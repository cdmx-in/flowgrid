//! The endpoints runners call. Every one but `register` needs a runner credential.

use super::auth::{self, Runner};
use super::{App, Fail, audit, logs, now, poll, queue};
use crate::protocol::{
    self, Finish, Heartbeat, HeartbeatReply, LogReply, Register, Registered, State as Run,
    StepReport,
};
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use std::time::Duration;

/// How long a claim waits for work. Short, so a draining runner stops soon.
const CLAIM_WAIT: Duration = Duration::from_secs(5);

pub async fn register(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Register>,
) -> Result<Json<Registered>, Fail> {
    let version = auth::version(&headers);
    auth::check_version(version)?;
    let bad = |m| Fail::Status(StatusCode::BAD_REQUEST, m);
    let labels = protocol::labels(&body.labels)
        .ok_or_else(|| bad("labels: at most 16, of a-z 0-9 - _ ."))?
        .join(",");
    if body.name.is_empty() || body.name.len() > 64 {
        return Err(bad("name: 1 to 64 bytes"));
    }
    if !(1..=64).contains(&body.capacity) {
        return Err(bad("capacity: 1 to 64"));
    }
    let token = auth::hash_token(&body.token);
    let time = now();
    let mut tx = app.db.begin().await?;
    let used = sqlx::query!(
        r#"DELETE FROM registration_tokens WHERE token_hash = ? AND expires_at >= ?
           RETURNING restricted AS "restricted!: bool""#,
        token,
        time
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(used) = used else {
        return Err(Fail::Status(
            StatusCode::UNAUTHORIZED,
            "registration token is wrong, used or expired",
        ));
    };
    let credential = auth::random_token("mgr")?;
    let hash = auth::hash_token(&credential);
    let row = sqlx::query!(
        r#"INSERT INTO runners (name, labels, capacity, credential_hash, protocol, restricted)
           VALUES (?, ?, ?, ?, ?, ?) RETURNING id AS "id!""#,
        body.name,
        labels,
        body.capacity,
        hash,
        version,
        used.restricted
    )
    .fetch_one(&mut *tx)
    .await?;
    let target = audit::runner(row.id);
    audit::record(&mut tx, None, "runner_registered", target, &body.name).await?;
    tx.commit().await?;
    Ok(Json(Registered {
        id: row.id,
        credential,
    }))
}

pub async fn claim(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
) -> Result<Response, Fail> {
    let until = tokio::time::Instant::now() + CLAIM_WAIT;
    loop {
        if let Some(mut claimed) = queue::claim(&app, runner.id).await? {
            let run_id = claimed.job.run_id;
            if let Some((installation, repo)) = claimed.github {
                match poll::clone_access(&app, installation, repo).await {
                    Ok((token, url)) => {
                        claimed.job.clone_token = token;
                        claimed.job.repo_url = url;
                    }
                    Err(error) => {
                        tracing::warn!(error = format!("{error:#}"), run_id, "no clone token");
                        queue::give_back(&app, run_id, &format!("no clone token: {error}")).await?;
                        return Ok(StatusCode::NO_CONTENT.into_response());
                    }
                }
            }
            tracing::info!(run_id, runner_id = runner.id, "run claimed");
            return Ok(Json(claimed.job).into_response());
        }
        if tokio::time::Instant::now() >= until {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

pub async fn heartbeat(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Json(body): Json<Heartbeat>,
) -> Result<Json<HeartbeatReply>, Fail> {
    Ok(Json(HeartbeatReply {
        cancel: queue::heartbeat(&app, runner.id, &body.runs).await?,
        lease_secs: app.lease_secs,
    }))
}

/// A runner may write only to a run it holds right now.
async fn holds(app: &App, runner: &Runner, run_id: i64) -> Result<(), Fail> {
    let row = sqlx::query!(
        "SELECT state FROM runs WHERE id = ? AND runner_id = ?",
        run_id,
        runner.id
    )
    .fetch_optional(&app.db)
    .await?;
    match row {
        Some(r) if r.state == "running" => Ok(()),
        _ => Err(Fail::Status(StatusCode::CONFLICT, "not your running run")),
    }
}

#[derive(serde::Deserialize)]
pub struct LogQuery {
    offset: u64,
}

pub async fn log(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Path((run_id, idx)): Path<(i64, i64)>,
    Query(query): Query<LogQuery>,
    body: Bytes,
) -> Result<Json<LogReply>, Fail> {
    holds(&app, &runner, run_id).await?;
    let step = sqlx::query!(
        "SELECT idx FROM steps WHERE run_id = ? AND idx = ?",
        run_id,
        idx
    )
    .fetch_optional(&app.db)
    .await?;
    if step.is_none() {
        return Err(Fail::Status(StatusCode::NOT_FOUND, "no such step"));
    }
    let next = logs::append(&app, run_id, idx, query.offset, &body).await?;
    Ok(Json(LogReply { next }))
}

pub async fn step(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Path((run_id, idx)): Path<(i64, i64)>,
    Json(body): Json<StepReport>,
) -> Result<(), Fail> {
    holds(&app, &runner, run_id).await?;
    let state = body.state.as_str();
    sqlx::query!(
        "UPDATE steps SET state = ?, exit_code = ?
         WHERE run_id = ? AND idx = ? AND state IN ('queued', 'running')",
        state,
        body.exit_code,
        run_id,
        idx
    )
    .execute(&app.db)
    .await?;
    Ok(())
}

pub async fn finish(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Path(run_id): Path<i64>,
    Json(body): Json<Finish>,
) -> Result<(), Fail> {
    holds(&app, &runner, run_id).await?;
    if body.state == Run::Running {
        return Err(Fail::Status(StatusCode::BAD_REQUEST, "not a final state"));
    }
    let error: String = body.error.chars().take(1000).collect();
    queue::finish(&app, run_id, body.state, &error).await?;
    Ok(())
}
