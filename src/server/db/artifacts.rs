//! The files kept from runs' steps: one row for each stored archive. The bytes are in the data
//! directory, under the row's id. An artifact belongs to its run's project.

use super::{Access, Conn, Result, Sql, runs};
use crate::server::auth::Role;
use sea_orm::FromQueryResult;

#[derive(Clone, Debug, FromQueryResult)]
pub struct Artifact {
    pub id: i64,
    pub step_index: i64,
    /// The step's name.
    pub name: String,
    pub sha256: String,
    pub size: i64,
    pub created_at: i64,
}

fn select() -> Sql {
    Sql::new(
        "SELECT a.id AS id, a.step_index AS step_index, a.name AS name, \
                a.sha256 AS sha256, a.size AS size, a.created_at AS created_at \
         FROM artifacts a JOIN runs r ON r.id = a.run_id WHERE 1 = 1",
    )
}

/// The archive of one step.
pub async fn find(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    step_index: i64,
) -> Result<Option<Artifact>> {
    select()
        .text(" AND a.run_id = ")
        .bind(run_id)
        .text(" AND a.step_index = ")
        .bind(step_index)
        .within(access, "r.project_id")
        .one(c)
        .await
}

/// The archives of a run, by step.
pub async fn of_run(c: &impl Conn, access: &Access, run_id: i64) -> Result<Vec<Artifact>> {
    select()
        .text(" AND a.run_id = ")
        .bind(run_id)
        .within(access, "r.project_id")
        .text(" ORDER BY a.step_index, a.name")
        .all(c)
        .await
}

/// A project's archives, the oldest first: what its limit removes in that order.
pub async fn of_project(c: &impl Conn, access: &Access, project_id: i64) -> Result<Vec<Artifact>> {
    select()
        .text(" AND r.project_id = ")
        .bind(project_id)
        .within(access, "r.project_id")
        .text(" ORDER BY a.created_at, a.id")
        .all(c)
        .await
}

/// Those stored at `before` or earlier.
pub async fn stored_before(c: &impl Conn, access: &Access, before: i64) -> Result<Vec<Artifact>> {
    select()
        .text(" AND a.created_at <= ")
        .bind(before)
        .within(access, "r.project_id")
        .text(" ORDER BY a.id")
        .all(c)
        .await
}

/// What an upload by the run `uploader` may not push out of a project's limit: the archives of
/// the newest run of its default branch that kept any, and of the newest that passed. None if
/// `uploader` is of that branch itself, or the branch is not known.
pub async fn of_default_branch(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    uploader: i64,
) -> Result<Vec<i64>> {
    Sql::new(
        "WITH kept AS (SELECT r.id AS id, r.state AS state FROM runs r \
             JOIN projects p ON p.id = r.project_id \
             WHERE r.kind = 'branch' AND r.ref_name = p.default_branch \
               AND EXISTS (SELECT 1 FROM artifacts k WHERE k.run_id = r.id) \
               AND NOT EXISTS (SELECT 1 FROM runs u WHERE u.kind = 'branch' \
                   AND u.ref_name = p.default_branch AND u.id = ",
    )
    .bind(uploader)
    .text(") AND r.project_id = ")
    .bind(project_id)
    .within(access, "r.project_id")
    .text(
        ") SELECT id FROM artifacts WHERE run_id IN \
             (SELECT MAX(id) FROM kept UNION SELECT MAX(id) FROM kept WHERE state = 'success')",
    )
    .column(c)
    .await
}

/// The bytes all stored archives take together, for the server's limit. A number only.
pub async fn total(c: &impl Conn) -> Result<i64> {
    let total: Option<i64> = Sql::new("SELECT COALESCE(SUM(size), 0) FROM artifacts")
        .scalar(c)
        .await?;
    Ok(total.unwrap_or(0))
}

/// Records the archive of a step, under the step's name as the database has it. `None`: the
/// step has one already, or it is not running now in a run `runner` holds: an upload can take
/// long enough for the run to have ended or moved.
pub async fn insert(
    c: &impl Conn,
    access: &Access,
    runner: i64,
    (run_id, step_index): (i64, i64),
    sha256: &str,
    size: i64,
    now: i64,
) -> Result<Option<i64>> {
    let mut q = Sql::new(
        "INSERT INTO artifacts (run_id, step_index, name, sha256, size, created_at) \
         SELECT s.run_id, s.step_index, s.name, ",
    )
    .bind(sha256)
    .text(", ")
    .bind(size)
    .text(", ")
    .bind(now)
    .text(
        " FROM steps s JOIN runs r ON r.id = s.run_id \
         WHERE s.state = 'running' AND r.state = 'running' AND r.runner_id = ",
    )
    .bind(runner)
    .text(" AND s.run_id = ")
    .bind(run_id)
    .text(" AND s.step_index = ")
    .bind(step_index);
    runs::guard(&mut q, access, "r.project_id", Role::Admin);
    q.push(" ON CONFLICT DO NOTHING RETURNING id");
    q.scalar(c).await
}

/// The ids of all rows, to tell which stored files belong to none.
pub async fn ids(c: &impl Conn, access: &Access) -> Result<Vec<i64>> {
    Sql::new("SELECT a.id FROM artifacts a JOIN runs r ON r.id = a.run_id WHERE 1 = 1")
        .within(access, "r.project_id")
        .column(c)
        .await
}

/// Forgets one archive: a maintainer's, or retention's. `true` if it was there to forget.
pub async fn delete(c: &impl Conn, access: &Access, id: i64) -> Result<bool> {
    let mut q = Sql::new("DELETE FROM artifacts WHERE id = ")
        .bind(id)
        .text(" AND EXISTS (SELECT 1 FROM runs r WHERE r.id = artifacts.run_id")
        .within_role(access, "r.project_id", Role::Maintainer);
    q.push(")");
    Ok(q.exec(c).await? == 1)
}
