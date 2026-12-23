//! API tokens: the lookup of a token that is presented, a user's own tokens, the admin's view of
//! everyone's, and the instance setting about tokens that never end.
//!
//! A token is a credential of its user, not project data: what a token may reach is decided by the
//! role query of `db::projects` (it knows the token's project list and scope). Here a user's own
//! tokens are filtered by `access.user()`, and what only an admin may see or change goes through
//! `access.require_admin()`. Project names inside a token's list are shown only for projects the
//! access sees.

use super::{Access, Conn, Result, Sql, is_unique_violation};
use sea_orm::FromQueryResult;

/// A token as the gate reads it, with its owner.
#[derive(Clone, FromQueryResult)]
pub struct Found {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub public_id: String,
    pub secret_hash: String,
    pub scope: String,
    pub all_projects: bool,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub last_used_at: Option<i64>,
    pub username: String,
    pub admin: bool,
    pub disabled: bool,
}

/// One indexed lookup by public id. The owner comes with it, so that a disabled user's tokens
/// are dead on the same request. Before anyone is known: no access.
pub async fn find(c: &impl Conn, public_id: &str) -> Result<Option<Found>> {
    Sql::new(
        "SELECT t.id AS id, t.user_id AS user_id, t.name AS name, t.public_id AS public_id,
                t.secret_hash AS secret_hash, t.scope AS scope, t.all_projects AS all_projects,
                t.expires_at AS expires_at, t.revoked_at AS revoked_at,
                t.last_used_at AS last_used_at, u.username AS username,
                u.is_admin AS admin, u.disabled AS disabled
         FROM api_tokens t JOIN users u ON u.id = t.user_id
         WHERE t.public_id = ",
    )
    .bind(public_id)
    .one(c)
    .await
}

/// The projects a limited token lists, as ids: read while the token is being checked, before
/// there is an access for it to be seen through.
pub async fn allowlist(c: &impl Conn, token_id: i64) -> Result<Vec<i64>> {
    Sql::new("SELECT project_id FROM api_token_projects WHERE api_token_id = ")
        .bind(token_id)
        .column(c)
        .await
}

/// Records a use, if none was recorded in the last minute: a busy token must not turn into a
/// write on every request. One statement decides, so racing requests write once. Part of
/// checking the token, before there is an access.
pub async fn touch(c: &impl Conn, id: i64, now: i64, address: &str) -> Result<()> {
    Sql::new("UPDATE api_tokens SET last_used_at = ")
        .bind(now)
        .text(", last_used_address = ")
        .bind(address)
        .text(" WHERE id = ")
        .bind(id)
        .text(" AND (last_used_at IS NULL OR last_used_at <= ")
        .bind(now)
        .text(" - 60)")
        .exec(c)
        .await?;
    Ok(())
}

/// Dead tokens of the caller go a month after they died, so that making and revoking them in a
/// loop cannot grow the table.
pub async fn prune(c: &impl Conn, access: &Access, before: i64) -> Result<()> {
    let Some(user) = access.user() else {
        return Ok(());
    };
    Sql::new("DELETE FROM api_tokens WHERE user_id = ")
        .bind(user)
        .text(" AND (revoked_at < ")
        .bind(before)
        .text(" OR expires_at < ")
        .bind(before)
        .text(")")
        .exec(c)
        .await?;
    Ok(())
}

pub struct New<'a> {
    pub name: &'a str,
    pub public_id: &'a str,
    pub secret_hash: &'a str,
    pub scope: &'a str,
    pub all_projects: bool,
    pub expires_at: Option<i64>,
    pub now: i64,
    /// Most tokens that work a user may have, this one included.
    pub max_active: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Inserted {
    Made(i64),
    /// The user has `max_active` that work already.
    Full,
    /// The public id is taken: the caller draws another.
    Taken,
}

#[derive(FromQueryResult)]
struct Id {
    id: i64,
}

/// A token for the caller, limited to `projects` (all of them are listed, and only those the
/// access sees are kept: a project it cannot see is not added). One statement counts the user's
/// tokens that work and adds this one, so that the limit holds however many connections there
/// are and however many requests come at once. Only a clash of public ids is turned into
/// `Taken`: any other failure, a failed CHECK or a missing value, is an error, and the caller
/// does not go round again. Not for a runner or the system: they own no tokens.
pub async fn insert(
    c: &impl Conn,
    access: &Access,
    new: &New<'_>,
    projects: &[i64],
) -> Result<Inserted> {
    let Some(user) = access.user() else {
        return Ok(Inserted::Full);
    };
    let made: Result<Option<Id>> = Sql::new(
        "INSERT INTO api_tokens
           (user_id, name, public_id, secret_hash, scope, all_projects, expires_at, created_at)
         SELECT ",
    )
    .bind(user)
    .text(", ")
    .bind(new.name)
    .text(", ")
    .bind(new.public_id)
    .text(", ")
    .bind(new.secret_hash)
    .text(", ")
    .bind(new.scope)
    .text(", ")
    .bind(new.all_projects)
    .text(", ")
    .bind(new.expires_at)
    .text(", ")
    .bind(new.now)
    .text(" WHERE (SELECT COUNT(*) FROM api_tokens WHERE user_id = ")
    .bind(user)
    .text(" AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ")
    .bind(new.now)
    .text(")) < ")
    .bind(new.max_active)
    .text(" RETURNING id")
    .one(c)
    .await;
    let id = match made {
        Ok(Some(row)) => row.id,
        Ok(None) => return Ok(Inserted::Full),
        Err(e) if is_unique_violation(&e) => return Ok(Inserted::Taken),
        Err(e) => return Err(e),
    };
    for project in projects {
        // The same rule as everywhere: only what the access sees.
        Sql::new("INSERT INTO api_token_projects (api_token_id, project_id) SELECT ")
            .bind(id)
            .text(", p.id FROM projects p WHERE p.id = ")
            .bind(*project)
            .within(access, "p.id")
            .exec(c)
            .await?;
    }
    Ok(Inserted::Made(id))
}

/// A token for the list views. `projects` is JSON: `[{"id": 1, "name": "x"}]`.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Row {
    pub id: i64,
    pub user_id: i64,
    pub owner: String,
    pub public_id: String,
    pub name: String,
    pub scope: String,
    pub all_projects: bool,
    pub projects: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub last_used_address: Option<String>,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

/// Newest first, `limit` of them with an id below `before`. `user` and `state` (`active`,
/// `expired`, `revoked`, or `dead` for the last two) narrow it down. An admin may ask for any
/// user's tokens or everyone's; anyone else gets their own, and nothing when they ask for
/// another's.
pub async fn list(
    c: &impl Conn,
    access: &Access,
    user: Option<i64>,
    state: Option<&str>,
    before: i64,
    limit: i64,
    now: i64,
) -> Result<Vec<Row>> {
    if !access.administers() && (user.is_none() || user != access.user()) {
        return Ok(Vec::new());
    }
    let mut q = Sql::new(
        "SELECT t.id AS id, t.user_id AS user_id, u.username AS owner, t.public_id AS public_id,
                t.name AS name, t.scope AS scope, t.all_projects AS all_projects,
                (SELECT json_group_array(json_object('id', p.id, 'name', p.name))
                   FROM api_token_projects a JOIN projects p ON p.id = a.project_id
                   WHERE a.api_token_id = t.id",
    );
    q.push_within(access, "p.id");
    q.push(
        ") AS projects, t.created_at AS created_at, t.last_used_at AS last_used_at,
                t.last_used_address AS last_used_address, t.expires_at AS expires_at,
                t.revoked_at AS revoked_at
         FROM api_tokens t JOIN users u ON u.id = t.user_id
         WHERE t.id < ",
    )
    .push_bind(before);
    if let Some(user) = user {
        q.push(" AND t.user_id = ").push_bind(user);
    }
    match state {
        None => {}
        Some("revoked") => {
            q.push(" AND t.revoked_at IS NOT NULL");
        }
        Some("dead") => {
            q.push(" AND (t.revoked_at IS NOT NULL OR t.expires_at <= ")
                .push_bind(now)
                .push(")");
        }
        Some("expired") => {
            q.push(" AND t.revoked_at IS NULL AND t.expires_at <= ")
                .push_bind(now);
        }
        Some("active") => {
            q.push(" AND t.revoked_at IS NULL AND (t.expires_at IS NULL OR t.expires_at > ")
                .push_bind(now)
                .push(")");
        }
        // A state nobody has: no token is in it.
        Some(_) => {
            q.push(" AND 0");
        }
    }
    q.push(" ORDER BY t.id DESC LIMIT ").push_bind(limit);
    q.all(c).await
}

/// The names of a token's projects, for `me`: those the access sees.
pub async fn projects_of(
    c: &impl Conn,
    access: &Access,
    token_id: i64,
) -> Result<Vec<(i64, String)>> {
    #[derive(FromQueryResult)]
    struct P {
        id: i64,
        name: String,
    }
    let rows: Vec<P> = Sql::new(
        "SELECT p.id AS id, p.name AS name FROM api_token_projects a
         JOIN projects p ON p.id = a.project_id WHERE a.api_token_id = ",
    )
    .bind(token_id)
    .within(access, "p.id")
    .text(" ORDER BY p.name, p.id")
    .all(c)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.name)).collect())
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Brief {
    pub user_id: i64,
    pub name: String,
    pub public_id: String,
    pub revoked_at: Option<i64>,
}

/// One token: any for an admin, the caller's own for anyone else. One that is not theirs is as
/// missing as one that is not there.
pub async fn brief(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Brief>> {
    let mut q = Sql::new("SELECT user_id, name, public_id, revoked_at FROM api_tokens WHERE id = ")
        .bind(id);
    if !access.administers() {
        let Some(user) = access.user() else {
            return Ok(None);
        };
        q = q.text(" AND user_id = ").bind(user);
    }
    q.one(c).await
}

/// Ends a token, if it is the caller's (an admin's: anyone's) and still works. Whether it did.
pub async fn revoke(c: &impl Conn, access: &Access, id: i64, now: i64) -> Result<bool> {
    let mut q = Sql::new("UPDATE api_tokens SET revoked_at = ")
        .bind(now)
        .text(" WHERE id = ")
        .bind(id)
        .text(" AND revoked_at IS NULL");
    if !access.administers() {
        let Some(user) = access.user() else {
            return Ok(false);
        };
        q = q.text(" AND user_id = ").bind(user);
    }
    Ok(q.exec(c).await? > 0)
}

/// Every token of `user_id` that still works: the user's own, or any user's for an admin. How
/// many.
pub async fn revoke_all(c: &impl Conn, access: &Access, user_id: i64, now: i64) -> Result<u64> {
    if !access.administers() && access.user() != Some(user_id) {
        return Ok(0);
    }
    Sql::new("UPDATE api_tokens SET revoked_at = ")
        .bind(now)
        .text(" WHERE user_id = ")
        .bind(user_id)
        .text(" AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ")
        .bind(now)
        .text(")")
        .exec(c)
        .await
}

/// Whether tokens without an end may be made. An instance setting, read by whoever lists tokens.
pub async fn allow_no_expiry(c: &impl Conn) -> Result<bool> {
    let allow: Option<bool> = Sql::new("SELECT allow_no_expiry FROM api_settings WHERE id = 1")
        .scalar(c)
        .await?;
    Ok(allow.unwrap_or(false))
}

pub async fn set_allow_no_expiry(c: &impl Conn, access: &Access, allow: bool) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE api_settings SET allow_no_expiry = ")
        .bind(allow)
        .text(" WHERE id = 1")
        .exec(c)
        .await?;
    Ok(())
}

/// With the setting off, a token that never expired gets an end. How many.
pub async fn end_never_expiring(c: &impl Conn, access: &Access, at: i64) -> Result<u64> {
    access.require_admin()?;
    Sql::new("UPDATE api_tokens SET expires_at = ")
        .bind(at)
        .text(" WHERE expires_at IS NULL AND revoked_at IS NULL")
        .exec(c)
        .await
}

/// What a user proves with at the moment of making a token: the password hash they have (an
/// Argon2 hash, or an empty or marker text for an account without a password), and when their
/// session began. `None`: no such session, or the user is disabled.
#[derive(Clone, FromQueryResult)]
pub struct Proof {
    pub password_hash: String,
    pub session_created_at: i64,
}

/// The caller's own session and password: nobody else's.
pub async fn proof(
    c: &impl Conn,
    access: &Access,
    session_hash: &str,
    now: i64,
) -> Result<Option<Proof>> {
    let Some(user) = access.user() else {
        return Ok(None);
    };
    Sql::new(
        "SELECT u.password_hash AS password_hash, s.created_at AS session_created_at
         FROM users u JOIN sessions s ON s.user_id = u.id
         WHERE u.id = ",
    )
    .bind(user)
    .text(" AND s.token_hash = ")
    .bind(session_hash)
    .text(" AND s.expires_at >= ")
    .bind(now)
    .text(" AND u.disabled = 0")
    .one(c)
    .await
}
