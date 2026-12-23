//! The leak-matrix entries and seed rows of `db::audit`.
//!
//! What is project-owned here: the events of a project (members read them), and the name or the
//! facts of a project and of a run. Those are matrix reads. The audit log, the chain, the
//! settings and the detector states are for admins and the log upkeep: each of those functions
//! is an `Entry::open` AND listed in [`admin_only`], where a test calls it as everyone and
//! checks that only an administrator (or the system) gets an answer. The writes of the log
//! append for whoever acted and are open.

use super::{EVERYONE, Entry, Fixture, Who};
use crate::server::audit::types::TargetKind;
use crate::server::db::audit::read::{Filter, Scope, Seen, Window};
use crate::server::db::audit::{Atomic, Settings, Stored, maintain, names, read, write};
use crate::server::db::{Access, Db, Result};
use std::future::Future;
use std::pin::Pin;

/// Events of each project, and the runs the names and facts are looked up by. The events carry
/// an action of their own: other areas seed events too, and the matrix counts only these.
const EVENTS_PER_PROJECT: usize = 2;
const MARK: &str = "leak.audit_matrix";
const RUN_BASE: i64 = 7000;

fn mine() -> Filter {
    Filter {
        action: Some(MARK.to_owned()),
        ..Filter::default()
    }
}

pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    for (i, project) in f.projects.iter().enumerate() {
        let name = ["alpha", "bravo", "charlie"][i];
        for n in 0..2 {
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO audit_entries
                   (created_at, action, category, actor_kind, actor_name, project_id, project_name)
                 VALUES (?, 'project.updated', 'projects', 'user', 'admin', ?, ?) RETURNING id",
            )
            .bind(100 + n)
            .bind(project)
            .bind(name)
            .fetch_one(f.pool())
            .await?;
            sqlx::query(
                "INSERT INTO audit_changes (audit_entry_id, position, field, value_type, after_value)
                 VALUES (?, 0, 'name', 'text', ?)",
            )
            .bind(id)
            .bind(name)
            .execute(f.pool())
            .await?;
            sqlx::query(
                "INSERT INTO events
                   (created_at, last_occurred_at, action, category, actor_kind, project_id, project_name)
                 VALUES (?1, ?1, ?4, 'runs', 'system', ?2, ?3)",
            )
            .bind(100 + n)
            .bind(project)
            .bind(name)
            .bind(MARK)
            .execute(f.pool())
            .await?;
        }
        sqlx::query(
            "INSERT INTO runs (id, project_id, number, state, created_at) VALUES (?1, ?2, ?1, 'queued', 0)",
        )
        .bind(RUN_BASE + i as i64)
        .bind(project)
        .execute(f.pool())
        .await?;
    }
    // Events of no project: only admins read them.
    for n in 0..2 {
        sqlx::query(
            "INSERT INTO events (created_at, last_occurred_at, action, category, actor_kind)
             VALUES (?1, ?1, ?2, 'runners', 'system')",
        )
        .bind(100 + n)
        .bind(MARK)
        .execute(f.pool())
        .await?;
    }
    sqlx::query("INSERT INTO event_states (state_key, state_value, changed_at) VALUES ('runner:1', 'online', 0)")
        .execute(f.pool())
        .await?;
    // The chain's record agrees with the rows that were put in.
    sqlx::query("UPDATE audit_chain SET head_id = (SELECT MAX(id) FROM audit_entries)")
        .execute(f.pool())
        .await?;
    Ok(())
}

/// The project of run `RUN_BASE + i`.
fn run_id(i: usize) -> i64 {
    RUN_BASE + i as i64
}

fn project_of(f: &Fixture, run: i64) -> i64 {
    f.pid(usize::try_from(run - RUN_BASE).unwrap_or(usize::MAX))
}

pub fn entries() -> Vec<Entry> {
    let mut all = vec![
        // ---- Events: members read their own project's.
        Entry::read(
            "audit::read::event_page",
            EVENTS_PER_PROJECT,
            |f, a| async move {
                let mut seen = Vec::new();
                for index in 0..=3 {
                    let page = read::event_page(
                        &f.db,
                        &a,
                        Scope::Project(f.pid(index)),
                        &mine(),
                        &Window::first(100),
                    )
                    .await?;
                    seen.extend(page.rows.iter().map(|r| r.project_id.unwrap_or(-1)));
                }
                Ok(seen)
            },
        )
        .users_only(),
        Entry::read(
            "audit::read::event_count",
            EVENTS_PER_PROJECT,
            |f, a| async move {
                let mut seen = Vec::new();
                for index in 0..=3 {
                    let p = f.pid(index);
                    let n = read::event_count(&f.db, &a, Scope::Project(p), &mine(), 100).await?;
                    seen.extend(std::iter::repeat_n(p, usize::try_from(n)?));
                }
                Ok(seen)
            },
        )
        .users_only(),
        Entry::read(
            "audit::read::event_one",
            EVENTS_PER_PROJECT,
            |f, a| async move {
                let events: Vec<(i64, i64)> = sqlx::query_as(
                    "SELECT id, project_id FROM events WHERE action = ? AND project_id IS NOT NULL",
                )
                .bind(MARK)
                .fetch_all(f.pool())
                .await?;
                let mut seen = Vec::new();
                // Every event, asked for in the scope of every project and of one that is not there:
                // an id of another project's is as good as none.
                for (id, _) in events {
                    for index in 0..=3 {
                        if let Some(row) =
                            read::event_one(&f.db, &a, Scope::Project(f.pid(index)), id).await?
                        {
                            seen.push(row.project_id.unwrap_or(-1));
                            anyhow::ensure!(
                                row.project_id == Some(f.pid(index)),
                                "event {id} came back for another project's scope"
                            );
                        }
                    }
                }
                Ok(seen)
            },
        )
        .users_only(),
        // ---- Names and facts of what belongs to a project.
        Entry::read("audit::names::name_of", 2, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                let p = f.pid(index);
                if !names::name_of(&f.db, &a, TargetKind::Project, p)
                    .await?
                    .is_empty()
                {
                    seen.push(p);
                }
                let run = run_id(index);
                if !names::name_of(&f.db, &a, TargetKind::Run, run)
                    .await?
                    .is_empty()
                {
                    seen.push(project_of(&f, run));
                }
            }
            Ok(seen)
        }),
        Entry::read("audit::names::current_names", 2, |f, a| async move {
            let projects: Vec<i64> = (0..=3).map(|i| f.pid(i)).collect();
            let runs: Vec<i64> = (0..=3).map(run_id).collect();
            let mut seen: Vec<i64> = names::current_names(&f.db, &a, "project", &projects)
                .await?
                .into_keys()
                .collect();
            seen.extend(
                names::current_names(&f.db, &a, "run", &runs)
                    .await?
                    .into_keys()
                    .map(|run| project_of(&f, run)),
            );
            Ok(seen)
        }),
        Entry::read("audit::names::project_name", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if names::project_name(&f.db, &a, f.pid(index))
                    .await?
                    .is_some()
                {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        Entry::read("audit::names::project_names", 1, |f, a| async move {
            let ids: Vec<i64> = (0..=3).map(|i| f.pid(i)).collect();
            let found = names::project_names(&f.db, &a, &ids).await?;
            // The fixture names its projects alpha, bravo, charlie, in that order.
            Ok(found
                .iter()
                .filter_map(|n| ["alpha", "bravo", "charlie"].iter().position(|m| m == n))
                .map(|i| f.pid(i))
                .collect())
        }),
        Entry::read("audit::names::project_of_run", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if let Some((project, _)) = names::project_of_run(&f.db, &a, run_id(index)).await? {
                    seen.push(project);
                }
            }
            Ok(seen)
        }),
        Entry::read("audit::names::run_facts", 1, |f, a| async move {
            let mut seen = Vec::new();
            for index in 0..=3 {
                if let Some(facts) = names::run_facts(&f.db, &a, run_id(index)).await? {
                    seen.push(facts.project_id);
                }
            }
            Ok(seen)
        }),
        // ---- Not project data.
        Entry::open(
            "audit::write::insert_entry",
            "appends an entry for whoever acted (a failed sign-in has no one); nothing is read back",
        ),
        Entry::open(
            "audit::write::insert_event",
            "appends an event for whoever acted or whatever happened; nothing is read back",
        ),
        Entry::open(
            "audit::write::transition",
            "the last state a detector saw, by its own key: not owned by a project",
        ),
        Entry::open(
            "audit::names::runner_name",
            "a runner's name: runners belong to no project",
        ),
        Entry::open(
            "audit::names::user_name",
            "a user's name: users belong to no project",
        ),
        Entry::open(
            "audit::names::user_by_email",
            "the lookup by the name typed at sign-in, before anyone is signed in",
        ),
        Entry::open(
            "audit::names::user_is_admin",
            "a flag of a user: users belong to no project",
        ),
    ];
    // The admin-only functions.
    all.extend(admin_only().into_iter().map(|(name, _)| {
        Entry::open(
            name,
            "admin only: refuses every access that is not an administrator or the system (the test in this file)",
        )
    }));
    all
}

// ---- The functions that are for admins and the upkeep of the logs.

type Call =
    Box<dyn Fn(Fixture, Access) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

fn gated<F, Fut, T>(name: &'static str, run: F) -> (&'static str, Call)
where
    F: Fn(Fixture, Access) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<T>> + Send + 'static,
{
    (
        name,
        Box::new(move |f, a| {
            let done = run(f, a);
            Box::pin(async move { done.await.map(|_| ()) })
        }),
    )
}

fn admin_only() -> Vec<(&'static str, Call)> {
    let filter = Filter::default;
    let window = || Window::first(10);
    vec![
        gated("audit::read::audit_page", move |f, a| async move {
            read::audit_page(&f.db, &a, &filter(), &window()).await
        }),
        gated("audit::read::audit_export", move |f, a| async move {
            read::audit_export(&f.db, &a, &filter(), 0, 10).await
        }),
        gated("audit::read::audit_count", move |f, a| async move {
            read::audit_count(&f.db, &a, &filter(), 10).await
        }),
        gated("audit::read::audit_one", |f, a| async move {
            read::audit_one(&f.db, &a, 1).await
        }),
        gated("audit::read::changes_of", |f, a| async move {
            read::changes_of(&f.db, &a, 1).await
        }),
        gated("audit::read::changes_between", |f, a| async move {
            read::changes_between(&f.db, &a, 1, 10).await
        }),
        gated("audit::read::changes_brief", |f, a| async move {
            read::changes_brief(&f.db, &a, &[1, 2]).await
        }),
        gated("audit::read::count_since", |f, a| async move {
            read::count_since(&f.db, &a, "project.updated", 1, 0).await
        }),
        gated("audit::read::seen_since", |f, a| async move {
            read::seen_since(&f.db, &a, "project.updated", &Seen::default(), 0).await
        }),
        gated("audit::read::listed_since", |f, a| async move {
            read::listed_since(&f.db, &a, "project.updated", None, "", 0).await
        }),
        gated("audit::read::recent_count", |f, a| async move {
            read::recent_count(&f.db, &a, "project.updated", None, 0, 10).await
        }),
        gated("audit::read::actor_facets", |f, a| async move {
            read::actor_facets(&f.db, &a, false).await
        }),
        gated("audit::read::project_facets", |f, a| async move {
            read::project_facets(&f.db, &a, true).await
        }),
        gated("audit::read::states", |f, a| async move {
            read::states(&f.db, &a, "runner:").await
        }),
        gated("audit::read::state_of", |f, a| async move {
            read::state_of(&f.db, &a, "runner:1").await
        }),
        gated("audit::maintain::chain_state", |f, a| async move {
            maintain::chain_state(&f.db, &a).await
        }),
        gated("audit::maintain::settings", |f, a| async move {
            maintain::settings(&f.db, &a).await
        }),
        gated("audit::maintain::set_settings", |f, a| async move {
            let s = Settings {
                event_retention_days: 90,
                event_max_rows: 1_000_000,
                audit_retention_days: 0,
            };
            maintain::set_settings(&f.db, &a, &s).await
        }),
        gated("audit::maintain::mark_exported", |f, a| async move {
            maintain::mark_exported(&f.db, &a, 0, 0).await
        }),
        gated("audit::maintain::entries_after", |f, a| async move {
            maintain::entries_after(&f.db, &a, 0, 10).await
        }),
        gated("audit::maintain::entry_hash_of", |f, a| async move {
            maintain::entry_hash_of(&f.db, &a, 1).await
        }),
        gated("audit::maintain::declared_prune", |f, a| async move {
            maintain::declared_prune(&f.db, &a).await
        }),
        gated("audit::maintain::record_sound", |f, a| async move {
            maintain::record_sound(&f.db, &a, 0, "", 0, false).await
        }),
        gated("audit::maintain::record_broken", |f, a| async move {
            maintain::record_broken(&f.db, &a, 0, 0, "x").await
        }),
        gated("audit::maintain::remove_events_before", |f, a| async move {
            maintain::remove_events_before(&f.db, &a, 0, 10).await
        }),
        gated("audit::maintain::events_total", |f, a| async move {
            maintain::events_total(&f.db, &a).await
        }),
        gated("audit::maintain::remove_oldest_events", |f, a| async move {
            maintain::remove_oldest_events(&f.db, &a, 0).await
        }),
        gated("audit::maintain::prune_edge", |f, a| async move {
            maintain::prune_edge(&f.db, &a, 0, 0, 0).await
        }),
        gated("audit::maintain::remove_through", |f, a| async move {
            maintain::remove_through(&f.db, &a, 0, "").await
        }),
        gated("audit::names::runner_state", |f, a| async move {
            names::runner_state(&f.db, &a, f.runner_a).await
        }),
        gated("audit::names::runner_project_ids", |f, a| async move {
            names::runner_project_ids(&f.db, &a, f.runner_a).await
        }),
        gated("audit::names::runner_liveness", |f, a| async move {
            names::runner_liveness(&f.db, &a).await
        }),
    ]
}

/// An admin's token is not among them: it sees every project, but it does no admin work.
fn may_read_everything(who: Who) -> bool {
    super::administers(who)
}

#[tokio::test]
async fn the_log_functions_that_are_not_a_projects_answer_an_administrator_only()
-> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for (name, call) in admin_only() {
        for who in EVERYONE {
            let answer = call(f.clone(), f.access(who)).await;
            match (may_read_everything(who), &answer) {
                (true, Ok(())) => {}
                (false, Err(e)) if e.to_string().contains("admin access required") => {}
                (allowed, other) => {
                    anyhow::bail!("{name} as {who:?}: may answer: {allowed}, it said {other:?}")
                }
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_whole_event_log_is_for_admins_and_a_projects_for_its_members() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let first: i64 = sqlx::query_scalar("SELECT MIN(id) FROM events WHERE action = ?")
        .bind(MARK)
        .fetch_one(f.pool())
        .await?;
    let all = |who: Who| {
        let f = f.clone();
        async move {
            let a = f.access(who);
            let page = read::event_page(&f.db, &a, Scope::All, &mine(), &Window::first(100)).await;
            let count = read::event_count(&f.db, &a, Scope::All, &mine(), 100).await;
            let one = read::event_one(&f.db, &a, Scope::All, first).await;
            (page, count, one)
        }
    };
    for who in EVERYONE {
        let (page, count, one) = all(who).await;
        if may_read_everything(who) {
            // Three projects with two events, and two of no project.
            assert_eq!(page?.rows.len(), 3 * EVENTS_PER_PROJECT + 2, "{who:?}");
            assert_eq!(count?, 3 * EVENTS_PER_PROJECT as i64 + 2, "{who:?}");
            assert!(one?.is_some(), "{who:?}");
        } else {
            assert!(page.is_err() && count.is_err() && one.is_err(), "{who:?}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_entry_is_written_on_the_db_and_in_a_transaction() -> anyhow::Result<()> {
    // The writes are open, so what they do is checked here: on the database itself, in a
    // transaction that is kept, and in one that is dropped (nothing is left of it).
    async fn write_one(c: &impl Atomic) -> Result<i64> {
        let (stored, changes) = sample();
        write::insert_entry(c, &stored, &changes).await
    }
    fn sample() -> (Stored, Vec<crate::server::db::audit::StoredChange>) {
        let stored = Stored {
            id: 0,
            created_at: 1,
            action: "user.disabled".into(),
            category: "users".into(),
            outcome: "success".into(),
            error_kind: String::new(),
            actor_kind: "system".into(),
            actor_id: None,
            actor_name: String::new(),
            actor_role: String::new(),
            actor_is_admin: false,
            via: "system".into(),
            credential_id: None,
            target_kind: None,
            target_id: None,
            target_name: String::new(),
            project_id: None,
            project_name: String::new(),
            client_address: None,
            user_agent: String::new(),
            request_id: String::new(),
            note: String::new(),
            change_count: 0,
            changes_omitted: 0,
            schema_version: 1,
            prev_hash: String::new(),
            entry_hash: String::new(),
        };
        (stored, Vec::new())
    }
    let f = Fixture::new().await?;
    let head = head_of(&f.db).await?;
    assert_eq!(write_one(&f.db).await?, head + 1);
    let tx = f.db.begin().await?;
    assert_eq!(write_one(&tx).await?, head + 2);
    tx.commit().await?;
    let tx = f.db.begin().await?;
    assert_eq!(write_one(&tx).await?, head + 3);
    drop(tx);
    assert_eq!(head_of(&f.db).await?, head + 2);
    Ok(())
}

async fn head_of(db: &Db) -> Result<i64> {
    Ok(maintain::chain_state(db, &Access::system()).await?.head_id)
}
