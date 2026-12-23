//! Pages, filters, search, and how fast a log of a size that is meant is read.

use super::super::maintain;
use super::super::types::{ActorKind, Category, ErrorKind, Outcome, TargetKind};
use super::super::{Actor, Entry, Subject, change};
use super::*;
use crate::server::db::Access;
use crate::server::db::audit::read::{self, Filter, Scope};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

async fn add(
    app: &App,
    action: &str,
    who: &str,
    target: &str,
    outcome: Outcome,
    project: Option<(i64, &str)>,
) -> anyhow::Result<i64> {
    let actor = Actor {
        name: who.to_owned(),
        id: Some(1),
        ..Actor::system()
    };
    let mut entry = Entry::new(
        action,
        Actor {
            kind: ActorKind::User,
            ..actor
        },
    )
    .target(Subject::new(TargetKind::User, Some(7), target))
    .outcome(
        outcome,
        if outcome == Outcome::Success {
            ErrorKind::None
        } else {
            ErrorKind::Forbidden
        },
    );
    if let Some((id, name)) = project {
        entry = entry.project(id, name);
    }
    let db = &app.store;
    Ok(change(db, entry).await?.expect("written"))
}

fn ids(page: &Value) -> Vec<i64> {
    page["entries"]
        .as_array()
        .map(|a| a.iter().filter_map(|e| e["id"].as_i64()).collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn pages_hold_still_while_entries_are_added_with_no_gap_and_no_repeat() -> anyhow::Result<()>
{
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    for i in 0..230 {
        add(
            &app,
            "user.disabled",
            "Priya",
            &format!("u{i}"),
            Outcome::Success,
            None,
        )
        .await?;
    }
    let start = count(&app, "SELECT head_id FROM audit_chain").await?;
    let (_, first, _) = call(&app, get("/api/v1/audit?limit=50", &boss)).await?;
    let top = ids(&first)[0];
    assert_eq!(top, start);
    let (mut walked, mut next) = (ids(&first), first["next"].as_str().map(str::to_owned));
    let mut added = 0;
    while let Some(cursor) = next {
        // While the reader reads, the log grows.
        for _ in 0..7 {
            add(
                &app,
                "user.enabled",
                "Priya",
                "later",
                Outcome::Success,
                None,
            )
            .await?;
            added += 1;
        }
        let (_, page, _) = call(
            &app,
            get(&format!("/api/v1/audit?limit=50&cursor={cursor}"), &boss),
        )
        .await?;
        walked.extend(ids(&page));
        next = page["next"].as_str().map(str::to_owned);
    }
    // Every entry that was there at the start, once, newest first: nothing that came later.
    let expected: Vec<i64> = (1..=start).rev().collect();
    assert_eq!(walked, expected);
    assert_eq!(walked.iter().collect::<BTreeSet<_>>().len(), walked.len());
    // And what came later is counted, not slipped in: the pill.
    let (_, fresh, _) = call(&app, get(&format!("/api/v1/audit?newer_than={top}"), &boss)).await?;
    assert_eq!(fresh["new_count"], added);
    assert_eq!(fresh["entries"].as_array().map(Vec::len), Some(0));
    let (_, none, _) = call(
        &app,
        get(
            &format!("/api/v1/audit?newer_than={}&action=user.disabled", top),
            &boss,
        ),
    )
    .await?;
    assert_eq!(none["new_count"], 0);
    done(dir)
}

#[tokio::test]
async fn filters_combine_and_each_one_narrows() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let people = ["Priya", "Sam", "Wei"];
    let actions = [
        "user.disabled",
        "project.created",
        "auth.login_failed",
        "runner.registered",
    ];
    for i in 0..120 {
        let outcome = [Outcome::Success, Outcome::Denied, Outcome::Failed][i % 3];
        let project = (i % 4 == 0).then_some((10 + (i % 3) as i64, "api-server"));
        add(
            &app,
            actions[i % 4],
            people[i % 3],
            &format!("target-{}", i % 10),
            outcome,
            project,
        )
        .await?;
    }
    let all = |q: &str| {
        let q = q.to_owned();
        let app = app.clone();
        let boss = boss.clone();
        async move {
            let mut got = Vec::new();
            let mut cursor = String::new();
            loop {
                let (code, page, body) = call(
                    &app,
                    get(&format!("/api/v1/audit?limit=7&cursor={cursor}&{q}"), &boss),
                )
                .await?;
                assert_eq!(code, StatusCode::OK, "{q}: {body}");
                got.extend(ids(&page));
                match page["next"].as_str() {
                    Some(n) => cursor = n.to_owned(),
                    None => return anyhow::Ok(got),
                }
            }
        }
    };
    let sql = |where_: &str| {
        let q = format!(
            "SELECT id FROM audit_entries WHERE {where_} ORDER BY created_at DESC, id DESC"
        );
        let app = app.clone();
        async move {
            anyhow::Ok(
                sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(q))
                    .fetch_all(&app.db)
                    .await?,
            )
        }
    };
    for (query, where_) in [
        ("category=runners", "category = 'runners'"),
        ("outcome=denied", "outcome = 'denied'"),
        (
            "category=auth&outcome=failed",
            "category = 'auth' AND outcome = 'failed'",
        ),
        (
            "actor=user:1&action=project.created",
            "actor_id = 1 AND action = 'project.created'",
        ),
        ("target=user:7", "target_id = 7"),
        ("project=11", "project_id = 11"),
        (
            "project=11&outcome=success",
            "project_id = 11 AND outcome = 'success'",
        ),
        ("error_kind=forbidden", "error_kind = 'forbidden'"),
        (
            "via=session&category=users",
            "via = 'session' AND category = 'users'",
        ),
        ("from=0&to=99999999999", "1 = 1"),
        ("from=99999999999", "1 = 0"),
        ("q=priya", "actor_name = 'Priya'"),
        (
            "q=priya+disabled",
            "actor_name = 'Priya' AND action = 'user.disabled'",
        ),
        ("q=target-3", "target_name = 'target-3'"),
        (
            "q=PRIYA&outcome=denied&category=users",
            "actor_name = 'Priya' AND outcome = 'denied' AND category = 'users'",
        ),
        ("q=login+failed", "action = 'auth.login_failed'"),
        ("q=%25", "0 = 1"),
        ("q=_", "0 = 1"),
        ("q=nobody-by-this-name", "0 = 1"),
    ] {
        let got = all(query).await?;
        let want = sql(where_).await?;
        assert_eq!(got, want, "{query}");
    }
    // A wrong value is refused, not ignored.
    for bad in [
        "category=nonsense",
        "outcome=maybe",
        "actor=user:x",
        "target=project",
        "cursor=abc",
        "limit=x",
    ] {
        let (code, ..) = call(&app, get(&format!("/api/v1/audit?{bad}"), &boss)).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (_, huge, _) = call(&app, get("/api/v1/audit?limit=100000", &boss)).await?;
    assert!(ids(&huge).len() <= 100);
    done(dir)
}

/// Gives the seeded entries the hashes of a chain, one after the other from the first, and says
/// where the chain ends. Every entry is chained, so the check of the whole log has something to
/// check: it walks a real chain of 100,000.
async fn chain_the_seed(app: &App) -> anyhow::Result<()> {
    use crate::server::audit::chain;
    let access = Access::system();
    let (mut last, mut prev) = (0, String::new());
    let mut hashes = Vec::new();
    loop {
        let rows = maintain_rows(app, &access, last).await?;
        if rows.is_empty() {
            break;
        }
        for mut row in rows {
            row.prev_hash = prev.clone();
            prev = chain::entry_hash(&row, &[]);
            hashes.push((row.id, row.prev_hash, prev.clone()));
            last = row.id;
        }
    }
    // The log refuses to be rewritten, for good reason: this seed is made before there is a log.
    sqlx::raw_sql("DROP TRIGGER audit_entries_no_update")
        .execute(&app.db)
        .await?;
    let mut tx = app.db.begin().await?;
    for (id, before, hash) in hashes {
        sqlx::query("UPDATE audit_entries SET prev_hash = ?, entry_hash = ? WHERE id = ?")
            .bind(before)
            .bind(hash)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE audit_chain SET head_id = ?, head_hash = ?")
        .bind(last)
        .bind(&prev)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

async fn maintain_rows(
    app: &App,
    access: &Access,
    after: i64,
) -> anyhow::Result<Vec<crate::server::db::audit::Stored>> {
    Ok(crate::server::db::audit::maintain::entries_after(&app.store, access, after, 5000).await?)
}

/// 100,000 entries and 500,000 events, from SQL: the speed is that of the statements.
async fn seed(app: &App) -> anyhow::Result<()> {
    let base = now() - 100_000 * 30;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100000)
         INSERT INTO audit_entries
           (id, created_at, action, category, outcome, actor_kind, actor_id, actor_name, via,
            target_kind, target_id, target_name, project_id, project_name, schema_version)
         SELECT i, ?1 + i * 30,
           CASE i % 5 WHEN 0 THEN 'user.disabled' WHEN 1 THEN 'project.updated' WHEN 2 THEN 'auth.login'
                      WHEN 3 THEN 'runner.paused' ELSE 'member.added' END,
           CASE i % 5 WHEN 0 THEN 'users' WHEN 1 THEN 'projects' WHEN 2 THEN 'auth'
                      WHEN 3 THEN 'runners' ELSE 'users' END,
           CASE WHEN i % 17 = 0 THEN 'denied' WHEN i % 11 = 0 THEN 'failed' ELSE 'success' END,
           'user', 1 + i % 50, 'user' || (1 + i % 50), 'session',
           'project', 1 + i % 200, 'project-' || (1 + i % 200), 1 + i % 200, 'project-' || (1 + i % 200), 1
         FROM n",
    )
    .bind(base)
    .execute(&app.db)
    .await?;
    chain_the_seed(app).await?;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500000)
         INSERT INTO events
           (created_at, last_occurred_at, action, category, actor_kind, actor_id, actor_name, target_kind,
            target_id, target_name, project_id, project_name, value)
         SELECT ?1 + i * 6, ?1 + i * 6,
           CASE i % 4 WHEN 0 THEN 'run.succeeded' WHEN 1 THEN 'run.failed' WHEN 2 THEN 'run.created'
                      ELSE 'runner.online' END,
           CASE i % 4 WHEN 3 THEN 'runners' ELSE 'runs' END,
           'runner', 1 + i % 20, 'build-' || (1 + i % 20), 'run', i, '#' || i,
           CASE WHEN i % 4 = 3 THEN NULL ELSE 1 + i % 200 END,
           CASE WHEN i % 4 = 3 THEN '' ELSE 'project-' || (1 + i % 200) END, ''
         FROM n",
    )
    .bind(base)
    .execute(&app.db)
    .await?;
    Ok(())
}

async fn plan(app: &App, sql: &str, binds: &[Value]) -> anyhow::Result<String> {
    let mut q = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {sql}"
    )));
    for b in binds {
        q = match b {
            Value::Number(n) => q.bind(n.as_i64().unwrap_or(0)),
            other => q.bind(other.as_str().unwrap_or_default().to_owned()),
        };
    }
    let rows = q.fetch_all(&app.db).await?;
    Ok(rows.into_iter().map(|r| r.3).collect::<Vec<_>>().join("; "))
}

/// The bound for one page of one question on a log this size, in a build without
/// optimisation, on the host the tests run on.
const BOUND: Duration = Duration::from_millis(100);

#[tokio::test]
#[ignore = "seeds 600,000 rows and loads the host for 15 s: CI runs it alone, `cargo test -- --ignored a_log_of_this_size`"]
async fn a_log_of_this_size_is_read_by_index_and_within_the_bound() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let began = Instant::now();
    seed(&app).await?;
    eprintln!(
        "seeded 100000 entries and 500000 events in {:?}",
        began.elapsed()
    );
    let project = project(&app, "project-17").await?;
    let (ann, ann_cookie) = user(&app, "ann", false).await?;
    member(&app, ann, project, "viewer").await?;
    sqlx::query("UPDATE events SET project_id = ? WHERE id % 1000 = 0 AND project_id IS NOT NULL")
        .bind(project)
        .execute(&app.db)
        .await?;
    let (mid_at, mid_id): (i64, i64) =
        sqlx::query_as("SELECT created_at, id FROM audit_entries WHERE id = 60000")
            .fetch_one(&app.db)
            .await?;
    let (from, to) = (mid_at, mid_at + 3600);

    // The statements, and what the database says it will do with them.
    let cases: [(&str, Filter, Option<read::Cursor>, Vec<Value>); 8] = [
        (
            "everything",
            Filter::default(),
            None,
            vec![json!(51), json!(0)],
        ),
        (
            "a deep page",
            Filter::default(),
            Some((mid_at, mid_id)),
            vec![json!(mid_at), json!(mid_id), json!(51), json!(0)],
        ),
        (
            "one category",
            Filter {
                category: Some(Category::Users),
                ..Filter::default()
            },
            None,
            vec![json!("users"), json!(51), json!(0)],
        ),
        (
            "one outcome",
            Filter {
                outcome: Some(Outcome::Denied),
                ..Filter::default()
            },
            None,
            vec![json!("denied"), json!(51), json!(0)],
        ),
        (
            "one actor",
            Filter {
                actor: Some((ActorKind::User, Some(7))),
                ..Filter::default()
            },
            None,
            vec![json!("user"), json!(7), json!(51), json!(0)],
        ),
        (
            "one project",
            Filter {
                project: Some(17),
                ..Filter::default()
            },
            None,
            vec![json!(17), json!(51), json!(0)],
        ),
        (
            "one target",
            Filter {
                target: Some((TargetKind::Project, 17)),
                ..Filter::default()
            },
            None,
            vec![json!("project"), json!(17), json!(51), json!(0)],
        ),
        (
            "a time range",
            Filter {
                from: Some(from),
                to: Some(to),
                ..Filter::default()
            },
            None,
            vec![json!(from), json!(to), json!(51), json!(0)],
        ),
    ];
    for (what, filter, cursor, binds) in cases {
        let window = read::Window {
            seek: cursor.map_or(read::Seek::Start, read::Seek::After),
            ..read::Window::first(50)
        };
        let sql = read::audit_page_sql(&filter, &window);
        let how = plan(&app, &sql, &binds).await?;
        assert!(
            how.contains("USING INDEX") || how.contains("USING COVERING INDEX"),
            "{what}: {how}"
        );
        assert!(!how.contains("TEMP B-TREE"), "{what}: {how}");
        let began = Instant::now();
        let rows = read::audit_page(&app.store, &Access::system(), &filter, &window)
            .await?
            .rows;
        let took = began.elapsed();
        eprintln!("audit, {what}: {} rows in {took:?}, {how}", rows.len());
        assert!(took < BOUND, "{what} took {took:?}");
        assert!(!rows.is_empty(), "{what}");
    }
    let sys = Access::system();
    let events: [(&str, Access, Scope, Filter); 4] = [
        ("everything", sys, Scope::All, Filter::default()),
        (
            "one category",
            sys,
            Scope::All,
            Filter {
                category: Some(Category::Runners),
                ..Filter::default()
            },
        ),
        (
            "one project",
            sys,
            Scope::All,
            Filter {
                project: Some(17),
                ..Filter::default()
            },
        ),
        (
            "a member's project",
            Access::Member { user: ann },
            Scope::Project(project),
            Filter::default(),
        ),
    ];
    for (what, access, scope, filter) in events {
        let sql = read::event_page_sql(&access, scope, &filter, &read::Window::first(50));
        let binds: Vec<Value> = match (scope, &filter) {
            (Scope::Project(p), _) => vec![json!(p), json!(ann), json!(51), json!(0)],
            (_, f) if f.category.is_some() => vec![json!("runners"), json!(51), json!(0)],
            (_, f) if f.project.is_some() => vec![json!(17), json!(51), json!(0)],
            _ => vec![json!(51), json!(0)],
        };
        let how = plan(&app, &sql, &binds).await?;
        assert!(
            how.contains("USING INDEX") || how.contains("USING COVERING INDEX"),
            "{what}: {how}"
        );
        assert!(!how.contains("TEMP B-TREE"), "{what}: {how}");
        let began = Instant::now();
        let rows = read::event_page(
            &app.store,
            &access,
            scope,
            &filter,
            &read::Window::first(50),
        )
        .await?
        .rows;
        let took = began.elapsed();
        eprintln!("events, {what}: {} rows in {took:?}, {how}", rows.len());
        assert!(took < BOUND, "{what} took {took:?}");
        assert!(!rows.is_empty(), "{what}");
    }

    // The same through the routes, with the work of views and names on top.
    for (what, uri, cookie) in [
        ("audit page", "/api/v1/audit?limit=50".to_owned(), &boss),
        (
            "audit, filtered",
            "/api/v1/audit?limit=50&category=users&outcome=denied&project=17".to_owned(),
            &boss,
        ),
        (
            "audit, new",
            format!("/api/v1/audit?newer_than={}", 101_000 - 40),
            &boss,
        ),
        ("events page", "/api/v1/events?limit=50".to_owned(), &boss),
        (
            "events, filtered",
            "/api/v1/events?limit=50&category=runs&project=17".to_owned(),
            &boss,
        ),
        (
            "events of a project",
            format!("/api/v1/projects/{project}/events?limit=50"),
            &ann_cookie,
        ),
        ("integrity", "/api/v1/audit/integrity".to_owned(), &boss),
    ] {
        let began = Instant::now();
        let (code, ..) = call(&app, get(&uri, cookie)).await?;
        let took = began.elapsed();
        eprintln!("{what}: {code} in {took:?}");
        assert_eq!(code, StatusCode::OK, "{what}");
        assert!(took < BOUND, "{what} took {took:?}");
    }
    // A search reads every row: it is allowed more, and is still a single scan.
    let began = Instant::now();
    let (_, found, _) = call(
        &app,
        get("/api/v1/audit?q=project-17+denied&limit=50", &boss),
    )
    .await?;
    let took = began.elapsed();
    eprintln!("audit search: {} rows in {took:?}", ids(&found).len());
    assert!(took < Duration::from_millis(500), "a search took {took:?}");

    // Nothing holds the one connection for long: while the whole log is checked, and while it
    // is exported, a statement of someone else waits for a page and no more.
    for work in ["verify", "export"] {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let probe = {
            let (app, stop) = (app.clone(), stop.clone());
            tokio::spawn(async move {
                let mut worst = Duration::ZERO;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let began = Instant::now();
                    let _ = sqlx::query_scalar::<_, i64>("SELECT 1")
                        .fetch_one(&app.db)
                        .await;
                    worst = worst.max(began.elapsed());
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                worst
            })
        };
        let began = Instant::now();
        if work == "verify" {
            let v = maintain::verify(&app, &Access::system(), true, false).await?;
            assert_eq!((v.broken, v.checked), (None, 100_000));
        } else {
            let (code, _, body) = call(
                &app,
                post("/api/v1/audit/export", &boss, &json!({"format": "csv"})),
            )
            .await?;
            assert_eq!(code, StatusCode::OK);
            assert_eq!(
                body.lines().count() as i64,
                50_000 + 1,
                "the export stops at its cap"
            );
        }
        let whole = began.elapsed();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let worst = probe.await?;
        eprintln!(
            "{work} of 100000 entries took {whole:?}; another statement waited {worst:?} at worst"
        );
        assert!(
            worst < Duration::from_millis(250),
            "{work}: another statement waited {worst:?}"
        );
    }
    done(dir)
}

#[tokio::test]
async fn a_list_can_be_counted_numbered_turned_round_and_kept_in_bounds() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    for i in 0..57 {
        let who = ["Priya", "Sam"][i % 2];
        add(&app, "user.disabled", who, "raj", Outcome::Success, None).await?;
    }
    let head = count(&app, "SELECT head_id FROM audit_chain").await?;
    let page = |q: &str| {
        let (app, boss, q) = (app.clone(), boss.clone(), q.to_owned());
        async move { anyhow::Ok(call(&app, get(&format!("/api/v1/audit?{q}"), &boss)).await?) }
    };

    // Counted, and numbered: 25 to a page of 57, the last one short.
    let (code, p1, _) = page("limit=25").await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        (
            p1["total"].as_i64(),
            p1["total_capped"].as_bool(),
            p1["page"].as_i64(),
            p1["size"].as_i64()
        ),
        (Some(57), Some(false), Some(1), Some(25))
    );
    assert_eq!(ids(&p1), (head - 24..=head).rev().collect::<Vec<_>>());
    let (_, p3, _) = page("limit=25&page=3").await?;
    assert_eq!(ids(&p3), (head - 56..=head - 50).rev().collect::<Vec<_>>());
    assert_eq!((p3["next"].is_null(), p3["prev"].is_null()), (true, false));
    let (_, p2, _) = page("limit=25&page=2").await?;
    assert_eq!(ids(&p2).len(), 25);
    assert_eq!(p2["total"], 57);
    // A filter narrows the count.
    let (_, narrowed, _) = page("limit=10&actor=user:1&q=sam").await?;
    assert_eq!(narrowed["total"], 28);

    // Oldest first.
    let (_, oldest, _) = page("limit=5&sort=asc").await?;
    assert_eq!(ids(&oldest), (1..=5).collect::<Vec<_>>());
    assert_eq!(oldest["total"], 57);

    // Walked forward by cursor and back again: the same pages, as they were.
    let (mut forward, mut cursor) = (vec![ids(&p1)], p1["next"].as_str().map(str::to_owned));
    while let Some(c) = cursor {
        let (_, next, _) = page(&format!("limit=25&cursor={c}")).await?;
        assert!(
            next["total"].is_null(),
            "a page after a cursor is not counted"
        );
        forward.push(ids(&next));
        cursor = next["next"].as_str().map(str::to_owned);
        if cursor.is_none() {
            let mut back = vec![ids(&next)];
            let mut at = next["prev"].as_str().map(str::to_owned);
            while let Some(c) = at {
                let (_, before, _) = page(&format!("limit=25&cursor={c}&direction=prev")).await?;
                back.push(ids(&before));
                at = before["prev"].as_str().map(str::to_owned);
            }
            back.reverse();
            assert_eq!(back, forward);
        }
    }
    assert_eq!(
        forward.iter().map(Vec::len).collect::<Vec<_>>(),
        [25, 25, 7]
    );
    // The same, oldest first.
    let (_, first, _) = page("limit=30&sort=asc").await?;
    let (_, second, _) = page(&format!(
        "limit=30&sort=asc&cursor={}",
        first["next"].as_str().unwrap_or_default()
    ))
    .await?;
    assert_eq!(ids(&first).len() + ids(&second).len(), 57);
    assert_eq!(ids(&second)[0], 31);
    let (_, back, _) = page(&format!(
        "limit=30&sort=asc&direction=prev&cursor={}",
        second["prev"].as_str().unwrap_or_default()
    ))
    .await?;
    assert_eq!(ids(&back), ids(&first));

    // Out of bounds is refused, not guessed at.
    for bad in [
        "sort=sideways",
        "direction=up&cursor=1.1",
        "page=0&limit=0",
        "from=500&to=100",
        "from=5&to=5",
        "limit=25&page=401",
    ] {
        let (code, ..) = page(bad).await?;
        let expect = if bad.starts_with("page=0") {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        assert_eq!(code, expect, "{bad}");
    }
    done(dir)
}

#[tokio::test]
async fn the_filters_offer_what_there_is_to_filter_by() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    for (action, id, who, project) in [
        ("user.disabled", 1, "Priya", (4, "api-server")),
        ("user.disabled", 2, "Sam", (9, "billing")),
        ("user.enabled", 1, "Priya", (4, "api-server-renamed")),
    ] {
        let actor = Actor {
            kind: ActorKind::User,
            id: Some(id),
            name: who.to_owned(),
            ..Actor::system()
        };
        let entry = Entry::new(action, actor).project(project.0, project.1);
        let db = &app.store;
        change(db, entry).await?;
    }
    let (code, f, _) = call(&app, get("/api/v1/audit/facets", &boss)).await?;
    assert_eq!(code, StatusCode::OK);
    let names = |v: &Value, key: &str| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .map(|e| e[key].as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    // Who appears, the one who acted last first.
    assert_eq!(names(&f["actors"], "name"), ["Priya", "Sam"]);
    // A project is as it was last called there.
    let projects = names(&f["projects"], "name");
    assert!(
        projects.contains(&"api-server-renamed".to_owned())
            && projects.contains(&"billing".to_owned())
    );
    assert!(!projects.contains(&"api-server".to_owned()));
    let actions = names(&f["actions"], "id");
    assert!(
        actions.contains(&"user.disabled".to_owned())
            && actions.contains(&"project.pipeline_changed".to_owned())
    );
    assert!(
        !actions.contains(&"run.succeeded".to_owned()),
        "the audit log's actions, not the events'"
    );
    let labels = names(&f["actions"], "label");
    assert!(labels.contains(&"Disabled a user".to_owned()), "{labels:?}");
    assert_eq!(f["outcomes"], json!(["success", "denied", "failed"]));
    assert!(
        f["vias"]
            .as_array()
            .is_some_and(|v| v.contains(&json!("api_token")))
    );
    let (_, e, _) = call(&app, get("/api/v1/audit/facets?log=events", &boss)).await?;
    assert!(names(&e["actions"], "id").contains(&"run.succeeded".to_owned()));
    assert_eq!(
        call(&app, get("/api/v1/audit/facets?log=other", &boss))
            .await?
            .0,
        StatusCode::BAD_REQUEST
    );
    done(dir)
}

#[tokio::test]
async fn a_chained_log_is_checked_at_speed() -> anyhow::Result<()> {
    use super::super::chain::{self, Stored, StoredChange};
    let (app, dir) = test_app().await?;
    // 20,000 entries with real hashes, one change on every third: what the check has to do.
    let began = Instant::now();
    let mut tx = app.db.begin().await?;
    let mut prev = String::new();
    for id in 1..=20_000_i64 {
        let mut e = Stored {
            id,
            created_at: now() - 20_000 + id,
            action: "user.disabled".into(),
            category: "users".into(),
            outcome: "success".into(),
            error_kind: String::new(),
            actor_kind: "user".into(),
            actor_id: Some(1 + id % 40),
            actor_name: format!("user{}", 1 + id % 40),
            actor_role: "admin".into(),
            actor_is_admin: true,
            via: "session".into(),
            credential_id: None,
            target_kind: Some("user".into()),
            target_id: Some(id % 500),
            target_name: format!("target{}", id % 500),
            project_id: None,
            project_name: String::new(),
            client_address: None,
            user_agent: String::new(),
            request_id: String::new(),
            note: String::new(),
            change_count: i64::from(id % 3 == 0),
            changes_omitted: 0,
            schema_version: 1,
            prev_hash: prev.clone(),
            entry_hash: String::new(),
        };
        let changes: Vec<StoredChange> = (id % 3 == 0)
            .then(|| StoredChange {
                audit_entry_id: id,
                position: 0,
                field: "disabled".into(),
                value_type: "bool".into(),
                before_value: Some("false".into()),
                after_value: Some("true".into()),
                is_secret: false,
                before_truncated: false,
                after_truncated: false,
            })
            .into_iter()
            .collect();
        e.entry_hash = chain::entry_hash(&e, &changes);
        sqlx::query(
            "INSERT INTO audit_entries (id, created_at, action, category, outcome, actor_kind, actor_id, actor_name,
               actor_role, actor_is_admin, via, target_kind, target_id, target_name, change_count, schema_version, prev_hash, entry_hash)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(e.id).bind(e.created_at).bind(&e.action).bind(&e.category).bind(&e.outcome).bind(&e.actor_kind)
        .bind(e.actor_id).bind(&e.actor_name).bind(&e.actor_role).bind(e.actor_is_admin).bind(&e.via)
        .bind(&e.target_kind).bind(e.target_id).bind(&e.target_name).bind(e.change_count).bind(e.schema_version)
        .bind(&e.prev_hash).bind(&e.entry_hash)
        .execute(&mut *tx)
        .await?;
        for c in &changes {
            sqlx::query("INSERT INTO audit_changes (audit_entry_id, position, field, value_type, before_value, after_value) VALUES (?, 0, ?, ?, ?, ?)")
                .bind(c.audit_entry_id).bind(&c.field).bind(&c.value_type).bind(&c.before_value).bind(&c.after_value)
                .execute(&mut *tx)
                .await?;
        }
        prev = e.entry_hash;
    }
    sqlx::query("UPDATE audit_chain SET head_id = 20000, head_hash = ?")
        .bind(&prev)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    eprintln!("wrote 20000 chained entries in {:?}", began.elapsed());

    let began = Instant::now();
    let v = maintain::verify(&app, &Access::system(), true, false).await?;
    let took = began.elapsed();
    eprintln!("checked 20000 chained entries in {took:?}");
    assert_eq!((v.broken, v.checked, v.verified_id), (None, 20_000, 20_000));
    // The check of 100,000, at this rate, is a few seconds, and holds no connection for long.
    assert!(took < Duration::from_secs(20), "{took:?}");
    // And one entry of it changed is found.
    sqlx::raw_sql("DROP TRIGGER audit_entries_no_update; UPDATE audit_entries SET actor_name = 'x' WHERE id = 12345;")
        .execute(&app.db)
        .await?;
    assert_eq!(
        maintain::verify(&app, &Access::system(), true, false)
            .await?
            .broken
            .map(|b| b.id),
        Some(12_345)
    );
    done(dir)
}
