//! Users, their flags and passwords, and what an admin grants them in projects.
//!
//! An account is not project data. The lookups made before anyone is signed in (by name, by
//! email for a single sign-on) take no access. A user's own password is the caller's own row
//! (`access.user()`). The users list, the flags, an admin's password reset, email addresses and
//! the grants of projects (`set_member`) are for an admin: `access.require_admin()` is their
//! first line, so a route that let anyone else in fails loudly instead of leaking.

use super::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;

#[derive(FromQueryResult)]
struct Count {
    n: i64,
}

/// Whether any user exists: false only before the setup.
pub async fn exists(c: &impl Conn) -> Result<bool> {
    let any: Option<bool> = Sql::new("SELECT EXISTS(SELECT 1 FROM users)")
        .scalar(c)
        .await?;
    Ok(any.unwrap_or(false))
}

/// What signing in with a name needs of the account.
#[derive(Clone, FromQueryResult)]
pub struct Login {
    pub id: i64,
    pub password_hash: String,
}

/// The enabled user of this name. Before anyone is signed in: no access.
pub async fn login_by_name(c: &impl Conn, username: &str) -> Result<Option<Login>> {
    Sql::new("SELECT id, password_hash FROM users WHERE username = ")
        .bind(username)
        .text(" AND disabled = 0")
        .one(c)
        .await
}

/// A user as the admin's list shows them.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Listed {
    pub id: i64,
    pub username: String,
    pub admin: bool,
    pub disabled: bool,
    /// From the audit log: `None` for an account that predates it.
    pub created_at: Option<i64>,
    pub last_login_at: Option<i64>,
    /// Sessions open now.
    pub sessions: i64,
}

pub async fn list(c: &impl Conn, access: &Access, now: i64) -> Result<Vec<Listed>> {
    access.require_admin()?;
    Sql::new(
        "SELECT u.id AS id, u.username AS username, u.is_admin AS admin, u.disabled AS disabled,
                (SELECT MIN(e.created_at) FROM audit_entries e
                  WHERE e.target_kind = 'user' AND e.target_id = u.id
                    AND e.action IN ('user.created', 'user.sso_created', 'auth.setup_completed')) AS created_at,
                (SELECT MAX(e.created_at) FROM audit_entries e
                  WHERE e.actor_kind = 'user' AND e.actor_id = u.id
                    AND e.action IN ('auth.login', 'auth.sso_login')) AS last_login_at,
                (SELECT COUNT(*) FROM sessions s WHERE s.user_id = u.id AND s.expires_at >= ",
    )
    .bind(now)
    .text(") AS sessions FROM users u ORDER BY u.username")
    .all(c)
    .await
}

/// One grant of a project to a user.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Membership {
    pub user_id: i64,
    pub project_id: i64,
    pub name: String,
    pub role: String,
}

/// Every grant of every user, by project name: the admin's users page.
pub async fn memberships(c: &impl Conn, access: &Access) -> Result<Vec<Membership>> {
    access.require_admin()?;
    Sql::new(
        "SELECT m.user_id AS user_id, m.project_id AS project_id, p.name AS name, m.role AS role
         FROM members m JOIN projects p ON p.id = m.project_id ORDER BY p.name",
    )
    .all(c)
    .await
}

#[derive(FromQueryResult)]
struct Id {
    id: i64,
}

/// A new user. `None`: the name is taken (in any letter case).
pub async fn add(
    c: &impl Conn,
    access: &Access,
    username: &str,
    password_hash: &str,
    admin: bool,
) -> Result<Option<i64>> {
    access.require_admin()?;
    let row: Option<Id> =
        Sql::new("INSERT OR IGNORE INTO users (username, password_hash, is_admin) VALUES (")
            .bind(username)
            .text(", ")
            .bind(password_hash)
            .text(", ")
            .bind(admin)
            .text(") RETURNING id")
            .one(c)
            .await?;
    Ok(row.map(|r| r.id))
}

/// The first user, an admin, made by the setup: in the same statement that checks that there is
/// none, so that two setups cannot both win. `None`: there is one already. Before anyone is
/// signed in: no access.
pub async fn create_first_admin(
    c: &impl Conn,
    username: &str,
    password_hash: &str,
) -> Result<Option<i64>> {
    let row: Option<Id> = Sql::new("INSERT INTO users (username, password_hash, is_admin) SELECT ")
        .bind(username)
        .text(", ")
        .bind(password_hash)
        .text(", 1 WHERE NOT EXISTS (SELECT 1 FROM users) RETURNING id")
        .one(c)
        .await?;
    Ok(row.map(|r| r.id))
}

#[derive(Clone, Copy, Debug, FromQueryResult)]
pub struct Flags {
    pub admin: bool,
    pub disabled: bool,
}

pub async fn flags(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Flags>> {
    access.require_admin()?;
    Sql::new("SELECT is_admin AS admin, disabled FROM users WHERE id = ")
        .bind(id)
        .one(c)
        .await
}

/// Sets the flags, unless that would leave no enabled admin: one statement, so that two admins
/// cannot demote each other at once. Whether it was done.
pub async fn set_flags(
    c: &impl Conn,
    access: &Access,
    id: i64,
    admin: bool,
    disabled: bool,
) -> Result<bool> {
    access.require_admin()?;
    let done = Sql::new("UPDATE users SET is_admin = ")
        .bind(admin)
        .text(", disabled = ")
        .bind(disabled)
        .text(" WHERE id = ")
        .bind(id)
        .text(" AND ((")
        .bind(admin)
        .text(" = 1 AND ")
        .bind(disabled)
        .text(" = 0) OR EXISTS (SELECT 1 FROM users WHERE id != ")
        .bind(id)
        .text(" AND is_admin = 1 AND disabled = 0))")
        .exec(c)
        .await?;
    Ok(done > 0)
}

/// An admin gives a user another password.
pub async fn set_password(c: &impl Conn, access: &Access, id: i64, hash: &str) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE users SET password_hash = ")
        .bind(hash)
        .text(" WHERE id = ")
        .bind(id)
        .exec(c)
        .await?;
    Ok(())
}

#[derive(FromQueryResult)]
struct Hash {
    password_hash: String,
}

/// The caller's own password hash.
pub async fn password_hash(c: &impl Conn, access: &Access) -> Result<Option<String>> {
    let Some(user) = access.user() else {
        return Ok(None);
    };
    let row: Option<Hash> = Sql::new("SELECT password_hash FROM users WHERE id = ")
        .bind(user)
        .one(c)
        .await?;
    Ok(row.map(|r| r.password_hash))
}

/// The caller's own password, from `checked` (the hash they proved they know) to `hash`: only if
/// the account is still as it was and enabled. Whether it was changed.
pub async fn change_password(
    c: &impl Conn,
    access: &Access,
    hash: &str,
    checked: &str,
) -> Result<bool> {
    let Some(user) = access.user() else {
        return Ok(false);
    };
    let done = Sql::new("UPDATE users SET password_hash = ")
        .bind(hash)
        .text(" WHERE id = ")
        .bind(user)
        .text(" AND password_hash = ")
        .bind(checked)
        .text(" AND disabled = 0")
        .exec(c)
        .await?;
    Ok(done > 0)
}

/// Whether the session is of an enabled admin: asked again inside the transaction of a change,
/// because hashing took a while. The caller's own session, not project data.
pub async fn session_is_admin(c: &impl Conn, session_hash: &str) -> Result<bool> {
    let row: Option<Count> = Sql::new(
        "SELECT 1 AS n FROM users u JOIN sessions s ON s.user_id = u.id
         WHERE s.token_hash = ",
    )
    .bind(session_hash)
    .text(" AND u.is_admin = 1 AND u.disabled = 0")
    .one(c)
    .await?;
    Ok(row.is_some())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmailSet {
    Done,
    /// No such user.
    Unknown,
    /// Another user has this address.
    Taken,
}

/// The address a provider that links by email matches, as an admin sets it. Empty takes it away.
/// Unique among users, in any letter case.
pub async fn set_email(c: &impl Conn, access: &Access, id: i64, email: &str) -> Result<EmailSet> {
    access.require_admin()?;
    let done = Sql::new("UPDATE users SET email = ")
        .bind(email)
        .text(" WHERE id = ")
        .bind(id)
        .text(" AND (")
        .bind(email)
        .text(" = '' OR NOT EXISTS (SELECT 1 FROM users WHERE id != ")
        .bind(id)
        .text(" AND lower(email) = ")
        .bind(email)
        .text("))")
        .exec(c)
        .await?;
    if done > 0 {
        return Ok(EmailSet::Done);
    }
    let exists: Option<Count> = Sql::new("SELECT COUNT(*) AS n FROM users WHERE id = ")
        .bind(id)
        .one(c)
        .await?;
    Ok(if exists.is_none_or(|e| e.n == 0) {
        EmailSet::Unknown
    } else {
        EmailSet::Taken
    })
}

/// The user a provider's verified address may be linked to.
#[derive(Clone, FromQueryResult)]
pub struct Candidate {
    pub id: i64,
    pub username: String,
    pub password_hash: String,
    pub disabled: bool,
    pub admin: bool,
    /// How many provider sign-ins the user has already.
    pub identities: i64,
}

/// The user whose address an admin set to this one, in any letter case. During a single sign-on
/// callback, before anyone is signed in: no access.
pub async fn link_candidate(c: &impl Conn, email: &str) -> Result<Option<Candidate>> {
    Sql::new(
        "SELECT id, username, password_hash, disabled, is_admin AS admin,
                (SELECT COUNT(*) FROM user_identities WHERE user_id = users.id) AS identities
         FROM users WHERE email != '' AND lower(email) = lower(",
    )
    .bind(email)
    .text(")")
    .one(c)
    .await
}

/// Whether a user of this name exists, in any letter case. During a single sign-on callback.
pub async fn name_taken(c: &impl Conn, name: &str) -> Result<bool> {
    let taken: Option<bool> =
        Sql::new("SELECT EXISTS(SELECT 1 FROM users WHERE lower(username) = lower(")
            .bind(name)
            .text("))")
            .scalar(c)
            .await?;
    Ok(taken.unwrap_or(false))
}

/// A user a provider's first sign-in makes: no admin, and a hash no password verifies against.
/// During a single sign-on callback, before anyone is signed in: no access.
pub async fn create_sso(c: &impl Conn, name: &str, password_hash: &str) -> Result<i64> {
    let row: Option<Id> =
        Sql::new("INSERT INTO users (username, password_hash, is_admin) VALUES (")
            .bind(name)
            .text(", ")
            .bind(password_hash)
            .text(", 0) RETURNING id")
            .one(c)
            .await?;
    row.map(|r| r.id)
        .ok_or_else(|| sea_orm::DbErr::RecordNotInserted)
}

/// What setting one grant did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Granted {
    /// The user or the project does not exist.
    Unknown,
    /// The user already has exactly this.
    Same,
    /// Changed from `old` (`None`: there was no grant).
    Changed { old: Option<String> },
}

/// Gives a user a role in a project, changes it, or takes it away (`role` is `None`). An admin's
/// edit of anyone's access, whatever the project: the first line says so.
pub async fn set_member(
    c: &impl Conn,
    access: &Access,
    user_id: i64,
    project_id: i64,
    role: Option<&str>,
) -> Result<Granted> {
    access.require_admin()?;
    #[derive(FromQueryResult)]
    struct Known {
        users: i64,
        projects: i64,
    }
    let known: Option<Known> = Sql::new("SELECT (SELECT COUNT(*) FROM users WHERE id = ")
        .bind(user_id)
        .text(") AS users, (SELECT COUNT(*) FROM projects WHERE id = ")
        .bind(project_id)
        .text(") AS projects")
        .one(c)
        .await?;
    if known.is_none_or(|k| k.users == 0 || k.projects == 0) {
        return Ok(Granted::Unknown);
    }
    #[derive(FromQueryResult)]
    struct Role {
        role: String,
    }
    let old: Option<String> = Sql::new("SELECT role FROM members WHERE user_id = ")
        .bind(user_id)
        .text(" AND project_id = ")
        .bind(project_id)
        .one::<Role>(c)
        .await?
        .map(|r| r.role);
    if old.as_deref() == role {
        return Ok(Granted::Same);
    }
    match role {
        Some(role) => {
            Sql::new("INSERT INTO members (user_id, project_id, role) VALUES (")
                .bind(user_id)
                .text(", ")
                .bind(project_id)
                .text(", ")
                .bind(role)
                .text(") ON CONFLICT (user_id, project_id) DO UPDATE SET role = ")
                .bind(role)
                .exec(c)
                .await?;
        }
        None => {
            Sql::new("DELETE FROM members WHERE user_id = ")
                .bind(user_id)
                .text(" AND project_id = ")
                .bind(project_id)
                .exec(c)
                .await?;
        }
    }
    Ok(Granted::Changed { old })
}
