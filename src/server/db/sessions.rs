//! Sessions (a browser that signed in) and the credential of a runner, the other way to be known
//! to the server.
//!
//! A session belongs to a user, not to a project: what the user may see in a project is decided by
//! the role query of `db::projects`. The lookups before anyone is signed in (by cookie hash, by
//! runner credential) take no access; a user's own sessions are filtered by `access.user()`;
//! listing or ending another user's, or all sessions of a provider, is for an admin.

use super::entity::sessions;
use super::{Access, Conn, Result, Sql};
use sea_orm::{ColumnTrait, EntityTrait, FromQueryResult, QueryFilter};

/// The user a live session belongs to, as every request reads them.
#[derive(Clone, Debug, FromQueryResult)]
pub struct SessionUser {
    pub id: i64,
    pub email: String,
    pub admin: bool,
    pub last_seen_at: i64,
    /// Whether a password can sign this account in.
    pub password: bool,
    /// The name of the provider the session was made through, if any.
    pub sso_provider: Option<String>,
}

/// The enabled user of a session that has not expired. Every request asks, so nothing about the
/// user goes stale.
pub async fn by_token(c: &impl Conn, token_hash: &str, now: i64) -> Result<Option<SessionUser>> {
    Sql::new(
        "SELECT u.id AS id, u.email AS email, u.is_admin AS admin,
                s.last_seen_at AS last_seen_at,
                substr(u.password_hash, 1, 7) = '$argon2' AS password,
                (SELECT p.name FROM sso_providers p WHERE p.id = s.sso_provider_id) AS sso_provider
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ",
    )
    .bind(token_hash)
    .text(" AND s.expires_at >= ")
    .bind(now)
    .text(" AND u.disabled = 0")
    .one(c)
    .await
}

/// Counts the session as used at `now`: written only when the stored time is `gap` seconds
/// old, and the guard in the statement keeps simultaneous requests to one write. It is the
/// session's own record, written while the request is being admitted.
pub async fn touch(c: &impl Conn, token_hash: &str, now: i64, gap: i64) -> Result<()> {
    Sql::new("UPDATE sessions SET last_seen_at = ")
        .bind(now)
        .text(" WHERE token_hash = ")
        .bind(token_hash)
        .text(" AND last_seen_at <= ")
        .bind(now)
        .text(" - ")
        .bind(gap)
        .exec(c)
        .await?;
    Ok(())
}

/// A session to make: the user is named, and the password hash is the one that was verified.
pub struct NewSession<'a> {
    pub token_hash: &'a str,
    pub user_id: i64,
    /// The hash the password was checked against.
    pub password_hash: &'a str,
    pub now: i64,
    pub expires_at: i64,
    pub user_agent: &'a str,
    pub address: &'a str,
    pub sso_provider: Option<i64>,
    /// Sealed.
    pub id_token: Option<&'a [u8]>,
}

/// Makes the session, after clearing the expired ones, and says whether it did. It does not when
/// the user was disabled or got another password since `password_hash` was read: one statement
/// decides, so that a session never outlives the password it was made with.
pub async fn create(c: &impl Conn, new: &NewSession<'_>) -> Result<bool> {
    sessions::Entity::delete_many()
        .filter(sessions::Column::ExpiresAt.lt(new.now))
        .exec(c.raw())
        .await?;
    let made = Sql::new(
        "INSERT INTO sessions (token_hash, user_id, expires_at, created_at, last_seen_at,
           user_agent, client_address, sso_provider_id, id_token)
         SELECT ",
    )
    .bind(new.token_hash)
    .text(", id, ")
    .bind(new.expires_at)
    .text(", ")
    .bind(new.now)
    .text(", ")
    .bind(new.now)
    .text(", ")
    .bind(new.user_agent)
    .text(", ")
    .bind(new.address)
    .text(", ")
    .bind(new.sso_provider)
    .text(", ")
    .bind(new.id_token.map(<[u8]>::to_vec))
    .text(" FROM users WHERE id = ")
    .bind(new.user_id)
    .text(" AND password_hash = ")
    .bind(new.password_hash)
    .text(" AND disabled = 0")
    .exec(c)
    .await?;
    Ok(made == 1)
}

/// Ends the session of this cookie hash, if there is one. Logging out, or logging in again.
pub async fn end(c: &impl Conn, token_hash: &str) -> Result<()> {
    sessions::Entity::delete_many()
        .filter(sessions::Column::TokenHash.eq(token_hash))
        .exec(c.raw())
        .await?;
    Ok(())
}

/// What a session made by a provider remembers for the provider's own logout.
#[derive(Clone, FromQueryResult)]
pub struct Ended {
    pub sso_provider_id: Option<i64>,
    /// Sealed.
    pub id_token: Option<Vec<u8>>,
}

/// Ends the session of this cookie hash, and returns what it remembered, if it was there.
pub async fn take(c: &impl Conn, token_hash: &str) -> Result<Option<Ended>> {
    Sql::new("DELETE FROM sessions WHERE token_hash = ")
        .bind(token_hash)
        .text(" RETURNING sso_provider_id, id_token")
        .one(c)
        .await
}

/// A session as it is listed: named by `public_id`, never by the token or its hash.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Listed {
    pub id: String,
    pub current: bool,
    pub user_agent: String,
    pub address: String,
    /// The name of the provider it was signed in through. `None`: with a password.
    pub provider: Option<String>,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub expires_at: i64,
}

/// The caller's own sessions that have not ended, the one with `current_hash` first.
pub async fn list_own(
    c: &impl Conn,
    access: &Access,
    current_hash: &str,
    now: i64,
    limit: i64,
) -> Result<Vec<Listed>> {
    let Some(user) = access.user() else {
        return Ok(Vec::new());
    };
    listed(c, user, current_hash, now, limit).await
}

/// The same of any user, for an admin. `current_hash` marks the admin's own, if it is theirs.
pub async fn list_for_user(
    c: &impl Conn,
    access: &Access,
    user_id: i64,
    current_hash: &str,
    now: i64,
    limit: i64,
) -> Result<Vec<Listed>> {
    access.require_admin()?;
    listed(c, user_id, current_hash, now, limit).await
}

async fn listed(
    c: &impl Conn,
    user: i64,
    current_hash: &str,
    now: i64,
    limit: i64,
) -> Result<Vec<Listed>> {
    Sql::new("SELECT public_id AS id, token_hash = ")
        .bind(current_hash)
        .text(
            " AS \"current\", user_agent, client_address AS address,
              (SELECT p.name FROM sso_providers p WHERE p.id = sessions.sso_provider_id) AS provider,
              created_at, last_seen_at, expires_at FROM sessions WHERE user_id = ",
        )
        .bind(user)
        .text(" AND expires_at >= ")
        .bind(now)
        .text(" ORDER BY token_hash = ")
        .bind(current_hash)
        .text(" DESC, last_seen_at DESC LIMIT ")
        .bind(limit)
        .all(c)
        .await
}

#[derive(FromQueryResult)]
struct Current {
    current: bool,
}

/// Ends one of the caller's own sessions by its public id. `None`: it is not theirs, or not
/// there, which look the same. `Some(true)`: it was the one with `current_hash`.
pub async fn revoke_own(
    c: &impl Conn,
    access: &Access,
    public_id: &str,
    current_hash: &str,
) -> Result<Option<bool>> {
    let Some(user) = access.user() else {
        return Ok(None);
    };
    revoke(c, user, public_id, current_hash).await
}

/// The same for a session of `user_id`, for an admin. A session of anyone else is `None`.
pub async fn revoke_for_user(
    c: &impl Conn,
    access: &Access,
    user_id: i64,
    public_id: &str,
    current_hash: &str,
) -> Result<Option<bool>> {
    access.require_admin()?;
    revoke(c, user_id, public_id, current_hash).await
}

async fn revoke(
    c: &impl Conn,
    user: i64,
    public_id: &str,
    current_hash: &str,
) -> Result<Option<bool>> {
    let gone: Option<Current> = Sql::new("DELETE FROM sessions WHERE public_id = ")
        .bind(public_id)
        .text(" AND user_id = ")
        .bind(user)
        .text(" RETURNING token_hash = ")
        .bind(current_hash)
        .text(" AS \"current\"")
        .one(c)
        .await?;
    Ok(gone.map(|g| g.current))
}

/// Ends every session of the caller but the one with `current_hash`. How many.
pub async fn revoke_others(c: &impl Conn, access: &Access, current_hash: &str) -> Result<u64> {
    let Some(user) = access.user() else {
        return Ok(0);
    };
    let done = sessions::Entity::delete_many()
        .filter(sessions::Column::UserId.eq(user))
        .filter(sessions::Column::TokenHash.ne(current_hash))
        .exec(c.raw())
        .await?;
    Ok(done.rows_affected)
}

/// Ends every session of `user_id`: the user's own (a password change), or any user's for an
/// admin (a reset, a disabled account). How many.
pub async fn end_for_user(c: &impl Conn, access: &Access, user_id: i64) -> Result<u64> {
    if !access.administers() && access.user() != Some(user_id) {
        return Ok(0);
    }
    let done = sessions::Entity::delete_many()
        .filter(sessions::Column::UserId.eq(user_id))
        .exec(c.raw())
        .await?;
    Ok(done.rows_affected)
}

/// Ends every session a provider made: it was switched off, pointed at another issuer, or
/// deleted. How many.
pub async fn end_for_provider(c: &impl Conn, access: &Access, provider: i64) -> Result<u64> {
    access.require_admin()?;
    let done = sessions::Entity::delete_many()
        .filter(sessions::Column::SsoProviderId.eq(provider))
        .exec(c.raw())
        .await?;
    Ok(done.rows_affected)
}

/// Ends the sessions of one user that a provider made: the link between them was cut.
pub async fn end_for_identity(
    c: &impl Conn,
    access: &Access,
    user_id: i64,
    provider: i64,
) -> Result<u64> {
    access.require_admin()?;
    let done = sessions::Entity::delete_many()
        .filter(sessions::Column::UserId.eq(user_id))
        .filter(sessions::Column::SsoProviderId.eq(provider))
        .exec(c.raw())
        .await?;
    Ok(done.rows_affected)
}

#[derive(FromQueryResult)]
struct RunnerId {
    id: i64,
}

/// The runner of a credential that is not revoked: it is marked seen now, and the protocol
/// version it spoke is recorded even when the server refuses it, so that the UI can show
/// "outdated". Before anyone is known: no access.
pub async fn runner_seen(
    c: &impl Conn,
    credential_hash: &str,
    version: u32,
    now: i64,
) -> Result<Option<i64>> {
    let row: Option<RunnerId> = Sql::new("UPDATE runners SET last_seen_at = ")
        .bind(now)
        .text(", protocol_version = ")
        .bind(i64::from(version))
        .text(" WHERE credential_hash = ")
        .bind(credential_hash)
        .text(" AND revoked = 0 RETURNING id")
        .one(c)
        .await?;
    Ok(row.map(|r| r.id))
}
