//! Liveness, readiness and the numbers of the health page.

use super::access_tests::{member, user};
use super::health::{percentile, series};
use super::tests::{form, page, test_app};
use super::*;
use anyhow::Context;
use axum::body::Body;
use serde_json::Value;
use std::time::Instant;
use tower::ServiceExt;

/// Status, headers and body of one request.
async fn call(
    app: &App,
    request: Request,
) -> anyhow::Result<(StatusCode, axum::http::HeaderMap, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let (code, headers) = (response.status(), response.headers().clone());
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok((code, headers, String::from_utf8(body.to_vec())?))
}

async fn get(app: &App, uri: &str) -> anyhow::Result<(StatusCode, String)> {
    let (code, _, body) = call(app, page(uri, "")?).await?;
    Ok((code, body))
}

const READY: &str = r#"{"status":"ready"}"#;

/// An app whose readiness is checked afresh each time, and gives up quickly.
async fn quick() -> anyhow::Result<(App, PathBuf)> {
    let (mut app, dir) = test_app().await?;
    let ready = &mut Arc::get_mut(&mut app).context("shared")?.metrics.ready;
    ready.ttl = Duration::ZERO;
    ready.timeout = Duration::from_millis(300);
    Ok((app, dir))
}

fn not_ready(check: &str) -> String {
    format!(r#"{{"status":"not_ready","failing":"{check}"}}"#)
}

/// No path, no version, no error text from the system, no header that says what runs here.
fn says_nothing_more(dir: &std::path::Path, headers: &axum::http::HeaderMap, body: &str) {
    let dir = dir.display().to_string();
    for secret in [
        dir.as_str(),
        env!("CARGO_PKG_VERSION"),
        "sqlite",
        "sqlx",
        "millgate.db",
        "pool",
        "No such file",
    ] {
        assert!(!body.contains(secret), "{secret} in {body}");
    }
    for name in ["server", "x-powered-by", "via", "set-cookie"] {
        assert!(!headers.contains_key(name), "{name} header");
    }
    assert!(body.len() < 64, "{body}");
}

#[tokio::test]
async fn liveness_and_readiness_answer_without_a_session() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    for (uri, expected) in [("/healthz", r#"{"status":"ok"}"#), ("/readyz", READY)] {
        let (code, headers, body) = call(&app, page(uri, "")?).await?;
        assert_eq!((code, body.as_str()), (StatusCode::OK, expected));
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["cache-control"], "no-store");
        says_nothing_more(&dir, &headers, &body);
        // A stale or wrong session changes nothing: there is no session check.
        let (code, _) = call(&app, page(uri, "millgate_session=wrong")?)
            .await
            .map(|(c, _, b)| (c, b))?;
        assert_eq!(code, StatusCode::OK);
    }
    // HEAD works for the proxies that use it.
    let head = Request::builder()
        .method("HEAD")
        .uri("/readyz")
        .body(Body::empty())?;
    assert_eq!(call(&app, head).await?.0, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn health_checks_do_not_touch_the_login_limiter() -> anyhow::Result<()> {
    let (app, dir) = quick().await?;
    // More than the limit for one address. If they counted, the login below would be refused.
    for _ in 0..120 {
        assert_eq!(get(&app, "/readyz").await?.0, StatusCode::OK);
        assert_eq!(get(&app, "/healthz").await?.0, StatusCode::OK);
    }
    let login = |name: &str| {
        form(
            "/api/v1/login",
            "",
            format!(r#"{{"email":"{name}","password":"wrong"}}"#),
        )
    };
    assert_eq!(call(&app, login("a")?).await?.0, StatusCode::UNAUTHORIZED);
    // And a lockout of the login does not reach them.
    let mut last = StatusCode::OK;
    for _ in 0..12 {
        last = call(&app, login("locked")?).await?.0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(get(&app, "/readyz").await?, (StatusCode::OK, READY.into()));
    assert_eq!(get(&app, "/healthz").await?.0, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_failing_database_makes_it_not_ready_but_alive() -> anyhow::Result<()> {
    let (app, dir) = quick().await?;
    assert_eq!(get(&app, "/readyz").await?.0, StatusCode::OK);
    app.db.close().await;
    let (code, headers, body) = call(&app, page("/readyz", "")?).await?;
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, not_ready("database"));
    says_nothing_more(&dir, &headers, &body);
    assert_eq!(get(&app, "/healthz").await?.0, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_slow_database_is_not_waited_for() -> anyhow::Result<()> {
    let (app, dir) = quick().await?;
    // The one connection is busy, as in a long write.
    let busy = app.db.acquire().await?;
    let began = Instant::now();
    let (code, body) = get(&app, "/readyz").await?;
    assert_eq!(
        (code, body),
        (StatusCode::SERVICE_UNAVAILABLE, not_ready("database"))
    );
    assert!(began.elapsed() < Duration::from_secs(2));
    // Liveness is untouched by it.
    let began = Instant::now();
    assert_eq!(get(&app, "/healthz").await?.0, StatusCode::OK);
    assert!(began.elapsed() < Duration::from_millis(200));
    drop(busy);
    assert_eq!(get(&app, "/readyz").await?, (StatusCode::OK, READY.into()));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_crowd_of_callers_costs_one_check() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    {
        let ready = &mut Arc::get_mut(&mut app).context("shared")?.metrics.ready;
        ready.ttl = Duration::from_secs(5);
        ready.timeout = Duration::from_millis(400);
    }
    let busy = app.db.acquire().await?;
    let began = Instant::now();
    let calls: Vec<_> = (0..60)
        .map(|_| {
            let app = app.clone();
            tokio::spawn(async move { get(&app, "/readyz").await })
        })
        .collect();
    for call in calls {
        assert_eq!(call.await??.0, StatusCode::SERVICE_UNAVAILABLE);
    }
    // One wait of 0.4 s for all of them, not 60, and one run of the checks.
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "{:?}",
        began.elapsed()
    );
    let ran = app
        .metrics
        .ready
        .probes
        .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(ran, 1, "the checks ran {ran} times for 60 callers");
    drop(busy);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn readiness_is_kept_for_a_second() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    assert_eq!(get(&app, "/readyz").await?.0, StatusCode::OK);
    app.db.close().await;
    // Still the answer of a moment ago.
    assert_eq!(get(&app, "/readyz").await?.0, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(
        get(&app, "/readyz").await?.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_data_directory_that_cannot_be_written_makes_it_not_ready() -> anyhow::Result<()> {
    let (mut app, dir) = quick().await?;
    // Running as root, a read-only directory would still be written to: one that is gone, or
    // is a file, is not.
    let gone = dir.join("gone");
    Arc::get_mut(&mut app).context("shared")?.data_dir = gone.clone();
    let (code, headers, body) = call(&app, page("/readyz", "")?).await?;
    assert_eq!(
        (code, body.as_str()),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            not_ready("data_dir").as_str()
        )
    );
    says_nothing_more(&gone, &headers, &body);
    std::fs::write(&gone, "a file")?;
    assert_eq!(get(&app, "/readyz").await?.1, not_ready("data_dir"));
    assert_eq!(get(&app, "/healthz").await?.0, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_database_behind_its_migrations_is_not_ready() -> anyhow::Result<()> {
    let (app, dir) = quick().await?;
    sqlx::query(
        "DELETE FROM _sqlx_migrations WHERE version = (SELECT MAX(version) FROM _sqlx_migrations)",
    )
    .execute(&app.db)
    .await?;
    let (code, headers, body) = call(&app, page("/readyz", "")?).await?;
    assert_eq!(
        (code, body.as_str()),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            not_ready("migrations").as_str()
        )
    );
    says_nothing_more(&dir, &headers, &body);
    assert_eq!(get(&app, "/healthz").await?.0, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn schema_names_are_snake_case() -> anyhow::Result<()> {
    // Every name the database holds after all migrations: tables, columns, indexes, triggers.
    let (app, dir) = test_app().await?;
    let snake = |name: &str| {
        let word = |w: &str| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        };
        let mut parts = name.split('_');
        parts
            .next()
            .is_some_and(|w| word(w) && w.as_bytes()[0].is_ascii_lowercase())
            && parts.all(word)
    };
    assert!(snake("run_times") && snake("runs_2"));
    assert!(!snake("runTimes") && !snake("run-times") && !snake("_x") && !snake("a__b"));
    // sqlx's own table and SQLite's internal ones are not ours.
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, tbl_name FROM sqlite_master
         WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name NOT LIKE '\\_sqlx%' ESCAPE '\\'",
    )
    .fetch_all(&app.db)
    .await?;
    assert!(objects.len() > 20, "{} objects", objects.len());
    let mut columns = 0;
    for (name, table) in &objects {
        assert!(snake(name), "name {name}");
        let found: Vec<(String,)> = sqlx::query_as("SELECT name FROM pragma_table_info(?)")
            .bind(table)
            .fetch_all(&app.db)
            .await?;
        for (column,) in found {
            assert!(snake(&column), "column {table}.{column}");
            columns += 1;
        }
    }
    assert!(columns > 80, "{columns} columns");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// --- the numbers of the page ---

/// Day 20,000 since the epoch, half an hour after midnight UTC.
const NOW: i64 = 20_000 * 86_400 + 1_800;
const HOUR: i64 = NOW / 3600;

#[test]
fn buckets_cross_a_day_boundary() {
    // 23:59 yesterday and 00:00 today are two hours and two days apart.
    let rows = [
        (HOUR - 1, 0, 2),       // yesterday, 23:xx: two passed
        (HOUR - 1, 1, 1),       // and one failed
        (HOUR, 0, 3),           // today, 00:xx: three passed
        (HOUR, 2, 4),           // and four were cancelled
        (HOUR - 24, 0, 5),      // yesterday at 00:xx: before this day, in the day before
        (HOUR - 23, 1, 7),      // yesterday at 01:xx: the first hour shown
        (HOUR - 48, 0, 9),      // too old for the hours, and for the "before" count
        (HOUR - 24 * 7, 0, 11), // seven days ago: out of the days
    ];
    let s = series(&rows, NOW);
    assert_eq!(s.hourly.len(), 24);
    assert_eq!(s.daily.len(), 7);
    let last = &s.hourly[23];
    assert_eq!(
        (last.t, last.success, last.failure, last.other),
        (HOUR * 3600, 3, 0, 4)
    );
    let before = &s.hourly[22];
    assert_eq!(
        (before.t, before.success, before.failure),
        ((HOUR - 1) * 3600, 2, 1)
    );
    assert_eq!(
        (s.hourly[0].t, s.hourly[0].failure),
        ((HOUR - 23) * 3600, 7)
    );
    // Hours step by an hour, days by a day.
    assert!(s.hourly.windows(2).all(|w| w[1].t - w[0].t == 3600));
    assert!(s.daily.windows(2).all(|w| w[1].t - w[0].t == 86_400));
    assert_eq!(s.daily[6].t, 20_000 * 86_400);
    // Today holds only what finished after midnight. Yesterday the rest of that day.
    let today = &s.daily[6];
    assert_eq!((today.success, today.failure, today.other), (3, 0, 4));
    let yesterday = &s.daily[5];
    assert_eq!(
        (yesterday.success, yesterday.failure, yesterday.other),
        (2 + 5, 1 + 7, 0)
    );
    assert_eq!(s.daily[4].success, 9, "two days back");
    assert_eq!(
        s.daily.iter().map(|d| d.success).sum::<i64>(),
        3 + 2 + 5 + 9
    );
    // The 24 hours before the shown ones, for comparison: yesterday 00:xx.
    assert_eq!(s.before, 5);
}

#[test]
fn an_empty_history_is_a_full_set_of_empty_buckets() {
    let s = series(&[], NOW);
    assert_eq!((s.hourly.len(), s.daily.len(), s.before), (24, 7, 0));
    assert!(
        s.hourly
            .iter()
            .chain(&s.daily)
            .all(|b| b.success + b.failure + b.other == 0)
    );
    assert_eq!(s.hourly[23].t, HOUR * 3600);
    assert_eq!(s.daily[0].t, (20_000 - 6) * 86_400);
}

#[test]
fn percentiles_take_the_nearest_rank() {
    let hundred: Vec<i64> = (1..=100).collect();
    assert_eq!(percentile(&hundred, 50), Some(50));
    assert_eq!(percentile(&hundred, 95), Some(95));
    assert_eq!(percentile(&hundred, 100), Some(100));
    assert_eq!(percentile(&[7], 50), Some(7));
    assert_eq!(percentile(&[7], 95), Some(7));
    assert_eq!(percentile(&[1, 2], 50), Some(1));
    assert_eq!(percentile(&[1, 2], 95), Some(2));
    assert_eq!(percentile(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10], 95), Some(10));
    assert_eq!(percentile(&[], 50), None);
}

async fn stats(app: &App, cookie: &str) -> anyhow::Result<(StatusCode, Value)> {
    let (code, _, body) = call(app, page("/api/v1/health/stats", cookie)?).await?;
    Ok((code, serde_json::from_str(&body).unwrap_or(Value::Null)))
}

#[tokio::test]
async fn the_stats_of_a_new_installation_are_empty_but_complete() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (code, s) = stats(&app, &admin).await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(s["runs"]["hourly"].as_array().map(Vec::len), Some(24));
    assert_eq!(s["runs"]["daily"].as_array().map(Vec::len), Some(7));
    assert_eq!(s["runs"]["day"]["success"], 0);
    assert_eq!(s["runs"]["day"]["p50_secs"], Value::Null);
    assert_eq!(s["runs"]["week"]["p95_secs"], Value::Null);
    assert_eq!(s["queue"]["queued"], 0);
    assert_eq!(s["queue"]["oldest_wait_secs"], Value::Null);
    assert_eq!(s["runners"]["listed"], serde_json::json!([]));
    assert_eq!(s["forges"][0]["connected"], false);
    assert_eq!(s["ready"]["failing"], Value::Null);
    assert_eq!(s["server"]["version"], env!("CARGO_PKG_VERSION"));
    let on_disk = s["server"]["db_bytes"]
        .as_u64()
        .zip(s["server"]["wal_bytes"].as_u64());
    assert!(on_disk.is_some_and(|(db, wal)| db + wal > 0));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

async fn finished(app: &App, state: &str, ago: i64, took: Option<i64>) -> anyhow::Result<()> {
    let at = now() - ago;
    sqlx::query(
        "INSERT INTO runs (project_id, number, state, created_at, started_at, finished_at)
         VALUES (1, (SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = 1), ?, ?, ?, ?)",
    )
    .bind(state)
    .bind(at - 100)
    .bind(took.map(|t| at - t))
    .bind(at)
    .execute(&app.db)
    .await?;
    Ok(())
}

#[tokio::test]
async fn the_stats_count_what_finished_and_how_long_it_took() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    fixtures::project_with_id(&app.db, 1, "p", "https://h/r", "", "").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    // Five minutes ago: passed in 10 s, 20 s, 30 s, 40 s and 300 s. Failed in 60 s. Cancelled
    // before it started. Lost.
    for took in [10, 20, 30, 40, 300] {
        finished(&app, "success", 300, Some(took)).await?;
    }
    finished(&app, "failure", 300, Some(60)).await?;
    finished(&app, "cancelled", 300, None).await?;
    finished(&app, "lost", 300, Some(5000)).await?;
    // Three days ago: two passed in 100 s and 200 s.
    finished(&app, "success", 3 * 86_400, Some(100)).await?;
    finished(&app, "success", 3 * 86_400, Some(200)).await?;
    // Twenty days ago, and still running: neither counts.
    finished(&app, "success", 20 * 86_400, Some(1)).await?;
    sqlx::query(
        "INSERT INTO runs (project_id, number, state, created_at, started_at)
         VALUES (1, (SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = 1), 'running', ?, ?)",
    )
    .bind(now())
    .bind(now())
    .execute(&app.db)
    .await?;
    let (code, s) = stats(&app, &admin).await?;
    assert_eq!(code, StatusCode::OK);
    let day = &s["runs"]["day"];
    // `lost` counts as failed, `cancelled` as other.
    let counts = ["success", "failure", "other"].map(|k| day[k].as_i64());
    assert_eq!(counts, [Some(5), Some(2), Some(1)]);
    // Durations of the runs that passed, failed or timed out: 10 20 30 40 60 300.
    assert_eq!(
        (day["p50_secs"].as_i64(), day["p95_secs"].as_i64()),
        (Some(30), Some(300))
    );
    let week = &s["runs"]["week"];
    assert_eq!(week["success"], 7);
    // 10 20 30 40 60 100 200 300: the median is the fourth, the 95th percentile the eighth.
    assert_eq!(
        (week["p50_secs"].as_i64(), week["p95_secs"].as_i64()),
        (Some(40), Some(300))
    );
    // This hour holds all of the first group, unless the test straddles an hour.
    let hourly = s["runs"]["hourly"].as_array().context("hourly")?;
    let total: i64 = hourly
        .iter()
        .map(|b| b["success"].as_i64().unwrap_or(0))
        .sum();
    assert_eq!(total, 5);
    assert_eq!(s["queue"]["running"], 1);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn runners_are_listed_with_the_state_the_metrics_count() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let time = now();
    for (name, protocol, seen, paused, revoked) in [
        ("online", i64::from(crate::protocol::VERSION), time, 0, 0),
        ("paused", i64::from(crate::protocol::VERSION), time, 1, 0),
        (
            "offline",
            i64::from(crate::protocol::VERSION),
            time - 1000,
            0,
            0,
        ),
        ("outdated", 1, time, 0, 0),
        ("revoked", i64::from(crate::protocol::VERSION), time, 0, 1),
        ("never", i64::from(crate::protocol::VERSION), 0, 0, 0),
    ] {
        let id = fixtures::runner(&app.db, name, "linux,x86", 3, name).await?;
        sqlx::query(
            "UPDATE runners SET protocol_version = ?, last_seen_at = ?, paused = ?, revoked = ?
             WHERE id = ?",
        )
        .bind(protocol)
        .bind(seen)
        .bind(paused)
        .bind(revoked)
        .bind(id)
        .execute(&app.db)
        .await?;
    }
    let (_, s) = stats(&app, &admin).await?;
    let listed = s["runners"]["listed"].as_array().context("listed")?;
    // Revoked ones are counted, not listed.
    assert_eq!(listed.len(), 5);
    for row in listed {
        let name = row["name"].as_str().context("name")?;
        let state = if name == "never" { "offline" } else { name };
        assert_eq!(row["state"], state, "{name}");
        assert_eq!(row["labels"], "linux,x86");
    }
    assert_eq!(listed[4]["seen_secs_ago"], Value::Null);
    let r = &s["runners"];
    let counts = ["online", "paused", "offline", "outdated", "revoked"].map(|k| r[k].as_i64());
    assert_eq!(counts, [Some(1), Some(1), Some(2), Some(1), Some(1)]);
    assert_eq!(
        r["capacity"], 3,
        "only the online runner that is not paused"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn only_an_admin_reads_the_stats() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    fixtures::project_with_id(&app.db, 1, "p", "https://h/r", "", "").await?;
    let (viewer, cookie) = user(&app, "viewer", false).await?;
    member(&app, viewer, 1, "viewer").await?;
    assert_eq!(stats(&app, &cookie).await?.0, StatusCode::FORBIDDEN);
    assert_eq!(stats(&app, "").await?.0, StatusCode::UNAUTHORIZED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn any_number_of_open_pages_cost_one_set_of_queries() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    Arc::get_mut(&mut app).context("shared")?.metrics.ttl = Duration::from_millis(400);
    let (_, admin) = user(&app, "admin", true).await?;
    let reads = || {
        app.metrics
            .collections
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    // Twenty tabs asking together, as a busy morning would.
    let tabs: Vec<_> = (0..20)
        .map(|_| {
            let (app, admin) = (app.clone(), admin.clone());
            tokio::spawn(async move { stats(&app, &admin).await })
        })
        .collect();
    let mut pages = Vec::new();
    for tab in tabs {
        let (code, page) = tab.await??;
        assert_eq!(code, StatusCode::OK);
        pages.push(page);
    }
    assert_eq!(reads(), 1);
    assert!(
        pages.iter().all(|p| p == &pages[0]),
        "the same page for all"
    );
    // After the window, the next one reads again.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(stats(&app, &admin).await?.0, StatusCode::OK);
    assert_eq!(reads(), 2);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_busy_database_ends_a_stats_call_and_is_not_cached() -> anyhow::Result<()> {
    use axum::response::IntoResponse;
    let (mut app, dir) = test_app().await?;
    Arc::get_mut(&mut app).context("shared")?.metrics.timeout = Duration::from_millis(300);
    let (_, admin) = user(&app, "admin", true).await?;
    // The handler itself: the gate in front of it needs the database too.
    let busy = app.db.acquire().await?;
    let began = Instant::now();
    let answer = match super::health::stats(axum::extract::State(app.clone())).await {
        Ok(page) => page,
        Err(refusal) => refusal.into_response(),
    };
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(answer.into_body(), 1024).await?;
    assert_eq!(
        &body[..],
        br#"{"error":{"code":"error","message":"the database is busy, try again"}}"#
    );
    assert!(began.elapsed() < Duration::from_secs(3));
    // A refusal is not kept.
    drop(busy);
    assert_eq!(stats(&app, &admin).await?.0, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
