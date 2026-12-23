//! The hash chain: a sound one is verified, and every way of changing the log is found.

use super::super::maintain::{self, Verdict};
use super::super::{Actor, Entry, change, record, user as user_target};
use super::*;
use crate::server::db::Access;
use crate::server::db::audit::Settings;
use crate::server::db::audit::maintain as repo;

/// Some entries, with changes, from real requests. Returns the admin's cookie.
async fn history(app: &App) -> anyhow::Result<String> {
    let (_, boss) = user(app, "boss", true).await?;
    let p = project(app, "api-server").await?;
    let (raj, _) = user(app, "raj", false).await?;
    let r = runner(app, "build-01").await?;
    for (path, body) in [
        (
            format!("/api/v1/projects/{p}/settings"),
            json!({"name": "billing", "labels": "a,b"}),
        ),
        (format!("/api/v1/users/{raj}"), json!({"disabled": true})),
        (
            format!("/api/v1/users/{raj}/access"),
            json!({"project_id": p, "role": "viewer"}),
        ),
        (format!("/api/v1/runners/{r}/pause"), json!({})),
        (
            format!("/api/v1/projects/{p}/settings"),
            json!({"name": "api-server"}),
        ),
        (format!("/api/v1/runners/{r}/resume"), json!({})),
    ] {
        let (code, ..) = call(app, post(&path, &boss, &body)).await?;
        assert!(code.is_success(), "{path} {code}");
    }
    Ok(boss)
}

/// What a person with a hold of the database file could do: take the guards off.
async fn lift(app: &App) -> anyhow::Result<()> {
    sqlx::raw_sql(
        "DROP TRIGGER audit_entries_no_update; DROP TRIGGER audit_entries_no_delete;
         DROP TRIGGER audit_changes_no_update; DROP TRIGGER audit_changes_no_delete;
         DROP TRIGGER audit_chain_forward;",
    )
    .execute(&app.db)
    .await?;
    Ok(())
}

async fn full(app: &App) -> anyhow::Result<Verdict> {
    Ok(maintain::verify(app, &Access::system(), true, false).await?)
}

#[tokio::test]
async fn what_is_written_in_a_transaction_goes_with_it_or_not_at_all() -> anyhow::Result<()> {
    use super::super::events::{self, Event};
    let (app, dir) = test_app().await?;
    let entries = || count(&app, "SELECT COUNT(*) FROM audit_entries");
    let events_of = || count(&app, "SELECT COUNT(*) FROM events");
    let (e0, v0) = (entries().await?, events_of().await?);
    // Dropped: the entry, its chain head and the event are gone with it.
    let tx = app.store.begin().await?;
    change(&tx, Entry::new("auth.logout", Actor::system())).await?;
    record(&tx, None, "login_failed", user_target(1), "").await?;
    events::record(&tx, Event::new("system.started")).await?;
    drop(tx);
    assert_eq!((entries().await?, events_of().await?), (e0, v0));
    assert_eq!(count(&app, "SELECT head_id FROM audit_chain").await?, e0);
    // Kept: all of it, and the chain is whole.
    let tx = app.store.begin().await?;
    change(&tx, Entry::new("auth.logout", Actor::system())).await?;
    record(&tx, None, "login_failed", user_target(1), "").await?;
    events::record(&tx, Event::new("system.started")).await?;
    tx.commit().await?;
    assert_eq!((entries().await?, events_of().await?), (e0 + 2, v0 + 1));
    assert_eq!(full(&app).await?.broken, None);
    done(dir)
}

#[tokio::test]
async fn a_sound_chain_verifies_and_the_next_check_resumes() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    history(&app).await?;
    let head = count(&app, "SELECT head_id FROM audit_chain").await?;
    let verdict = full(&app).await?;
    assert_eq!(
        (verdict.broken.clone(), verdict.checked, verdict.verified_id),
        (None, head, head)
    );
    let state = repo::chain_state(&app.store, &Access::system()).await?;
    assert_eq!(
        (
            state.status.as_str(),
            state.verified_id,
            state.verified_hash
        ),
        ("ok", head, state.head_hash.clone())
    );

    let db = &app.store;
    change(db, Entry::new("auth.logout", Actor::system())).await?;
    let next = maintain::verify(&app, &Access::system(), false, false).await?;
    assert_eq!(
        (next.checked, next.verified_id, next.broken),
        (1, head + 1, None)
    );
    // An entry's hash is the hash of what it says and of the one before it.
    let e = last(&app, "auth.logout").await?;
    assert_eq!(e.prev_hash.len(), 64);
    assert_ne!(e.entry_hash, e.prev_hash);
    done(dir)
}

#[tokio::test]
async fn every_way_of_changing_the_log_is_found_where_it_happened() -> anyhow::Result<()> {
    // What is done to the rows, where the break should be reported, and what it should say.
    let cases: [(&str, &str, i64, &str); 9] = [
        (
            "an entry's actor is rewritten",
            "UPDATE audit_entries SET actor_name = 'mallory' WHERE id = 3",
            3,
            "content",
        ),
        (
            "an outcome is rewritten",
            "UPDATE audit_entries SET outcome = 'denied' WHERE id = 2",
            2,
            "content",
        ),
        (
            "a value of a change is rewritten",
            "UPDATE audit_changes SET after_value = 'x' WHERE audit_entry_id = 3",
            3,
            "content",
        ),
        (
            "a change is removed",
            "DELETE FROM audit_changes WHERE audit_entry_id = 2",
            2,
            "changes",
        ),
        (
            "an entry in the middle is removed",
            "DELETE FROM audit_changes WHERE audit_entry_id = 4; DELETE FROM audit_entries WHERE id = 4",
            4,
            "missing",
        ),
        (
            "the newest entry is removed",
            "DELETE FROM audit_changes WHERE audit_entry_id = (SELECT MAX(id) FROM audit_entries); DELETE FROM audit_entries WHERE id = (SELECT MAX(id) FROM audit_entries)",
            -1,
            "newest",
        ),
        (
            "a link is rewritten",
            "UPDATE audit_entries SET prev_hash = 'ab' WHERE id = 5",
            5,
            "follow",
        ),
        (
            "a time is rewritten",
            "UPDATE audit_entries SET created_at = created_at - 1000 WHERE id = 6",
            6,
            "content",
        ),
        (
            "an entry is added behind the chain's back",
            "INSERT INTO audit_entries (id, created_at, action, category, actor_kind) SELECT MAX(id) + 1, 1, 'x.y', 'system', 'system' FROM audit_entries; UPDATE audit_chain SET head_id = head_id + 1",
            -1,
            "follow",
        ),
    ];
    for (what, sql, at, says) in cases {
        let (app, dir) = test_app().await?;
        history(&app).await?;
        assert_eq!(full(&app).await?.broken, None);
        lift(&app).await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(&app.db)
            .await?;
        let verdict = full(&app).await?;
        let broken = verdict
            .broken
            .unwrap_or_else(|| panic!("{what}: not found"));
        if at >= 0 {
            assert_eq!(broken.id, at, "{what}: {}", broken.reason);
        }
        assert!(broken.reason.contains(says), "{what}: {}", broken.reason);
        let state = repo::chain_state(&app.store, &Access::system()).await?;
        assert_eq!(state.status, "broken", "{what}");

        // It is said once: in the log, and as an event. A second check finds it again and
        // says nothing more.
        let again = full(&app).await?;
        assert!(again.broken.is_some(), "{what}");
        assert_eq!(
            count(
                &app,
                "SELECT COUNT(*) FROM audit_entries WHERE action = 'audit.chain_broken'"
            )
            .await?,
            1,
            "{what}"
        );
        assert_eq!(
            count(
                &app,
                "SELECT COUNT(*) FROM events WHERE action = 'audit.chain_broken'"
            )
            .await?,
            1,
            "{what}"
        );
        // An incremental check does not forget it either.
        assert!(
            maintain::verify(&app, &Access::system(), false, false)
                .await?
                .broken
                .is_some(),
            "{what}"
        );
        done(dir)?;
    }
    Ok(())
}

#[tokio::test]
async fn two_entries_that_trade_places_are_found() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let db = &app.store;
    for _ in 0..4 {
        change(db, Entry::new("auth.logout", Actor::system())).await?;
    }
    assert_eq!(full(&app).await?.broken, None);
    lift(&app).await?;
    sqlx::raw_sql(
        "UPDATE audit_entries SET id = -1 WHERE id = 2; UPDATE audit_entries SET id = 2 WHERE id = 3;
         UPDATE audit_entries SET id = 3 WHERE id = -1;",
    )
    .execute(&app.db)
    .await?;
    let broken = full(&app).await?.broken.expect("found");
    assert!((2..=3).contains(&broken.id), "{broken:?}");
    done(dir)
}

#[tokio::test]
async fn the_database_refuses_what_the_chain_would_only_notice() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    history(&app).await?;
    for sql in [
        "UPDATE audit_entries SET actor_name = 'x'",
        "DELETE FROM audit_entries",
        "UPDATE audit_changes SET after_value = 'x'",
        "DELETE FROM audit_changes",
        "UPDATE audit_chain SET head_id = 0",
        "UPDATE audit_chain SET anchor_id = anchor_id - 1",
        "DELETE FROM audit_chain",
    ] {
        let done = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(&app.db)
            .await;
        assert!(done.is_err(), "{sql}");
    }
    assert_eq!(full(&app).await?.broken, None);
    done(dir)
}

#[tokio::test]
async fn what_an_entry_mentions_may_be_deleted_and_the_entry_stays_readable() -> anyhow::Result<()>
{
    let (app, dir) = test_app().await?;
    let boss = history(&app).await?;
    let raj = count(&app, "SELECT id FROM users WHERE username = 'raj'").await?;
    let at = format!("/api/v1/audit/{}", last(&app, "user.disabled").await?.id);
    let (_, before, _) = call(&app, get(&at, &boss)).await?;
    assert_eq!(before["entry"]["target"]["exists"], true);

    sqlx::raw_sql(
        "DELETE FROM members; DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE username = 'raj');
         DELETE FROM users WHERE username = 'raj'; DELETE FROM runs; DELETE FROM runner_projects;
         DELETE FROM projects;",
    )
    .execute(&app.db)
    .await?;
    let (code, after, _) = call(&app, get(&at, &boss)).await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(after["entry"]["target"]["name"], "raj");
    assert_eq!(after["entry"]["target"]["exists"], false);
    assert_eq!(after["entry"]["message"], "boss disabled the user raj");
    assert_eq!(after["changes"], before["changes"]);
    // A deleted user has no link, a deleted project none either, and the labels stay.
    let member = last(&app, "member.added").await?;
    let (_, shown, _) = call(&app, get(&format!("/api/v1/audit/{}", member.id), &boss)).await?;
    // The name it had when the access was given, not the one it has now.
    assert_eq!(shown["entry"]["project"]["name"], "billing");
    assert_eq!(shown["entry"]["project"]["exists"], false);
    assert!(
        shown["entry"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("billing")
    );
    assert_eq!(full(&app).await?.broken, None);
    let _ = raj;
    done(dir)
}

#[tokio::test]
async fn the_first_callers_still_work_and_are_written_in_the_new_form() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (boss, cookie) = user(&app, "boss", true).await?;
    let p = project(&app, "api-server").await?;
    let r = runner(&app, "build-01").await?;
    let db = &app.store;
    // The call exactly as it was written before: an actor, an action, a target, a detail.
    record(
        db,
        Some((boss, "boss")),
        "user_created",
        user_target(boss),
        "admin",
    )
    .await?;
    record(db, None, "login_failed", user_target(boss), "").await?;
    record(
        db,
        Some((boss, "boss")),
        "run_started",
        super::super::project(p),
        "run 1, pipeline abc",
    )
    .await?;
    record(
        db,
        None,
        "runner_registered",
        super::super::runner(r),
        "build-01",
    )
    .await?;
    // A name nobody registered, as another branch will write one.
    record(
        db,
        Some((boss, "boss")),
        "login.widget_created",
        user_target(boss),
        "Okta",
    )
    .await?;

    let created = last(&app, "user.created").await?;
    assert_eq!(
        (
            created.target_name.as_str(),
            created.note.as_str(),
            created.actor_role.as_str()
        ),
        ("boss", "admin", "admin")
    );
    assert_eq!(last(&app, "auth.login_failed").await?.outcome, "failed");
    assert_eq!(
        last(&app, "run.triggered").await?.project_name,
        "api-server"
    );
    assert_eq!(
        last(&app, "runner.registered").await?.target_name,
        "build-01"
    );

    let (_, page, _) = call(&app, get("/api/v1/audit?limit=100", &cookie)).await?;
    let messages: Vec<String> = page["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["message"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(
        messages.contains(&"boss created the user boss".to_owned()),
        "{messages:?}"
    );
    // The unknown action reads as its id in words, in the neutral tone, with a generic icon.
    let unknown = page["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|e| e["action"] == "login.widget_created")
        .expect("entry");
    assert_eq!(unknown["message"], "Login widget created: boss (by boss)");
    assert_eq!(
        (
            unknown["known"].as_bool(),
            unknown["tone"].as_str(),
            unknown["icon"].as_str()
        ),
        (Some(false), Some("neutral"), Some("circle"))
    );
    assert_eq!(unknown["category"], "auth");
    assert_eq!(full(&app).await?.broken, None);
    done(dir)
}

#[tokio::test]
async fn pruning_needs_an_export_and_leaves_a_chain_that_verifies() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let boss = history(&app).await?;
    // A retention of "older than tomorrow", which the setting's own range does not allow.
    let eager = Settings {
        event_retention_days: 90,
        event_max_rows: 1_000_000,
        audit_retention_days: -1,
    };

    // The setting itself is refused until an export was made.
    let body =
        json!({"event_retention_days": 90, "event_max_rows": 1000000, "audit_retention_days": 30});
    let (code, ..) = call(&app, post("/api/v1/settings/logs", &boss, &body)).await?;
    assert_eq!(code, StatusCode::CONFLICT);
    // And nothing is pruned that no export has reached.
    assert_eq!(maintain::prune_audit(&app, &eager).await?, 0);

    let (code, _, exported) = call(
        &app,
        post("/api/v1/audit/export", &boss, &json!({"format": "json"})),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);
    let archive: Value = serde_json::from_str(&exported)?;
    let through = count(&app, "SELECT exported_through_id FROM audit_chain").await?;
    assert_eq!(
        archive["entries"].as_array().map(Vec::len),
        Some(usize::try_from(through)?)
    );
    assert_eq!(archive["complete"], true);
    let (code, ..) = call(&app, post("/api/v1/settings/logs", &boss, &body)).await?;
    assert_eq!(code, StatusCode::OK);

    // More entries after the export: those stay, whatever their age.
    let db = &app.store;
    for _ in 0..3 {
        change(db, Entry::new("auth.logout", Actor::system())).await?;
    }
    let head = count(&app, "SELECT head_id FROM audit_chain").await?;
    let removed = maintain::prune_audit(&app, &eager).await?;
    assert_eq!(removed, through);
    let state = repo::chain_state(&app.store, &Access::system()).await?;
    assert_eq!((state.anchor_id, state.head_id), (through, head + 1));
    assert_eq!(
        count(&app, "SELECT MIN(id) FROM audit_entries").await?,
        through + 1
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM audit_changes WHERE audit_entry_id <= (SELECT anchor_id FROM audit_chain)").await?, 0);
    // The prune is in the log, and the chain verifies from its anchor.
    let pruned = last(&app, "audit.pruned").await?;
    assert_eq!(
        changes(&app, pruned.id).await?,
        [
            ("through_entry".into(), None, Some(through.to_string())),
            ("entries_removed".into(), None, Some(through.to_string())),
        ]
    );
    let v = full(&app).await?;
    assert_eq!(v.broken, None);
    // What is past the anchor is still protected.
    let kept =
        sqlx::raw_sql("DELETE FROM audit_entries WHERE id = (SELECT MAX(id) FROM audit_entries)")
            .execute(&app.db)
            .await;
    assert!(kept.is_err());
    // Another pass finds nothing more that an export reached.
    assert_eq!(maintain::prune_audit(&app, &eager).await?, 0);
    done(dir)
}

#[tokio::test]
async fn a_prune_that_nothing_in_the_log_declares_is_found() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    history(&app).await?;
    let hash = text(&app, "SELECT entry_hash FROM audit_entries WHERE id = 3").await?;
    // The chain stays whole from the anchor, as after a real prune; only the entry that
    // says "this was pruned" is missing.
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "UPDATE audit_chain SET anchor_id = 3, anchor_hash = '{hash}';
         DELETE FROM audit_changes WHERE audit_entry_id <= 3; DELETE FROM audit_entries WHERE id <= 3;"
    )))
    .execute(&app.db)
    .await?;
    let broken = full(&app).await?.broken.expect("found");
    assert!(broken.reason.contains("without a record"), "{broken:?}");
    // A moved anchor with a wrong hash is found as a link that does not follow.
    done(dir)
}

#[test]
fn what_a_pass_makes_of_the_end_of_the_chain() {
    use maintain::{Settle, settle};
    // The record and the walk agree.
    assert_eq!(settle(10, "h", 10, "h", true), Settle::Sound);
    assert_eq!(settle(0, "", 0, "", false), Settle::Sound);
    // They agree on where, and not on the hash: the record was changed, or an entry was.
    assert!(matches!(settle(10, "x", 10, "h", true), Settle::Broken(_)));
    // The walk got further than the record says: the record went back.
    assert!(matches!(settle(9, "h", 10, "h", true), Settle::Broken(_)));
    // Writers were ahead of the pass, which did find entries: walk on, and if it never catches
    // up that is no break.
    assert_eq!(settle(12, "h", 10, "h", true), Settle::Again);
    // The record says more and the pass found nothing at all: the entries are not there.
    assert!(matches!(settle(12, "h", 10, "h", false), Settle::Broken(_)));
}

#[tokio::test]
async fn entries_written_while_the_chain_is_checked_are_no_break() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let db = &app.store;
    for _ in 0..1500 {
        change(db, Entry::new("auth.logout", Actor::system())).await?;
    }
    // A writer that never stops while the check walks, and walks again, six times.
    let writer = tokio::spawn({
        let app = app.clone();
        async move {
            for _ in 0..400 {
                let db = &app.store;
                change(db, Entry::new("auth.logout", Actor::system()))
                    .await
                    .expect("written");
                tokio::task::yield_now().await;
            }
        }
    });
    for round in 0..6 {
        let v = maintain::verify(&app, &Access::system(), true, false).await?;
        assert_eq!(v.broken, None, "round {round}");
        assert!(v.verified_id >= 1500, "round {round}: {}", v.verified_id);
    }
    writer.await?;
    let state = repo::chain_state(&app.store, &Access::system()).await?;
    assert_eq!(state.status, "ok");
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'audit.chain_broken'"
        )
        .await?,
        0
    );
    // And what came after is checked by the next one.
    let v = maintain::verify(&app, &Access::system(), false, false).await?;
    assert_eq!((v.broken, v.verified_id), (None, 1900));
    done(dir)
}

#[tokio::test]
async fn a_check_and_a_prune_at_the_same_time_do_not_break_each_other() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let boss = history(&app).await?;
    let eager = Settings {
        event_retention_days: 90,
        event_max_rows: 1_000_000,
        audit_retention_days: -1,
    };
    for round in 0..5 {
        let db = &app.store;
        for _ in 0..40 {
            change(db, Entry::new("auth.logout", Actor::system())).await?;
        }
        // Everything so far is archived, so that the prune has something to remove.
        let (code, ..) = call(
            &app,
            post("/api/v1/audit/export", &boss, &json!({"format": "json"})),
        )
        .await?;
        assert_eq!(code, StatusCode::OK);
        let sys = Access::system();
        let (pruned, a, b) = tokio::join!(
            maintain::prune_audit(&app, &eager),
            maintain::verify(&app, &sys, true, false),
            maintain::verify(&app, &sys, false, true),
        );
        assert!(pruned? > 0, "round {round}");
        assert_eq!(a?.broken, None, "round {round}");
        assert_eq!(b?.broken, None, "round {round}");
    }
    assert_eq!(full(&app).await?.broken, None);
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'audit.chain_broken'"
        )
        .await?,
        0
    );
    done(dir)
}

#[tokio::test]
async fn a_checked_entry_that_has_gone_is_a_break_and_the_whole_chain_is_looked_at_daily()
-> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    history(&app).await?;
    let t0 = pin();
    assert_eq!(full(&app).await?.broken, None);
    let state = repo::chain_state(&app.store, &Access::system()).await?;
    assert_eq!(state.full_verified_at, Some(t0));

    // The background pass: the new part, and not the whole, for a day...
    let db = &app.store;
    change(db, Entry::new("auth.logout", Actor::system())).await?;
    crate::server::pin_clock(Some(t0 + 3600));
    maintain::keep(&app).await?;
    let state = repo::chain_state(&app.store, &Access::system()).await?;
    assert_eq!(
        (state.full_verified_at, state.verified_at),
        (Some(t0), Some(t0 + 3600))
    );
    // ...and then the whole.
    crate::server::pin_clock(Some(t0 + 90_000));
    maintain::keep(&app).await?;
    assert_eq!(
        repo::chain_state(&app.store, &Access::system())
            .await?
            .full_verified_at,
        Some(t0 + 90_000)
    );

    // An entry that the last check saw is gone: that is a break, not a reason to look again.
    lift(&app).await?;
    let seen = repo::chain_state(&app.store, &Access::system())
        .await?
        .verified_id;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DELETE FROM audit_changes WHERE audit_entry_id = {seen}; DELETE FROM audit_entries WHERE id = {seen};"
    )))
    .execute(&app.db)
    .await?;
    let broken = maintain::verify(&app, &Access::system(), false, false)
        .await?
        .broken
        .expect("found");
    assert_eq!(broken.id, seen);
    assert!(broken.reason.contains("verified before"), "{broken:?}");
    done(dir)
}

#[tokio::test]
async fn only_a_json_export_of_everything_that_the_client_took_counts_as_archived()
-> anyhow::Result<()> {
    use futures_util::StreamExt;
    let (app, dir) = test_app().await?;
    let boss = history(&app).await?;
    let marked = || count(&app, "SELECT exported_through_id FROM audit_chain");
    assert_eq!(marked().await?, 0);

    // A CSV is read whole, and counts for nothing: it has no hashes to check it by.
    let (code, ..) = call(
        &app,
        post("/api/v1/audit/export", &boss, &json!({"format": "csv"})),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(marked().await?, 0);
    // A JSON of some of the entries is not of all of them.
    let (code, ..) = call(
        &app,
        post(
            "/api/v1/audit/export",
            &boss,
            &json!({"format": "json", "category": "users"}),
        ),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(marked().await?, 0);
    // A JSON of everything, of which the client takes the first chunk and goes away.
    let response = router(app.clone())
        .oneshot(post(
            "/api/v1/audit/export",
            &boss,
            &json!({"format": "json"}),
        ))
        .await?;
    let mut body = response.into_body().into_data_stream();
    assert!(body.next().await.is_some());
    assert!(body.next().await.is_some());
    drop(body);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(
        marked().await?,
        0,
        "an export that was produced is not one that was received"
    );
    // The same, taken to its end.
    let (code, _, text_) = call(
        &app,
        post("/api/v1/audit/export", &boss, &json!({"format": "json"})),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);
    let archive: Value = serde_json::from_str(&text_)?;
    let last = archive["entries"]
        .as_array()
        .and_then(|a| a.last())
        .and_then(|e| e["id"].as_i64());
    assert_eq!(Some(marked().await?), last);
    // An export that begins after what was archived leaves a hole behind it: it moves nothing.
    let before = marked().await?;
    let db = &app.store;
    for _ in 0..5 {
        change(db, Entry::new("auth.logout", Actor::system())).await?;
    }
    call(
        &app,
        post(
            "/api/v1/audit/export",
            &boss,
            &json!({"format": "json", "after": before + 3}),
        ),
    )
    .await?;
    assert_eq!(marked().await?, before);
    done(dir)
}

/// Every entry is chained. A row that says it is not (version 0, as an import of an older
/// log would have written) is refused by the schema, so no entry can sit outside the hashes
/// with the verifier none the wiser.
#[tokio::test]
async fn the_schema_admits_no_entry_outside_the_chain() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    for version in [0, 2, -1] {
        let refused = sqlx::query(
            "INSERT INTO audit_entries (created_at, action, category, actor_kind, schema_version)
             VALUES (1, 'x.y', 'system', 'system', ?)",
        )
        .bind(version)
        .execute(&app.db)
        .await;
        assert!(refused.is_err(), "version {version} was accepted");
    }
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE schema_version != 1"
        )
        .await?,
        0
    );
    done(dir)
}
