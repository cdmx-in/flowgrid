//! The event log: a transition once, a flood once per window, and bounds.

use super::super::Subject;
use super::super::events::{self, Event};
use super::super::maintain;
use super::super::types::TargetKind;
use super::*;
use crate::server::db::Access;
use crate::server::db::audit::maintain as repo;
use crate::server::db::audit::read;
use crate::server::queue;

fn as_runner(path: &str, credential: &str, body: &Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("authorization", format!("Bearer {credential}"))
        .header("millgate-protocol", crate::protocol::VERSION.to_string())
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

async fn actions(app: &App) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT action FROM events ORDER BY id")
        .fetch_all(&app.db)
        .await?)
}

#[tokio::test]
async fn a_run_leaves_one_event_for_each_step_of_its_life() -> anyhow::Result<()> {
    // The clock is the test's: the run takes the seconds it is told to.
    let t0 = pin();
    let (app, dir) = test_app().await?;
    let p = project(&app, "api-server").await?;
    let r = runner(&app, "build-01").await?;
    let (run, _) = queue::create(&app, p).await?.expect("a run");
    assert_eq!(actions(&app).await?, ["run.created"]);

    // Claimed, and then a runner that calls again and again: heartbeats are not events.
    let (code, ..) = call(
        &app,
        as_runner("/api/v1/runner/claim", "build-01", &json!({})),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);
    for _ in 0..5 {
        call(
            &app,
            as_runner(
                "/api/v1/runner/heartbeat",
                "build-01",
                &json!({"runs": [run]}),
            ),
        )
        .await?;
    }
    call(
        &app,
        as_runner(
            &format!("/api/v1/runner/runs/{run}/steps/0/log?offset=0"),
            "build-01",
            &json!({}),
        ),
    )
    .await?;
    assert_eq!(actions(&app).await?, ["run.created", "run.started"]);
    assert_eq!(count(&app, "SELECT started_at FROM runs").await?, t0);
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM runs WHERE finished_at IS NOT NULL"
        )
        .await?,
        0
    );
    crate::server::pin_clock(Some(t0 + 192));

    let finish = json!({"state": "success", "error": ""});
    call(
        &app,
        as_runner(
            &format!("/api/v1/runner/runs/{run}/finish"),
            "build-01",
            &finish,
        ),
    )
    .await?;
    // A second finish of the same run changes nothing, and says nothing.
    call(
        &app,
        as_runner(
            &format!("/api/v1/runner/runs/{run}/finish"),
            "build-01",
            &finish,
        ),
    )
    .await?;
    assert_eq!(
        actions(&app).await?,
        ["run.created", "run.started", "run.succeeded"]
    );

    let (code, body, _) = {
        let (_, admin) = user(&app, "boss", true).await?;
        call(&app, get("/api/v1/events", &admin)).await?
    };
    assert_eq!(code, StatusCode::OK);
    let messages: Vec<&str> = body["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["message"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        messages,
        [
            "Run #1 of api-server succeeded after 3 min 12 s",
            "Runner build-01 started run #1 of api-server",
            "Run #1 was created (started by hand)"
                .replace("#1 was", "#1 of api-server was")
                .as_str(),
        ]
    );

    // The other ends a run can come to.
    for state in ["failure", "timed_out", "lost", "cancelled"] {
        let (id, _) = queue::create(&app, p).await?.expect("a run");
        queue::end(&app, id, state, "why").await?;
        queue::end(&app, id, state, "why").await?;
    }
    let all = actions(&app).await?;
    for action in ["run.failed", "run.timed_out", "run.lost", "run.cancelled"] {
        assert_eq!(all.iter().filter(|a| *a == action).count(), 1, "{action}");
    }
    let _ = r;
    done(dir)
}

#[tokio::test]
async fn a_runner_going_offline_and_coming_back_is_one_event_each() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let r = runner(&app, "build-01").await?;
    for _ in 0..3 {
        events::tick(&app, true).await;
    }
    assert_eq!(actions(&app).await?, ["runner.online"]);

    sqlx::query("UPDATE runners SET last_seen_at = last_seen_at - 3600")
        .execute(&app.db)
        .await?;
    for _ in 0..3 {
        events::tick(&app, true).await;
    }
    assert_eq!(actions(&app).await?, ["runner.online", "runner.offline"]);

    sqlx::query("UPDATE runners SET last_seen_at = ?")
        .bind(now())
        .execute(&app.db)
        .await?;
    events::tick(&app, true).await;
    events::tick(&app, true).await;
    assert_eq!(
        actions(&app).await?,
        ["runner.online", "runner.offline", "runner.online"]
    );

    // Just after the server starts, a runner that has not had its chance to call is not
    // called offline.
    sqlx::query("UPDATE runners SET last_seen_at = 1")
        .execute(&app.db)
        .await?;
    events::tick(&app, false).await;
    assert_eq!(actions(&app).await?.len(), 3);
    events::tick(&app, true).await;
    assert_eq!(
        actions(&app).await?.last().map(String::as_str),
        Some("runner.offline")
    );
    let _ = r;
    done(dir)
}

#[tokio::test]
async fn polling_that_fails_is_reported_when_it_starts_and_when_it_stops() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let p = project(&app, "api-server").await?;
    events::poll_result(&app, p, "api-server", "").await;
    events::poll_result(&app, p, "api-server", "HTTP 500").await;
    events::poll_result(&app, p, "api-server", "HTTP 502").await;
    events::poll_result(&app, p, "api-server", "HTTP 502").await;
    events::poll_result(&app, p, "api-server", "").await;
    events::poll_result(&app, p, "api-server", "").await;
    assert_eq!(actions(&app).await?, ["poll.failed", "poll.recovered"]);
    assert_eq!(
        text(
            &app,
            "SELECT value FROM events WHERE action = 'poll.failed'"
        )
        .await?,
        "HTTP 500"
    );
    done(dir)
}

#[tokio::test]
async fn a_flood_is_counted_in_one_row_for_its_window() -> anyhow::Result<()> {
    pin();
    let (app, dir) = test_app().await?;
    // Sign-in attempts with names nobody has: one event row and one entry, whatever the
    // number, and the names that were tried are kept nowhere.
    for i in 0..30 {
        let body = json!({"email": format!("guess-{i}"), "password": "SENTINEL-typed-password"});
        let (code, ..) = call(&app, from("203.0.113.7", post("/api/v1/login", "", &body))).await?;
        assert!(code == StatusCode::UNAUTHORIZED || code == StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM events WHERE action = 'auth.unknown_user_attempts'"
        )
        .await?,
        1
    );
    assert!(
        count(
            &app,
            "SELECT count FROM events WHERE action = 'auth.unknown_user_attempts'"
        )
        .await?
            >= 30 - 1
    );
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'auth.login_failed'"
        )
        .await?,
        1
    );
    let kept = text(
        &app,
        "SELECT group_concat(target_name || actor_name || note) FROM audit_entries",
    )
    .await
    .unwrap_or_default();
    assert!(!kept.contains("guess-"), "{kept}");
    let e = last(&app, "auth.login_failed").await?;
    assert_eq!(
        (e.error_kind.as_str(), e.client_address.as_deref()),
        ("unknown_user", Some("203.0.113.7"))
    );

    // The same, for what other code reports: rejected webhook deliveries.
    for _ in 0..500 {
        let ev = Event::new("webhook.rejected")
            .target(Subject::new(TargetKind::Webhook, None, "github"))
            .address(Some("198.51.100.1"))
            .value("bad signature")
            .grouped("github|198.51.100.1", 600);
        events::emit(&app, ev).await;
    }
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM events WHERE action = 'webhook.rejected'"
        )
        .await?,
        1
    );
    assert_eq!(
        count(
            &app,
            "SELECT count FROM events WHERE action = 'webhook.rejected'"
        )
        .await?,
        500
    );
    done(dir)
}

#[tokio::test]
async fn pruning_removes_old_events_and_only_events() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let (raj, _) = user(&app, "raj", false).await?;
    call(
        &app,
        post(
            &format!("/api/v1/users/{raj}"),
            &boss,
            &json!({"disabled": true}),
        ),
    )
    .await?;
    let audit_before = count(&app, "SELECT COUNT(*) FROM audit_entries").await?;
    let changes_before = count(&app, "SELECT COUNT(*) FROM audit_changes").await?;
    assert!(audit_before > 0 && changes_before > 0);

    let day = 86_400;
    for (age, name) in [(1, "new"), (89, "recent"), (91, "old"), (400, "older")] {
        sqlx::query(
            "INSERT INTO events (created_at, last_occurred_at, action, category, actor_kind, target_name)
             VALUES (?1, ?1, 'system.started', 'system', 'system', ?2)",
        )
        .bind(now() - age * day)
        .bind(name)
        .execute(&app.db)
        .await?;
    }
    let settings = repo::settings(&app.store, &Access::system()).await?;
    assert_eq!(settings.event_retention_days, 90);
    let gone = maintain::prune_events(&app, &settings).await?;
    assert_eq!(gone, 2);
    let left = text(&app, "SELECT group_concat(target_name) FROM events WHERE target_name IN ('new','recent','old','older')").await?;
    assert_eq!(left, "new,recent");
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM audit_entries").await?,
        audit_before
    );
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM audit_changes").await?,
        changes_before
    );
    // It says so, once.
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM events WHERE action = 'system.events_pruned'"
        )
        .await?,
        1
    );
    done(dir)
}

#[tokio::test]
async fn the_event_table_stays_within_its_bound() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    sqlx::query("UPDATE log_settings SET event_max_rows = 1000")
        .execute(&app.db)
        .await?;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500)
         INSERT INTO events (created_at, last_occurred_at, action, category, actor_kind, value)
         SELECT ?1 - 1500 + i, ?1 - 1500 + i, 'system.started', 'system', 'system', i FROM n",
    )
    .bind(now())
    .execute(&app.db)
    .await?;
    let settings = repo::settings(&app.store, &Access::system()).await?;
    maintain::prune_events(&app, &settings).await?;
    // 1000 kept, and the newest of them: the oldest 500 went. The pruning adds its own line.
    let kept = count(
        &app,
        "SELECT COUNT(*) FROM events WHERE action = 'system.started'",
    )
    .await?;
    assert_eq!(kept, 1000);
    assert_eq!(
        count(
            &app,
            "SELECT MIN(CAST(value AS INTEGER)) FROM events WHERE action = 'system.started'"
        )
        .await?,
        501
    );
    done(dir)
}

#[tokio::test]
async fn a_run_given_back_has_not_begun_and_one_that_ended_has_an_end() -> anyhow::Result<()> {
    let t0 = pin();
    let (app, dir) = test_app().await?;
    let p = project(&app, "api-server").await?;
    let r = runner(&app, "build-01").await?;
    let (run, _) = queue::create(&app, p).await?.expect("a run");
    assert_eq!(
        text(
            &app,
            "SELECT COALESCE(started_at, 'none') || '/' || COALESCE(finished_at, 'none') FROM runs"
        )
        .await?,
        "none/none"
    );

    // Taken: the start is written by the statement that takes it.
    assert!(queue::claim(&app, r).await?.is_some());
    assert_eq!(count(&app, "SELECT started_at FROM runs").await?, t0);
    // Given back (no clone token, say): it has not begun, and goes to the queue again.
    queue::give_back(&app, run, "no clone token").await?;
    assert_eq!(
        text(
            &app,
            "SELECT state || '/' || COALESCE(started_at, 'none') FROM runs"
        )
        .await?,
        "queued/none"
    );
    // Taken again, later.
    crate::server::pin_clock(Some(t0 + 100));
    sqlx::query("UPDATE runs SET available_at = 0")
        .execute(&app.db)
        .await?;
    assert!(queue::claim(&app, r).await?.is_some());
    assert_eq!(count(&app, "SELECT started_at FROM runs").await?, t0 + 100);
    crate::server::pin_clock(Some(t0 + 160));
    assert!(queue::end(&app, run, "failure", "boom").await?);
    assert_eq!(count(&app, "SELECT finished_at FROM runs").await?, t0 + 160);
    // The duration is from the last start to the end.
    assert_eq!(
        count(
            &app,
            "SELECT duration_secs FROM events WHERE action = 'run.failed'"
        )
        .await?,
        60
    );
    // A run that never started is timed from its making.
    let (waiting, _) = queue::create(&app, p).await?.expect("a run");
    crate::server::pin_clock(Some(t0 + 200));
    queue::end(&app, waiting, "cancelled", "").await?;
    assert_eq!(
        count(
            &app,
            "SELECT duration_secs FROM events WHERE action = 'run.cancelled'"
        )
        .await?,
        40
    );
    done(dir)
}

#[tokio::test]
async fn looking_for_transitions_that_are_not_there_writes_nothing() -> anyhow::Result<()> {
    pin();
    let (app, dir) = test_app().await?;
    let p = project(&app, "api-server").await?;
    for name in ["build-01", "build-02", "build-03"] {
        runner(&app, name).await?;
    }
    events::tick(&app, true).await;
    events::poll_result(&app, p, "api-server", "").await;
    events::poll_result(&app, p, "api-server", "HTTP 500").await;
    assert_eq!(count(&app, "SELECT COUNT(*) FROM events").await?, 4);
    // Nothing changed: ten ticks and ten polls leave no write behind them, not a transaction.
    let before = count(&app, "SELECT total_changes()").await?;
    for _ in 0..10 {
        events::tick(&app, true).await;
        events::poll_result(&app, p, "api-server", "HTTP 500").await;
    }
    assert_eq!(count(&app, "SELECT total_changes()").await?, before);
    // The states of all the runners come in one statement.
    let states = read::states(&app.store, &Access::system(), "runner:").await?;
    assert_eq!(states.len(), 3);
    done(dir)
}

#[tokio::test]
async fn a_run_whose_runner_went_silent_is_lost_with_its_running_step() -> anyhow::Result<()> {
    // The end-to-end tests found this: a run that ends `lost` ends its running step as `lost`
    // too, and a schema that does not know that state refuses the update, so the run stayed
    // `running` for ever and the reaper logged an error every second.
    let (app, dir) = test_app().await?;
    let p = project(&app, "api-server").await?;
    let r = runner(&app, "build-01").await?;
    let (run, _) = queue::create(&app, p).await?.expect("a run");
    assert!(queue::claim(&app, r).await?.is_some());
    sqlx::query("UPDATE steps SET state = 'running' WHERE step_index = 0")
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE runs SET lease_expires_at = 1 WHERE state = 'running'")
        .execute(&app.db)
        .await?;
    queue::expire(&app).await?;
    assert_eq!(
        text(&app, "SELECT state FROM runs WHERE id = 1").await?,
        "lost"
    );
    assert_eq!(
        text(&app, "SELECT group_concat(state) FROM (SELECT state FROM steps WHERE run_id = 1 ORDER BY step_index)")
            .await?
            .split(',')
            .next()
            .unwrap_or(""),
        "lost"
    );
    // Ended already: ending it again changes nothing.
    assert!(!queue::end(&app, run, "lost", "again").await?);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
