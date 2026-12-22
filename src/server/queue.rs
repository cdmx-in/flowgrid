//! Run states, leases and which runner may take which run.

use super::{App, now};
use crate::protocol::{Job, State};

/// Most runs that may wait at once.
const QUEUE_CAP: i64 = 1000;

fn lease_end(app: &App) -> i64 {
    now() + app.lease_secs.cast_signed()
}

/// Returns the new run, or `None` if the project does not exist or the queue is full.
pub async fn create(app: &App, project_id: i64) -> anyhow::Result<Option<i64>> {
    let time = now();
    let mut tx = app.db.begin().await?;
    let run = sqlx::query!(
        r#"INSERT INTO runs (project_id, state, created_at)
           SELECT id, 'queued', ? FROM projects
           WHERE id = ? AND (SELECT COUNT(*) FROM runs WHERE state = 'queued') < ?
           RETURNING id AS "id!""#,
        time,
        project_id,
        QUEUE_CAP
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(run) = run else {
        return Ok(None);
    };
    for (idx, name) in [(0i64, "checkout"), (1, "step 1"), (2, "step 2")] {
        sqlx::query!(
            "INSERT INTO steps (run_id, idx, name, state) VALUES (?, ?, ?, 'queued')",
            run.id,
            idx,
            name
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Some(run.id))
}

fn has_all(have: &str, want: &str) -> bool {
    want.split(',')
        .filter(|w| !w.is_empty())
        .all(|w| have.split(',').any(|h| h == w))
}

/// Gives the oldest run this runner may take to it, if it has room.
pub async fn claim(app: &App, runner_id: i64) -> anyhow::Result<Option<Job>> {
    let runner = sqlx::query!("SELECT labels FROM runners WHERE id = ?", runner_id)
        .fetch_one(&app.db)
        .await?;
    let queued = sqlx::query!(
        r#"SELECT r.id AS "id!", p.labels, p.repo_url, p.image, p.step1, p.step2
           FROM runs r JOIN projects p ON p.id = r.project_id
           WHERE r.state = 'queued' ORDER BY r.id"#
    )
    .fetch_all(&app.db)
    .await?;
    let Some(run) = queued
        .into_iter()
        .find(|r| has_all(&runner.labels, &r.labels))
    else {
        return Ok(None);
    };
    // One statement, so that pause, revoke, cancel and capacity cannot race with the claim.
    let lease = lease_end(app);
    let taken = sqlx::query!(
        "UPDATE runs SET state = 'running', runner_id = ?1, lease_expires = ?2
         WHERE id = ?3 AND state = 'queued'
           AND (SELECT COUNT(*) FROM runs WHERE runner_id = ?1 AND state = 'running')
             < (SELECT capacity FROM runners WHERE id = ?1 AND paused = 0 AND revoked = 0)",
        runner_id,
        lease,
        run.id
    )
    .execute(&app.db)
    .await?;
    Ok((taken.rows_affected() == 1).then(|| Job {
        run_id: run.id,
        repo_url: run.repo_url,
        image: run.image,
        steps: vec![run.step1, run.step2],
    }))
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
pub async fn waiting_reason(app: &App, labels: &str) -> anyhow::Result<String> {
    // A runner counts as online while a lease it renewed would still be valid.
    let cutoff = now() - app.lease_secs.cast_signed();
    let runners = sqlx::query!(
        r#"SELECT labels, paused AS "paused!: bool", protocol, last_seen
           FROM runners WHERE revoked = 0"#
    )
    .fetch_all(&app.db)
    .await?;
    let online: Vec<_> = runners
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
