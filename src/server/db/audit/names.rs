//! What users, projects, runners and runs are called now, and the facts the events are made of.
//!
//! A project's name and a run's facts belong to the project: they take an [`Access`] and are
//! missing for one that cannot see it. A user's and a runner's belong to no project.

use crate::server::audit::types::TargetKind;
use crate::server::db::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;
use std::collections::HashMap;

#[derive(FromQueryResult)]
struct Named {
    name: String,
}

#[derive(FromQueryResult)]
struct IdName {
    id: i64,
    name: String,
}

/// The name a target has now, or empty if it is gone (or the access cannot see it). Only
/// users, projects, runners and runs have names to look up.
pub async fn name_of(c: &impl Conn, access: &Access, kind: TargetKind, id: i64) -> Result<String> {
    let q = match kind {
        TargetKind::User => Sql::new("SELECT email AS name FROM users WHERE id = ").bind(id),
        TargetKind::Project => Sql::new("SELECT name FROM projects WHERE id = ")
            .bind(id)
            .within(access, "id"),
        TargetKind::Runner => Sql::new("SELECT name FROM runners WHERE id = ").bind(id),
        TargetKind::Run => Sql::new("SELECT '#' || number AS name FROM runs WHERE id = ")
            .bind(id)
            .within(access, "project_id"),
        _ => return Ok(String::new()),
    };
    Ok(q.one::<Named>(c).await?.map(|r| r.name).unwrap_or_default())
}

/// The names that users, projects, runners and runs have now, by id. Absent: gone, or not
/// visible to the access. A user is called by the address; `user_name` is the name the account
/// has given itself, absent where it has none.
pub async fn current_names(
    c: &impl Conn,
    access: &Access,
    kind: &str,
    ids: &[i64],
) -> Result<HashMap<i64, String>> {
    let q = match kind {
        "user" => Sql::new("SELECT id, email AS name FROM users WHERE id IN "),
        "user_name" => Sql::new("SELECT id, name FROM users WHERE name <> '' AND id IN "),
        "project" => Sql::new("SELECT id, name FROM projects WHERE id IN "),
        "runner" => Sql::new("SELECT id, name FROM runners WHERE id IN "),
        "run" => Sql::new("SELECT id, '#' || number AS name FROM runs WHERE id IN "),
        _ => return Ok(HashMap::new()),
    };
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let q = q.list(ids.iter().copied());
    let q = match kind {
        "project" => q.within(access, "id"),
        "run" => q.within(access, "project_id"),
        _ => q,
    };
    let rows: Vec<IdName> = q.all(c).await?;
    Ok(rows.into_iter().map(|r| (r.id, r.name)).collect())
}

/// The name of a project, if the access sees it.
pub async fn project_name(c: &impl Conn, access: &Access, id: i64) -> Result<Option<String>> {
    Ok(Sql::new("SELECT name FROM projects WHERE id = ")
        .bind(id)
        .within(access, "id")
        .one::<Named>(c)
        .await?
        .map(|r| r.name))
}

/// Names of the projects among `ids` that the access sees, by name: for a list that is being
/// compared.
pub async fn project_names(c: &impl Conn, access: &Access, ids: &[i64]) -> Result<Vec<String>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<Named> = Sql::new("SELECT name FROM projects WHERE id IN ")
        .list(ids.iter().copied())
        .within(access, "id")
        .text(" ORDER BY name")
        .all(c)
        .await?;
    Ok(rows.into_iter().map(|r| r.name).collect())
}

#[derive(FromQueryResult)]
struct ProjectOfRun {
    id: i64,
    name: String,
}

/// The project a run belongs to, and its name, if the access sees it.
pub async fn project_of_run(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
) -> Result<Option<(i64, String)>> {
    let row: Option<ProjectOfRun> = Sql::new(
        "SELECT p.id, p.name FROM runs r JOIN projects p ON p.id = r.project_id WHERE r.id = ",
    )
    .bind(run_id)
    .within(access, "r.project_id")
    .one(c)
    .await?;
    Ok(row.map(|r| (r.id, r.name)))
}

#[derive(Debug, FromQueryResult)]
pub struct RunFacts {
    pub number: i64,
    pub project_id: i64,
    pub project_name: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub runner_id: Option<i64>,
    pub runner_name: Option<String>,
}

/// What an event about a run says of it, if the access sees the run's project.
pub async fn run_facts(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<RunFacts>> {
    Sql::new(
        "SELECT r.number, r.project_id, p.name AS project_name, r.created_at, r.started_at,
                r.finished_at, r.runner_id, ru.name AS runner_name
         FROM runs r JOIN projects p ON p.id = r.project_id
           LEFT JOIN runners ru ON ru.id = r.runner_id
         WHERE r.id = ",
    )
    .bind(run_id)
    .within(access, "r.project_id")
    .one(c)
    .await
}

// ---- Not owned by a project.

/// The name of a runner, empty if it is gone.
pub async fn runner_name(c: &impl Conn, id: i64) -> Result<String> {
    Ok(Sql::new("SELECT name FROM runners WHERE id = ")
        .bind(id)
        .one::<Named>(c)
        .await?
        .map(|r| r.name)
        .unwrap_or_default())
}

#[derive(FromQueryResult)]
struct RunnerRow {
    name: String,
    paused: bool,
    revoked: bool,
    restricted: bool,
}

/// What a runner is now: its switches, before a change to them.
#[derive(Debug)]
pub struct RunnerState {
    pub paused: bool,
    pub revoked: bool,
    pub restricted: bool,
}

/// A runner's name and switches. For the admin who is about to change them.
pub async fn runner_state(
    c: &impl Conn,
    access: &Access,
    id: i64,
) -> Result<Option<(String, RunnerState)>> {
    access.require_admin()?;
    let row: Option<RunnerRow> =
        Sql::new("SELECT name, paused, revoked, restricted FROM runners WHERE id = ")
            .bind(id)
            .one(c)
            .await?;
    Ok(row.map(|r| {
        (
            r.name,
            RunnerState {
                paused: r.paused,
                revoked: r.revoked,
                restricted: r.restricted,
            },
        )
    }))
}

/// The projects a runner is restricted to, as ids. For the admin who is about to change them.
pub async fn runner_project_ids(c: &impl Conn, access: &Access, id: i64) -> Result<Vec<i64>> {
    access.require_admin()?;
    Sql::new("SELECT project_id FROM runner_projects WHERE runner_id = ")
        .bind(id)
        .column(c)
        .await
}

#[derive(Debug, FromQueryResult)]
pub struct Liveness {
    pub id: i64,
    pub name: String,
    pub last_seen: i64,
    pub revoked: bool,
}

/// When every runner was last seen, for the detector of runners that came and went.
pub async fn runner_liveness(c: &impl Conn, access: &Access) -> Result<Vec<Liveness>> {
    access.require_admin()?;
    Sql::new("SELECT id, name, last_seen_at AS last_seen, revoked FROM runners")
        .all(c)
        .await
}

/// A user's name, if they exist.
pub async fn user_name(c: &impl Conn, id: i64) -> Result<Option<String>> {
    Ok(Sql::new("SELECT email AS name FROM users WHERE id = ")
        .bind(id)
        .one::<Named>(c)
        .await?
        .map(|r| r.name))
}

#[derive(FromQueryResult)]
struct IsAdmin {
    is_admin: bool,
}

/// Whether the user is an administrator; `false` for one that is gone.
pub async fn user_is_admin(c: &impl Conn, id: i64) -> Result<bool> {
    Ok(Sql::new("SELECT is_admin FROM users WHERE id = ")
        .bind(id)
        .one::<IsAdmin>(c)
        .await?
        .is_some_and(|r| r.is_admin))
}

#[derive(FromQueryResult)]
struct UserByEmail {
    id: i64,
    email: String,
    disabled: bool,
}

/// A user by the address typed at sign-in: its id, its address, and whether it is disabled.
pub async fn user_by_email(c: &impl Conn, email: &str) -> Result<Option<(i64, String, bool)>> {
    let row: Option<UserByEmail> =
        Sql::new("SELECT id, email, disabled FROM users WHERE lower(email) = lower(")
            .bind(email)
            .text(")")
            .one(c)
            .await?;
    Ok(row.map(|r| (r.id, r.email, r.disabled)))
}
