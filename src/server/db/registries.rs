//! Registry logins and which projects they are granted to. A password goes in sealed and comes
//! out sealed: only a claim opens it, for the runner that takes the run. The logins are the
//! admins'; a project's maintainers see which ones it has, without their passwords.

use super::{Access, Conn, Result, Sql};
use crate::server::auth::Role;
use sea_orm::FromQueryResult;

/// A project that may pull with a login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub project_id: i64,
    pub project: String,
    /// The repositories of the registry it may pull, `*` any text.
    pub pull: String,
}

/// A login as the admin page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: i64,
    pub registry: String,
    pub username: String,
    pub updated_at: i64,
    /// The name, or the email, of who set it. `""`: that user is gone.
    pub updated_by: String,
    pub grants: Vec<Grant>,
}

/// What a project may pull with, as its maintainers see it.
#[derive(Clone, Debug, PartialEq, Eq, FromQueryResult)]
pub struct Granted {
    pub registry: String,
    pub username: String,
    pub pull: String,
}

/// The same as a claim reads it. No `Debug`: the password is nobody's to print.
#[derive(FromQueryResult)]
pub struct Sealed {
    pub registry: String,
    pub username: String,
    pub password: Vec<u8>,
    pub pull: String,
}

/// One row for each grant of a login, or one without for a login that has none.
#[derive(FromQueryResult)]
struct ListedRow {
    id: i64,
    registry: String,
    username: String,
    updated_at: i64,
    updated_by: String,
    project_id: Option<i64>,
    project: Option<String>,
    pull: Option<String>,
}

#[derive(FromQueryResult)]
struct Id {
    id: i64,
}

/// Every login and its grants, without passwords. Admins only.
pub async fn list(c: &impl Conn, access: &Access) -> Result<Vec<Listed>> {
    access.require_admin()?;
    let rows: Vec<ListedRow> = Sql::new(
        "SELECT l.id AS id, l.registry AS registry, l.username AS username,
                l.updated_at AS updated_at,
                COALESCE(NULLIF(u.name, ''), u.email, '') AS updated_by,
                g.project_id AS project_id, p.name AS project, g.pull AS pull
         FROM registry_logins l
         LEFT JOIN users u ON u.id = l.updated_by_user_id
         LEFT JOIN registry_grants g ON g.registry_login_id = l.id
         LEFT JOIN projects p ON p.id = g.project_id
         ORDER BY l.registry, l.username, p.name, p.id",
    )
    .all(c)
    .await?;
    let mut logins: Vec<Listed> = Vec::new();
    for row in rows {
        if logins.last().is_none_or(|last| last.id != row.id) {
            logins.push(Listed {
                id: row.id,
                registry: row.registry,
                username: row.username,
                updated_at: row.updated_at,
                updated_by: row.updated_by,
                grants: Vec::new(),
            });
        }
        if let (Some(last), Some(project_id), Some(project), Some(pull)) =
            (logins.last_mut(), row.project_id, row.project, row.pull)
        {
            last.grants.push(Grant {
                project_id,
                project,
                pull,
            });
        }
    }
    Ok(logins)
}

/// Adds a login. `None`: there is one of this registry and user already. Admins only.
pub async fn insert(
    c: &impl Conn,
    access: &Access,
    registry: &str,
    username: &str,
    password: Vec<u8>,
    now: i64,
) -> Result<Option<i64>> {
    access.require_admin()?;
    let row: Option<Id> = Sql::new(
        "INSERT INTO registry_logins (registry, username, password, updated_at, updated_by_user_id)
         VALUES (",
    )
    .bind(registry)
    .text(", ")
    .bind(username)
    .text(", ")
    .bind(password)
    .text(", ")
    .bind(now)
    .text(", ")
    .bind(access.user())
    .text(") ON CONFLICT (registry, username) DO NOTHING RETURNING id")
    .one(c)
    .await?;
    Ok(row.map(|row| row.id))
}

/// Gives a login a new user name and password. Its registry and grants stay. `false`: there is
/// no such login. Admins only.
pub async fn replace(
    c: &impl Conn,
    access: &Access,
    id: i64,
    username: &str,
    password: Vec<u8>,
    now: i64,
) -> Result<bool> {
    access.require_admin()?;
    Ok(Sql::new("UPDATE registry_logins SET username = ")
        .bind(username)
        .text(", password = ")
        .bind(password)
        .text(", updated_at = ")
        .bind(now)
        .text(", updated_by_user_id = ")
        .bind(access.user())
        .text(" WHERE id = ")
        .bind(id)
        .exec(c)
        .await?
        > 0)
}

/// Removes a login and every grant of it. Admins only.
pub async fn delete(c: &impl Conn, access: &Access, id: i64) -> Result<bool> {
    access.require_admin()?;
    Ok(Sql::new("DELETE FROM registry_logins WHERE id = ")
        .bind(id)
        .exec(c)
        .await?
        > 0)
}

/// The login a project has for a registry, and its pattern. Admins only.
pub async fn grant_of(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    registry: &str,
) -> Result<Option<(i64, String)>> {
    access.require_admin()?;
    #[derive(FromQueryResult)]
    struct Row {
        registry_login_id: i64,
        pull: String,
    }
    let row: Option<Row> =
        Sql::new("SELECT registry_login_id, pull FROM registry_grants WHERE project_id = ")
            .bind(project_id)
            .text(" AND registry = ")
            .bind(registry)
            .one(c)
            .await?;
    Ok(row.map(|row| (row.registry_login_id, row.pull)))
}

/// Grants a login to a project, or changes the pattern of the grant it has. The caller has seen
/// that the project has no other login for the registry. Admins only.
pub async fn grant(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    login_id: i64,
    pull: &str,
) -> Result<()> {
    access.require_admin()?;
    Sql::new(
        "INSERT INTO registry_grants (project_id, registry, registry_login_id, pull)
         SELECT ",
    )
    .bind(project_id)
    .text(", registry, id, ")
    .bind(pull)
    .text(" FROM registry_logins WHERE id = ")
    .bind(login_id)
    .text(" ON CONFLICT (project_id, registry) DO UPDATE SET pull = excluded.pull")
    .exec(c)
    .await?;
    Ok(())
}

/// Takes a login away from a project. `false`: it had not got it. Admins only.
pub async fn revoke(
    c: &impl Conn,
    access: &Access,
    login_id: i64,
    project_id: i64,
) -> Result<bool> {
    access.require_admin()?;
    Ok(
        Sql::new("DELETE FROM registry_grants WHERE registry_login_id = ")
            .bind(login_id)
            .text(" AND project_id = ")
            .bind(project_id)
            .exec(c)
            .await?
            > 0,
    )
}

/// What a project may pull with, without passwords: for a maintainer.
pub async fn of_project(c: &impl Conn, access: &Access, project_id: i64) -> Result<Vec<Granted>> {
    Sql::new(
        "SELECT g.registry AS registry, l.username AS username, g.pull AS pull
         FROM registry_grants g JOIN registry_logins l ON l.id = g.registry_login_id
         WHERE g.project_id = ",
    )
    .bind(project_id)
    .within_role(access, "g.project_id", Role::Maintainer)
    .text(" ORDER BY g.registry")
    .all(c)
    .await
}

/// The logins of a project with their sealed passwords: for a runner that serves the project (a
/// claim), and otherwise for a maintainer.
pub async fn sealed(c: &impl Conn, access: &Access, project_id: i64) -> Result<Vec<Sealed>> {
    let mut q = Sql::new(
        "SELECT g.registry AS registry, l.username AS username, l.password AS password,
                g.pull AS pull
         FROM registry_grants g JOIN registry_logins l ON l.id = g.registry_login_id
         WHERE g.project_id = ",
    )
    .bind(project_id);
    super::runs::guard(&mut q, access, "g.project_id", Role::Maintainer);
    q.text(" ORDER BY g.registry").all(c).await
}
