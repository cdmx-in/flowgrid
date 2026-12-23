//! What the review of the first version asked for: nothing is thrown away for a fault that is
//! not the document's, a fixed setting is picked up at once, a long history stays cheap, and
//! the small bits of housekeeping around it.

use super::client::Kind;
use super::config::check_instance;
use super::deliver;
use super::fake_os::Effect;
use super::tests::{
    H, configure, drain, fast, harness, lines, log, of_type, offsets, project, run, set_state,
    turn_on,
};
use super::tests_setup::{get, post};
use crate::pipeline::{Pipeline, Step};
use crate::server::audit::{
    Subject,
    events::{self, Event},
};
use crate::server::db::Access;
use crate::server::db::shipping::{self, Advance};
use crate::server::queue::{self, NewRun, Plan};
use crate::server::tests::test_app;
use crate::server::{fixtures, now};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Step logs only, with a log of five lines, shipping on and a cluster that can be told to refuse.
async fn five_lines(refuse: Option<(u16, &'static str)>) -> (H, Arc<AtomicBool>) {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(5));
    turn_on(&h, true).await;
    configure(&h, |s| s.kinds.audit_events = false).await;
    configure(&h, |s| s.kinds.run_events = false).await;
    let on = Arc::new(AtomicBool::new(true));
    if let Some((status, kind)) = refuse {
        let flag = on.clone();
        h.fake.with(|s| {
            s.reject = Some(Arc::new(move |_: &Value| {
                flag.load(Ordering::SeqCst).then_some((status, kind))
            }));
        });
    }
    (h, on)
}

#[tokio::test]
async fn only_a_refusal_of_the_document_itself_is_skipped() {
    // What the cluster says about one item, and whether Flowgrid may leave that document behind.
    let cases: &[(u16, &str, bool)] = &[
        (400, "mapper_parsing_exception", true),
        (400, "document_parsing_exception", true),
        (400, "validation_exception", false),
        (400, "index_closed_exception", false),
        (400, "invalid_index_name_exception", false),
        (400, "illegal_argument_exception", false),
        (400, "strict_dynamic_mapping_exception", false),
        (401, "security_exception", false),
        (403, "cluster_block_exception", false),
        (404, "index_not_found_exception", false),
        (413, "content_too_long_exception", false),
        (422, "unprocessable_entity", false),
        (429, "es_rejected_execution_exception", false),
        (500, "internal_server_error", false),
        (503, "unavailable_shards_exception", false),
    ];
    for &(status, kind, skipped) in cases {
        let (h, refuse) = five_lines(Some((status, kind))).await;
        if skipped {
            drain(&h.app).await;
            let s = shipping::load(&h.app.store, &Access::system())
                .await
                .unwrap();
            assert_eq!(
                (s.documents_skipped, s.documents_shipped),
                (5, 0),
                "{status} {kind}"
            );
            assert_eq!(h.fake.doc_count(), 0);
            assert!(!offsets(&h.app).await.is_empty(), "it went on past them");
            continue;
        }
        // Not the document's fault: it keeps trying, moves nothing, throws nothing away, and says why.
        let stuck = tokio::time::timeout(Duration::from_millis(500), drain(&h.app)).await;
        assert!(stuck.is_err(), "{status} {kind}: it gave up");
        assert!(
            offsets(&h.app).await.is_empty(),
            "{status} {kind}: a checkpoint moved"
        );
        let s = shipping::load(&h.app.store, &Access::system())
            .await
            .unwrap();
        assert_eq!(
            s.documents_skipped, 0,
            "{status} {kind}: a document was thrown away"
        );
        let error = h.app.shipping.stats().last_error.expect("an error to show");
        assert_eq!(
            (error.status, error.error_type.as_str()),
            (Some(status), kind)
        );
        let (_, view) = super::tests_setup::get(&h, "/api/v1/shipping").await;
        assert_eq!(
            view["status"]["last_error"]["error_type"], kind,
            "the page shows it"
        );
        // The cluster is put right: everything arrives, once.
        refuse.store(false, Ordering::SeqCst);
        drain(&h.app).await;
        assert_eq!(of_type(&h.fake, "step_log").len(), 5, "{status} {kind}");
        assert_eq!(
            shipping::load(&h.app.store, &Access::system())
                .await
                .unwrap()
                .documents_skipped,
            0
        );
    }
}

#[tokio::test]
async fn a_whole_request_refused_is_never_skipped_either() {
    for effect in [
        Effect::Status(400),
        Effect::Status(403),
        Effect::Status(404),
    ] {
        let (h, _) = five_lines(None).await;
        h.fake.inject("/_bulk", usize::MAX, effect);
        let stuck = tokio::time::timeout(Duration::from_millis(400), drain(&h.app)).await;
        assert!(stuck.is_err());
        assert!(offsets(&h.app).await.is_empty());
        assert_eq!(
            shipping::load(&h.app.store, &Access::system())
                .await
                .unwrap()
                .documents_skipped,
            0
        );
        h.fake.clear_injections();
        drain(&h.app).await;
        assert_eq!(of_type(&h.fake, "step_log").len(), 5);
    }
    // One small document that a cluster calls too large is still not thrown away.
    let (h, _) = five_lines(None).await;
    h.fake.with(|s| s.max_body = Some(10));
    let stuck = tokio::time::timeout(Duration::from_millis(400), drain(&h.app)).await;
    assert!(stuck.is_err());
    assert_eq!(
        shipping::load(&h.app.store, &Access::system())
            .await
            .unwrap()
            .documents_skipped,
        0
    );
    assert!(offsets(&h.app).await.is_empty());
}

#[tokio::test]
async fn a_fixed_password_is_picked_up_at_once() {
    let h = harness().await;
    let mut tuning = fast();
    // A retry that waited for its turn would sleep for seconds.
    tuning.backoff_base = Duration::from_secs(8);
    tuning.backoff_cap = Duration::from_secs(8);
    h.app.shipping.set_tuning(tuning);
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(3));
    h.fake
        .with(|s| s.basic = Some(("writer".into(), "right".into())));
    turn_on(&h, true).await;
    configure(&h, |s| s.kinds.audit_events = false).await;
    configure(&h, |s| s.kinds.run_events = false).await;
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "basic", "username": "writer", "secret": "wrong"}),
    )
    .await;
    assert_eq!(code, 200);
    deliver::start(h.app.clone());
    let started = Instant::now();
    while h.app.shipping.stats().last_error.is_none() && started.elapsed() < Duration::from_secs(3)
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        h.app.shipping.stats().last_error.map(|e| e.kind),
        Some(Kind::Unauthorized)
    );
    assert_eq!(h.fake.doc_count(), 0);
    // No pause, no resume: the new password is saved, and the next try uses it.
    let (code, _) = post(&h, "/api/v1/shipping/settings", json!({"secret": "right"})).await;
    assert_eq!(code, 200);
    let fixed = Instant::now();
    while of_type(&h.fake, "step_log").len() < 3 && fixed.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        of_type(&h.fake, "step_log").len(),
        3,
        "waited {:?}",
        fixed.elapsed()
    );
    assert!(h.app.shipping.stats().last_error.is_none());
}

#[tokio::test]
async fn a_changed_prefix_or_rotation_makes_the_batch_again() {
    let h = harness().await;
    let mut tuning = fast();
    tuning.backoff_base = Duration::from_secs(8);
    tuning.backoff_cap = Duration::from_secs(8);
    h.app.shipping.set_tuning(tuning);
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, &lines(3));
    turn_on(&h, true).await;
    configure(&h, |s| s.kinds.audit_events = false).await;
    configure(&h, |s| s.kinds.run_events = false).await;
    h.fake.inject("/_bulk", 1, Effect::Status(503));
    deliver::start(h.app.clone());
    let started = Instant::now();
    while h.app.shipping.stats().last_error.is_none() && started.elapsed() < Duration::from_secs(3)
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"index_prefix": "other", "rotation": "yearly"}),
    )
    .await;
    assert_eq!(code, 200);
    let fixed = Instant::now();
    while h.fake.doc_count() < 3 && fixed.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let indices: Vec<String> = h.fake.with(|s| s.indices.keys().cloned().collect());
    assert_eq!(indices.len(), 1, "{indices:?}");
    assert!(
        indices[0].starts_with("other-") && indices[0].len() == "other-2026".len(),
        "{indices:?}"
    );
}

#[tokio::test]
async fn old_steps_that_are_idle_do_not_hide_a_newer_run() {
    let h = harness().await;
    let p = project(&h.app).await;
    // 250 runs that are going and have written nothing, older than the one that has.
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 250)
         INSERT INTO runs (project_id, state, created_at, number, branch, sha)
         SELECT ?1, 'running', ?2, i, 'main', 'abc' FROM n",
    )
    .bind(p)
    .bind(now())
    .execute(&h.app.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO steps (run_id, step_index, name, state)
         SELECT id, 0, 'checkout', 'running' FROM runs",
    )
    .execute(&h.app.db)
    .await
    .unwrap();
    let newest = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, newest, 1, &lines(3));
    turn_on(&h, true).await;
    configure(&h, |s| s.kinds.audit_events = false).await;
    configure(&h, |s| s.kinds.run_events = false).await;
    drain(&h.app).await;
    assert_eq!(of_type(&h.fake, "step_log").len(), 3);
}

#[tokio::test]
async fn a_long_history_costs_one_cheap_pass_and_is_forgotten() {
    let h = harness().await;
    let p = project(&h.app).await;
    // 3,000 finished runs of two steps each, long ago.
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO runs (project_id, state, created_at, number, branch, sha)
         SELECT ?1, 'success', 1000 + i, i, 'main', 'abc' FROM n",
    )
    .bind(p)
    .execute(&h.app.db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO steps (run_id, step_index, name, state)
         SELECT r.id, k.step_index, 'step', 'success'
         FROM runs r, (SELECT 0 AS step_index UNION ALL SELECT 1) k",
    )
    .execute(&h.app.db)
    .await
    .unwrap();
    let last: i64 = sqlx::query_scalar("SELECT MAX(id) FROM runs")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    turn_on(&h, true).await;
    configure(&h, |s| s.kinds.audit_events = false).await;
    configure(&h, |s| s.kinds.run_events = false).await;
    let started = Instant::now();
    drain(&h.app).await;
    let first = started.elapsed();
    assert!(first < Duration::from_secs(10), "{first:?}");
    let s = shipping::load(&h.app.store, &Access::system())
        .await
        .unwrap();
    // The watermark is past all of it, and the offsets of what is behind it are gone.
    assert_eq!(s.first_run_id, last + 1);
    assert!(offsets(&h.app).await.is_empty());
    assert!(h.fake.requests("POST", "/_bulk").is_empty());
    // The next pass has nothing to scan.
    let started = Instant::now();
    drain(&h.app).await;
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn what_the_page_counts_is_capped_and_cached() {
    let h = harness().await;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100500)
         INSERT INTO audit_entries (created_at, actor_kind, actor_id, actor_name, action, category, note) SELECT ?1, 'user', 1, 'a', 'x', 'system', '' FROM n",
    )
    .bind(now())
    .execute(&h.app.db)
    .await
    .unwrap();
    let access = Access::system();
    shipping::seed(&h.app.store, &access, true).await.unwrap();
    let (audit, _) = shipping::pending_rows(&h.app.store, &access).await.unwrap();
    assert_eq!(audit, shipping::COUNT_CAP);
    // A count made a moment ago is reused.
    let mut tuning = fast();
    tuning.lag_ttl = Duration::from_secs(60);
    h.app.shipping.set_tuning(tuning);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    for _ in 0..3 {
        let got: Result<_, ()> = h
            .app
            .shipping
            .lag_cached(async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok((1, 2, 3))
            })
            .await;
        assert_eq!(got, Ok((1, 2, 3)));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_test_event_is_written_as_the_writer_and_looked_for_as_the_account_of_the_step() {
    let h = harness().await;
    h.fake.with(|s| {
        s.basic = Some(("admin".into(), "a-pass".into()));
        s.restricted = Some(("writer".into(), "w-pass".into()));
    });
    configure(&h, |_| {}).await;
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "basic", "username": "writer", "secret": "w-pass"}),
    )
    .await;
    assert_eq!(code, 200);
    // As the writer alone: written, and not verified.
    let (_, sent) = post(&h, "/api/v1/shipping/test-event", json!({})).await;
    assert_eq!(sent["outcome"], "sent_not_verified", "{sent}");
    assert_eq!(sent["failure"]["kind"], "forbidden");
    let first = sent["id"].as_str().unwrap().to_owned();
    assert!(
        h.fake
            .with(|s| s.indices.values().any(|d| d.contains_key(&first)))
    );
    // Removing needs a right the writer lacks: it says so, and deletes nothing.
    let (_, gone) = post(
        &h,
        "/api/v1/shipping/test-event/remove",
        json!({"id": first}),
    )
    .await;
    assert_eq!(gone["outcome"], "failed");
    assert_eq!(gone["failure"]["kind"], "forbidden");
    assert!(
        h.fake
            .with(|s| s.indices.values().any(|d| d.contains_key(&first)))
    );
    // With the credentials of this step: found, and removed.
    let admin =
        json!({"credentials": {"kind": "basic", "username": "admin", "password": "a-pass"}});
    let (_, sent) = post(&h, "/api/v1/shipping/test-event", admin.clone()).await;
    assert_eq!(sent["outcome"], "found", "{sent}");
    let bulk = h.fake.requests("POST", "/_bulk");
    let search = h.fake.requests("POST", "/flowgrid-");
    use base64::Engine;
    let b64 = |u: &str, p: &str| {
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"))
        )
    };
    assert!(
        bulk.iter()
            .all(|r| r.authorization.as_deref() == Some(b64("writer", "w-pass").as_str())),
        "written as the writer"
    );
    assert!(
        search
            .iter()
            .any(|r| r.authorization.as_deref() == Some(b64("admin", "a-pass").as_str())),
        "looked for as the admin"
    );
    let id = sent["id"].as_str().unwrap();
    let mut body = admin;
    body["id"] = json!(id);
    let (_, gone) = post(&h, "/api/v1/shipping/test-event/remove", body).await;
    assert_eq!(gone["outcome"], "removed", "{gone}");
}

#[tokio::test]
async fn a_new_server_makes_up_its_own_name_and_keeps_it() {
    let (a, dir_a) = test_app().await.unwrap();
    let (b, dir_b) = test_app().await.unwrap();
    let access = Access::system();
    let (first, second) = (
        shipping::load(&a.store, &access).await.unwrap().instance,
        shipping::load(&b.store, &access).await.unwrap().instance,
    );
    assert!(first.starts_with("fg-") && first.len() == 11, "{first}");
    assert!(check_instance(&first).is_ok());
    assert_ne!(first, "flowgrid");
    assert_ne!(first, second, "two servers got one name");
    // Kept: loading again, and saving other settings, leave it.
    assert_eq!(
        shipping::load(&a.store, &access).await.unwrap().instance,
        first
    );
    let s = shipping::load(&a.store, &access).await.unwrap();
    shipping::save(&a.store, &access, &s, shipping::SecretChange::Keep, now())
        .await
        .unwrap();
    assert_eq!(
        shipping::load(&a.store, &access).await.unwrap().instance,
        first
    );
    for dir in [dir_a, dir_b] {
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[tokio::test]
async fn a_commit_that_finds_the_checkpoints_reset_writes_nothing() {
    let h = harness().await;
    let access = Access::system();
    shipping::seed(&h.app.store, &access, true).await.unwrap();
    let mine = Advance::Audit(5);
    // Reset after the batch was made: the counter is not the one it was made under.
    let kept = shipping::commit(&h.app.store, &access, &mine, 3, 0, now(), || false)
        .await
        .unwrap();
    assert!(!kept);
    assert_eq!(
        shipping::high_water(&h.app.store, &Access::system(), "audit_events")
            .await
            .unwrap(),
        Some(0)
    );
    assert_eq!(
        shipping::load(&h.app.store, &Access::system())
            .await
            .unwrap()
            .documents_shipped,
        0
    );
    let kept = shipping::commit(&h.app.store, &access, &mine, 3, 0, now(), || true)
        .await
        .unwrap();
    assert!(kept);
    assert_eq!(
        shipping::high_water(&h.app.store, &Access::system(), "audit_events")
            .await
            .unwrap(),
        Some(5)
    );
    // The route bumps the counter before it takes the connection, and again after.
    let before = h.app.shipping.generation();
    let (code, _) = post(&h, "/api/v1/shipping/reset", json!({"confirm": true})).await;
    assert_eq!(code, 200);
    assert!(h.app.shipping.generation() >= before + 2);
}

/// `(run, event, state)` of every run event the cluster has, in a fixed order.
fn run_event_docs(h: &H) -> Vec<(i64, String, String)> {
    let rank = |event: &str| {
        ["created", "started", "finished"]
            .iter()
            .position(|e| *e == event)
    };
    let mut seen: Vec<_> = of_type(&h.fake, "run_event")
        .iter()
        .map(|d| {
            let text = |key: &str| d.2[key].as_str().unwrap_or_default().to_owned();
            (
                d.2["run_id"].as_i64().unwrap_or_default(),
                text("event"),
                text("state"),
            )
        })
        .collect();
    seen.sort_by_key(|(run, event, _)| (*run, rank(event)));
    seen
}

#[tokio::test]
async fn run_events_are_the_run_events_of_the_event_log_and_nothing_else() {
    let h = harness().await;
    let p = project(&h.app).await;
    turn_on(&h, true).await;
    configure(&h, |s| s.kinds.audit_events = false).await;
    configure(&h, |s| s.kinds.step_logs = false).await;
    // An event of another kind is in the same table and is not a run event.
    events::emit(
        &h.app,
        Event::new("runner.online").target(Subject::runner(1, "builder-1")),
    )
    .await;
    let done = run(&h.app, p, now(), "queued", 2).await;
    set_state(&h.app, done, "running").await;
    set_state(&h.app, done, "success").await;
    // Made over at once: created, and ended in the same breath, as what it was made as.
    let refused = run(&h.app, p, now(), "failure", 0).await;
    let skipped = run(&h.app, p, now(), "skipped", 0).await;
    drain(&h.app).await;
    let want = |run: i64, event: &str, state: &str| (run, event.to_owned(), state.to_owned());
    assert_eq!(
        run_event_docs(&h),
        [
            want(done, "created", "queued"),
            want(done, "started", "running"),
            want(done, "finished", "success"),
            want(refused, "created", "failure"),
            want(refused, "finished", "failure"),
            want(skipped, "created", "skipped"),
            want(skipped, "finished", "skipped"),
        ]
    );
    // The checkpoint is an id of the event log, and the one other event is behind it or before it.
    let last: i64 = sqlx::query_scalar("SELECT MAX(id) FROM events WHERE target_kind = 'run'")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(
        shipping::high_water(&h.app.store, &Access::system(), "run_events")
            .await
            .unwrap(),
        Some(last)
    );
    // What the retention removed before it was shipped is a gap and nothing more.
    let gone = run(&h.app, p, now(), "queued", 0).await;
    let kept = run(&h.app, p, now(), "queued", 0).await;
    sqlx::query("DELETE FROM events WHERE target_kind = 'run' AND target_id = ?")
        .bind(gone)
        .execute(&h.app.db)
        .await
        .unwrap();
    drain(&h.app).await;
    let seen = run_event_docs(&h);
    assert!(seen.contains(&want(kept, "created", "queued")));
    assert!(seen.iter().all(|(run, _, _)| *run != gone));
    let (_, pending) = shipping::pending_rows(&h.app.store, &Access::system())
        .await
        .unwrap();
    assert_eq!(pending, 0);
}

/// With no run event to ship, the events of other kinds after the checkpoint were walked again at
/// every pass, until the next run: a log busy with sign-ins and runners, and idle of runs, cost
/// more at each flush. The checkpoint moves past them, and a run event that comes later is
/// still shipped.
#[tokio::test]
async fn the_checkpoint_moves_past_events_that_are_not_run_events() {
    let h = harness().await;
    let p = project(&h.app).await;
    turn_on(&h, true).await;
    configure(&h, |s| s.kinds.audit_events = false).await;
    configure(&h, |s| s.kinds.step_logs = false).await;
    let first = run(&h.app, p, now(), "queued", 0).await;
    drain(&h.app).await;
    let at = || async {
        shipping::high_water(&h.app.store, &Access::system(), "run_events")
            .await
            .unwrap()
            .unwrap()
    };
    let shipped = at().await;
    for _ in 0..5 {
        sqlx::query(
            "INSERT INTO events (created_at, last_occurred_at, action, category, actor_kind)
             VALUES (1, 1, 'runner.online', 'runners', 'system')",
        )
        .execute(&h.app.db)
        .await
        .unwrap();
    }
    let newest: i64 = sqlx::query_scalar("SELECT MAX(id) FROM events")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert!(newest >= shipped + 5);
    drain(&h.app).await;
    assert_eq!(at().await, newest);
    // Idle again: nothing moves, nothing is sent twice.
    drain(&h.app).await;
    assert_eq!(at().await, newest);
    // A run that comes after is shipped.
    let next = run(&h.app, p, now(), "queued", 0).await;
    drain(&h.app).await;
    let docs = run_event_docs(&h);
    assert_eq!(
        docs.iter().filter(|(run, _, _)| *run == first).count(),
        1,
        "{docs:?}"
    );
    assert!(docs.contains(&(next, "created".to_owned(), "queued".to_owned())));
}

#[tokio::test]
async fn what_the_server_writes_for_a_run_is_what_is_shipped() {
    let h = harness().await;
    let p = project(&h.app).await;
    let runner = fixtures::runner(&h.app.db, "builder-1", "", 1, "hash")
        .await
        .unwrap();
    turn_on(&h, true).await;
    configure(&h, |s| s.kinds.audit_events = false).await;
    configure(&h, |s| s.kinds.step_logs = false).await;
    let new = NewRun {
        project_id: p,
        kind: "manual",
        ..Default::default()
    };
    let pipeline = Pipeline {
        depth: 1,
        cache: Vec::new(),
        steps: vec![Step {
            name: "test".into(),
            image: "alpine".into(),
            run: "true".into(),
            timeout_secs: None,
            ..Default::default()
        }],
    };
    let tx = h.app.store.begin().await.unwrap();
    let refused = queue::insert(&tx, &new, &Plan::Invalid("no pipeline".into()))
        .await
        .unwrap()
        .unwrap()
        .id;
    let made = queue::insert(&tx, &new, &Plan::Run(pipeline))
        .await
        .unwrap()
        .unwrap()
        .id;
    tx.commit().await.unwrap();
    let claimed = queue::claim(&h.app, runner).await.unwrap().unwrap();
    assert_eq!(claimed.job.run_id, made);
    events::run_started(&h.app, made, runner).await;
    queue::end(&h.app, made, "success", "").await.unwrap();
    drain(&h.app).await;
    let want = |run: i64, event: &str, state: &str| (run, event.to_owned(), state.to_owned());
    assert_eq!(
        run_event_docs(&h),
        [
            want(refused, "created", "failure"),
            want(refused, "finished", "failure"),
            want(made, "created", "queued"),
            want(made, "started", "running"),
            want(made, "finished", "success"),
        ]
    );
    let finished = of_type(&h.fake, "run_event")
        .into_iter()
        .find(|d| d.2["run_id"] == made && d.2["event"] == "finished")
        .unwrap();
    assert_eq!(finished.2["runner_name"], "builder-1");
    assert_eq!(finished.2["trigger"], "manual");
    assert!(finished.2["duration_seconds"].is_i64());
}

#[tokio::test]
async fn the_terminal_states_of_the_code_are_the_ones_of_the_schema() {
    let (app, dir) = test_app().await.unwrap();
    let sql: String = sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE name = 'runs'")
        .fetch_one(&app.db)
        .await
        .unwrap();
    // The states of `runs.state`: the quoted words of its CHECK, less those of a run not over.
    let list = sql
        .split("CHECK (state IN")
        .nth(1)
        .and_then(|c| c.split(')').next());
    let mut got: Vec<&str> = list
        .unwrap()
        .split('\'')
        .skip(1)
        .step_by(2)
        .filter(|s| !["queued", "awaiting_approval", "running"].contains(s))
        .collect();
    got.sort_unstable();
    let mut want: Vec<&str> = shipping::TERMINAL_STATES.to_vec();
    want.sort_unstable();
    assert_eq!(got, want);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn existing_indices_named_like_the_pattern_but_not_by_flowgrid_are_listed() {
    let h = harness().await;
    configure(&h, |_| {}).await;
    h.fake.with(|s| {
        for name in [
            "flowgrid-2025.12.31",
            "flowgrid-2026.12",
            "flowgrid-2024",
            "flowgrid-2-test",
            "flowgrid-2x",
            "flowgrid-backup",
            "other-2025",
        ] {
            s.indices.insert(name.into(), Default::default());
        }
    });
    let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
    assert_eq!(seen["strangers_known"], true);
    // `flowgrid-backup` is outside the pattern, so the cluster does not list it at all.
    assert_eq!(seen["strangers"], json!(["flowgrid-2-test", "flowgrid-2x"]));
    assert!(super::setup::is_ours("flowgrid", "flowgrid-2026.12.22"));
    for no in [
        "flowgrid-2026.12.22.1",
        "flowgrid-26",
        "flowgrid-2026-12",
        "flowgrid2026",
        "flowgrid-2026.1",
    ] {
        assert!(!super::setup::is_ours("flowgrid", no), "{no}");
    }
    // A cluster that will not say: not known, and not "none".
    h.fake.with(|s| {
        s.deny.insert("cat".into());
    });
    let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
    assert_eq!(
        (
            seen["strangers_known"].as_bool(),
            seen["strangers"].as_array().map(Vec::len)
        ),
        (Some(false), Some(0))
    );
}

/// An admin who may change the address must not be able to read the stored password or key by
/// pointing the shipper at a host of their own: the secret is typed again for a new address.
#[tokio::test]
async fn a_stored_secret_does_not_follow_a_new_address_unless_it_is_typed_again() {
    let h = harness().await;
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"url": "https://os.example:9200", "auth_kind": "basic", "username": "writer",
               "secret": "first-secret-value"}),
    )
    .await;
    assert_eq!(code, 200);
    let (code, answer) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"url": "https://elsewhere.example:9200"}),
    )
    .await;
    assert_eq!(code, 400, "{answer}");
    assert!(answer.to_string().contains("type it again"), "{answer}");
    let (_, view) = get(&h, "/api/v1/shipping").await;
    assert_eq!(view["settings"]["url"], "https://os.example:9200");
    assert_eq!(view["settings"]["secret_set"], true);
    // The same address, written another way, and any other field, need no secret.
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"url": "https://os.example:9200/", "instance": "ci-2"}),
    )
    .await;
    assert_eq!(code, 200);
    // Typed again, the new address is taken, with the new secret and not the old one.
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"url": "https://elsewhere.example:9200", "secret": "second-secret-value"}),
    )
    .await;
    assert_eq!(code, 200);
    let stored = shipping::load(&h.app.store, &Access::system())
        .await
        .unwrap();
    let opened = h
        .app
        .key
        .open(
            super::SECRET_PURPOSE,
            stored.sealed_secret.as_deref().unwrap(),
        )
        .unwrap();
    assert_eq!(opened, b"second-secret-value");
    // Without a secret there is nothing to carry over: a bare address is fine.
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "none"}),
    )
    .await;
    assert_eq!(code, 200);
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"url": "https://third.example:9200"}),
    )
    .await;
    assert_eq!(code, 200);
}
