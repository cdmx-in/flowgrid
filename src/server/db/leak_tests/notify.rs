//! The leak-matrix entries and seed rows of `db::notify`.
//!
//! Seed: one chat channel, "room", that every project may use and subscribes to. Per project
//! (index i): the subscription, the grant, run 40_000 + i with a queued message, and run 40_010 + i,
//! which has no message yet, for the functions that queue one.

use super::{EVERYONE, Entry, Fixture};
use crate::server::auth::Role;
use crate::server::db::notify::{self, Attempt, Subscribed};
use crate::server::notify::{Config, Rule};

pub async fn seed(f: &Fixture) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO notify_channels (id, name, kind, enabled, all_projects, secret, chat_hint)
         VALUES (1, 'room', 'chat', 1, 0, x'00', 'abcd')",
    )
    .execute(f.pool())
    .await?;
    for (i, project) in f.projects.iter().enumerate() {
        let i = i as i64;
        sqlx::query("INSERT INTO notify_subscriptions (project_id, notify_channel_id, rule) VALUES (?, 1, 'all')")
            .bind(project)
            .execute(f.pool())
            .await?;
        sqlx::query(
            "INSERT INTO notify_channel_projects (notify_channel_id, project_id) VALUES (1, ?)",
        )
        .bind(project)
        .execute(f.pool())
        .await?;
        for run in [40_000 + i, 40_010 + i] {
            sqlx::query(
                "INSERT INTO runs (id, project_id, number, state, kind, ref_name, sha, created_at, started_at, finished_at)
                 VALUES (?1, ?2, ?1, 'failure', 'branch', 'main', ?3, 0, 1, 5)",
            )
            .bind(run)
            .bind(project)
            .bind(format!("sha{run}"))
            .execute(f.pool())
            .await?;
        }
        sqlx::query(
            "INSERT INTO notify_outbox (run_id, notify_channel_id, event, created_at) VALUES (?, 1, '{}', 0)",
        )
        .bind(40_000 + i)
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

async fn count(f: &Fixture, sql: &'static str, project: i64) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(sql)
        .bind(project)
        .fetch_one(f.pool())
        .await?)
}

async fn outbox_of(f: &Fixture, run: i64) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM notify_outbox WHERE run_id = ?")
            .bind(run)
            .fetch_one(f.pool())
            .await?,
    )
}

const GRANTS: &str = "SELECT COUNT(*) FROM notify_channel_projects WHERE project_id = ?";
const SUBSCRIPTIONS: &str = "SELECT COUNT(*) FROM notify_subscriptions WHERE project_id = ?";

pub fn entries() -> Vec<Entry> {
    vec![
        // Run 40_010 + index ended: its message is queued if the access may end that run. Run 40_013
        // does not exist.
        Entry::write(
            "notify::enqueue",
            Role::Operator,
            true,
            |f, a, index| async move {
                let run = 40_010 + index as i64;
                let before = outbox_of(&f, run).await?;
                notify::enqueue(&f.db, &a, run, "failure").await?;
                Ok(outbox_of(&f, run).await? > before)
            },
        ),
        Entry::read("notify::grants", 1, |f, a| async move {
            let all = notify::grants(&f.db, &a, None).await?;
            // Asking for the channel alone shows no more.
            let one = notify::grants(&f.db, &a, Some(1)).await?;
            anyhow::ensure!(
                all.len() == one.len(),
                "grants of one channel and of all differ"
            );
            Ok(all.into_iter().map(|g| g.project_id).collect())
        }),
        Entry::read("notify::subscribed", 1, |f, a| async move {
            let all = notify::subscribed(&f.db, &a).await?;
            Ok(all.into_iter().map(|s| s.project_id).collect())
        }),
        Entry::read("notify::project_channels", 1, |f, a| async move {
            let mut seen = Vec::new();
            // Every project there is, and one that is not.
            for index in 0..=3 {
                for _ in notify::project_channels(&f.db, &a, f.pid(index)).await? {
                    seen.push(f.pid(index));
                }
            }
            Ok(seen)
        }),
        // The admin's grant for the project, taken away and given again: only an admin can.
        Entry::write(
            "notify::set_grants",
            Role::Admin,
            false,
            |f, a, index| async move {
                let project = f.pid(index);
                sqlx::query("DELETE FROM notify_channel_projects WHERE project_id = ?")
                    .bind(project)
                    .execute(f.pool())
                    .await?;
                notify::set_grants(&f.db, &a, 1, &[project]).await?;
                Ok(count(&f, GRANTS, project).await? > 0)
            },
        ),
        // A subscription of a project that has no grant any more goes: only an admin does that.
        Entry::write(
            "notify::drop_ungranted",
            Role::Admin,
            false,
            |f, a, index| async move {
                let project = f.pid(index);
                sqlx::query("DELETE FROM notify_channel_projects WHERE project_id = ?")
                    .bind(project)
                    .execute(f.pool())
                    .await?;
                let before = count(&f, SUBSCRIPTIONS, project).await?;
                notify::drop_ungranted(&f.db, &a, 1).await?;
                Ok(count(&f, SUBSCRIPTIONS, project).await? < before)
            },
        ),
        Entry::write(
            "notify::set_subscription",
            Role::Maintainer,
            false,
            |f, a, index| async move {
                let done =
                    notify::set_subscription(&f.db, &a, f.pid(index), 1, Some(Rule::Failures))
                        .await?;
                Ok(matches!(done, Subscribed::Set(..) | Subscribed::Removed(_)))
            },
        ),
        // What follows is the admin's or the notifier's: `require_admin` is the first line of each,
        // and the tests of the notify module run them as an admin and as the system. The test at
        // the end of this file refuses everyone else.
        Entry::open("notify::load_config", ADMIN),
        Entry::open("notify::store_config", ADMIN),
        Entry::open("notify::channels", ADMIN),
        Entry::open("notify::channel", ADMIN),
        Entry::open("notify::channel_count", ADMIN),
        Entry::open("notify::name_taken", ADMIN),
        Entry::open("notify::insert_channel", ADMIN),
        Entry::open("notify::set_secret", ADMIN),
        Entry::open("notify::update_channel", ADMIN),
        Entry::open("notify::delete_channel", ADMIN),
        Entry::open("notify::prune_outbox", WORKER),
        Entry::open("notify::due_channels", WORKER),
        Entry::open("notify::next_due", WORKER),
        Entry::open("notify::record_attempt", WORKER),
        Entry::open("notify::delivered_to", LEDGER),
        Entry::open("notify::mark_delivered", LEDGER),
    ]
}

const ADMIN: &str = "a channel, its settings and its sealed secret belong to no project: the admin's (require_admin first)";
const LEDGER: &str = "the worker's note of who a queued WhatsApp message was already sent to, so that a retry does not send it twice: system only (require_admin first, the test at the end of this file)";
const WORKER: &str =
    "the notification worker's queue, for every channel at once: system only (require_admin first)";

/// The matrix over this area's entries alone, so that it says what is wrong with them first.
#[tokio::test]
async fn the_notify_entries_hold_for_every_access() -> anyhow::Result<()> {
    for entry in entries() {
        super::check_read(&entry).await?;
        super::check_write(&entry).await?;
    }
    Ok(())
}

/// The functions marked as the admin's or the worker's refuse everyone but an admin (or the
/// system), and a refusal changes nothing. WhatsApp's delivery ledger is among them: it holds who
/// was sent a message.
#[tokio::test]
async fn the_admin_and_worker_functions_refuse_everyone_else() -> anyhow::Result<()> {
    for who in EVERYONE {
        let f = Fixture::new().await?;
        let a = f.access(who);
        if super::administers(who) {
            continue;
        }
        let db = &f.db;
        let config = Config::Whatsapp {
            phone_number_id: "109876543210987".into(),
            template: "millgate_run_finished".into(),
            language: "en_US".into(),
            to: vec!["+14155552671".into()],
        };
        let refused = [
            notify::load_config(db, &a, 1).await.is_err(),
            notify::store_config(db, &a, 1, &config).await.is_err(),
            notify::channels(db, &a).await.is_err(),
            notify::channel(db, &a, 1).await.is_err(),
            notify::channel_count(db, &a).await.is_err(),
            notify::name_taken(db, &a, "room", 0).await.is_err(),
            notify::insert_channel(db, &a, "new", true, false)
                .await
                .is_err(),
            notify::set_secret(db, &a, 1, vec![1]).await.is_err(),
            notify::update_channel(db, &a, 1, "renamed", true, false)
                .await
                .is_err(),
            notify::delete_channel(db, &a, 1).await.is_err(),
            notify::prune_outbox(db, &a, i64::MAX).await.is_err(),
            notify::due_channels(db, &a, i64::MAX).await.is_err(),
            notify::next_due(db, &a, 1, i64::MAX).await.is_err(),
            notify::record_attempt(db, &a, 1, Attempt::Sent { tries: 1 })
                .await
                .is_err(),
            notify::delivered_to(db, &a, 1).await.is_err(),
            notify::mark_delivered(db, &a, 1, &"0".repeat(64))
                .await
                .is_err(),
        ];
        assert!(refused.iter().all(|r| *r), "{who:?}: {refused:?}");
        // And nothing was changed on the way.
        let name: String = sqlx::query_scalar("SELECT name FROM notify_channels WHERE id = 1")
            .fetch_one(f.pool())
            .await?;
        let channels: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notify_channels")
            .fetch_one(f.pool())
            .await?;
        let sent: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notify_outbox_deliveries")
            .fetch_one(f.pool())
            .await?;
        assert_eq!((name.as_str(), channels, sent), ("room", 1, 0), "{who:?}");
    }
    Ok(())
}
