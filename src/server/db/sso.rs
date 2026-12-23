//! Single sign-on: the providers an admin configures, and who a provider's subject is here.
//!
//! None of it is project data. The reads of a sign-in in progress (a provider by id, an identity
//! by subject, the buttons of the login page) happen before anyone is signed in and take no
//! access. What an admin configures or looks at (`require_admin`) and what a user sees of their
//! own sign-ins (`access.user()`) takes one.

use super::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;

/// A provider, with what a sign-in needs of it. The secret is sealed, and never leaves the server.
#[derive(Clone, FromQueryResult)]
pub struct Provider {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: Option<Vec<u8>>,
    /// Separated by spaces, in the order typed.
    pub scopes: String,
    pub domains: String,
    /// Separated by ", ", in the order typed. Empty: no rule.
    pub allowed_groups: String,
    pub admin_groups: String,
    pub create_users: bool,
    pub link_by_email: bool,
    pub enabled: bool,
}

/// One provider by id. During a sign-in, and for an admin's check of it: no access.
pub async fn provider(c: &impl Conn, id: i64) -> Result<Option<Provider>> {
    Sql::new(
        "SELECT p.id AS id, p.name AS name, p.kind AS kind, p.issuer_url AS issuer_url,
                p.client_id AS client_id, p.client_secret AS client_secret,
                COALESCE((SELECT group_concat(scope, ' ' ORDER BY position)
                          FROM sso_provider_scopes WHERE sso_provider_id = p.id), '') AS scopes,
                COALESCE((SELECT group_concat(domain, ' ' ORDER BY position)
                          FROM sso_provider_domains WHERE sso_provider_id = p.id), '') AS domains,
                COALESCE((SELECT group_concat(name, ', ' ORDER BY position) FROM sso_provider_groups
                          WHERE sso_provider_id = p.id AND role = 'allowed'), '') AS allowed_groups,
                COALESCE((SELECT group_concat(name, ', ' ORDER BY position) FROM sso_provider_groups
                          WHERE sso_provider_id = p.id AND role = 'admin'), '') AS admin_groups,
                p.create_users AS create_users, p.link_by_email AS link_by_email,
                p.enabled AS enabled
         FROM sso_providers p WHERE p.id = ",
    )
    .bind(id)
    .one(c)
    .await
}

/// A provider on the sign-in page.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Button {
    pub id: i64,
    pub name: String,
    pub kind: String,
}

/// The enabled providers, by name. The sign-in page asks before anyone is signed in.
pub async fn buttons(c: &impl Conn) -> Result<Vec<Button>> {
    Sql::new("SELECT id, name, kind FROM sso_providers WHERE enabled = 1 ORDER BY name")
        .all(c)
        .await
}

#[derive(FromQueryResult)]
struct Name {
    name: String,
}

/// The name of a provider, if it exists: so that a failed sign-in is audited for a real provider
/// only. Before anyone is signed in.
pub async fn provider_name(c: &impl Conn, id: i64) -> Result<Option<String>> {
    let row: Option<Name> = Sql::new("SELECT name FROM sso_providers WHERE id = ")
        .bind(id)
        .one(c)
        .await?;
    Ok(row.map(|r| r.name))
}

/// A provider as the admin's page shows it.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Listed {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub issuer_url: String,
    pub client_id: String,
    pub has_secret: bool,
    pub scopes: String,
    pub domains: String,
    pub allowed_groups: String,
    pub admin_groups: String,
    pub create_users: bool,
    pub link_by_email: bool,
    pub enabled: bool,
    pub identities: i64,
}

#[derive(Clone, Debug)]
pub struct Providers {
    pub providers: Vec<Listed>,
    /// The id the next provider will get: the largest plus one.
    pub next_id: i64,
}

pub async fn admin_list(c: &impl Conn, access: &Access) -> Result<Providers> {
    access.require_admin()?;
    let providers = Sql::new(
        "SELECT p.id AS id, p.name AS name, p.kind AS kind, p.issuer_url AS issuer_url,
                p.client_id AS client_id, p.client_secret IS NOT NULL AS has_secret,
                COALESCE((SELECT group_concat(scope, ' ' ORDER BY position)
                          FROM sso_provider_scopes WHERE sso_provider_id = p.id), '') AS scopes,
                COALESCE((SELECT group_concat(domain, ' ' ORDER BY position)
                          FROM sso_provider_domains WHERE sso_provider_id = p.id), '') AS domains,
                COALESCE((SELECT group_concat(name, ', ' ORDER BY position) FROM sso_provider_groups
                          WHERE sso_provider_id = p.id AND role = 'allowed'), '') AS allowed_groups,
                COALESCE((SELECT group_concat(name, ', ' ORDER BY position) FROM sso_provider_groups
                          WHERE sso_provider_id = p.id AND role = 'admin'), '') AS admin_groups,
                p.create_users AS create_users, p.link_by_email AS link_by_email,
                p.enabled AS enabled,
                (SELECT COUNT(*) FROM user_identities WHERE sso_provider_id = p.id) AS identities
         FROM sso_providers p ORDER BY lower(p.name)",
    )
    .all(c)
    .await?;
    let next_id = Sql::new("SELECT COALESCE(MAX(id), 0) + 1 FROM sso_providers")
        .scalar::<i64>(c)
        .await?
        .unwrap_or(1);
    Ok(Providers { providers, next_id })
}

/// What a provider is made or changed to. `scopes` and `domains` are words separated by spaces,
/// once each. The group lists are names, once each.
pub struct Form<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub issuer_url: &'a str,
    pub client_id: &'a str,
    pub create_users: bool,
    pub link_by_email: bool,
    pub enabled: bool,
    pub scopes: &'a str,
    pub domains: &'a str,
    pub allowed_groups: &'a [String],
    pub admin_groups: &'a [String],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    Made(i64),
    /// The most providers there may be exist already.
    Full,
    /// Another provider has this name, in any letter case.
    Taken,
}

#[derive(FromQueryResult)]
struct Id {
    id: i64,
}

/// Replaces the scopes, domains and groups of a provider with the typed ones, in that order. All
/// are already cleaned: once each, and short enough for the tables' CHECKs. Runs in the
/// transaction that writes the provider's row.
async fn set_lists(c: &impl Conn, id: i64, form: &Form<'_>) -> Result<()> {
    Sql::new("DELETE FROM sso_provider_scopes WHERE sso_provider_id = ")
        .bind(id)
        .exec(c)
        .await?;
    Sql::new("DELETE FROM sso_provider_domains WHERE sso_provider_id = ")
        .bind(id)
        .exec(c)
        .await?;
    Sql::new("DELETE FROM sso_provider_groups WHERE sso_provider_id = ")
        .bind(id)
        .exec(c)
        .await?;
    for (position, scope) in (0_i64..).zip(form.scopes.split_whitespace()) {
        Sql::new("INSERT INTO sso_provider_scopes (sso_provider_id, position, scope) VALUES (")
            .bind(id)
            .text(", ")
            .bind(position)
            .text(", ")
            .bind(scope)
            .text(")")
            .exec(c)
            .await?;
    }
    for (position, domain) in (0_i64..).zip(form.domains.split_whitespace()) {
        Sql::new("INSERT INTO sso_provider_domains (sso_provider_id, position, domain) VALUES (")
            .bind(id)
            .text(", ")
            .bind(position)
            .text(", ")
            .bind(domain)
            .text(")")
            .exec(c)
            .await?;
    }
    for (role, names) in [
        ("allowed", form.allowed_groups),
        ("admin", form.admin_groups),
    ] {
        for (position, name) in (0_i64..).zip(names) {
            Sql::new(
                "INSERT INTO sso_provider_groups (sso_provider_id, role, position, name) VALUES (",
            )
            .bind(id)
            .text(", ")
            .bind(role)
            .text(", ")
            .bind(position)
            .text(", ")
            .bind(name.as_str())
            .text(")")
            .exec(c)
            .await?;
        }
    }
    Ok(())
}

/// A new provider, if there is room (`max`) and the name is free.
pub async fn add(
    c: &impl Conn,
    access: &Access,
    form: &Form<'_>,
    max: i64,
    now: i64,
) -> Result<Added> {
    access.require_admin()?;
    let count = Sql::new("SELECT COUNT(*) FROM sso_providers")
        .scalar::<i64>(c)
        .await?
        .unwrap_or(0);
    if count >= max {
        return Ok(Added::Full);
    }
    let made: Option<Id> = Sql::new(
        "INSERT OR IGNORE INTO sso_providers (name, kind, issuer_url, client_id,
           create_users, link_by_email, enabled, created_at) VALUES (",
    )
    .bind(form.name)
    .text(", ")
    .bind(form.kind)
    .text(", ")
    .bind(form.issuer_url)
    .text(", ")
    .bind(form.client_id)
    .text(", ")
    .bind(form.create_users)
    .text(", ")
    .bind(form.link_by_email)
    .text(", ")
    .bind(form.enabled)
    .text(", ")
    .bind(now)
    .text(") RETURNING id")
    .one(c)
    .await?;
    let Some(made) = made else {
        return Ok(Added::Taken);
    };
    set_lists(c, made.id, form).await?;
    Ok(Added::Made(made.id))
}

/// Changes a provider, unless another one has the name. Whether it did (no: the name is taken,
/// or there is no such provider).
pub async fn update(c: &impl Conn, access: &Access, id: i64, form: &Form<'_>) -> Result<bool> {
    access.require_admin()?;
    let done = Sql::new("UPDATE sso_providers SET name = ")
        .bind(form.name)
        .text(", kind = ")
        .bind(form.kind)
        .text(", issuer_url = ")
        .bind(form.issuer_url)
        .text(", client_id = ")
        .bind(form.client_id)
        .text(", create_users = ")
        .bind(form.create_users)
        .text(", link_by_email = ")
        .bind(form.link_by_email)
        .text(", enabled = ")
        .bind(form.enabled)
        .text(" WHERE id = ")
        .bind(id)
        .text(" AND NOT EXISTS (SELECT 1 FROM sso_providers WHERE id != ")
        .bind(id)
        .text(" AND lower(name) = lower(")
        .bind(form.name)
        .text("))")
        .exec(c)
        .await?;
    if done == 0 {
        return Ok(false);
    }
    set_lists(c, id, form).await?;
    Ok(true)
}

/// Stores the provider's client secret, already sealed for this provider.
pub async fn set_secret(c: &impl Conn, access: &Access, id: i64, sealed: &[u8]) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE sso_providers SET client_secret = ")
        .bind(sealed.to_vec())
        .text(" WHERE id = ")
        .bind(id)
        .exec(c)
        .await?;
    Ok(())
}

/// What went with a deleted provider.
#[derive(Clone, Debug)]
pub struct Deleted {
    pub name: String,
    pub sessions_ended: u64,
    pub identities_removed: u64,
}

/// Deletes a provider with what it signed in: its sessions and linked identities. `None`: there
/// is no such provider.
pub async fn delete(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Deleted>> {
    access.require_admin()?;
    let Some(name) = provider_name(c, id).await? else {
        return Ok(None);
    };
    let sessions_ended = super::sessions::end_for_provider(c, access, id).await?;
    let identities_removed = Sql::new("DELETE FROM user_identities WHERE sso_provider_id = ")
        .bind(id)
        .exec(c)
        .await?;
    Sql::new("DELETE FROM sso_providers WHERE id = ")
        .bind(id)
        .exec(c)
        .await?;
    Ok(Some(Deleted {
        name,
        sessions_ended,
        identities_removed,
    }))
}

/// A sign-in linked to a user, as the admin's page lists it.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Linked {
    pub id: i64,
    pub user_id: i64,
    pub user_email: String,
    pub provider_id: i64,
    pub provider: String,
    pub email: String,
    pub created_at: i64,
    pub last_login_at: i64,
}

/// A user, for the choice of whom to link.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Person {
    pub id: i64,
    pub email: String,
    /// Whether a password can sign this user in.
    pub password: bool,
}

#[derive(Clone, Debug)]
pub struct Overview {
    pub identities: Vec<Linked>,
    pub people: Vec<Person>,
    pub providers: i64,
}

pub async fn overview(c: &impl Conn, access: &Access) -> Result<Overview> {
    access.require_admin()?;
    let identities = Sql::new(
        "SELECT i.id AS id, i.user_id AS user_id, u.email AS user_email,
                i.sso_provider_id AS provider_id, p.name AS provider, i.email AS email,
                i.created_at AS created_at, i.last_login_at AS last_login_at
         FROM user_identities i
           JOIN users u ON u.id = i.user_id JOIN sso_providers p ON p.id = i.sso_provider_id
         ORDER BY u.email, p.name",
    )
    .all(c)
    .await?;
    let people = Sql::new(
        "SELECT id, email, substr(password_hash, 1, 7) = '$argon2' AS password FROM users",
    )
    .all(c)
    .await?;
    let providers = Sql::new("SELECT COUNT(*) FROM sso_providers")
        .scalar::<i64>(c)
        .await?
        .unwrap_or(0);
    Ok(Overview {
        identities,
        people,
        providers,
    })
}

/// The link an admin cut: whose it was, and to which provider.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Unlinked {
    pub user_id: i64,
    pub provider_id: i64,
    pub name: String,
}

/// Cuts a link, and ends the sessions that provider made for that user. `None`: no such link.
pub async fn unlink(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Unlinked>> {
    access.require_admin()?;
    let row: Option<Unlinked> = Sql::new(
        "SELECT i.user_id AS user_id, i.sso_provider_id AS provider_id, p.name AS name
         FROM user_identities i JOIN sso_providers p ON p.id = i.sso_provider_id WHERE i.id = ",
    )
    .bind(id)
    .one(c)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Sql::new("DELETE FROM user_identities WHERE id = ")
        .bind(id)
        .exec(c)
        .await?;
    super::sessions::end_for_identity(c, access, row.user_id, row.provider_id).await?;
    Ok(Some(row))
}

/// The names of the providers each user is linked to, by provider name: the admin's users page.
pub async fn linked_names(c: &impl Conn, access: &Access) -> Result<Vec<(i64, String)>> {
    access.require_admin()?;
    #[derive(FromQueryResult)]
    struct Link {
        user_id: i64,
        name: String,
    }
    let rows: Vec<Link> = Sql::new(
        "SELECT i.user_id AS user_id, p.name AS name
         FROM user_identities i JOIN sso_providers p ON p.id = i.sso_provider_id ORDER BY p.name",
    )
    .all(c)
    .await?;
    Ok(rows.into_iter().map(|r| (r.user_id, r.name)).collect())
}

/// A provider the caller signed in through, for their account page.
#[derive(Clone, Debug, FromQueryResult)]
pub struct SignIn {
    pub provider: String,
    /// The verified address the provider gave at the last sign-in, if it gave one.
    pub email: String,
    pub last_login_at: i64,
}

/// The caller's own linked providers: nobody else's.
pub async fn own_sign_ins(c: &impl Conn, access: &Access) -> Result<Vec<SignIn>> {
    let Some(user) = access.user() else {
        return Ok(Vec::new());
    };
    Sql::new(
        "SELECT p.name AS provider, i.email AS email, i.last_login_at AS last_login_at
         FROM user_identities i JOIN sso_providers p ON p.id = i.sso_provider_id
         WHERE i.user_id = ",
    )
    .bind(user)
    .text(" ORDER BY p.name")
    .all(c)
    .await
}

/// A subject known here: who it is, and whether they may sign in.
#[derive(Clone, FromQueryResult)]
pub struct Known {
    pub id: i64,
    pub user_id: i64,
    pub user_email: String,
    pub password_hash: String,
    pub disabled: bool,
}

/// The user of a provider's subject. The subject, never the email, is the key. During a sign-in,
/// before anyone is signed in: no access.
pub async fn identity(
    c: &impl Conn,
    provider: i64,
    issuer_url: &str,
    sub: &str,
) -> Result<Option<Known>> {
    Sql::new(
        "SELECT i.id AS id, u.id AS user_id, u.email AS user_email,
                u.password_hash AS password_hash, u.disabled AS disabled
         FROM user_identities i JOIN users u ON u.id = i.user_id
         WHERE i.sso_provider_id = ",
    )
    .bind(provider)
    .text(" AND i.issuer_url = ")
    .bind(issuer_url)
    .text(" AND i.sub = ")
    .bind(sub)
    .one(c)
    .await
}

/// A sign-in of a known identity: the address the provider gave this time, and when.
pub async fn touch_identity(c: &impl Conn, id: i64, email: &str, now: i64) -> Result<()> {
    Sql::new("UPDATE user_identities SET email = ")
        .bind(email)
        .text(", last_login_at = ")
        .bind(now)
        .text(" WHERE id = ")
        .bind(id)
        .exec(c)
        .await?;
    Ok(())
}

pub struct NewIdentity<'a> {
    pub user_id: i64,
    pub provider: i64,
    pub issuer_url: &'a str,
    pub sub: &'a str,
    pub email: &'a str,
    pub now: i64,
}

/// Links a provider's subject to a user. During a sign-in, before anyone is signed in.
pub async fn link_identity(c: &impl Conn, new: &NewIdentity<'_>) -> Result<()> {
    Sql::new(
        "INSERT INTO user_identities
           (user_id, sso_provider_id, issuer_url, sub, email, created_at, last_login_at) VALUES (",
    )
    .bind(new.user_id)
    .text(", ")
    .bind(new.provider)
    .text(", ")
    .bind(new.issuer_url)
    .text(", ")
    .bind(new.sub)
    .text(", ")
    .bind(new.email)
    .text(", ")
    .bind(new.now)
    .text(", ")
    .bind(new.now)
    .text(")")
    .exec(c)
    .await?;
    Ok(())
}

#[derive(FromQueryResult)]
struct Switch {
    password_login: bool,
}

/// Whether an admin left password sign-in on. Only the stored choice: `sso::password_login` says
/// what is offered. Read before anyone is signed in: no access.
pub async fn password_login(c: &impl Conn) -> Result<bool> {
    let row: Option<Switch> = Sql::new("SELECT password_login FROM signin_settings WHERE id = 1")
        .one(c)
        .await?;
    Ok(row.is_none_or(|r| r.password_login))
}

pub async fn set_password_login(c: &impl Conn, access: &Access, on: bool) -> Result<()> {
    access.require_admin()?;
    // An upsert: with the row missing, an UPDATE would report success and store nothing.
    Sql::new("INSERT INTO signin_settings (id, password_login) VALUES (1, ")
        .bind(on)
        .text(") ON CONFLICT (id) DO UPDATE SET password_login = excluded.password_login")
        .exec(c)
        .await?;
    Ok(())
}
