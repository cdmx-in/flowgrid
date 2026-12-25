//! Runs and their steps: the queue (make, claim, lease, end, cancel), what the run pages read,
//! and the project reads the UI makes beside them.
//!
//! A run is owned by its project. A function that reads one applies [`Sql::within`] to the run's
//! project; a function that changes one needs a role too (`within_role`), except the few a runner
//! does for a run of a project it serves, which take [`guard`]: a runner passes by serving the
//! project, anyone else by the role. A project or run the access may not touch is as missing as
//! one that is not there.

use super::gate::CHECK_OF_P;
use super::{Access, Conn, Result, Sql};
use crate::server::auth::Role;
use sea_orm::FromQueryResult;

/// The rule of something a runner may do for a project it serves, and a user only with `min`.
pub(super) fn guard(q: &mut Sql, access: &Access, project: &'static str, min: Role) {
    if matches!(access, Access::Runner { .. }) {
        q.push_within(access, project);
    } else {
        q.push_within_role(access, project, min);
    }
}

#[derive(FromQueryResult)]
struct Id {
    id: i64,
}

// ---- Making a run ---------------------------------------------------------------------------

/// A run to be made, with the state it is made in: `queued`, or one that has ended before it
/// began (`failure` for a pipeline that is not acceptable, `skipped`).
pub struct NewRun<'a> {
    pub project_id: i64,
    pub state: &'a str,
    pub error: &'a str,
    pub job: &'a str,
    pub kind: &'a str,
    pub ref_name: &'a str,
    pub branch: &'a str,
    pub sha: &'a str,
    pub author: &'a str,
    pub message: &'a str,
    /// A pull request from a fork.
    pub fork: bool,
    pub now: i64,
    pub finished: Option<i64>,
    /// `''` unless the server made it as a check: then the gate.
    pub gate: &'a str,
    /// Only a runner of this pool may take it: `build` for a build.
    pub pool: &'a str,
    /// A gate run of the commit at the head of the default branch: since when.
    pub on_default_at: Option<i64>,
    /// A check a person asked to be run again.
    pub by_hand: bool,
}

/// Whether the project has no repository address: `Some(true)`. `None`: no such project, or
/// the access does not see it.
pub async fn repo_url_is_empty(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
) -> Result<Option<bool>> {
    #[derive(FromQueryResult)]
    struct Row {
        empty: bool,
    }
    let row: Option<Row> =
        Sql::new("SELECT repo_url = '' AS empty FROM project_repo_urls WHERE project_id = ")
            .bind(project_id)
            .within(access, "project_id")
            .one(c)
            .await?;
    Ok(row.map(|r| r.empty))
}

/// The pipeline text a project added by URL runs from. `None`: no such project, it follows a
/// forge, or the access does not see it.
pub async fn url_pipeline(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
) -> Result<Option<String>> {
    #[derive(FromQueryResult)]
    struct Row {
        pipeline: String,
    }
    let row: Option<Row> = Sql::new("SELECT pipeline FROM project_url_sources WHERE project_id = ")
        .bind(project_id)
        .within(access, "project_id")
        .one(c)
        .await?;
    Ok(row.map(|r| r.pipeline))
}

/// How many runs of a pool wait, in all projects: each pool has its own cap, so that one no
/// runner serves does not hold back the others. A count is not a project's data.
pub async fn queued_total(c: &impl Conn, pool: &str) -> Result<i64> {
    Ok(
        Sql::new("SELECT COUNT(*) FROM runs WHERE state = 'queued' AND pool = ")
            .bind(pool)
            .scalar(c)
            .await?
            .unwrap_or(0),
    )
}

/// Makes the run, numbered after the project's newest, and its steps, in order: of each the name
/// and why it is not run. A step with no such reason is `queued`, the others `skipped`. `None` if
/// the change already has a run (a unique index says so) or the project is
/// not there for this access: the number comes from the same statement, so two runs cannot
/// share one.
pub async fn create(
    c: &impl Conn,
    access: &Access,
    run: &NewRun<'_>,
    steps: &[(&str, &str)],
) -> Result<Option<i64>> {
    let row: Option<Id> = Sql::new(
        "INSERT OR IGNORE INTO runs \
           (project_id, state, created_at, finished_at, error, job, kind, ref_name, branch, sha, \
            author, message, fork, gate, pool, on_default_at, by_hand, number) \
         SELECT ",
    )
    .bind(run.project_id)
    .text(", ")
    .bind(run.state)
    .text(", ")
    .bind(run.now)
    .text(", ")
    .bind(run.finished)
    .text(", ")
    .bind(run.error)
    .text(", ")
    .bind(run.job)
    .text(", ")
    .bind(run.kind)
    .text(", ")
    .bind(run.ref_name)
    .text(", ")
    .bind(run.branch)
    .text(", ")
    .bind(run.sha)
    .text(", ")
    .bind(run.author)
    .text(", ")
    .bind(run.message)
    .text(", ")
    .bind(run.fork)
    .text(", ")
    .bind(run.gate)
    .text(", ")
    .bind(run.pool)
    .text(", ")
    .bind(run.on_default_at)
    .text(", ")
    .bind(run.by_hand)
    .text(", (SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = ")
    .bind(run.project_id)
    .text(") FROM projects WHERE id = ")
    .bind(run.project_id)
    .within_role(access, "id", Role::Operator)
    .text(" RETURNING id")
    .one(c)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    // The steps belong to the run just made, which the statement above let in.
    for (index, &(name, skip_reason)) in (0i64..).zip(steps) {
        let state = if skip_reason.is_empty() {
            "queued"
        } else {
            "skipped"
        };
        Sql::new("INSERT INTO steps (run_id, step_index, name, state, skip_reason) VALUES (")
            .bind(row.id)
            .text(", ")
            .bind(index)
            .text(", ")
            .bind(name)
            .text(", ")
            .bind(state)
            .text(", ")
            .bind(skip_reason)
            .text(")")
            .exec(c)
            .await?;
    }
    Ok(Some(row.id))
}

// ---- Taking a run ---------------------------------------------------------------------------

/// What a runner needs to start a run: the job, where to clone it from, and what the run is.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Claimable {
    pub id: i64,
    pub job: String,
    pub kind: String,
    pub ref_name: String,
    pub branch: String,
    pub sha: String,
    pub fork: bool,
    /// `''` for a build, else the gate this run judges: it is given no secret and no login.
    pub gate: String,
    pub number: i64,
    pub project_id: i64,
    pub repo_url: String,
    /// `github`, `bitbucket`, or empty for a project added by URL.
    pub forge: String,
    pub github_installation: Option<i64>,
    pub github_repo_id: Option<i64>,
    pub bitbucket_repo: Option<String>,
    pub workspace: Option<String>,
    /// Whether the runner that asks is limited to named projects.
    pub restricted: bool,
    /// For a project connected in place, the repository it follows now: what one repository's
    /// builds cached is not another's. Else empty.
    pub cache_of: String,
}

/// The next queued run this runner may take, if any: one of the runner's own pool, whose
/// project lets the runner in and has no label the runner lacks (a project without labels is
/// open to every runner). Whole words, as the rows are. The labels say what a build needs, so
/// they do not apply to a gate. Not taken yet: see [`take`].
pub async fn next_claimable(
    c: &impl Conn,
    access: &Access,
    runner_id: i64,
    now: i64,
) -> Result<Option<Claimable>> {
    Sql::new(
        "SELECT r.id AS id, r.job AS job, r.kind AS kind, r.ref_name AS ref_name, \
                r.branch AS branch, r.sha AS sha, r.fork AS fork, r.gate AS gate, r.number AS number, \
                p.id AS project_id, \
                (SELECT repo_url FROM project_repo_urls WHERE project_id = p.id) AS repo_url, \
                CASE p.source_kind WHEN 'url' THEN '' ELSE p.source_kind END AS forge, \
                g.github_installation_id AS github_installation, \
                g.github_repo_id AS github_repo_id, \
                b.bitbucket_repo_uuid AS bitbucket_repo, \
                (SELECT slug FROM bitbucket_workspace) AS workspace, \
                CASE WHEN EXISTS (SELECT 1 FROM project_former_url_sources f \
                                  WHERE f.project_id = p.id) \
                     THEN COALESCE(CAST(g.github_repo_id AS TEXT), b.bitbucket_repo_uuid, '') \
                     ELSE '' END AS cache_of, \
                (SELECT restricted FROM runners WHERE id = ",
    )
    .bind(runner_id)
    .text(
        ") AS restricted \
         FROM runs r \
         JOIN projects p ON p.id = r.project_id \
         LEFT JOIN project_github_sources g ON g.project_id = p.id \
         LEFT JOIN project_bitbucket_sources b ON b.project_id = p.id \
         WHERE r.state = 'queued' AND r.available_at <= ",
    )
    .bind(now)
    .text(" AND r.pool = (SELECT pool FROM runners WHERE id = ")
    .bind(runner_id)
    .text(") AND ((SELECT restricted FROM runners WHERE id = ")
    .bind(runner_id)
    .text(
        ") = 0 OR EXISTS (SELECT 1 FROM runner_projects rp \
                          WHERE rp.runner_id = ",
    )
    .bind(runner_id)
    .text(
        " AND rp.project_id = r.project_id)) \
         AND (r.pool != 'build' \
              OR NOT EXISTS (SELECT 1 FROM project_labels pl \
                             WHERE pl.project_id = p.id \
                               AND pl.label NOT IN \
                                 (SELECT label FROM runner_labels WHERE runner_id = ",
    )
    .bind(runner_id)
    .text(")))")
    .within(access, "r.project_id")
    // Builds in the order they came. Checks by project, the one that has waited longest for a
    // runner first: one repository's many refs must not hold back every other. Among its own,
    // the default branch's first, which more pushes would otherwise move to the back again.
    .text(
        " ORDER BY CASE WHEN r.gate = '' THEN 0 ELSE COALESCE(( \
              SELECT MAX(x.started_at) FROM runs x \
              WHERE x.project_id = r.project_id AND x.gate != ''), 0) END, \
              r.on_default_at IS NULL, r.id LIMIT 1",
    )
    .one(c)
    .await
}

/// Gives the queued run to the runner, if it still can have it: one statement, so that pause,
/// revoke, cancel, capacity, a change of the runner's scope and another runner's claim cannot race
/// with it. `restricted` is as the claim read it, as what it sends depends on it. Starts the run in
/// the same statement.
pub async fn take(
    c: &impl Conn,
    access: &Access,
    runner_id: i64,
    restricted: bool,
    run_id: i64,
    lease_until: i64,
    now: i64,
) -> Result<bool> {
    let mut q = Sql::new("UPDATE runs SET state = 'running', runner_id = ")
        .bind(runner_id)
        .text(", lease_expires_at = ")
        .bind(lease_until)
        .text(", error = '', started_at = ")
        .bind(now)
        .text(", finished_at = NULL WHERE id = ")
        .bind(run_id)
        .text(" AND pool = (SELECT pool FROM runners WHERE id = ")
        .bind(runner_id)
        .text(
            ") AND state = 'queued' \
              AND (SELECT COUNT(*) FROM runs WHERE runner_id = ",
        )
        .bind(runner_id)
        .text(
            " AND state = 'running') \
                < (SELECT capacity FROM runners WHERE id = ",
        )
        .bind(runner_id)
        .text(" AND paused = 0 AND revoked = 0 AND restricted = ")
        .bind(restricted)
        .text(
            ") \
              AND ((SELECT restricted FROM runners WHERE id = ",
        )
        .bind(runner_id)
        .text(
            ") = 0 OR EXISTS (SELECT 1 FROM runner_projects rp \
                              WHERE rp.runner_id = ",
        )
        .bind(runner_id)
        .text(" AND rp.project_id = runs.project_id))");
    guard(&mut q, access, "runs.project_id", Role::Admin);
    Ok(q.exec(c).await? == 1)
}

/// Puts a claimed run back, to be tried again at `available_at`. It has not begun.
pub async fn give_back(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    available_at: i64,
    why: &str,
) -> Result<bool> {
    let mut q = Sql::new("UPDATE runs SET state = 'queued', runner_id = NULL, available_at = ")
        .bind(available_at)
        .text(", error = ")
        .bind(why)
        .text(", waited = ")
        .bind(why)
        .text(", started_at = NULL WHERE id = ")
        .bind(run_id)
        .text(" AND state = 'running'");
    guard(&mut q, access, "runs.project_id", Role::Admin);
    Ok(q.exec(c).await? > 0)
}

/// Extends the lease of a run the runner holds. `Some(cancel_requested)`; `None` if the runner
/// does not hold it (any more).
pub async fn heartbeat(
    c: &impl Conn,
    access: &Access,
    runner_id: i64,
    run_id: i64,
    lease_until: i64,
) -> Result<Option<bool>> {
    #[derive(FromQueryResult)]
    struct Row {
        cancel: bool,
    }
    let mut q = Sql::new("UPDATE runs SET lease_expires_at = ")
        .bind(lease_until)
        .text(" WHERE id = ")
        .bind(run_id)
        .text(" AND runner_id = ")
        .bind(runner_id)
        .text(" AND state = 'running'");
    guard(&mut q, access, "runs.project_id", Role::Admin);
    let row: Option<Row> = q
        .text(" RETURNING cancel_requested AS cancel")
        .one(c)
        .await?;
    Ok(row.map(|r| r.cancel))
}

/// Extends every lease: after a restart the runners have had no chance to call.
pub async fn renew_all(c: &impl Conn, access: &Access, lease_until: i64) -> Result<u64> {
    let mut q = Sql::new("UPDATE runs SET lease_expires_at = ")
        .bind(lease_until)
        .text(" WHERE state = 'running'");
    q.push_within_role(access, "runs.project_id", Role::Admin);
    q.exec(c).await
}

/// The runs that are running with a lease that ran out before `now`.
pub async fn expired(c: &impl Conn, access: &Access, now: i64) -> Result<Vec<i64>> {
    Sql::new("SELECT id FROM runs WHERE state = 'running' AND lease_expires_at < ")
        .bind(now)
        .within(access, "project_id")
        .column(c)
        .await
}

/// The state of a run, if the runner holds it: what the runner's endpoints check before they
/// write.
pub async fn held_state(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    runner_id: i64,
) -> Result<Option<String>> {
    #[derive(FromQueryResult)]
    struct Row {
        state: String,
    }
    let row: Option<Row> = Sql::new("SELECT state FROM runs WHERE id = ")
        .bind(run_id)
        .text(" AND runner_id = ")
        .bind(runner_id)
        .within(access, "project_id")
        .one(c)
        .await?;
    Ok(row.map(|r| r.state))
}

/// What a running run was built from: the server works out from it again, after a restart, what
/// it hides in the run's log.
#[derive(FromQueryResult)]
pub struct Built {
    pub project_id: i64,
    pub job: String,
    pub kind: String,
    pub ref_name: String,
    pub fork: bool,
    pub gate: String,
}

pub async fn built(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<Built>> {
    Sql::new(
        "SELECT project_id, job, kind, ref_name, fork, gate FROM runs \
         WHERE state = 'running' AND id = ",
    )
    .bind(run_id)
    .within(access, "project_id")
    .one(c)
    .await
}

/// Sets how a step stands, if it had not ended: `true` the first time. `running` stamps the
/// start (the first report of it), any other state the end.
pub async fn finish_step(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    step_index: i64,
    state: &str,
    exit_code: Option<i64>,
    now: i64,
) -> Result<bool> {
    let running = state == "running";
    let mut q = Sql::new("UPDATE steps SET state = ")
        .bind(state)
        .text(", exit_code = ")
        .bind(exit_code)
        .text(", started_at = COALESCE(started_at, ")
        .bind(running.then_some(now))
        .text("), finished_at = ")
        .bind((!running).then_some(now))
        .text(" WHERE run_id = ")
        .bind(run_id)
        .text(" AND step_index = ")
        .bind(step_index)
        .text(
            " AND state IN ('queued', 'running') \
              AND EXISTS (SELECT 1 FROM runs r WHERE r.id = steps.run_id",
        );
    guard(&mut q, access, "r.project_id", Role::Admin);
    q.push(")");
    Ok(q.exec(c).await? == 1)
}

// ---- Ending a run ---------------------------------------------------------------------------

/// A run that was ended, and what that did to its steps.
pub struct Ended {
    /// When it began, for the duration; `None` if it never did.
    pub started_at: Option<i64>,
    /// The state each step that was unfinished ended in.
    pub steps: Vec<String>,
}

/// Ends a run that is `queued` or `running` in `state`; its unfinished steps end with it (the
/// running one in the same state, the others `skipped`). `None` if it had already ended, or the
/// access may not end it.
pub async fn end(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    state: &str,
    error: &str,
    now: i64,
) -> Result<Option<Ended>> {
    #[derive(FromQueryResult)]
    struct Row {
        started_at: Option<i64>,
    }
    let ended: Option<Row> = Sql::new("UPDATE runs SET state = ")
        .bind(state)
        .text(", error = ")
        .bind(error)
        .text(", finished_at = ")
        .bind(now)
        .text(" WHERE id = ")
        .bind(run_id)
        .text(" AND state IN ('queued', 'running')")
        .within_role(access, "runs.project_id", Role::Operator)
        .text(" RETURNING started_at")
        .one(c)
        .await?;
    let Some(ended) = ended else {
        return Ok(None);
    };
    #[derive(FromQueryResult)]
    struct Step {
        state: String,
    }
    let steps: Vec<Step> = Sql::new("UPDATE steps SET state = CASE state WHEN 'running' THEN ")
        .bind(state)
        .text(" ELSE 'skipped' END, finished_at = CASE state WHEN 'running' THEN ")
        .bind(now)
        .text(" END WHERE run_id = ")
        .bind(run_id)
        .text(" AND state IN ('queued', 'running') RETURNING state")
        .all(c)
        .await?;
    Ok(Some(Ended {
        started_at: ended.started_at,
        steps: steps.into_iter().map(|s| s.state).collect(),
    }))
}

/// Asks the runner of a running run to stop it (it hears at its next heartbeat). A run that is not
/// running is not changed.
pub async fn request_cancel(c: &impl Conn, access: &Access, run_id: i64) -> Result<bool> {
    Ok(Sql::new("UPDATE runs SET cancel_requested = 1 WHERE id = ")
        .bind(run_id)
        .text(" AND state = 'running'")
        .within_role(access, "runs.project_id", Role::Operator)
        .exec(c)
        .await?
        > 0)
}

/// The state of a run, if the access sees it.
pub async fn state_of(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<String>> {
    #[derive(FromQueryResult)]
    struct Row {
        state: String,
    }
    let row: Option<Row> = Sql::new("SELECT state FROM runs WHERE id = ")
        .bind(run_id)
        .within(access, "project_id")
        .one(c)
        .await?;
    Ok(row.map(|r| r.state))
}

// ---- Why a run waits ------------------------------------------------------------------------

/// What `queue::why_waiting` needs to know of a runner that is not revoked.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Waiter {
    pub labels: String,
    pub paused: bool,
    pub protocol: i64,
    pub last_seen: i64,
    /// Whether it may take runs of the project in question.
    pub serves: bool,
    /// Which runs it takes.
    pub pool: String,
}

/// The runners that are not revoked, as they stand towards `project_id`. Whether a restricted
/// runner serves a project the access does not see is a no.
pub async fn waiters(c: &impl Conn, access: &Access, project_id: i64) -> Result<Vec<Waiter>> {
    Sql::new(
        "SELECT COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM runner_labels \
                          WHERE runner_id = runners.id), '') AS labels, \
                paused, protocol_version AS protocol, last_seen_at AS last_seen, pool, \
                (restricted = 0 OR EXISTS (SELECT 1 FROM runner_projects rp \
                   WHERE rp.runner_id = runners.id AND rp.project_id = ",
    )
    .bind(project_id)
    .within(access, "rp.project_id")
    .text(")) AS serves FROM runners WHERE revoked = 0")
    .all(c)
    .await
}

/// A queued run, and what `queue::why_waiting` needs to know of it.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Queued {
    pub id: i64,
    pub project_id: i64,
    pub labels: String,
    pub pool: String,
}

/// The runs that were already queued at `made_before` and have not said why themselves: one that
/// was given back holds its own reason.
pub async fn queued_before(
    c: &impl Conn,
    access: &Access,
    made_before: i64,
) -> Result<Vec<Queued>> {
    Sql::new(
        "SELECT r.id AS id, r.project_id AS project_id, r.pool AS pool, \
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels \
                          WHERE project_id = r.project_id), '') AS labels \
         FROM runs r WHERE r.state = 'queued' AND r.error = '' AND r.created_at <= ",
    )
    .bind(made_before)
    .within(access, "r.project_id")
    .all(c)
    .await
}

/// Keeps why a run is waiting, while it still is.
pub async fn set_waited(c: &impl Conn, access: &Access, run_id: i64, why: &str) -> Result<bool> {
    Ok(Sql::new("UPDATE runs SET waited = ")
        .bind(why)
        .text(" WHERE id = ")
        .bind(run_id)
        .text(" AND state = 'queued' AND waited != ")
        .bind(why)
        .within_role(access, "runs.project_id", Role::Operator)
        .exec(c)
        .await?
        > 0)
}

// ---- How long a run took ---------------------------------------------------------------------

/// A run's own times, and whether its runner had built the project before.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Timed {
    pub project_id: i64,
    pub gate: String,
    pub pool: String,
    pub state: String,
    pub kind: String,
    pub ref_name: String,
    pub job: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub waited: String,
    /// `None`: no runner has taken the run.
    pub first_on_runner: Option<bool>,
}

pub async fn timed(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<Timed>> {
    Sql::new(
        "SELECT r.project_id AS project_id, r.state AS state, r.kind AS kind, r.gate AS gate, \
                r.pool AS pool, r.ref_name AS ref_name, r.job AS job, r.created_at AS created_at, \
                r.started_at AS started_at, r.finished_at AS finished_at, r.waited AS waited, \
                CASE WHEN r.runner_id IS NULL THEN NULL ELSE NOT EXISTS \
                  (SELECT 1 FROM runs e WHERE e.project_id = r.project_id \
                     AND e.runner_id = r.runner_id AND e.id < r.id AND e.started_at IS NOT NULL) \
                END AS first_on_runner \
         FROM runs r WHERE r.id = ",
    )
    .bind(run_id)
    .within(access, "r.project_id")
    .one(c)
    .await
}

/// What a run is compared with: the last successful runs of its project before it, of the same
/// trigger (`branch`: of the same branch).
#[derive(Clone, Copy, Debug)]
pub struct Like<'a> {
    pub project_id: i64,
    pub before: i64,
    pub kind: &'a str,
    pub ref_name: &'a str,
    /// `''` for a build: a check is never compared with one.
    pub gate: &'a str,
    /// Nor is a run of another pool: a deploy has no gate either.
    pub pool: &'a str,
    pub limit: i64,
}

fn like(mut q: Sql, access: &Access, like: Like<'_>) -> Sql {
    q = q
        .text(" WHERE b.project_id = ")
        .bind(like.project_id)
        .text(" AND b.state = 'success' AND b.id < ")
        .bind(like.before)
        .text(" AND b.kind = ")
        .bind(like.kind)
        .text(" AND b.gate = ")
        .bind(like.gate)
        .text(" AND b.pool = ")
        .bind(like.pool);
    if like.kind == "branch" {
        q = q.text(" AND b.ref_name = ").bind(like.ref_name);
    }
    q.within(access, "b.project_id")
        .text(" ORDER BY b.id DESC LIMIT ")
        .bind(like.limit)
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Baseline {
    pub sha: String,
    pub job: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

/// Newest first.
pub async fn baseline(c: &impl Conn, access: &Access, of: Like<'_>) -> Result<Vec<Baseline>> {
    let q = Sql::new(
        "SELECT b.sha AS sha, b.job AS job, b.created_at AS created_at, \
                b.started_at AS started_at, b.finished_at AS finished_at FROM runs b",
    );
    like(q, access, of).all(c).await
}

/// The measured steps that succeeded in those runs.
#[derive(Clone, Debug, FromQueryResult)]
pub struct StepTime {
    pub name: String,
    pub seconds: i64,
}

pub async fn baseline_steps(c: &impl Conn, access: &Access, of: Like<'_>) -> Result<Vec<StepTime>> {
    let q = Sql::new(
        "SELECT s.name AS name, s.finished_at - s.started_at AS seconds FROM steps s \
         WHERE s.state = 'success' AND s.started_at IS NOT NULL AND s.finished_at IS NOT NULL \
           AND s.run_id IN (SELECT b.id FROM runs b",
    );
    like(q, access, of).text(")").all(c).await
}

// ---- What the pages read --------------------------------------------------------------------

/// A project of the list the UI shows.
#[derive(Clone, Debug, FromQueryResult)]
pub struct ProjectRow {
    pub id: i64,
    pub name: String,
    pub repo_url: String,
    /// State of the newest run, if there is one, and its number and when it was made.
    pub last_state: Option<String>,
    pub last_number: Option<i64>,
    pub last_at: Option<i64>,
    /// State of the security check that stands for the project: see [`CHECK_OF_P`].
    pub check_state: Option<String>,
    /// `None` for an access that has no role (a runner).
    pub role: Option<String>,
    /// The labels a runner needs to take its runs, comma separated.
    pub labels: String,
    /// The text a run of a URL project starts from. Empty for a project that follows a forge.
    pub pipeline: String,
    /// `github`, `bitbucket`, or empty for a project added by URL.
    pub forge: String,
}

/// The projects the access sees, by name.
pub async fn projects(c: &impl Conn, access: &Access) -> Result<Vec<ProjectRow>> {
    Sql::new(
        "SELECT p.id AS id, p.name AS name, u.repo_url AS repo_url, \
                lr.state AS last_state, lr.number AS last_number, lr.created_at AS last_at, \
                 c.state AS check_state, COALESCE(s.pipeline, '') AS pipeline, \
                 CASE p.source_kind WHEN 'url' THEN '' ELSE p.source_kind END AS forge, \
                CASE WHEN ",
    )
    .bind(access.is_admin())
    .text(
        " THEN 'admin' ELSE m.role END AS role, \
          COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels \
                    WHERE project_id = p.id), '') AS labels \
         FROM projects p \
           JOIN project_repo_urls u ON u.project_id = p.id \
           LEFT JOIN project_url_sources s ON s.project_id = p.id \
           LEFT JOIN runs lr ON lr.id = (SELECT MAX(id) FROM runs \
                                         WHERE project_id = p.id AND pool = 'build') \
           LEFT JOIN runs c ON c.id = ",
    )
    .text(CHECK_OF_P)
    .text(" LEFT JOIN members m ON m.project_id = p.id AND m.user_id = ")
    .bind(access.user().unwrap_or(0))
    .text(" WHERE 1 = 1")
    .within(access, "p.id")
    .text(" ORDER BY p.name")
    .all(c)
    .await
}

/// One project as its page shows it.
#[derive(Clone, Debug, FromQueryResult)]
pub struct ProjectDetail {
    pub name: String,
    pub repo_url: String,
    /// The text a run of a URL project starts from. Empty for a project that follows a forge.
    pub pipeline: String,
    pub labels: String,
    pub poll_error: String,
    /// `github`, `bitbucket`, or empty for a project added by URL.
    pub forge: String,
    pub hook_error: String,
    pub registered: bool,
    pub delivered: bool,
    pub baselined: bool,
    pub ai_allowed: bool,
    pub security_gate: bool,
    /// The text a connected project ran from while it was one by URL. Else empty.
    pub former_pipeline: String,
}

pub async fn project(c: &impl Conn, access: &Access, id: i64) -> Result<Option<ProjectDetail>> {
    Sql::new(
        "SELECT p.name AS name, u.repo_url AS repo_url, \
                COALESCE(s.pipeline, '') AS pipeline, \
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels \
                          WHERE project_id = p.id), '') AS labels, \
                COALESCE(pl.poll_error, '') AS poll_error, \
                CASE p.source_kind WHEN 'url' THEN '' ELSE p.source_kind END AS forge, \
                COALESCE(pl.hook_error, '') AS hook_error, \
                COALESCE(h.forge_hook_id != '', 0) AS registered, \
                COALESCE(h.last_delivery_at > 0, 0) AS delivered, \
                COALESCE(pl.baselined, 0) AS baselined, p.ai_allowed AS ai_allowed, \
                p.security_gate AS security_gate, \
                COALESCE((SELECT f.pipeline FROM project_former_url_sources f \
                          WHERE f.project_id = p.id AND p.source_kind != 'url'), '') \
                  AS former_pipeline \
         FROM projects p \
           JOIN project_repo_urls u ON u.project_id = p.id \
           LEFT JOIN project_url_sources s ON s.project_id = p.id \
           LEFT JOIN project_polls pl ON pl.project_id = p.id \
           LEFT JOIN project_hooks h ON h.project_id = p.id \
         WHERE p.id = ",
    )
    .bind(id)
    .within(access, "p.id")
    .one(c)
    .await
}

/// A run in the list of a project.
#[derive(Clone, Debug, FromQueryResult)]
pub struct RunBrief {
    pub id: i64,
    pub number: i64,
    pub state: String,
    pub kind: String,
    pub ref_name: String,
    pub message: String,
    /// `''` for a build, else the gate the server made it for.
    pub gate: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

/// The id of run number `number` of a project.
pub async fn id_by_number(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    number: i64,
) -> Result<Option<i64>> {
    Sql::new("SELECT id FROM runs WHERE project_id = ")
        .bind(project_id)
        .text(" AND number = ")
        .bind(number)
        .within(access, "project_id")
        .scalar(c)
        .await
}

/// The runs of a project below run `before`, newest first, at most `limit`.
pub async fn project_runs(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    before: i64,
    limit: i64,
) -> Result<Vec<RunBrief>> {
    Sql::new(
        "SELECT id, number, state, kind, ref_name, message, gate, created_at, started_at, \
                finished_at FROM runs WHERE project_id = ",
    )
    .bind(project_id)
    .text(" AND id < ")
    .bind(before)
    .within(access, "project_id")
    .text(" ORDER BY id DESC LIMIT ")
    .bind(limit)
    .all(c)
    .await
}

/// What changes when a run page needs to reload: the state of the run and of each step, and
/// whether a cancel was asked for.
#[derive(Clone, Debug)]
pub struct Signature {
    pub state: String,
    pub cancel: bool,
    pub steps: Vec<String>,
}

pub async fn signature(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<Signature>> {
    #[derive(FromQueryResult)]
    struct Run {
        state: String,
        cancel: bool,
    }
    #[derive(FromQueryResult)]
    struct Step {
        state: String,
    }
    let run: Option<Run> =
        Sql::new("SELECT state, cancel_requested AS cancel FROM runs WHERE id = ")
            .bind(run_id)
            .within(access, "project_id")
            .one(c)
            .await?;
    let Some(run) = run else {
        return Ok(None);
    };
    let steps: Vec<Step> = Sql::new(
        "SELECT s.state AS state FROM steps s JOIN runs r ON r.id = s.run_id WHERE s.run_id = ",
    )
    .bind(run_id)
    .within(access, "r.project_id")
    .text(" ORDER BY s.step_index")
    .all(c)
    .await?;
    Ok(Some(Signature {
        state: run.state,
        cancel: run.cancel,
        steps: steps.into_iter().map(|s| s.state).collect(),
    }))
}

/// A run as its page shows it.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Detail {
    pub state: String,
    pub error: String,
    pub cancel: bool,
    pub number: i64,
    pub kind: String,
    pub ref_name: String,
    pub sha: String,
    pub author: String,
    pub message: String,
    pub project_id: i64,
    pub name: String,
    pub labels: String,
    /// The pipeline the run was made with, as JSON. `""`: it never had one.
    pub job: String,
    /// `''` for a build, else the gate the server made it for.
    pub gate: String,
    pub pool: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
}

pub async fn detail(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<Detail>> {
    Sql::new(
        "SELECT r.state AS state, r.error AS error, r.cancel_requested AS cancel, \
                r.number AS number, r.kind AS kind, r.ref_name AS ref_name, r.sha AS sha, \
                r.author AS author, r.message AS message, r.job AS job, r.gate AS gate, \
                r.pool AS pool, r.created_at AS created_at, r.started_at AS started_at, \
                p.id AS project_id, p.name AS name, \
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels \
                          WHERE project_id = p.id), '') AS labels \
         FROM runs r JOIN projects p ON p.id = r.project_id WHERE r.id = ",
    )
    .bind(run_id)
    .within(access, "r.project_id")
    .one(c)
    .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct StepRow {
    pub idx: i64,
    pub name: String,
    pub state: String,
    pub exit_code: Option<i64>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// Why `when` left the step out; empty for a step of the job.
    pub skip_reason: String,
}

/// The steps of a run, in order.
pub async fn steps(c: &impl Conn, access: &Access, run_id: i64) -> Result<Vec<StepRow>> {
    Sql::new(
        "SELECT s.step_index AS idx, s.name AS name, s.state AS state, s.exit_code AS exit_code, \
                s.started_at AS started_at, s.finished_at AS finished_at, \
                s.skip_reason AS skip_reason \
         FROM steps s JOIN runs r ON r.id = s.run_id WHERE s.run_id = ",
    )
    .bind(run_id)
    .within(access, "r.project_id")
    .text(" ORDER BY s.step_index")
    .all(c)
    .await
}
