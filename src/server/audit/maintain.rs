//! Keeping the logs: the check of the chain and the pruning. What breaks the chain, and what
//! may go, is decided here; the statements are in `db::audit::maintain`.

use super::types::{ErrorKind, Outcome, TargetKind};
use super::{Actor, Changes, Entry, Subject, chain, change, events};
use crate::server::db::audit::{Chain, Settings, Stored, maintain as repo, read};
use crate::server::db::{Access, Result};
use crate::server::{App, now};
use serde::Serialize;
use std::collections::HashMap;

const PAGE: i64 = 500;
const PRUNE_BATCH: i64 = 2000;
const EVENT_BATCH: i64 = 5000;
/// How often the whole chain is checked in the background, in seconds.
const FULL_CHECK_EVERY: i64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Broken {
    pub id: i64,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Verdict {
    /// Entries whose hash was recomputed in this pass.
    pub checked: i64,
    /// The chain is sound up to here.
    pub verified_id: i64,
    pub broken: Option<Broken>,
}

fn broken(verdict: &mut Verdict, id: i64, reason: impl Into<String>) {
    verdict.broken = Some(Broken {
        id,
        reason: reason.into(),
    });
}

/// Walks the chain from `last`, whose hash is `prev`, and says where it breaks, if it does.
/// A page at a time, and the connection is free between two pages.
async fn walk(
    app: &App,
    access: &Access,
    verdict: &mut Verdict,
    last: &mut i64,
    prev: &mut String,
) -> Result<()> {
    loop {
        let rows: Vec<Stored> = repo::entries_after(&app.store, access, *last, PAGE).await?;
        if rows.is_empty() {
            return Ok(());
        }
        let mut changes = match (rows.first(), rows.last()) {
            (Some(a), Some(b)) => read::changes_between(&app.store, access, a.id, b.id).await?,
            _ => HashMap::new(),
        };
        for row in rows {
            let mine = changes.remove(&row.id).unwrap_or_default();
            if row.id != *last + 1 {
                broken(
                    verdict,
                    *last + 1,
                    format!("entries {} to {} are missing", *last + 1, row.id - 1),
                );
                return Ok(());
            }
            if row.prev_hash != *prev {
                broken(verdict, row.id, "it does not follow the entry before it");
                return Ok(());
            }
            if i64::try_from(mine.len()).unwrap_or(-1) != row.change_count {
                broken(verdict, row.id, "its changes were added or removed");
                return Ok(());
            }
            if chain::entry_hash(&row, &mine) != row.entry_hash {
                broken(verdict, row.id, "its content was changed");
                return Ok(());
            }
            *prev = row.entry_hash;
            *last = row.id;
            verdict.checked += 1;
        }
    }
}

/// What a pass that has walked as far as it could says of the end of the chain.
#[derive(Debug, PartialEq, Eq)]
pub enum Settle {
    /// The walk ends where the record of the chain says it does, with the hash it says.
    Sound,
    /// Entries were written while it walked: walk on to them.
    Again,
    /// The record says there are entries that the table does not have.
    Broken(&'static str),
}

/// `advanced`: this pass found entries. If the record says more than was found, and the pass
/// found some, then writers were ahead of it, and it is not a break: only an entry that the
/// record has and the table has not, found by a pass that came up empty, is one.
pub fn settle(head_id: i64, head_hash: &str, last: i64, prev: &str, advanced: bool) -> Settle {
    const GONE: &str = "the newest entries were removed, or the record of the chain was changed";
    if head_id < last || (head_id == last && head_hash != prev) {
        Settle::Broken(GONE)
    } else if head_id == last {
        Settle::Sound
    } else if advanced {
        Settle::Again
    } else {
        Settle::Broken("the newest entries are missing")
    }
}

/// Checks the chain. `full` starts from the oldest entry kept, otherwise from where the last
/// check ended. `manual`: an admin asked, so a sound chain is also an event.
///
/// Held against a prune of the log, which moves where the chain starts. Entries written while
/// it walks are no break: the check is then of the chain up to where it got, and the next
/// goes on. A break is recorded once, in the log and as an event, and stays until a full check
/// finds the chain sound again.
pub async fn verify(app: &App, access: &Access, full: bool, manual: bool) -> Result<Verdict> {
    let _one_at_a_time = app.log_lock.lock().await;
    let state = repo::chain_state(&app.store, access).await?;
    let mut last = state.anchor_id;
    let mut prev = state.anchor_hash.clone();
    let mut verdict = Verdict {
        checked: 0,
        verified_id: last,
        broken: None,
    };
    let resume = !full && state.status != "broken" && state.verified_id > state.anchor_id;
    if resume {
        let hash = repo::entry_hash_of(&app.store, access, state.verified_id).await?;
        if hash.as_deref() == Some(state.verified_hash.as_str()) {
            last = state.verified_id;
            prev.clone_from(&state.verified_hash);
        } else {
            // An entry that was checked is gone or other than it was: not a reason to start over.
            broken(
                &mut verdict,
                state.verified_id,
                "an entry that was verified before is gone, or is not what it was",
            );
        }
    }
    for _ in 0..4 {
        if verdict.broken.is_some() {
            break;
        }
        let before = last;
        walk(app, access, &mut verdict, &mut last, &mut prev).await?;
        if verdict.broken.is_some() {
            break;
        }
        // Entries may have been added while the walk went on: ask where the chain ends now.
        let head = repo::chain_state(&app.store, access).await?;
        match settle(head.head_id, &head.head_hash, last, &prev, last > before) {
            Settle::Sound => break,
            Settle::Again => {}
            Settle::Broken(reason) => {
                broken(&mut verdict, head.head_id.min(last + 1), reason);
            }
        }
    }
    if verdict.broken.is_none() && last < state.verified_id && state.verified_id > state.anchor_id {
        broken(
            &mut verdict,
            last + 1,
            "entries that were verified before are gone",
        );
    }
    if verdict.broken.is_none() && state.anchor_id > 0 {
        // A prune must have declared itself in the log, in an entry the chain covers.
        let declared = repo::declared_prune(&app.store, access).await?;
        if declared != Some(state.anchor_id.to_string()) {
            broken(
                &mut verdict,
                state.anchor_id,
                "entries were removed without a record of the prune",
            );
        }
    }
    verdict.verified_id = last;
    record_verdict(app, access, &state, &verdict, &prev, manual, !resume).await?;
    Ok(verdict)
}

async fn record_verdict(
    app: &App,
    access: &Access,
    before: &Chain,
    verdict: &Verdict,
    prev: &str,
    manual: bool,
    from_start: bool,
) -> Result<()> {
    let time = now();
    match &verdict.broken {
        None => {
            // `full_verified_at` moves only for a check that began at the start of the chain.
            repo::record_sound(
                &app.store,
                access,
                verdict.verified_id,
                prev,
                time,
                from_start,
            )
            .await?;
            if manual || before.status == "broken" {
                events::emit(
                    app,
                    events::Event::new("audit.verified")
                        .target(Subject::new(TargetKind::AuditLog, None, "Audit log"))
                        .value(&verdict.verified_id.to_string()),
                )
                .await;
            }
        }
        Some(b) => {
            repo::record_broken(&app.store, access, time, b.id, &b.reason).await?;
            if before.status != "broken" {
                let mut changes = Changes::default();
                changes.number("broken_entry", None, Some(b.id));
                let entry = Entry::new("audit.chain_broken", Actor::system())
                    .target(Subject::new(TargetKind::AuditLog, None, "Audit log"))
                    .outcome(Outcome::Failed, ErrorKind::Internal)
                    .note(&b.reason)
                    .changes(changes);
                change(&app.store, entry).await?;
                events::emit(
                    app,
                    events::Event::new("audit.chain_broken")
                        .target(Subject::new(TargetKind::AuditLog, None, "Audit log"))
                        .value(&b.id.to_string()),
                )
                .await;
            }
        }
    }
    Ok(())
}

// ---- Pruning. Background work: the log's own upkeep.

/// Removes the events older than their retention, and the oldest beyond their bound.
/// Returns how many.
pub async fn prune_events(app: &App, s: &Settings) -> Result<i64> {
    let sys = Access::system();
    let cutoff = now() - s.event_retention_days * 86_400;
    let mut removed = 0;
    loop {
        let done = repo::remove_events_before(&app.store, &sys, cutoff, EVENT_BATCH).await?;
        removed += done.cast_signed();
        if done.cast_signed() < EVENT_BATCH {
            break;
        }
        tokio::task::yield_now().await;
    }
    loop {
        let total = repo::events_total(&app.store, &sys).await?;
        let excess = total - s.event_max_rows;
        if excess <= 0 {
            break;
        }
        let done = repo::remove_oldest_events(&app.store, &sys, excess.min(EVENT_BATCH)).await?;
        removed += done.cast_signed();
        tokio::task::yield_now().await;
    }
    if removed > 0 {
        events::emit(
            app,
            events::Event::new("system.events_pruned").count(removed),
        )
        .await;
    }
    Ok(removed)
}

/// Removes audit entries older than the retention, if there is one, that a full export has
/// reached, in batches. The chain keeps the hash of the last one removed as its anchor, and
/// an entry in the log says what was removed. Returns how many.
pub async fn prune_audit(app: &App, s: &Settings) -> Result<i64> {
    if s.audit_retention_days == 0 {
        return Ok(0);
    }
    let sys = Access::system();
    // Held against a check, which reads where the chain starts and walks from there.
    let _one_at_a_time = app.log_lock.lock().await;
    let cutoff = now() - s.audit_retention_days * 86_400;
    let mut removed = 0;
    loop {
        let state = repo::chain_state(&app.store, &sys).await?;
        let upto = state
            .exported_through_id
            .min(state.head_id - 1)
            .min(state.anchor_id + PRUNE_BATCH);
        let Some((through, hash)) =
            repo::prune_edge(&app.store, &sys, state.anchor_id, upto, cutoff).await?
        else {
            return Ok(removed);
        };
        let tx = app.store.begin().await?;
        let gone = repo::remove_through(&tx, &sys, through, &hash).await?;
        let mut changes = Changes::default();
        changes.number("through_entry", None, Some(through));
        changes.number("entries_removed", None, Some(gone));
        change(
            &tx,
            Entry::new("audit.pruned", Actor::system())
                .target(Subject::new(TargetKind::AuditLog, None, "Audit log"))
                .changes(changes),
        )
        .await?;
        tx.commit().await?;
        removed += gone;
        tokio::task::yield_now().await;
    }
}

/// What the background task does every few minutes.
pub async fn keep(app: &App) -> Result<()> {
    let sys = Access::system();
    let s = repo::settings(&app.store, &sys).await?;
    prune_events(app, &s).await?;
    prune_audit(app, &s).await?;
    // The new part every time, and the whole of it once a day: what lies behind the last
    // check is looked at again, in case something there was changed.
    let state = repo::chain_state(&app.store, &sys).await?;
    let day = state
        .full_verified_at
        .is_none_or(|t| now() - t >= FULL_CHECK_EVERY);
    verify(app, &sys, day, false).await?;
    Ok(())
}
