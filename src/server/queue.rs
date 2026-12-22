//! Run states, leases and which runner may take which run.

use super::{App, now};
use crate::pipeline::{self, Pipeline};
use crate::protocol::{Job, JobStep, State};
use sqlx::SqliteConnection;

/// Most runs that may wait at once.
const QUEUE_CAP: i64 = 1000;

fn lease_end(app: &App) -> i64 {
    now() + app.lease_secs.cast_signed()
}

/// A run to be made. `kind` is `manual`, `branch`, `tag` or `pr`.
#[derive(Default)]
pub struct NewRun {
    pub project_id: i64,
    pub kind: &'static str,
    /// Branch, tag or pull request number. With the commit, what makes a change unique.
    pub ref_name: String,
    /// The branch built: of the push, or of the pull request's head.
    pub branch: String,
    pub sha: String,
    pub author: String,
    pub message: String,
}

pub enum Plan {
    Run(Pipeline),
    /// The pipeline file is not acceptable.
    Invalid(String),
    /// Recognised and deliberately not run.
    Skipped(&'static str),
}

/// Inside a transaction, so that a change is recorded and its run made, or neither.
/// `None` if the change already has a run.
pub async fn insert(
    tx: &mut SqliteConnection,
    run: &NewRun,
    plan: &Plan,
) -> anyhow::Result<Option<i64>> {
    let (state, error, job) = match plan {
        Plan::Run(p) => ("queued", "", serde_json::to_string(p)?),
        Plan::Invalid(e) => ("failure", e.as_str(), String::new()),
        Plan::Skipped(why) => ("skipped", *why, String::new()),
    };
    let time = now();
    let row = sqlx::query!(
        r#"INSERT OR IGNORE INTO runs
             (project_id, state, created_at, error, job, kind, ref_name, branch, sha, author,
              message, number)
           VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
             (SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = ?1))
           RETURNING id AS "id!""#,
        run.project_id,
        state,
        time,
        error,
        job,
        run.kind,
        run.ref_name,
        run.branch,
        run.sha,
        run.author,
        run.message
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    if let Plan::Run(pipeline) = plan {
        let names =
            std::iter::once("checkout").chain(pipeline.steps.iter().map(|s| s.name.as_str()));
        for (idx, name) in (0i64..).zip(names) {
            sqlx::query!(
                "INSERT INTO steps (run_id, idx, name, state) VALUES (?, ?, ?, 'queued')",
                row.id,
                idx,
                name
            )
            .execute(&mut *tx)
            .await?;
        }
    }
    Ok(Some(row.id))
}

pub async fn full(tx: &mut SqliteConnection) -> sqlx::Result<bool> {
    let row = sqlx::query!(r#"SELECT COUNT(*) AS "n!: i64" FROM runs WHERE state = 'queued'"#)
        .fetch_one(tx)
        .await?;
    Ok(row.n >= QUEUE_CAP)
}

/// A manual run of a project added by URL, of the pipeline as it is now: the run keeps its own
/// copy. With the hash of that text. `None` if there is no such project, or the queue is full.
pub async fn create(app: &App, project_id: i64) -> anyhow::Result<Option<(i64, String)>> {
    let mut tx = app.db.begin().await?;
    let project = sqlx::query!(
        "SELECT pipeline FROM projects WHERE id = ? AND github_repo_id IS NULL",
        project_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(p) = project else {
        return Ok(None);
    };
    if full(&mut tx).await? {
        return Ok(None);
    }
    let run = NewRun {
        project_id,
        kind: "manual",
        ..NewRun::default()
    };
    // Saved text was valid when saved. The server's limits may be lower by now.
    let plan = match pipeline::parse(p.pipeline.as_bytes(), app.max_step_timeout) {
        Ok(pipeline) => Plan::Run(pipeline),
        Err(e) => Plan::Invalid(format!("pipeline line {}: {}", e.line, e.message)),
    };
    let id = insert(&mut tx, &run, &plan).await?;
    tx.commit().await?;
    let sha256 = super::auth::hash_token(&p.pipeline);
    Ok(id.map(|id| (id, sha256)))
}

fn has_all(have: &str, want: &str) -> bool {
    want.split(',')
        .filter(|w| !w.is_empty())
        .all(|w| have.split(',').any(|h| h == w))
}

/// A job taken from the queue, and what is needed to mint its clone token.
pub struct Claimed {
    pub job: Job,
    /// Installation and repository ID, for a GitHub project.
    pub github: Option<(i64, i64)>,
}

/// Gives the oldest run this runner may take to it, if it has room.
pub async fn claim(app: &App, runner_id: i64) -> anyhow::Result<Option<Claimed>> {
    let runner = sqlx::query!("SELECT labels FROM runners WHERE id = ?", runner_id)
        .fetch_one(&app.db)
        .await?;
    let time = now();
    let queued = sqlx::query!(
        r#"SELECT r.id AS "id!", r.job, r.kind, r.ref_name, r.branch, r.sha, r.number,
                  p.id AS "project_id!", p.labels, p.repo_url, p.github_installation,
                  p.github_repo_id
           FROM runs r JOIN projects p ON p.id = r.project_id
           WHERE r.state = 'queued' AND r.not_before <= ?1
             AND ((SELECT restricted FROM runners WHERE id = ?2) = 0
               OR EXISTS (SELECT 1 FROM runner_projects rp
                          WHERE rp.runner_id = ?2 AND rp.project_id = r.project_id))
           ORDER BY r.id"#,
        time,
        runner_id
    )
    .fetch_all(&app.db)
    .await?;
    let Some(run) = queued
        .into_iter()
        .find(|r| has_all(&runner.labels, &r.labels))
    else {
        return Ok(None);
    };
    let pipeline: Pipeline = serde_json::from_str(&run.job)?;
    // One statement, so that pause, revoke, cancel and capacity cannot race with the claim.
    let lease = lease_end(app);
    let taken = sqlx::query!(
        "UPDATE runs SET state = 'running', runner_id = ?1, lease_expires = ?2, error = ''
         WHERE id = ?3 AND state = 'queued'
           AND (SELECT COUNT(*) FROM runs WHERE runner_id = ?1 AND state = 'running')
             < (SELECT capacity FROM runners WHERE id = ?1 AND paused = 0 AND revoked = 0)
           AND ((SELECT restricted FROM runners WHERE id = ?1) = 0
             OR EXISTS (SELECT 1 FROM runner_projects rp
                        WHERE rp.runner_id = ?1 AND rp.project_id = runs.project_id))",
        runner_id,
        lease,
        run.id
    )
    .execute(&app.db)
    .await?;
    if taken.rows_affected() != 1 {
        return Ok(None);
    }
    let mut env = vec![("MILLGATE_RUN_NUMBER", run.number.to_string())];
    if let Some(url) = &app.external_url {
        env.push(("MILLGATE_RUN_URL", format!("{url}/runs/{}", run.id)));
    }
    if !run.sha.is_empty() {
        env.push(("MILLGATE_COMMIT", run.sha.clone()));
    }
    match run.kind.as_str() {
        "branch" => env.push(("MILLGATE_BRANCH", run.branch)),
        "tag" => env.push(("MILLGATE_TAG", run.ref_name)),
        "pr" => {
            env.push(("MILLGATE_BRANCH", run.branch));
            env.push(("MILLGATE_PR_NUMBER", run.ref_name));
        }
        _ => {}
    }
    Ok(Some(Claimed {
        github: run.github_installation.zip(run.github_repo_id),
        job: Job {
            run_id: run.id,
            project_id: run.project_id,
            repo_url: run.repo_url,
            commit: run.sha,
            depth: pipeline.depth,
            clone_token: String::new(),
            cache: pipeline.cache,
            env: env.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            steps: pipeline
                .steps
                .into_iter()
                .map(|s| JobStep {
                    image: s.image,
                    script: s.run,
                    timeout_secs: s.timeout_secs,
                })
                .collect(),
        },
    }))
}

/// Puts a claimed run back, to be tried again in a minute.
pub async fn give_back(app: &App, run_id: i64, why: &str) -> anyhow::Result<()> {
    let later = now() + 60;
    sqlx::query!(
        "UPDATE runs SET state = 'queued', runner_id = NULL, not_before = ?, error = ?
         WHERE id = ? AND state = 'running'",
        later,
        why,
        run_id
    )
    .execute(&app.db)
    .await?;
    Ok(())
}

/// Extends the leases of the runs the runner says it holds, and returns those it must stop.
pub async fn heartbeat(app: &App, runner_id: i64, runs: &[i64]) -> anyhow::Result<Vec<i64>> {
    let lease = lease_end(app);
    let mut cancel = Vec::new();
    for &id in runs {
        let row = sqlx::query!(
            r#"UPDATE runs SET lease_expires = ?
               WHERE id = ? AND runner_id = ? AND state = 'running'
               RETURNING cancel_requested AS "cancel!: bool""#,
            lease,
            id,
            runner_id
        )
        .fetch_optional(&app.db)
        .await?;
        if row.is_none_or(|r| r.cancel) {
            cancel.push(id);
        }
    }
    Ok(cancel)
}

pub async fn renew_all(app: &App) -> anyhow::Result<()> {
    let lease = lease_end(app);
    sqlx::query!(
        "UPDATE runs SET lease_expires = ? WHERE state = 'running'",
        lease
    )
    .execute(&app.db)
    .await?;
    Ok(())
}

/// Ends a run that is `queued` or `running`. Unfinished steps end with it.
/// `false` if it had already ended.
pub async fn end(app: &App, run_id: i64, state: &str, error: &str) -> anyhow::Result<bool> {
    let mut tx = app.db.begin().await?;
    let changed = sqlx::query!(
        "UPDATE runs SET state = ?, error = ? WHERE id = ? AND state IN ('queued', 'running')",
        state,
        error,
        run_id
    )
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "UPDATE steps SET state = CASE state WHEN 'running' THEN ? ELSE 'skipped' END
         WHERE run_id = ? AND state IN ('queued', 'running')",
        state,
        run_id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(run_id, state, "run ended");
    Ok(true)
}

pub async fn finish(app: &App, run_id: i64, state: State, error: &str) -> anyhow::Result<()> {
    end(app, run_id, state.as_str(), error).await?;
    Ok(())
}

/// A queued run is cancelled at once. A running one when its runner hears of it.
pub async fn cancel(app: &App, run_id: i64) -> anyhow::Result<()> {
    sqlx::query!(
        "UPDATE runs SET cancel_requested = 1 WHERE id = ? AND state = 'running'",
        run_id
    )
    .execute(&app.db)
    .await?;
    let queued = sqlx::query!("SELECT state FROM runs WHERE id = ?", run_id)
        .fetch_optional(&app.db)
        .await?
        .is_some_and(|r| r.state == "queued");
    if queued {
        end(app, run_id, "cancelled", "").await?;
    }
    Ok(())
}

pub async fn expire(app: &App) -> anyhow::Result<()> {
    let time = now();
    let dead = sqlx::query!(
        r#"SELECT id AS "id!" FROM runs WHERE state = 'running' AND lease_expires < ?"#,
        time
    )
    .fetch_all(&app.db)
    .await?;
    for run in dead {
        end(app, run.id, "lost", "the runner stopped responding").await?;
    }
    Ok(())
}

/// Why a queued run has not started, for the run page.
pub async fn waiting_reason(app: &App, project_id: i64, labels: &str) -> anyhow::Result<String> {
    // A runner counts as online while a lease it renewed would still be valid.
    let cutoff = now() - app.lease_secs.cast_signed();
    let runners = sqlx::query!(
        r#"SELECT labels, paused AS "paused!: bool", protocol, last_seen,
                  (restricted = 0 OR EXISTS (SELECT 1 FROM runner_projects rp
                     WHERE rp.runner_id = runners.id AND rp.project_id = ?)) AS "serves!: bool"
           FROM runners WHERE revoked = 0"#,
        project_id
    )
    .fetch_all(&app.db)
    .await?;
    let serving: Vec<_> = runners.iter().filter(|r| r.serves).collect();
    let online: Vec<_> = serving
        .iter()
        .filter(|r| {
            r.last_seen >= cutoff && u32::try_from(r.protocol).is_ok_and(crate::protocol::supported)
        })
        .collect();
    let matching: Vec<_> = online
        .iter()
        .filter(|r| has_all(&r.labels, labels))
        .collect();
    Ok(if runners.is_empty() {
        "no runner is registered".into()
    } else if serving.is_empty() {
        "no runner serves this project".into()
    } else if online.is_empty() {
        "no runner is online".into()
    } else if matching.is_empty() {
        format!("no online runner has every label: {labels}")
    } else if matching.iter().all(|r| r.paused) {
        "every matching runner is paused".into()
    } else {
        "every matching runner is busy".into()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_runner_needs_every_requested_label() {
        assert!(super::has_all("arm64,linux", "linux"));
        assert!(super::has_all("", ""));
        assert!(!super::has_all("linux", "linux,arm64"));
        assert!(!super::has_all("linux2", "linux"));
    }
}
