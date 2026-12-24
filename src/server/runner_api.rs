//! The endpoints runners call. Every one but `register` needs a runner credential.

use super::audit::events::{self, Event};
use super::audit::{self, Actor, Entry, Subject};
use super::auth::{self, Runner};
use super::db::Access;
use super::db::runners as fleet;
use super::db::runs;
use super::{App, Fail, gate, logs, now, queue, repo, step_secrets};
use crate::protocol::{
    self, Finish, Heartbeat, HeartbeatReply, LogReply, Register, Registered, ReportReply,
    State as Run, StepReport,
};
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use std::time::Duration;

/// The most runs a runner can hold, and so the most a heartbeat can name: its capacity is 1 to 64.
const MAX_HELD: usize = 64;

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
    // As a project's name is: it is shown in the UI, written to the audit log and exported, so a
    // line break or a control character in it would forge a line of the log.
    super::projects::check_name(&body.name)?;
    if !(1..=64).contains(&body.capacity) {
        return Err(bad("capacity: 1 to 64"));
    }
    let token = auth::hash_token(&body.token);
    let credential = auth::random_token("fgr")?;
    let hash = auth::hash_token(&credential);
    let tx = app.store.begin().await?;
    let registration = fleet::Registration {
        token_hash: &token,
        name: &body.name,
        capacity: i64::from(body.capacity),
        credential_hash: &hash,
        protocol: i64::from(version),
        labels: &labels,
    };
    let Some(row) = fleet::register(&tx, now(), &registration).await? else {
        return Err(Fail::Status(
            StatusCode::UNAUTHORIZED,
            "registration token is wrong, used or expired",
        ));
    };
    // The runner is the one who did it, with the token it was given, and what it became.
    let actor = Actor::runner(row.id, &body.name);
    let entry = Entry::new("runner.registered", actor.clone())
        .target(Subject::runner(row.id, &body.name))
        .note(if row.restricted {
            "dedicated"
        } else {
            "shared"
        });
    audit::change(&tx, entry).await?;
    events::record(
        &tx,
        Event::new("runner.registered")
            .actor(actor)
            .target(Subject::runner(row.id, &body.name)),
    )
    .await?;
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
            if let Some(repo) = &claimed.repo {
                match repo::clone_for(&app, repo).await {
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
            step_secrets::hide(&app, &claimed.job)?;
            events::run_started(&app, run_id, runner.id).await;
            step_secrets::sent(&app, runner.id, &claimed.job).await;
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
    // A runner holds at most its capacity, and `register` allows no more than 64. A longer list
    // is one write for each id, from a client that may send thousands in one body.
    if body.runs.len() > MAX_HELD {
        return Err(Fail::Status(StatusCode::BAD_REQUEST, "runs: at most 64"));
    }
    Ok(Json(HeartbeatReply {
        cancel: queue::heartbeat(&app, runner.id, &body.runs).await?,
        lease_secs: app.lease_secs,
    }))
}

/// A runner may write only to a run it holds right now.
pub(super) async fn holds(app: &App, runner: &Runner, run_id: i64) -> Result<(), Fail> {
    let state = runs::held_state(&app.store, &Access::runner(runner.id), run_id, runner.id).await?;
    match state {
        Some(state) if state == "running" => Ok(()),
        _ => Err(Fail::Status(StatusCode::CONFLICT, "not your running run")),
    }
}

/// The step of the run that the runner calls `nth`: it counts the steps of the job it was given,
/// which is without those `when` left out.
pub(super) async fn step_of(
    app: &App,
    access: &Access,
    run_id: i64,
    nth: i64,
) -> Result<i64, Fail> {
    let rows = runs::steps(&app.store, access, run_id).await?;
    let mut job = rows.iter().filter(|r| r.skip_reason.is_empty());
    usize::try_from(nth)
        .ok()
        .and_then(|n| job.nth(n))
        .map(|r| r.idx)
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "no such step"))
}

#[derive(serde::Deserialize)]
pub struct LogQuery {
    offset: u64,
}

pub async fn log(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Path((run_id, step_index)): Path<(i64, i64)>,
    Query(query): Query<LogQuery>,
    body: Bytes,
) -> Result<Json<LogReply>, Fail> {
    holds(&app, &runner, run_id).await?;
    let access = Access::runner(runner.id);
    let step_index = step_of(&app, &access, run_id, step_index).await?;
    let masker = step_secrets::masker(&app, &access, run_id).await?;
    let next = logs::append(&app, run_id, step_index, query.offset, &body, &masker).await?;
    Ok(Json(LogReply { next }))
}

/// A scanner's report, whole. The route bounds its size.
pub async fn report(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Path((run_id, step_index)): Path<(i64, i64)>,
    body: Bytes,
) -> Result<Json<ReportReply>, Fail> {
    holds(&app, &runner, run_id).await?;
    let access = Access::runner(runner.id);
    let refused = match gate::report(&app, &access, run_id, step_index, body).await? {
        gate::Report::Taken => "",
        gate::Report::Refused(why) => why,
        gate::Report::NoSuchStep => {
            return Err(Fail::Status(StatusCode::NOT_FOUND, "no such step"));
        }
    };
    Ok(Json(ReportReply {
        refused: refused.to_owned(),
    }))
}

pub async fn step(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Path((run_id, step_index)): Path<(i64, i64)>,
    Json(body): Json<StepReport>,
) -> Result<(), Fail> {
    holds(&app, &runner, run_id).await?;
    let state = body.state.as_str();
    let access = Access::runner(runner.id);
    let step_index = step_of(&app, &access, run_id, step_index).await?;
    let done = runs::finish_step(
        &app.store,
        &access,
        run_id,
        step_index,
        state,
        body.exit_code,
        super::now(),
    )
    .await?;
    if done {
        app.metrics.step_ended(state);
    }
    Ok(())
}

/// What the run page says of a run whose files an old runner could not keep.
const NOT_KEPT: &str = "The files this run was to keep were not: its runner is older than the \
                        server. Upgrade the runner.";

/// Whether the run was to keep files and the runner that ran it does not know of them: it
/// ignores what it does not know in a job, so the run can look complete.
async fn left_behind(
    app: &App,
    runner: &Runner,
    run_id: i64,
    headers: &HeaderMap,
) -> Result<bool, Fail> {
    let knows = headers
        .get(protocol::FEATURES_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|f| f.trim() == protocol::ARTIFACTS));
    if knows {
        return Ok(false);
    }
    let access = Access::runner(runner.id);
    let Some(run) = runs::detail(&app.store, &access, run_id).await? else {
        return Ok(false);
    };
    let job = queue::job_pipeline(&app.store, &access, run_id, &run.job).await;
    Ok(job.is_ok_and(|p| p.steps.iter().any(|s| !s.artifacts.is_empty())))
}

pub async fn finish(
    Extension(runner): Extension<Runner>,
    State(app): State<App>,
    Path(run_id): Path<i64>,
    headers: HeaderMap,
    Json(body): Json<Finish>,
) -> Result<(), Fail> {
    holds(&app, &runner, run_id).await?;
    if body.state == Run::Running {
        return Err(Fail::Status(StatusCode::BAD_REQUEST, "not a final state"));
    }
    let masker = step_secrets::masker(&app, &Access::runner(runner.id), run_id).await?;
    // Before it is cut, so that no part of a value is left at the end.
    let mut error: String = masker.text(&body.error).chars().take(1000).collect();
    if left_behind(&app, &runner, run_id, &headers).await? {
        error = [NOT_KEPT, &error].join(" ").trim_end().to_owned();
    }
    queue::finish(&app, run_id, body.state, &error).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::protocol::VERSION;
    use crate::server::tests::test_app;
    use crate::server::{App, auth, now, router};
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    /// Registers a runner with a registration token of its own.
    async fn register(app: &App, labels: &[&str]) -> anyhow::Result<StatusCode> {
        Ok(register_as(app, "r", labels).await?.0)
    }

    /// The same, under a name, with what the server answered.
    async fn register_as(
        app: &App,
        name: &str,
        labels: &[&str],
    ) -> anyhow::Result<(StatusCode, serde_json::Value)> {
        let token = auth::random_token("fgreg")?;
        sqlx::query("INSERT INTO registration_tokens (token_hash, expires_at) VALUES (?, ?)")
            .bind(auth::hash_token(&token))
            .bind(now() + 60)
            .execute(&app.db)
            .await?;
        let body =
            serde_json::json!({"token": token, "name": name, "labels": labels, "capacity": 1});
        let request = Request::builder()
            .method("POST")
            .uri("/api/v1/runner/register")
            .header("flowgrid-protocol", VERSION.to_string())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))?;
        let response = router(app.clone()).oneshot(request).await?;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
        Ok((status, serde_json::from_slice(&bytes).unwrap_or_default()))
    }

    #[tokio::test]
    async fn a_runner_name_is_one_plain_line() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let long = "x".repeat(65);
        for bad in [
            "",
            "   ",
            "build\nadmin",
            "bell\u{7}",
            "tab\there",
            long.as_str(),
        ] {
            assert_eq!(
                register_as(&app, bad, &[]).await?.0,
                StatusCode::BAD_REQUEST,
                "{bad:?}"
            );
        }
        let runners: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runners")
            .fetch_one(&app.db)
            .await?;
        assert_eq!(runners, 0);
        assert_eq!(
            register_as(&app, "build host 1", &[]).await?.0,
            StatusCode::OK
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// A runner holds at most its capacity, which is at most 64: a longer list is not a runner
    /// that holds that many runs, and each id in it is a write.
    #[tokio::test]
    async fn a_heartbeat_names_no_more_runs_than_a_runner_can_hold() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let (code, registered) = register_as(&app, "r", &[]).await?;
        assert_eq!(code, StatusCode::OK);
        let credential = registered["credential"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let beat = |runs: Vec<i64>| {
            let app = app.clone();
            let credential = credential.clone();
            async move {
                let request = Request::builder()
                    .method("POST")
                    .uri("/api/v1/runner/heartbeat")
                    .header("flowgrid-protocol", VERSION.to_string())
                    .header("authorization", format!("Bearer {credential}"))
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::json!({ "runs": runs }).to_string()))?;
                anyhow::Ok(router(app).oneshot(request).await?.status())
            }
        };
        assert_eq!(beat((1..=64).collect()).await?, StatusCode::OK);
        assert_eq!(beat((1..=65).collect()).await?, StatusCode::BAD_REQUEST);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn labels_are_sorted_and_stored_once_and_bad_ones_register_nothing() -> anyhow::Result<()>
    {
        let (app, dir) = test_app().await?;
        let long = "x".repeat(33);
        let many: Vec<String> = (0..17).map(|i| format!("l{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        for bad in [
            vec!["Linux"],
            vec!["linux", "ARM64"],
            vec!["<x>"],
            vec!["a/b"],
            vec![long.as_str()],
            many,
        ] {
            assert_eq!(
                register(&app, &bad).await?,
                StatusCode::BAD_REQUEST,
                "{bad:?}"
            );
        }
        let runners: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runners")
            .fetch_one(&app.db)
            .await?;
        assert_eq!(runners, 0);
        // Repeats, commas and spaces across the list come out as the one set of words.
        let labels = ["linux", "linux,arm64", "arm64 linux", "", "x86"];
        assert_eq!(register(&app, &labels).await?, StatusCode::OK);
        let stored: Vec<String> =
            sqlx::query_scalar("SELECT label FROM runner_labels ORDER BY label")
                .fetch_all(&app.db)
                .await?;
        assert_eq!(stored, ["arm64", "linux", "x86"]);
        let protocol: i64 = sqlx::query_scalar("SELECT protocol_version FROM runners")
            .fetch_one(&app.db)
            .await?;
        assert_eq!(protocol, i64::from(VERSION));
        // No labels at all is allowed: a runner for the projects that ask for none.
        assert_eq!(register(&app, &[]).await?, StatusCode::OK);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
