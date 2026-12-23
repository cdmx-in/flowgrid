//! Delivery: what is shipped, to which index, and what happens when the cluster is not well.
//! A fake OpenSearch on loopback stands in for the cluster, see `fake_os`.

use super::Tuning;
use super::client::Kind;
use super::config::{AuthKind, Kinds, Rotation, Settings, index_name, rfc3339};
use super::deliver::{self, Loop, Pass};
use super::fake_os::{Effect, Fake};
use crate::server::db::Access;
use crate::server::db::shipping::{self, SecretChange};
use crate::server::tests::test_app;
use crate::server::{App, auth, now, router};
use axum::body::Body;
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tower::ServiceExt;

pub(super) struct H {
    pub app: App,
    pub dir: PathBuf,
    pub fake: Fake,
    pub cookie: String,
}

impl Drop for H {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) fn fast() -> Tuning {
    Tuning {
        request_timeout: Duration::from_secs(3),
        connect_timeout: Duration::from_secs(1),
        backoff_base: Duration::from_millis(20),
        backoff_cap: Duration::from_millis(80),
        max_response: 1 << 20,
        find_for: Duration::from_secs(2),
        idle: Some(Duration::from_millis(20)),
        lag_ttl: Duration::ZERO,
    }
}

pub(super) async fn admin(app: &App) -> String {
    sqlx::query(
        "INSERT OR IGNORE INTO users (email, password_hash, is_admin) VALUES ('admin', '', 1)",
    )
    .execute(&app.db)
    .await
    .unwrap();
    let id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin'")
        .fetch_one(&app.db)
        .await
        .unwrap();
    let token = auth::random_token("fgs").unwrap();
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(auth::hash_token(&token))
        .bind(id)
        .bind(now() + 3600)
        .execute(&app.db)
        .await
        .unwrap();
    format!("flowgrid_session={token}")
}

pub(super) async fn harness() -> H {
    let (app, dir) = test_app().await.unwrap();
    app.shipping.set_tuning(fast());
    let fake = Fake::start().await;
    let cookie = admin(&app).await;
    // A new database makes up its own instance name. The tests want the same one every time.
    sqlx::query("UPDATE log_shipping_destinations SET instance_name = 'flowgrid'")
        .execute(&app.db)
        .await
        .unwrap();
    H {
        app,
        dir,
        fake,
        cookie,
    }
}

pub(super) async fn configure(h: &H, change: impl FnOnce(&mut Settings)) {
    let access = Access::system();
    let mut s = shipping::load(&h.app.store, &access).await.unwrap();
    s.url = h.fake.url.clone();
    change(&mut s);
    shipping::save(&h.app.store, &access, &s, SecretChange::Keep, now())
        .await
        .unwrap();
}

pub(super) const ALL: Kinds = Kinds {
    step_logs: true,
    audit_events: true,
    run_events: true,
};

/// Turns shipping on the way the route does: streams seeded, then the switch.
pub(super) async fn turn_on(h: &H, existing: bool) {
    configure(h, |s| {
        s.kinds = ALL;
        s.ship_existing = existing;
    })
    .await;
    let access = Access::system();
    shipping::seed(&h.app.store, &access, existing)
        .await
        .unwrap();
    shipping::set_switch(&h.app.store, &access, true, false, now())
        .await
        .unwrap();
}

pub(super) async fn project(app: &App) -> i64 {
    crate::server::fixtures::project(&app.db, "billing-api", "https://example.com/r", "", "")
        .await
        .unwrap()
}

/// The event the server writes of a run (`audit::events`), at `at`. The run events of the shipper
/// are these, so a test that makes a run by hand makes them too.
async fn event_at(app: &App, run: i64, action: &str, at: i64) {
    sqlx::query(
        "INSERT INTO events (created_at, last_occurred_at, action, category, actor_kind,
                             target_kind, target_id, target_name, project_id, project_name)
         SELECT ?1, ?1, ?2, 'runs', 'system', 'run', r.id, '#' || r.number, p.id, p.name
         FROM runs r JOIN projects p ON p.id = r.project_id WHERE r.id = ?3",
    )
    .bind(at)
    .bind(action)
    .bind(run)
    .execute(&app.db)
    .await
    .unwrap();
}

/// The event of a run that has come to `state`. None for a run that is only waiting.
fn action_of(state: &str) -> Option<&'static str> {
    Some(match state {
        "running" => "run.started",
        "success" => "run.succeeded",
        "failure" => "run.failed",
        "timed_out" => "run.timed_out",
        "cancelled" => "run.cancelled",
        "lost" => "run.lost",
        "skipped" => "run.skipped",
        _ => return None,
    })
}

pub(super) async fn run(
    app: &App,
    project: i64,
    created_at: i64,
    state: &str,
    steps: usize,
) -> i64 {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO runs (project_id, state, created_at, number, branch, sha)
         VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = ?1),
                 'main', 'abc123') RETURNING id",
    )
    .bind(project)
    .bind(state)
    .bind(created_at)
    .fetch_one(&app.db)
    .await
    .unwrap();
    for idx in 0..steps {
        sqlx::query(
            "INSERT INTO steps (run_id, step_index, name, state) VALUES (?, ?, ?, 'running')",
        )
        .bind(id)
        .bind(idx as i64)
        .bind(if idx == 0 {
            "checkout".to_owned()
        } else {
            format!("step {idx}")
        })
        .execute(&app.db)
        .await
        .unwrap();
    }
    // As the server makes a run: created, and for one that is made over, ended in the same breath.
    event_at(app, id, "run.created", created_at).await;
    if let Some(action) = action_of(state)
        && state != "running"
    {
        sqlx::query("UPDATE runs SET finished_at = created_at WHERE id = ?")
            .bind(id)
            .execute(&app.db)
            .await
            .unwrap();
        event_at(app, id, action, created_at).await;
    }
    id
}

pub(super) async fn set_state(app: &App, run: i64, state: &str) {
    let time = now();
    sqlx::query(
        "UPDATE runs SET state = ?1,
           started_at = CASE WHEN ?1 = 'running' THEN ?2 ELSE started_at END,
           finished_at = CASE WHEN ?1 IN ('success', 'failure', 'timed_out', 'cancelled', 'lost',
                                          'skipped') THEN ?2 ELSE finished_at END
         WHERE id = ?3",
    )
    .bind(state)
    .bind(time)
    .bind(run)
    .execute(&app.db)
    .await
    .unwrap();
    if let Some(action) = action_of(state) {
        event_at(app, run, action, time).await;
    }
}

pub(super) fn log(app: &App, run: i64, idx: i64, content: &[u8]) {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(app.data_dir.join(format!("logs/{run}-{idx}.log")))
        .unwrap()
        .write_all(content)
        .unwrap();
}

pub(super) async fn audit_at(app: &App, at: i64, action: &str) -> i64 {
    let id = sqlx::query_scalar(
        "INSERT INTO audit_entries (created_at, actor_kind, actor_id, actor_name, action, category, project_id, note)
         VALUES (?, 'user', 1, 'alice', ?, 'system', 1, 'detail') RETURNING id",
    )
    .bind(at)
    .bind(action)
    .fetch_one(&app.db)
    .await
    .unwrap();
    // The next entry the server writes takes the chain's head + 1, so the head moves too.
    sqlx::query("UPDATE audit_chain SET head_id = ? WHERE id = 1")
        .bind(id)
        .execute(&app.db)
        .await
        .unwrap();
    id
}

/// Runs passes until one has nothing to do.
pub(super) async fn drain(app: &App) {
    let mut state = Loop::default();
    for _ in 0..200 {
        match deliver::cycle(app, &mut state).await {
            Pass::Idle => return,
            Pass::Busy => {}
            Pass::Failed => panic!("the pass failed: {:?}", app.shipping.stats().last_error),
        }
    }
    panic!("the shipper never went idle");
}

pub(super) fn of_type(fake: &Fake, kind: &str) -> Vec<(String, String, Value)> {
    fake.docs()
        .into_iter()
        .filter(|(_, _, d)| d["event_type"] == kind)
        .collect()
}

pub(super) fn lines(n: usize) -> Vec<u8> {
    (0..n)
        .flat_map(|i| format!("line {i}\n").into_bytes())
        .collect()
}

pub(super) async fn offsets(app: &App) -> Vec<(i64, i64, i64, i64)> {
    sqlx::query_as(
        "SELECT run_id, step_index, shipped_offset, is_done FROM log_shipping_step_offsets
         ORDER BY run_id, step_index",
    )
    .fetch_all(&app.db)
    .await
    .unwrap()
}

pub(super) const MOMENT: i64 = 1_767_225_599; // 2025-12-31 23:59:59 UTC

#[tokio::test]
async fn all_three_kinds_arrive_with_their_fields() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, MOMENT, "queued", 3).await;
    turn_on(&h, true).await;
    log(&h.app, r, 1, b"first\nsecond\n");
    log(&h.app, r, 2, b"third\r\nlast, with no newline");
    set_state(&h.app, r, "running").await;
    set_state(&h.app, r, "success").await;
    let a = audit_at(&h.app, MOMENT, "project_added").await;
    drain(&h.app).await;

    let steps = of_type(&h.fake, "step_log");
    let mut got: Vec<_> = steps
        .iter()
        .map(|(i, id, d)| {
            (
                i.as_str(),
                id.as_str(),
                d["step_index"].as_i64().unwrap(),
                d["line_offset"].as_i64().unwrap(),
                d["line"].as_str().unwrap(),
            )
        })
        .collect();
    got.sort();
    let index = "flowgrid-2025.12.31";
    assert_eq!(
        got,
        [
            (index, "flowgrid-1-1-0", 1, 0, "first"),
            (index, "flowgrid-1-1-6", 1, 6, "second"),
            (index, "flowgrid-1-2-0", 2, 0, "third"),
            (index, "flowgrid-1-2-7", 2, 7, "last, with no newline"),
        ]
    );
    let doc = &steps[0].2;
    assert_eq!(
        (doc["run_id"].as_i64(), doc["run_number"].as_i64()),
        (Some(r), Some(1))
    );
    assert_eq!(
        (doc["project_name"].as_str(), doc["step_name"].is_string()),
        (Some("billing-api"), true)
    );
    assert_eq!(
        (doc["instance"].as_str(), doc["project_id"].as_i64()),
        (Some("flowgrid"), Some(p))
    );
    // The run's own time, so that the same line is the same document whenever it is read, and the
    // time it was read apart, in `read_at`.
    assert_eq!(doc["@timestamp"], rfc3339(MOMENT * 1000));
    assert!(doc["read_at"].as_str().unwrap().ends_with('Z'));

    let audit = of_type(&h.fake, "audit");
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].1, format!("flowgrid-audit-{a}"));
    assert_eq!(audit[0].0, index);
    let d = &audit[0].2;
    assert_eq!(
        (
            d["actor"].as_str(),
            d["action"].as_str(),
            d["project_id"].as_i64()
        ),
        (Some("alice"), Some("project_added"), Some(1))
    );
    assert_eq!(d["@timestamp"], rfc3339(MOMENT * 1000));

    // The run events are the run events of the event log, by its ids.
    let rows: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT id, action, created_at FROM events WHERE target_kind = 'run' ORDER BY id",
    )
    .fetch_all(&h.app.db)
    .await
    .unwrap();
    assert_eq!(
        rows.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
        ["run.created", "run.started", "run.succeeded"]
    );
    let events = of_type(&h.fake, "run_event");
    assert_eq!(events.len(), 3);
    for ((id, action, at), event) in rows.iter().zip(["created", "started", "finished"]) {
        let (index, _, d) = events
            .iter()
            .find(|(_, i, _)| *i == format!("flowgrid-run-{id}"))
            .unwrap();
        assert_eq!(d["event"], event, "{action}");
        assert_eq!(*index, index_name("flowgrid", Rotation::Daily, *at));
        assert_eq!(d["@timestamp"], rfc3339(at * 1000));
        assert_eq!(
            (
                d["run_id"].as_i64(),
                d["branch"].as_str(),
                d["commit_sha"].as_str()
            ),
            (Some(r), Some("main"), Some("abc123"))
        );
    }
    let finished = events
        .iter()
        .find(|(_, _, d)| d["event"] == "finished")
        .unwrap();
    assert_eq!(finished.2["state"], "success");
    assert!(finished.2["duration_seconds"].as_i64().unwrap() >= 0);
    let s = shipping::load(&h.app.store, &Access::system())
        .await
        .unwrap();
    assert_eq!(s.documents_shipped, 8);
    assert!(s.last_success_at.is_some());
}

#[tokio::test]
async fn nothing_is_read_or_sent_while_shipping_is_off_paused_or_empty() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(5));
    audit_at(&h.app, now(), "x").await;
    // Configured, not on.
    configure(&h, |s| s.kinds = ALL).await;
    drain(&h.app).await;
    // On and paused.
    turn_on(&h, true).await;
    configure(&h, |s| s.paused = true).await;
    shipping::set_switch(&h.app.store, &Access::system(), true, true, now())
        .await
        .unwrap();
    drain(&h.app).await;
    // On, nothing chosen.
    shipping::set_switch(&h.app.store, &Access::system(), true, false, now())
        .await
        .unwrap();
    configure(&h, |s| s.kinds = Kinds::default()).await;
    drain(&h.app).await;
    assert_eq!(h.fake.all_requests(), 0);
    assert!(offsets(&h.app).await.is_empty());
}

#[tokio::test]
async fn a_forced_retry_creates_no_duplicates() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(600));
    turn_on(&h, true).await;
    // The first batch is stored three times and the answer is lost each time.
    h.fake.inject("/_bulk", 3, Effect::ApplyThenStatus(503));
    drain(&h.app).await;
    assert_eq!(of_type(&h.fake, "step_log").len(), 600);
    assert!(h.fake.requests("POST", "/_bulk").len() >= 5);
    let s = shipping::load(&h.app.store, &Access::system())
        .await
        .unwrap();
    assert_eq!(s.documents_shipped, 600 + 1); // the lines, and the run event of its creation
}

#[tokio::test]
async fn a_restart_in_the_middle_of_a_batch_loses_nothing_and_duplicates_nothing() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(900));
    turn_on(&h, true).await;
    // The cluster stores the first batch and never answers: the server is killed meanwhile.
    h.fake
        .inject("/_bulk", 1, Effect::ApplyThenDelay(Duration::from_secs(30)));
    let app = h.app.clone();
    let task = tokio::spawn(async move { drain(&app).await });
    let started = Instant::now();
    while h.fake.doc_count() == 0 && started.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    task.abort();
    let _ = task.await;
    let before = h.fake.doc_count();
    assert!(before > 0);
    assert!(
        offsets(&h.app).await.is_empty(),
        "a checkpoint moved before the batch was answered"
    );
    h.fake.clear_injections();
    drain(&h.app).await;
    assert_eq!(of_type(&h.fake, "step_log").len(), 900);
    let length = std::fs::metadata(h.app.data_dir.join(format!("logs/{r}-1.log")))
        .unwrap()
        .len();
    assert_eq!(offsets(&h.app).await, [(r, 1, length as i64, 0)]);
}

#[tokio::test]
async fn it_resumes_from_its_checkpoints_while_the_cluster_goes_down_up_and_down() {
    let h = harness().await;
    let p = project(&h.app).await;
    turn_on(&h, true).await;
    let mut expected = 0;
    for round in 0..3 {
        let r = run(&h.app, p, now(), "running", 2).await;
        log(&h.app, r, 1, &lines(40 + round));
        audit_at(&h.app, now(), "round").await;
        expected += 40 + round + 1; // lines and an audit row
        // Down: it keeps trying, and moves nothing.
        h.fake.inject("/_bulk", usize::MAX, Effect::Status(503));
        let down = tokio::time::timeout(Duration::from_millis(300), drain(&h.app)).await;
        assert!(down.is_err(), "it gave up");
        h.fake.clear_injections();
        // Up, but only for this round's work: what was sent is exactly what was written.
        if round < 2 {
            drain(&h.app).await;
        }
    }
    drain(&h.app).await;
    assert_eq!(
        of_type(&h.fake, "step_log").len() + of_type(&h.fake, "audit").len(),
        expected
    );
    // Each document once: the fake keys documents by `_id`, so a duplicate would have been a 409.
    let ids: std::collections::BTreeSet<_> = h.fake.docs().into_iter().map(|d| d.1).collect();
    assert_eq!(ids.len(), h.fake.doc_count());
}

#[tokio::test]
async fn a_429_is_met_with_growing_pauses_and_the_stream_goes_on() {
    let h = harness().await;
    let mut tuning = fast();
    tuning.backoff_base = Duration::from_millis(50);
    tuning.backoff_cap = Duration::from_millis(400);
    h.app.shipping.set_tuning(tuning);
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(5));
    turn_on(&h, true).await;
    h.fake.inject("/_bulk", 5, Effect::Status(429));
    drain(&h.app).await;
    let times: Vec<_> = h
        .fake
        .requests("POST", "/_bulk")
        .iter()
        .map(|r| r.at)
        .collect();
    // The run event first: five refusals and then the answer. The lines come after.
    assert_eq!(times.len(), 7);
    // Half the nominal pause is the least it can be: 25, 50, 100, 200 ms, then the cap holds.
    for (i, floor) in [25u64, 50, 100, 200, 200].into_iter().enumerate() {
        let gap = times[i + 1] - times[i];
        assert!(
            gap >= Duration::from_millis(floor - 5),
            "pause {i} was {gap:?}"
        );
        assert!(
            gap < Duration::from_millis(400 + 300),
            "pause {i} was {gap:?}"
        );
    }
    assert_eq!(of_type(&h.fake, "step_log").len(), 5);
    assert!(h.app.shipping.stats().last_error.is_none());
}

#[tokio::test]
async fn a_server_error_and_a_credential_error_are_reported_without_detail() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(3));
    turn_on(&h, true).await;
    h.fake
        .with(|s| s.basic = Some(("writer".into(), "right".into())));
    let app = h.app.clone();
    let task = tokio::spawn(async move { drain(&app).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let error = h.app.shipping.stats().last_error.unwrap();
    assert_eq!(error.kind, Kind::Unauthorized);
    assert_eq!(h.fake.doc_count(), 0);
    task.abort();
}

#[tokio::test]
async fn basic_and_api_key_sign_in_work_from_the_stored_secret() {
    for (kind, set) in [(AuthKind::Basic, true), (AuthKind::ApiKey, false)] {
        let h = harness().await;
        let p = project(&h.app).await;
        let r = run(&h.app, p, now(), "running", 2).await;
        log(&h.app, r, 1, &lines(3));
        let secret = if set { "pa55word-xyz" } else { "key-abc-123" };
        configure(&h, |s| {
            s.auth_kind = kind;
            s.username = "writer".into();
        })
        .await;
        let sealed = h
            .app
            .key
            .seal(super::SECRET_PURPOSE, secret.as_bytes())
            .unwrap();
        let access = Access::system();
        let s = shipping::load(&h.app.store, &access).await.unwrap();
        shipping::save(
            &h.app.store,
            &access,
            &s,
            SecretChange::Set {
                sealed,
                hint: "23".into(),
            },
            now(),
        )
        .await
        .unwrap();
        turn_on(&h, true).await;
        h.fake.with(|s| {
            if set {
                s.basic = Some(("writer".into(), secret.into()));
            } else {
                s.api_key = Some(secret.into());
            }
        });
        drain(&h.app).await;
        assert_eq!(of_type(&h.fake, "step_log").len(), 3, "{kind:?}");
    }
}

#[tokio::test]
async fn a_document_the_cluster_refuses_for_good_is_skipped_and_counted() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(
        &h.app,
        r,
        1,
        b"fine\nPOISON secret-build-output\nalso fine\n",
    );
    turn_on(&h, true).await;
    h.fake.with(|s| {
        s.reject = Some(std::sync::Arc::new(|doc: &Value| {
            doc["line"]
                .as_str()
                .is_some_and(|l| l.contains("POISON"))
                .then_some((400, "mapper_parsing_exception"))
        }));
    });
    let (sink, _guard) = capture();
    drain(&h.app).await;
    let lines: Vec<_> = of_type(&h.fake, "step_log")
        .iter()
        .map(|d| d.2["line"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(lines.len(), 2);
    assert!(lines.contains(&"fine".to_owned()) && lines.contains(&"also fine".to_owned()));
    let s = shipping::load(&h.app.store, &Access::system())
        .await
        .unwrap();
    assert_eq!(s.documents_skipped, 1);
    // One request: the poisoned document did not hold the stream up.
    assert_eq!(h.fake.requests("POST", "/_bulk").len(), 2); // the run event, then the lines
    let stats = h.app.shipping.stats();
    assert_eq!(stats.skipped_since_start, 1);
    assert_eq!(
        stats.last_skip.as_deref(),
        Some("HTTP 400 mapper_parsing_exception")
    );
    assert!(offsets(&h.app).await[0].2 > 0);
    let logged = sink.text();
    assert!(logged.contains("document skipped"), "{logged}");
    assert!(
        !logged.contains("secret-build-output"),
        "a log line reached the server log"
    );
}

#[tokio::test]
async fn only_the_items_that_failed_are_sent_again() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(10));
    turn_on(&h, true).await;
    // Documents 3 and 7 are turned away once, as a busy node does.
    h.fake.with(|s| {
        for offset in [
            ("line 0\nline 1\nline 2\n").len(),
            "line 0\nline 1\nline 2\nline 3\nline 4\nline 5\nline 6\n".len(),
        ] {
            s.fail_once.insert(
                format!("flowgrid-{r}-1-{offset}"),
                (429, "es_rejected_execution_exception"),
            );
        }
    });
    drain(&h.app).await;
    assert_eq!(of_type(&h.fake, "step_log").len(), 10);
    let sent: Vec<usize> = h
        .fake
        .requests("POST", "/_bulk")
        .iter()
        .map(|r| r.body.iter().filter(|b| **b == b'\n').count() / 2)
        .collect();
    // The run event, the ten lines, and then the two that were turned away.
    assert_eq!(sent, [1, 10, 2]);
    assert_eq!(h.app.shipping.stats().retried, 2);
}

#[tokio::test]
async fn memory_stays_bounded_with_a_200_mb_log_and_a_dead_destination() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    let path = h.app.data_dir.join(format!("logs/{r}-1.log"));
    let mut file = std::fs::File::create(&path).unwrap();
    let chunk = [vec![b'x'; 99], vec![b'\n']].concat().repeat(10_000);
    for _ in 0..200 {
        file.write_all(&chunk).unwrap(); // 1 MB each
    }
    drop(file);
    assert!(std::fs::metadata(&path).unwrap().len() >= 200_000_000);
    turn_on(&h, true).await;
    configure(&h, |s| {
        s.kinds = Kinds {
            step_logs: true,
            ..Kinds::default()
        };
        s.batch_bytes = 1 << 20;
        s.batch_documents = 5000;
    })
    .await;
    h.fake.inject("/_bulk", usize::MAX, Effect::Status(503));
    let stuck = tokio::time::timeout(Duration::from_secs(2), drain(&h.app)).await;
    assert!(stuck.is_err());
    let stats = h.app.shipping.stats();
    // One batch of about a megabyte, and not a byte of the other 199.
    assert!(stats.buffered_peak > 100_000, "{}", stats.buffered_peak);
    assert!(
        stats.buffered_peak <= (1 << 20) + 64 * 1024,
        "{}",
        stats.buffered_peak
    );
    assert!(offsets(&h.app).await.is_empty());
    assert!(
        h.fake.requests("POST", "/_bulk").len() > 1,
        "it did not keep trying"
    );
}

#[tokio::test]
async fn a_multi_megabyte_line_is_cut_and_marked_and_the_next_line_is_intact() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    let mut content = vec![b'y'; 3 * 1024 * 1024];
    content.extend(b"\nafter\n");
    log(&h.app, r, 1, &content);
    turn_on(&h, true).await;
    drain(&h.app).await;
    let docs = of_type(&h.fake, "step_log");
    assert_eq!(docs.len(), 2);
    let big = docs.iter().find(|d| d.2["truncated"] == true).unwrap();
    let text = big.2["line"].as_str().unwrap();
    assert!(
        text.len() < super::config::LINE_MAX + 100 && text.contains("[line truncated"),
        "{}",
        text.len()
    );
    let next = docs.iter().find(|d| d.2["line"] == "after").unwrap();
    assert_eq!(next.2["line_offset"], 3 * 1024 * 1024 + 1);
}

#[tokio::test]
async fn invalid_utf8_nul_and_things_that_look_like_json_stay_in_their_line() {
    let h = harness().await;
    let p = project(&h.app).await;
    let created = now();
    let r = run(&h.app, p, created, "running", 2).await;
    let evil = r#"{"delete":{"_index":"victim","_id":"1"}}"#;
    let mut content = b"bad \xff\xfe bytes\nnul\0inside\n".to_vec();
    content.extend(
        format!("{evil}\n\"}}\n{{\"create\":{{\"_index\":\"x2\"}}}}\nsep \u{2028} here\n")
            .as_bytes(),
    );
    log(&h.app, r, 1, &content);
    turn_on(&h, true).await;
    drain(&h.app).await;
    let mut got: Vec<String> = of_type(&h.fake, "step_log")
        .iter()
        .map(|d| d.2["line"].as_str().unwrap().to_owned())
        .collect();
    got.sort();
    let mut want = vec![
        "bad \u{fffd}\u{fffd} bytes".to_owned(),
        "nulinside".to_owned(),
        evil.to_owned(),
        "\"}".to_owned(),
        "{\"create\":{\"_index\":\"x2\"}}".to_owned(),
        "sep \u{2028} here".to_owned(),
    ];
    want.sort();
    assert_eq!(got, want);
    // No index but the one that was meant.
    let indices: Vec<String> = h.fake.with(|s| s.indices.keys().cloned().collect());
    assert_eq!(indices, [index_name("flowgrid", Rotation::Daily, created)]);
}

#[tokio::test]
async fn gzip_bodies_are_sent_when_asked_for() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(50));
    turn_on(&h, true).await;
    configure(&h, |s| s.gzip = true).await;
    drain(&h.app).await;
    assert_eq!(of_type(&h.fake, "step_log").len(), 50);
    assert!(
        h.fake
            .requests("POST", "/_bulk")
            .iter()
            .all(|r| r.content_encoding.as_deref() == Some("gzip"))
    );
}

#[tokio::test]
async fn only_what_comes_after_is_shipped_unless_history_is_asked_for() {
    for existing in [false, true] {
        let h = harness().await;
        let p = project(&h.app).await;
        let old = run(&h.app, p, now() - 1000, "success", 2).await;
        log(&h.app, old, 1, b"old line\n");
        let live = run(&h.app, p, now() - 10, "running", 2).await;
        log(
            &h.app,
            live,
            1,
            b"live line, written before it was turned on\n",
        );
        audit_at(&h.app, now() - 50, "old_action").await;
        turn_on(&h, existing).await;
        drain(&h.app).await;
        let lines: Vec<String> = of_type(&h.fake, "step_log")
            .iter()
            .map(|d| d.2["line"].as_str().unwrap().to_owned())
            .collect();
        // A run still going is shipped from its first line.
        assert!(
            lines.contains(&"live line, written before it was turned on".to_owned()),
            "{existing}"
        );
        assert_eq!(lines.contains(&"old line".to_owned()), existing);
        assert_eq!(of_type(&h.fake, "audit").len(), usize::from(existing));
        // And what comes next, either way.
        log(&h.app, live, 1, b"new line\n");
        audit_at(&h.app, now(), "new_action").await;
        drain(&h.app).await;
        assert!(
            of_type(&h.fake, "step_log")
                .iter()
                .any(|d| d.2["line"] == "new line")
        );
        assert!(
            of_type(&h.fake, "audit")
                .iter()
                .any(|d| d.2["action"] == "new_action")
        );
    }
}

#[tokio::test]
async fn a_finished_step_is_marked_done_once_its_log_is_read_and_settled() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 3).await;
    log(&h.app, r, 1, b"a\n");
    turn_on(&h, true).await;
    set_state(&h.app, r, "success").await;
    drain(&h.app).await;
    // Just ended: still looked at, in case a last chunk arrives.
    assert!(offsets(&h.app).await.iter().all(|o| o.3 == 0));
    assert!(
        shipping::load(&h.app.store, &Access::system())
            .await
            .unwrap()
            .first_run_id
            <= r
    );
    sqlx::query("UPDATE runs SET finished_at = finished_at - 100")
        .execute(&h.app.db)
        .await
        .unwrap();
    drain(&h.app).await;
    // Done, a step that never had a log too, and so the watermark has passed the run and the
    // offsets below it are forgotten: the table does not grow with every step ever run.
    assert!(offsets(&h.app).await.is_empty());
    assert!(
        shipping::load(&h.app.store, &Access::system())
            .await
            .unwrap()
            .first_run_id
            > r
    );
    let requests = h.fake.requests("POST", "/_bulk").len();
    drain(&h.app).await;
    assert_eq!(h.fake.requests("POST", "/_bulk").len(), requests);
}

#[tokio::test]
async fn resetting_the_checkpoints_ships_everything_again_into_the_same_ids() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(7));
    turn_on(&h, true).await;
    drain(&h.app).await;
    let first = h.fake.doc_count();
    let sent = |h: &H| -> usize {
        h.fake
            .requests("POST", "/_bulk")
            .iter()
            .map(|r| r.body.iter().filter(|b| **b == b'\n').count() / 2)
            .sum()
    };
    assert_eq!(sent(&h), first);
    let (code, _) = super::tests_setup::post(&h, "/api/v1/shipping/reset", json!({})).await;
    assert_eq!(code, 400, "a reset without confirmation");
    let (code, _) =
        super::tests_setup::post(&h, "/api/v1/shipping/reset", json!({"confirm": true})).await;
    assert_eq!(code, 200);
    assert!(offsets(&h.app).await.is_empty());
    drain(&h.app).await;
    // Everything again, and the audit row of the reset itself, which is new.
    assert_eq!(sent(&h), 2 * first + 1);
    assert_eq!(h.fake.doc_count(), first + 1);
}

#[tokio::test]
async fn a_reset_during_a_batch_in_the_air_is_not_undone_by_it() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(30));
    turn_on(&h, true).await;
    h.fake
        .inject("/_bulk", 2, Effect::Delay(Duration::from_millis(400)));
    let app = h.app.clone();
    let task = tokio::spawn(async move { drain(&app).await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (code, _) =
        super::tests_setup::post(&h, "/api/v1/shipping/reset", json!({"confirm": true})).await;
    assert_eq!(code, 200);
    task.await.unwrap();
    drain(&h.app).await;
    // Everything is there, and a pass after the reset started from the beginning.
    assert_eq!(of_type(&h.fake, "step_log").len(), 30);
    let length = std::fs::metadata(h.app.data_dir.join(format!("logs/{r}-1.log")))
        .unwrap()
        .len();
    assert_eq!(offsets(&h.app).await, [(r, 1, length as i64, 0)]);
}

#[tokio::test]
async fn the_log_upload_is_as_fast_with_a_hanging_cluster_and_works_with_a_dead_one() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "queued", 2).await;
    let runner =
        crate::server::fixtures::runner(&h.app.db, "r", "", 1, &auth::hash_token("fgr_test"))
            .await
            .unwrap();
    sqlx::query("UPDATE runs SET state = 'running', runner_id = ? WHERE id = ?")
        .bind(runner)
        .bind(r)
        .execute(&h.app.db)
        .await
        .unwrap();
    let offset = std::sync::atomic::AtomicU64::new(0);
    let upload = async |h: &H| -> Duration {
        let body = "a log line of the usual length, with some digits 0123456789\n".repeat(20);
        let at = offset.fetch_add(body.len() as u64, std::sync::atomic::Ordering::SeqCst);
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/api/v1/runner/runs/{r}/steps/1/log?offset={at}"))
            .header("authorization", "Bearer fgr_test")
            .header("flowgrid-protocol", crate::protocol::VERSION.to_string())
            .body(Body::from(body))
            .unwrap();
        let started = Instant::now();
        let response = router(h.app.clone()).oneshot(request).await.unwrap();
        assert_eq!(response.status(), 200);
        started.elapsed()
    };
    let median = |mut v: Vec<Duration>| {
        v.sort();
        v[v.len() / 2]
    };
    let mut off = Vec::new();
    for _ in 0..30 {
        off.push(upload(&h).await);
    }
    // On, and the cluster takes half a minute to answer anything.
    h.fake
        .inject("/_bulk", usize::MAX, Effect::Delay(Duration::from_secs(30)));
    turn_on(&h, true).await;
    deliver::start(h.app.clone());
    let started = Instant::now();
    while h.fake.requests("POST", "/_bulk").is_empty() && started.elapsed() < Duration::from_secs(5)
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !h.fake.requests("POST", "/_bulk").is_empty(),
        "the shipper never sent"
    );
    let mut hanging = Vec::new();
    for _ in 0..30 {
        hanging.push(upload(&h).await);
    }
    let (a, b) = (median(off), median(hanging.clone()));
    assert!(
        b < a * 3 + Duration::from_millis(30),
        "median {a:?} became {b:?}"
    );
    assert!(hanging.iter().max().unwrap() < &Duration::from_millis(500));
    // Dead: nothing listens at all.
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", dead.local_addr().unwrap());
    drop(dead);
    configure(&h, |s| s.url = url).await;
    h.app.shipping.wake.notify_one();
    tokio::time::sleep(Duration::from_millis(100)).await;
    for _ in 0..5 {
        assert!(upload(&h).await < Duration::from_millis(500));
    }
    let stored = std::fs::metadata(h.app.data_dir.join(format!("logs/{r}-1.log")))
        .unwrap()
        .len();
    assert_eq!(stored, offset.load(std::sync::atomic::Ordering::SeqCst));
}

// ---------------------------------------------------------------------------------------
// The time part of the index name

#[tokio::test]
async fn an_event_goes_to_the_index_of_its_own_time_across_every_boundary_and_every_retry() {
    // 2025-12-31 23:59:59, 2026-01-01 00:00:00, and a leap day.
    for rotation in [Rotation::Daily, Rotation::Monthly, Rotation::Yearly] {
        for restart in [false, true] {
            let h = harness().await;
            configure(&h, |s| s.rotation = rotation).await;
            turn_on(&h, true).await;
            // 2019-12-31 23:59:59, 2020-01-01 00:00:00 and the last second of a leap day.
            let times = [1_577_836_799, 1_577_836_800, 1_583_020_799];
            for t in times {
                audit_at(&h.app, t, "x").await;
            }
            // And a run created at each of those times, with a line, over before it is shipped.
            let p = project(&h.app).await;
            for t in times {
                let r = run(&h.app, p, t, "success", 2).await;
                log(&h.app, r, 1, format!("line at {t}\n").as_bytes());
            }
            if restart {
                h.fake
                    .inject("/_bulk", 1, Effect::ApplyThenDelay(Duration::from_secs(30)));
                let app = h.app.clone();
                let task = tokio::spawn(async move { drain(&app).await });
                let started = Instant::now();
                while h.fake.doc_count() == 0 && started.elapsed() < Duration::from_secs(5) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                task.abort();
                let _ = task.await;
                h.fake.clear_injections();
            } else {
                h.fake.inject("/_bulk", 2, Effect::ApplyThenStatus(503));
            }
            drain(&h.app).await;
            let docs = of_type(&h.fake, "audit");
            // One document per event: a retry that named another index would make a second.
            assert_eq!(docs.len(), 3, "{rotation:?} restart={restart}");
            let mut seen: Vec<String> = docs.iter().map(|d| d.0.clone()).collect();
            seen.sort();
            let mut want: Vec<String> = times
                .iter()
                .map(|t| index_name("flowgrid", rotation, *t))
                .collect();
            want.sort();
            assert_eq!(seen, want, "{rotation:?}");
            // Today's index is not one of them: the send time is not what counts.
            let today = index_name("flowgrid", rotation, now());
            assert!(!seen.contains(&today));
            // The same for the lines of the steps (the time their run was created) and for the
            // events of the runs (created and finished, both at that time here).
            let index_of = |kind: &str| {
                let mut names: Vec<String> =
                    of_type(&h.fake, kind).into_iter().map(|d| d.0).collect();
                names.sort();
                names
            };
            assert_eq!(
                index_of("step_log"),
                want,
                "step logs, {rotation:?} restart={restart}"
            );
            let twice: Vec<String> = {
                let mut both = [want.clone(), want.clone()].concat();
                both.sort();
                both
            };
            assert_eq!(
                index_of("run_event"),
                twice,
                "run events, {rotation:?} restart={restart}"
            );
        }
    }
}

#[tokio::test]
async fn switching_the_rotation_changes_later_names_and_re_ships_nothing() {
    let h = harness().await;
    turn_on(&h, true).await;
    for t in [MOMENT - 100, MOMENT] {
        audit_at(&h.app, t, "before").await;
    }
    drain(&h.app).await;
    configure(&h, |s| s.rotation = Rotation::Monthly).await;
    for t in [MOMENT + 10, MOMENT + 20] {
        audit_at(&h.app, t, "after").await;
    }
    drain(&h.app).await;
    let mut names: Vec<(String, String)> = of_type(&h.fake, "audit")
        .iter()
        .map(|d| (d.2["action"].as_str().unwrap().to_owned(), d.0.clone()))
        .collect();
    names.sort();
    let want = |a: &str, i: &str| (a.to_owned(), i.to_owned());
    assert_eq!(
        names,
        [
            want("after", "flowgrid-2026.01"),
            want("after", "flowgrid-2026.01"),
            want("before", "flowgrid-2025.12.31"),
            want("before", "flowgrid-2025.12.31"),
        ]
    );
    // Four documents, each sent once: the checkpoints did not move.
    let sent: usize = h
        .fake
        .requests("POST", "/_bulk")
        .iter()
        .map(|r| r.body.iter().filter(|b| **b == b'\n').count() / 2)
        .sum();
    assert_eq!((sent, h.fake.doc_count()), (4, 4));
}

#[test]
fn index_names_do_not_depend_on_the_time_zone_of_the_server() {
    // The names are computed from epoch seconds with no local-time call at all. This runs the
    // same check in a child process whose TZ is far from UTC, as well as here.
    if std::env::var("FLOWGRID_TZ_CHILD").is_ok() {
        assert_eq!(index_name("p", Rotation::Daily, MOMENT), "p-2025.12.31");
        assert_eq!(index_name("p", Rotation::Daily, MOMENT + 1), "p-2026.01.01");
        assert_eq!(index_name("p", Rotation::Monthly, MOMENT + 1), "p-2026.01");
        assert_eq!(rfc3339(MOMENT * 1000), "2025-12-31T23:59:59.000Z");
        return;
    }
    for zone in ["Pacific/Kiritimati", "America/Los_Angeles", "Asia/Kolkata"] {
        // nosemgrep: rust.lang.security.current-exe.current-exe -- a test runs its own binary again as the child; no security decision rests on the path
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "server::shipper::tests::index_names_do_not_depend_on_the_time_zone_of_the_server",
            ])
            .env("FLOWGRID_TZ_CHILD", "1")
            .env("TZ", zone)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{zone}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn the_template_and_the_policy_patterns_match_every_name_shape_and_nothing_else() {
    let matches = |pattern: &str, name: &str| name.starts_with(pattern.trim_end_matches('*'));
    let s = settings_for("acme-ci");
    let pattern = s.pattern();
    for rotation in [Rotation::Daily, Rotation::Monthly, Rotation::Yearly] {
        assert!(matches(&pattern, &index_name("acme-ci", rotation, MOMENT)));
    }
    for outside in [
        "acme-cix-2025",
        "acme-ci-test-2025",
        "acme-ci-backup",
        "acme-ci-1",
        "acme-2025",
        "other-acme-ci-2025",
        "acme-ci",
        ".acme-ci-1",
    ] {
        assert!(!matches(&pattern, outside), "{outside}");
    }
    let template = super::setup::template_body(&s, 1);
    let policy = super::setup::policy_body(&s);
    assert_eq!(template["index_patterns"], json!([pattern]));
    assert_eq!(
        policy["policy"]["ism_template"][0]["index_patterns"],
        json!([pattern])
    );
}

pub(super) fn settings_for(prefix: &str) -> Settings {
    Settings {
        enabled: false,
        paused: false,
        url: "https://os.example:9200".into(),
        auth_kind: AuthKind::None,
        username: String::new(),
        sealed_secret: None,
        secret_hint: String::new(),
        ca_pem: String::new(),
        index_prefix: prefix.into(),
        rotation: Rotation::Daily,
        instance: "flowgrid".into(),
        kinds: ALL,
        ship_existing: false,
        batch_documents: 500,
        batch_bytes: 5 << 20,
        flush_seconds: 2,
        gzip: false,
        shards: 1,
        replicas: 1,
        refresh_seconds: 5,
        retention_days: 30,
        dashboards_url: String::new(),
        first_run_id: 0,
        documents_shipped: 0,
        documents_skipped: 0,
        last_success_at: None,
    }
}

// ---------------------------------------------------------------------------------------

#[derive(Clone, Default)]
pub(super) struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Sink {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Sink {
    type Writer = Sink;

    fn make_writer(&'a self) -> Sink {
        self.clone()
    }
}

/// Everything logged on this thread until the guard is dropped. The tests run on one thread.
pub(super) fn capture() -> (Sink, tracing::subscriber::DefaultGuard) {
    // A process-wide subscriber first: without one, a callsite that another test's thread
    // registered first is cached as "nobody listens", and this thread's scoped one misses it.
    let _ = crate::server::tests::captured_logs();
    let sink = Sink::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(sink.clone())
        .with_ansi(false)
        .finish();
    (sink.clone(), tracing::subscriber::set_default(subscriber))
}
