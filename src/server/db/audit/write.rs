//! Adding to the two logs. Nothing here edits or removes a row: that is `maintain`, for the
//! prune and the check of the chain.

use super::{Atomic, Stored, StoredChange};
use crate::server::audit::chain;
use crate::server::db::{Conn, Error, Result, Sql};
use sea_orm::{FromQueryResult, Value};

#[derive(FromQueryResult)]
struct Head {
    head_id: i64,
    head_hash: String,
}

/// Writes one entry with its changes, chained to the previous one, in a transaction nested in
/// the caller's (or one of its own, on a `Db`): all of it or none. `stored` is complete but for
/// `id`, `prev_hash` and `entry_hash`, which are the chain's to give. The id it got.
pub async fn insert_entry(
    c: &impl Atomic,
    stored: &Stored,
    changes: &[StoredChange],
) -> Result<i64> {
    let tx = c.nested().await?;
    let head: Head = Sql::new("SELECT head_id, head_hash FROM audit_chain WHERE id = 1")
        .one(&tx)
        .await?
        .ok_or_else(|| Error::RecordNotFound("audit_chain".into()))?;
    let id = head.head_id + 1;
    let mut row = stored.clone();
    row.id = id;
    row.prev_hash = head.head_hash;
    row.entry_hash = chain::entry_hash(&row, changes);
    let values: [Value; 27] = [
        row.id.into(),
        row.created_at.into(),
        row.action.into(),
        row.category.into(),
        row.outcome.into(),
        row.error_kind.into(),
        row.actor_kind.into(),
        row.actor_id.into(),
        row.actor_name.into(),
        row.actor_role.into(),
        row.actor_is_admin.into(),
        row.via.into(),
        row.credential_id.into(),
        row.target_kind.into(),
        row.target_id.into(),
        row.target_name.into(),
        row.project_id.into(),
        row.project_name.into(),
        row.client_address.into(),
        row.user_agent.into(),
        row.request_id.into(),
        row.note.into(),
        row.change_count.into(),
        row.changes_omitted.into(),
        row.schema_version.into(),
        row.prev_hash.into(),
        row.entry_hash.clone().into(),
    ];
    Sql::new(
        "INSERT INTO audit_entries
           (id, created_at, action, category, outcome, error_kind, actor_kind, actor_id,
            actor_name, actor_role, actor_is_admin, via, credential_id, target_kind, target_id,
            target_name, project_id, project_name, client_address, user_agent, request_id, note,
            change_count, changes_omitted, schema_version, prev_hash, entry_hash)
         VALUES ",
    )
    .list(values)
    .exec(&tx)
    .await?;
    for ch in changes {
        Sql::new(
            "INSERT INTO audit_changes
               (audit_entry_id, position, field, value_type, before_value, after_value,
                is_secret, before_truncated, after_truncated)
             VALUES ",
        )
        .list::<Value>([
            id.into(),
            ch.position.into(),
            ch.field.clone().into(),
            ch.value_type.clone().into(),
            ch.before_value.clone().into(),
            ch.after_value.clone().into(),
            ch.is_secret.into(),
            ch.before_truncated.into(),
            ch.after_truncated.into(),
        ])
        .exec(&tx)
        .await?;
    }
    Sql::new("UPDATE audit_chain SET head_id = ")
        .bind(id)
        .text(", head_hash = ")
        .bind(row.entry_hash)
        .text(" WHERE id = 1")
        .exec(&tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

/// An event as it is stored, clipped and categorised.
#[derive(Clone, Debug)]
pub struct NewEvent {
    pub created_at: i64,
    pub action: String,
    pub category: String,
    pub actor_kind: String,
    pub actor_id: Option<i64>,
    pub actor_name: String,
    pub target_kind: Option<String>,
    pub target_id: Option<i64>,
    pub target_name: String,
    pub project_id: Option<i64>,
    pub project_name: String,
    pub value: String,
    pub count: i64,
    pub duration_secs: Option<i64>,
    pub client_address: Option<String>,
    pub request_id: String,
    pub group_key: Option<String>,
}

/// Adds an event, or, if it carries a group key that a row of the window already has, counts
/// it there.
pub async fn insert_event(c: &impl Conn, ev: &NewEvent) -> Result<()> {
    let values: [Value; 18] = [
        ev.created_at.into(),
        ev.created_at.into(),
        ev.action.clone().into(),
        ev.category.clone().into(),
        ev.actor_kind.clone().into(),
        ev.actor_id.into(),
        ev.actor_name.clone().into(),
        ev.target_kind.clone().into(),
        ev.target_id.into(),
        ev.target_name.clone().into(),
        ev.project_id.into(),
        ev.project_name.clone().into(),
        ev.value.clone().into(),
        ev.count.into(),
        ev.duration_secs.into(),
        ev.client_address.clone().into(),
        ev.request_id.clone().into(),
        ev.group_key.clone().into(),
    ];
    Sql::new(
        "INSERT INTO events
           (created_at, last_occurred_at, action, category, actor_kind, actor_id, actor_name, target_kind,
            target_id, target_name, project_id, project_name, value, count, duration_secs,
            client_address, request_id, group_key)
         VALUES ",
    )
    .list(values)
    .text(
        " ON CONFLICT (group_key) WHERE group_key IS NOT NULL
         DO UPDATE SET count = count + excluded.count, last_occurred_at = excluded.last_occurred_at",
    )
    .exec(c)
    .await?;
    Ok(())
}

#[derive(FromQueryResult)]
struct StateValue {
    state_value: String,
}

/// Notes what a detector sees now. Returns what it saw before, if that differs, so that a
/// change is reported once. `initial` is what a key that was never seen counts as.
pub async fn transition(
    c: &impl Conn,
    key: &str,
    new: &str,
    initial: &str,
    now: i64,
) -> Result<Option<String>> {
    let old: Option<StateValue> =
        Sql::new("SELECT state_value FROM event_states WHERE state_key = ")
            .bind(key)
            .one(c)
            .await?;
    let old = old.map_or_else(|| initial.to_owned(), |s| s.state_value);
    if old == new {
        return Ok(None);
    }
    Sql::new("INSERT INTO event_states (state_key, state_value, changed_at) VALUES ")
        .list::<Value>([key.into(), new.into(), now.into()])
        .text(" ON CONFLICT (state_key) DO UPDATE SET state_value = ")
        .bind(new)
        .text(", changed_at = ")
        .bind(now)
        .exec(c)
        .await?;
    Ok(Some(old))
}
