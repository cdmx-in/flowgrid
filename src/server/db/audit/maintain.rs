//! Keeping the logs: where the chain stands, the settings, and what the check and the prune
//! need to read and write. The logic of both (what is broken, what may go) is in
//! `audit::maintain`; the statements are here. All of it is for admins and the log upkeep.

use super::{Chain, Settings, Stored};
use crate::server::db::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;

pub async fn chain_state(c: &impl Conn, access: &Access) -> Result<Chain> {
    access.require_admin()?;
    Sql::new(
        "SELECT head_id, head_hash, anchor_id, anchor_hash, verified_id, verified_hash,
                verified_at, full_verified_at, status, broken_id, broken_reason, exported_through_id, exported_at
         FROM audit_chain WHERE id = 1",
    )
    .one(c)
    .await?
    .ok_or_else(|| sea_orm::DbErr::RecordNotFound("audit_chain".into()))
}

pub async fn settings(c: &impl Conn, access: &Access) -> Result<Settings> {
    access.require_admin()?;
    Sql::new(
        "SELECT event_retention_days, event_max_rows, audit_retention_days
         FROM log_settings WHERE id = 1",
    )
    .one(c)
    .await?
    .ok_or_else(|| sea_orm::DbErr::RecordNotFound("log_settings".into()))
}

pub async fn set_settings(c: &impl Conn, access: &Access, s: &Settings) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE log_settings SET event_retention_days = ")
        .bind(s.event_retention_days)
        .text(", event_max_rows = ")
        .bind(s.event_max_rows)
        .text(", audit_retention_days = ")
        .bind(s.audit_retention_days)
        .text(" WHERE id = 1")
        .exec(c)
        .await?;
    Ok(())
}

/// A full export reached `through`: what is older may be pruned.
pub async fn mark_exported(c: &impl Conn, access: &Access, through: i64, now: i64) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE audit_chain SET exported_through_id = MAX(exported_through_id, ")
        .bind(through)
        .text("), exported_at = ")
        .bind(now)
        .text(" WHERE id = 1")
        .exec(c)
        .await?;
    Ok(())
}

// ---- The check of the chain.

/// The next entries of the chain after `last`, in order.
pub async fn entries_after(
    c: &impl Conn,
    access: &Access,
    last: i64,
    limit: i64,
) -> Result<Vec<Stored>> {
    access.require_admin()?;
    Sql::new("SELECT * FROM audit_entries WHERE id > ")
        .bind(last)
        .text(" ORDER BY id LIMIT ")
        .bind(limit)
        .all(c)
        .await
}

#[derive(FromQueryResult)]
struct Hash {
    entry_hash: String,
}

/// The hash an entry has, if it is still there.
pub async fn entry_hash_of(c: &impl Conn, access: &Access, id: i64) -> Result<Option<String>> {
    access.require_admin()?;
    Ok(Sql::new("SELECT entry_hash FROM audit_entries WHERE id = ")
        .bind(id)
        .one::<Hash>(c)
        .await?
        .map(|r| r.entry_hash))
}

#[derive(FromQueryResult)]
struct Declared {
    after_value: Option<String>,
}

/// The entry the newest prune declared itself in, as the id it says it removed through.
pub async fn declared_prune(c: &impl Conn, access: &Access) -> Result<Option<String>> {
    access.require_admin()?;
    let row: Option<Declared> = Sql::new(
        "SELECT c.after_value FROM audit_changes c
           JOIN audit_entries e ON e.id = c.audit_entry_id
         WHERE e.action = 'audit.pruned' AND c.field = 'through_entry'
         ORDER BY e.id DESC LIMIT 1",
    )
    .one(c)
    .await?;
    Ok(row.and_then(|r| r.after_value))
}

/// A check found the chain sound up to `verified_id`, whose hash is `hash`. `full_verified_at`
/// moves only for a check that began at the start of the chain.
pub async fn record_sound(
    c: &impl Conn,
    access: &Access,
    verified_id: i64,
    hash: &str,
    time: i64,
    from_start: bool,
) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE audit_chain SET verified_id = ")
        .bind(verified_id)
        .text(", verified_hash = ")
        .bind(hash)
        .text(", verified_at = ")
        .bind(time)
        .text(", full_verified_at = CASE WHEN ")
        .bind(from_start)
        .text(" THEN ")
        .bind(time)
        .text(" ELSE full_verified_at END, status = 'ok', broken_id = NULL, broken_reason = '' WHERE id = 1")
        .exec(c)
        .await?;
    Ok(())
}

/// A check found the chain broken at `id`.
pub async fn record_broken(
    c: &impl Conn,
    access: &Access,
    time: i64,
    id: i64,
    reason: &str,
) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE audit_chain SET verified_at = ")
        .bind(time)
        .text(", status = 'broken', broken_id = ")
        .bind(id)
        .text(", broken_reason = ")
        .bind(reason)
        .text(" WHERE id = 1")
        .exec(c)
        .await?;
    Ok(())
}

// ---- Pruning.

/// Removes up to `batch` events created before `cutoff`, the oldest first. How many.
pub async fn remove_events_before(
    c: &impl Conn,
    access: &Access,
    cutoff: i64,
    batch: i64,
) -> Result<u64> {
    access.require_admin()?;
    Sql::new("DELETE FROM events WHERE id IN (SELECT id FROM events WHERE created_at < ")
        .bind(cutoff)
        .text(" ORDER BY created_at LIMIT ")
        .bind(batch)
        .text(")")
        .exec(c)
        .await
}

pub async fn events_total(c: &impl Conn, access: &Access) -> Result<i64> {
    access.require_admin()?;
    let n = Sql::new("SELECT COUNT(*) FROM events").scalar(c).await?;
    Ok(n.unwrap_or(0))
}

/// Removes the `n` oldest events. How many.
pub async fn remove_oldest_events(c: &impl Conn, access: &Access, n: i64) -> Result<u64> {
    access.require_admin()?;
    Sql::new("DELETE FROM events WHERE id IN (SELECT id FROM events ORDER BY created_at, id LIMIT ")
        .bind(n)
        .text(")")
        .exec(c)
        .await
}

#[derive(FromQueryResult)]
struct Edge {
    id: i64,
    entry_hash: String,
}

/// The newest chained entry after `anchor_id`, up to `upto`, that is older than `cutoff`: where
/// a prune may end.
pub async fn prune_edge(
    c: &impl Conn,
    access: &Access,
    anchor_id: i64,
    upto: i64,
    cutoff: i64,
) -> Result<Option<(i64, String)>> {
    access.require_admin()?;
    let row: Option<Edge> = Sql::new("SELECT id, entry_hash FROM audit_entries WHERE id > ")
        .bind(anchor_id)
        .text(" AND id <= ")
        .bind(upto)
        .text(" AND created_at < ")
        .bind(cutoff)
        .text(" ORDER BY id DESC LIMIT 1")
        .one(c)
        .await?;
    Ok(row.map(|r| (r.id, r.entry_hash)))
}

/// Moves the anchor to `through` (whose hash is `hash`) and removes the entries up to it, and
/// their changes. In the transaction that also writes the entry saying so. How many entries.
pub async fn remove_through(
    c: &impl Conn,
    access: &Access,
    through: i64,
    hash: &str,
) -> Result<i64> {
    access.require_admin()?;
    // The anchor first: the triggers let go of what lies at or below it.
    Sql::new("UPDATE audit_chain SET anchor_id = ")
        .bind(through)
        .text(", anchor_hash = ")
        .bind(hash)
        .text(" WHERE id = 1")
        .exec(c)
        .await?;
    Sql::new("DELETE FROM audit_changes WHERE audit_entry_id <= ")
        .bind(through)
        .exec(c)
        .await?;
    let gone = Sql::new("DELETE FROM audit_entries WHERE id <= ")
        .bind(through)
        .exec(c)
        .await?;
    Ok(gone.cast_signed())
}
