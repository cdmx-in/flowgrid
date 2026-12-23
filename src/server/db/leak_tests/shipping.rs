//! The leak-matrix entries and seed rows of `db::shipping`.
//!
//! The destination, its checkpoints and the audit log are the admin's (`Entry::open`); what the
//! shipper reads of runs (steps still to look at, run events) is project-owned and is read here
//! as every access.

use super::{Entry, Fixture};
use crate::server::db::shipping;

/// Runs of these ids are this area's: other areas' rows must not count in the reads below.
const RUN: i64 = 61_000;
const EVENT: i64 = 861_000;

/// Nothing is seeded for every area: what the shipper reads is rows of the runs and events of the
/// other areas, whose reads count theirs. The two read entries add their own, with ids of their
/// own, to their private copy of the fixture (see `rows`).
pub async fn seed(_f: &Fixture) -> anyhow::Result<()> {
    Ok(())
}

/// A running run with one step that is half shipped, and its `run.created` event, in each project.
/// Idempotent: an entry runs once for every access.
async fn rows(f: &Fixture) -> anyhow::Result<()> {
    for (i, project) in f.projects.iter().enumerate() {
        let run = RUN + i as i64;
        sqlx::query("INSERT OR IGNORE INTO runs (id, project_id, number, state, created_at) VALUES (?1, ?2, ?1, 'running', 0)")
            .bind(run)
            .bind(project)
            .execute(f.pool())
            .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO steps (run_id, step_index, name) VALUES (?, 0, 'build')",
        )
        .bind(run)
        .execute(f.pool())
        .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO log_shipping_step_offsets (log_shipping_destination_id, run_id, step_index, shipped_offset)
             VALUES (?, ?, 0, 5)",
        )
        .bind(shipping::DESTINATION)
        .bind(run)
        .execute(f.pool())
        .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO events (id, created_at, last_occurred_at, action, category, actor_kind,
                                           target_kind, target_id, target_name, project_id)
             VALUES (?, 1, 1, 'run.created', 'runs', 'system', 'run', ?, '#1', ?)",
        )
        .bind(EVENT + i as i64)
        .bind(run)
        .bind(project)
        .execute(f.pool())
        .await?;
    }
    Ok(())
}

pub fn entries() -> Vec<Entry> {
    let mine = |run: i64| (RUN..RUN + 3).contains(&run);
    let config = "the one destination and its checkpoints: admin-only configuration, moved by the admin routes and the shipper (system)";
    vec![
        Entry::read("shipping::candidates", 1, move |f, a| async move {
            rows(&f).await?;
            let steps = shipping::candidates(&f.db, &a, RUN, (0, 0), 1000).await?;
            Ok(steps
                .into_iter()
                .filter(|c| mine(c.run_id))
                .map(|c| c.project_id)
                .collect())
        }),
        Entry::read("shipping::run_events_after", 1, move |f, a| async move {
            rows(&f).await?;
            let events = shipping::run_events_after(&f.db, &a, EVENT - 1, 1000).await?;
            Ok(events
                .into_iter()
                .filter(|e| mine(e.run_id))
                .map(|e| e.project_id)
                .collect())
        }),
        Entry::open("shipping::load", config),
        Entry::open("shipping::save", config),
        Entry::open("shipping::set_switch", config),
        Entry::open("shipping::seed", config),
        Entry::open("shipping::reset", config),
        Entry::open("shipping::high_water", config),
        Entry::open("shipping::newest_event", config),
        Entry::open("shipping::commit", config),
        Entry::open("shipping::pending_rows", config),
        Entry::open("shipping::advance_watermark", config),
        Entry::open(
            "shipping::backlog",
            "admin-only status: the backlog is one count for the whole server, shared by every caller; the steps are not shown to anyone",
        ),
        Entry::open(
            "shipping::audit_after",
            "admin-only: the whole audit log (entries of no project too), read by the shipper as the system",
        ),
    ]
}

/// The two reads alone, so that a failure of another area's entry does not hide them.
#[tokio::test]
async fn the_steps_and_run_events_of_a_project_are_shipped_to_no_one_else() -> anyhow::Result<()> {
    let mut ran = 0;
    for entry in entries() {
        ran += super::check_read(&entry).await?;
    }
    assert_eq!(ran, 2 * super::EVERYONE.len());
    Ok(())
}
