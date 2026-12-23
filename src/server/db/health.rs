//! Counts and facts for the health page, the metrics and readiness. Whole-server numbers, never a
//! project's own rows: only an admin or the system (the readiness probe, the metrics scrape, the
//! cached health page that every admin shares) may ask.

use super::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;

/// The newest migration that ran, after proving the database answers.
pub async fn migrated(c: &impl Conn, access: &Access) -> Result<i64> {
    access.require_admin()?;
    Sql::new("SELECT 1").scalar::<i64>(c).await?;
    Ok(
        Sql::new("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations WHERE success = 1")
            .scalar::<i64>(c)
            .await?
            .unwrap_or(0),
    )
}

#[derive(FromQueryResult)]
pub struct Bucket {
    pub hour: i64,
    pub class: i64,
    pub n: i64,
}

/// Runs finished since `since`, by hour and outcome class: 0 passed, 1 failed (also timed out and
/// lost), 2 anything else.
pub async fn finished_by_hour(c: &impl Conn, access: &Access, since: i64) -> Result<Vec<Bucket>> {
    access.require_admin()?;
    Sql::new(
        "SELECT finished_at / 3600 AS hour,
                CASE WHEN state = 'success' THEN 0
                     WHEN state IN ('failure', 'timed_out', 'lost') THEN 1 ELSE 2 END
                  AS class,
                COUNT(*) AS n
         FROM runs WHERE finished_at >= ",
    )
    .bind(since)
    .text(" GROUP BY 1, 2")
    .all(c)
    .await
}

#[derive(FromQueryResult)]
pub struct Took {
    pub finished: i64,
    pub secs: i64,
}

/// How long the newest `limit` runs that ran to their own end took. The index is named because
/// left alone SQLite reads every such run there ever was, by state, and sorts them.
pub async fn durations(
    c: &impl Conn,
    access: &Access,
    since: i64,
    limit: i64,
) -> Result<Vec<Took>> {
    access.require_admin()?;
    Sql::new(
        "SELECT finished_at AS finished, finished_at - started_at AS secs
         FROM runs INDEXED BY runs_finished
         WHERE started_at IS NOT NULL
           AND state IN ('success', 'failure', 'timed_out') AND finished_at >= ",
    )
    .bind(since)
    .text(" ORDER BY finished_at DESC LIMIT ")
    .bind(limit)
    .all(c)
    .await
}

#[derive(FromQueryResult)]
pub struct RunnerLine {
    pub id: i64,
    pub name: String,
    pub labels: String,
    pub capacity: i64,
    pub restricted: bool,
    pub last_seen: i64,
    pub state: String,
    pub in_use: i64,
}

/// The first 100 runners that are not revoked, with their state as of `cutoff`.
pub async fn runners(
    c: &impl Conn,
    access: &Access,
    version: i64,
    cutoff: i64,
) -> Result<Vec<RunnerLine>> {
    access.require_admin()?;
    Sql::new(
        "SELECT id, name,
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM runner_labels
                          WHERE runner_id = runners.id), '') AS labels,
                capacity, restricted, last_seen_at AS last_seen,
                CASE WHEN protocol_version != ",
    )
    .bind(version)
    .text(" THEN 'outdated' WHEN last_seen_at < ")
    .bind(cutoff)
    .text(
        " THEN 'offline' WHEN paused = 1 THEN 'paused' ELSE 'online' END AS state,
                (SELECT COUNT(*) FROM runs WHERE runner_id = runners.id AND state = 'running')
                  AS in_use
         FROM runners WHERE revoked = 0 ORDER BY id LIMIT 100",
    )
    .all(c)
    .await
}

/// Whether a GitHub App is connected.
pub async fn github_connected(c: &impl Conn, access: &Access) -> Result<bool> {
    access.require_admin()?;
    Ok(Sql::new("SELECT EXISTS(SELECT 1 FROM github_app)")
        .scalar::<bool>(c)
        .await?
        .unwrap_or(false))
}

#[derive(FromQueryResult)]
pub struct Followed {
    pub total: i64,
    pub failing: i64,
}

/// The projects that follow a GitHub repository, and how many of them failed their last poll.
pub async fn github_projects(c: &impl Conn, access: &Access) -> Result<Followed> {
    access.require_admin()?;
    Ok(Sql::new(
        "SELECT COUNT(*) AS total, COALESCE(SUM(pl.poll_error != ''), 0) AS failing
         FROM project_github_sources g
           LEFT JOIN project_polls pl ON pl.project_id = g.project_id",
    )
    .one::<Followed>(c)
    .await?
    .unwrap_or(Followed {
        total: 0,
        failing: 0,
    }))
}

#[derive(FromQueryResult)]
pub struct Active {
    pub state: String,
    pub n: i64,
}

/// Runs that have not ended, by state.
pub async fn active_runs(c: &impl Conn, access: &Access) -> Result<Vec<Active>> {
    access.require_admin()?;
    Sql::new(
        "SELECT state, COUNT(*) AS n FROM runs
         WHERE state IN ('queued', 'awaiting_approval', 'running') GROUP BY state",
    )
    .all(c)
    .await
}

/// When the oldest queued run was made. Ids grow with time, so the first queued id is it.
pub async fn oldest_queued(c: &impl Conn, access: &Access) -> Result<Option<i64>> {
    access.require_admin()?;
    Sql::new("SELECT created_at FROM runs WHERE state = 'queued' ORDER BY id LIMIT 1")
        .scalar::<i64>(c)
        .await
}

#[derive(FromQueryResult)]
pub struct Group {
    pub state: String,
    pub n: i64,
    pub capacity: i64,
    pub newest: Option<i64>,
    pub oldest: Option<i64>,
}

/// Runners by state: how many, their capacity, and how long ago the newest and the oldest
/// heartbeat was. A runner counts as online while a lease it renewed would still be valid.
pub async fn runner_groups(
    c: &impl Conn,
    access: &Access,
    time: i64,
    version: i64,
    cutoff: i64,
) -> Result<Vec<Group>> {
    access.require_admin()?;
    Sql::new(
        "SELECT CASE WHEN revoked = 1 THEN 'revoked' WHEN protocol_version != ",
    )
    .bind(version)
    .text(" THEN 'outdated' WHEN last_seen_at < ")
    .bind(cutoff)
    .text(" THEN 'offline' WHEN paused = 1 THEN 'paused' ELSE 'online' END AS state, COUNT(*) AS n, COALESCE(SUM(capacity), 0) AS capacity, MIN(CASE WHEN last_seen_at > 0 THEN ")
    .bind(time)
    .text(" - last_seen_at END) AS newest, MAX(CASE WHEN last_seen_at > 0 THEN ")
    .bind(time)
    .text(" - last_seen_at END) AS oldest FROM runners GROUP BY 1")
    .all(c)
    .await
}
