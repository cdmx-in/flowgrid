//! What the personal dashboard reads. Every statement starts from the projects the access may
//! see, so nothing outside them can be counted or named; the order and the limits are the ones
//! the page has always had.

use super::gate::CHECK_OF_P;
use super::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;

/// The `?1`, `?2` of the old statements, in order: whether the role is `admin`, and whose
/// memberships the left join looks at.
fn who(access: &Access) -> (bool, i64) {
    (access.is_admin(), access.user().unwrap_or(0))
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Card {
    pub id: i64,
    pub name: String,
    pub repo_url: String,
    /// `github`, `bitbucket`, or empty for a project added by URL.
    pub forge: String,
    /// `None` for an access that has no role (a runner).
    pub role: Option<String>,
    /// How many projects the access sees, not just the `limit` read.
    pub total: i64,
    pub last_id: Option<i64>,
    pub last_number: Option<i64>,
    pub last_state: Option<String>,
    pub last_at: Option<i64>,
    /// The security check that stands for the project: see [`CHECK_OF_P`].
    pub check_id: Option<i64>,
    pub check_number: Option<i64>,
    pub check_state: Option<String>,
    pub check_at: Option<i64>,
}

/// The first `limit` projects by name, each with its newest build that was not skipped, and its
/// security check.
pub async fn cards(c: &impl Conn, access: &Access, limit: i64) -> Result<Vec<Card>> {
    let (admin, user) = who(access);
    Sql::new(
        "SELECT p.id AS id, p.name AS name, u.repo_url AS repo_url, \
                CASE WHEN p.source_kind = 'url' THEN '' ELSE p.source_kind END AS forge, \
                CASE WHEN ",
    )
    .bind(admin)
    .text(
        " THEN 'admin' ELSE m.role END AS role, \
          COUNT(*) OVER () AS total, \
          lr.id AS last_id, lr.number AS last_number, lr.state AS last_state, \
          COALESCE(lr.finished_at, lr.started_at, lr.created_at) AS last_at, \
          c.id AS check_id, c.number AS check_number, c.state AS check_state, \
          COALESCE(c.finished_at, c.started_at, c.created_at) AS check_at \
         FROM projects p \
           JOIN project_repo_urls u ON u.project_id = p.id \
           LEFT JOIN members m ON m.project_id = p.id AND m.user_id = ",
    )
    .bind(user)
    .text(
        " LEFT JOIN runs lr ON lr.id = (SELECT id FROM runs WHERE project_id = p.id \
                                        AND pool = 'build' AND state != 'skipped' \
                                        ORDER BY id DESC LIMIT 1) \
           LEFT JOIN runs c ON c.id = ",
    )
    .text(CHECK_OF_P)
    .text(" WHERE 1 = 1")
    .within(access, "p.id")
    .text(" ORDER BY p.name, p.id LIMIT ")
    .bind(limit)
    .all(c)
    .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Mark {
    pub project_id: i64,
    pub id: i64,
    pub number: i64,
    pub state: String,
    pub created_at: i64,
}

/// The `strip` newest runs of each of the first `limit` projects by name: from the tenth newest
/// id on, by the index. Oldest first within a project.
pub async fn marks(c: &impl Conn, access: &Access, limit: i64, strip: i64) -> Result<Vec<Mark>> {
    Sql::new("WITH shown AS (SELECT p.id FROM projects p WHERE 1 = 1")
        .within(access, "p.id")
        .text(" ORDER BY p.name, p.id LIMIT ")
        .bind(limit)
        .text(
            ") SELECT r.project_id AS project_id, r.id AS id, r.number AS number, r.state AS state, \
                      r.created_at AS created_at \
             FROM shown s JOIN runs r ON r.project_id = s.id AND r.pool = 'build' \
               AND r.id >= COALESCE((SELECT id FROM runs WHERE project_id = s.id AND pool = 'build' \
                                     ORDER BY id DESC LIMIT 1 OFFSET ",
        )
        .bind(strip - 1)
        .text("), 0) ORDER BY r.project_id, r.id")
        .all(c)
        .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Failed {
    pub project_id: i64,
    pub name: String,
    pub run_id: i64,
    pub number: i64,
    pub state: String,
    pub error: String,
    /// The run is a security check, not a build.
    pub security: bool,
    pub at: i64,
    pub total: i64,
}

/// Projects whose latest build (not skipped) or security check did not succeed, newest first.
pub async fn failed(c: &impl Conn, access: &Access, limit: i64) -> Result<Vec<Failed>> {
    Sql::new(
        "SELECT p.id AS project_id, p.name AS name, r.id AS run_id, r.number AS number, \
                r.state AS state, r.error AS error, r.gate != '' AS security, \
                COALESCE(r.finished_at, r.created_at) AS at, COUNT(*) OVER () AS total \
         FROM projects p \
           JOIN runs r ON r.id IN ((SELECT id FROM runs WHERE project_id = p.id \
                                    AND pool = 'build' AND state != 'skipped' \
                                    ORDER BY id DESC LIMIT 1), ",
    )
    .text(CHECK_OF_P)
    .text(") WHERE r.state IN ('failure', 'timed_out', 'lost')")
    .within(access, "p.id")
    .text(" ORDER BY r.id DESC LIMIT ")
    .bind(limit)
    .all(c)
    .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Active {
    pub id: i64,
    pub number: i64,
    pub project_id: i64,
    pub name: String,
    pub labels: String,
    pub pool: String,
    pub state: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub error: String,
    pub security: bool,
    pub total: i64,
}

/// Queued and running runs, running first, oldest first.
pub async fn active(c: &impl Conn, access: &Access, limit: i64) -> Result<Vec<Active>> {
    Sql::new(
        "SELECT r.id AS id, r.number AS number, r.project_id AS project_id, p.name AS name, \
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels \
                          WHERE project_id = p.id), '') AS labels, \
                r.state AS state, r.created_at AS created_at, r.started_at AS started_at, \
                r.error AS error, r.pool AS pool, r.gate != '' AS security, \
                COUNT(*) OVER () AS total \
         FROM runs r JOIN projects p ON p.id = r.project_id \
         WHERE r.state IN ('queued', 'running')",
    )
    .within(access, "p.id")
    .text(" ORDER BY r.state = 'running' DESC, r.id LIMIT ")
    .bind(limit)
    .all(c)
    .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Stuck {
    pub id: i64,
    pub number: i64,
    pub project_id: i64,
    pub name: String,
    pub labels: String,
    pub pool: String,
    pub created_at: i64,
    pub error: String,
    pub security: bool,
    pub total: i64,
}

/// Queued runs created at or before `before`, oldest first.
pub async fn stuck(c: &impl Conn, access: &Access, before: i64, limit: i64) -> Result<Vec<Stuck>> {
    Sql::new(
        "SELECT r.id AS id, r.number AS number, r.project_id AS project_id, p.name AS name, \
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels \
                          WHERE project_id = p.id), '') AS labels, \
                r.created_at AS created_at, r.error AS error, r.pool AS pool, \
                r.gate != '' AS security, COUNT(*) OVER () AS total \
         FROM runs r JOIN projects p ON p.id = r.project_id \
         WHERE r.state = 'queued' AND r.created_at <= ",
    )
    .bind(before)
    .within(access, "p.id")
    .text(" ORDER BY r.id LIMIT ")
    .bind(limit)
    .all(c)
    .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Fleet {
    pub id: i64,
    pub paused: bool,
    pub protocol: i64,
    pub last_seen: i64,
    pub restricted: bool,
    pub labels: String,
    pub pool: String,
}

/// The runners that are not revoked, once: what a run waits for is read from this, for every
/// project that has a waiting run.
pub async fn fleet(c: &impl Conn) -> Result<Vec<Fleet>> {
    Sql::new(
        "SELECT id, paused, protocol_version AS protocol, last_seen_at AS last_seen, restricted, \
                pool, \
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM runner_labels \
                          WHERE runner_id = runners.id), '') AS labels \
         FROM runners WHERE revoked = 0",
    )
    .all(c)
    .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Link {
    pub runner_id: i64,
    pub project_id: i64,
}

/// Which runners are dedicated to which of `projects`, among those the access sees.
pub async fn dedicated(c: &impl Conn, access: &Access, projects: &[i64]) -> Result<Vec<Link>> {
    Sql::new(
        "SELECT runner_id, project_id FROM runner_projects \
         WHERE project_id IN (SELECT value FROM json_each(",
    )
    .bind(serde_json::to_string(projects).unwrap_or_default())
    .text("))")
    .within(access, "project_id")
    .all(c)
    .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Counts {
    pub runs: i64,
    pub finished: i64,
    pub succeeded: i64,
    pub failed: i64,
}

/// The runs of the week not counting skipped ones, and how they ended.
pub async fn counts(c: &impl Conn, access: &Access, since: i64, until: i64) -> Result<Counts> {
    let found = Sql::new("WITH scope AS MATERIALIZED (SELECT p.id FROM projects p WHERE 1 = 1")
        .within(access, "p.id")
        .text(
            ") SELECT COUNT(*) AS runs, \
                      COALESCE(SUM(r.state IN ('success', 'failure', 'timed_out', 'lost')), 0) \
                        AS finished, \
                      COALESCE(SUM(r.state = 'success'), 0) AS succeeded, \
                      COALESCE(SUM(r.state IN ('failure', 'timed_out', 'lost')), 0) AS failed \
               FROM scope s JOIN runs r ON r.project_id = s.id \
               WHERE r.created_at >= ",
        )
        .bind(since)
        .text(" AND r.created_at <= ")
        .bind(until)
        .text(" AND r.pool = 'build' AND r.state != 'skipped'")
        .one(c)
        .await?;
    // An aggregate without GROUP BY always has a row.
    Ok(found.unwrap_or(Counts {
        runs: 0,
        finished: 0,
        succeeded: 0,
        failed: 0,
    }))
}

#[derive(FromQueryResult)]
struct Secs {
    secs: i64,
}

/// The one or two middle durations of the `sample` newest runs of the week that succeeded,
/// failed or timed out, in seconds. SQLite has no median.
pub async fn middle_durations(
    c: &impl Conn,
    access: &Access,
    since: i64,
    until: i64,
    sample: i64,
) -> Result<Vec<i64>> {
    let rows: Vec<Secs> =
        Sql::new("WITH scope AS MATERIALIZED (SELECT p.id FROM projects p WHERE 1 = 1")
            .within(access, "p.id")
            .text(
                "), d AS MATERIALIZED ( \
                   SELECT max(r.finished_at - r.started_at, 0) AS secs \
                   FROM scope s JOIN runs r ON r.project_id = s.id \
                   WHERE r.created_at >= ",
            )
            .bind(since)
            .text(" AND r.created_at <= ")
            .bind(until)
            .text(
                " AND r.pool = 'build' AND r.state IN ('success', 'failure', 'timed_out') \
                   AND r.started_at IS NOT NULL AND r.finished_at IS NOT NULL \
                   ORDER BY r.id DESC LIMIT ",
            )
            .bind(sample)
            .text(
                ") SELECT secs FROM d ORDER BY secs \
                 LIMIT 2 - (SELECT COUNT(*) FROM d) % 2 OFFSET (SELECT (COUNT(*) - 1) / 2 FROM d)",
            )
            .all(c)
            .await?;
    Ok(rows.into_iter().map(|r| r.secs).collect())
}
