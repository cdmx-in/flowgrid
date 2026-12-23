//! An entry or an event as the log keeps it: clipped to its bounds, a secret never a value,
//! the address kept only where it is worth keeping. No database here: the repository
//! (`db::audit::write`) gets the result and adds what only the chain knows.

use super::Entry;
use super::chain::SCHEMA_VERSION;
use super::events::Event;
use super::redact;
use super::registry;
use super::types::{Category, Outcome, Stream, ValueType};
use crate::server::db::audit::write::NewEvent;
use crate::server::db::audit::{Stored, StoredChange};

/// Largest value kept of a field, in bytes. A longer one is cut and flagged.
pub const VALUE_CAP: usize = 1024;
/// The same for a diff of a long text, such as a pipeline's.
pub const DIFF_CAP: usize = 8 * 1024;
/// Most fields recorded for one entry. The rest are counted in `changes_omitted`.
pub const MAX_CHANGES: usize = 32;
/// Longest name, address or note stored.
pub const NAME_CAP: usize = 200;

/// `s` cut to at most `max` bytes, on a character boundary, and whether it was cut.
pub fn clip(s: &str, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s.to_owned(), false);
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_owned(), true)
}

/// Whether this address and agent are worth keeping: sign-ins, and who was turned away.
fn keeps_origin(category: Category, outcome: Outcome) -> bool {
    matches!(category, Category::Auth | Category::Security) || outcome == Outcome::Denied
}

/// The entry and its changes as they are stored, but for the id and the two hashes, which the
/// chain gives (`db::audit::write::insert_entry`).
pub fn entry(entry: &Entry, created_at: i64) -> (Stored, Vec<StoredChange>) {
    let category = registry::find(Stream::Audit, &entry.action)
        .map_or_else(|| registry::guess_category(&entry.action), |d| d.category);
    let (address, agent) = if keeps_origin(category, entry.outcome) {
        (
            entry.req.address.as_deref().map(|a| clip(a, 64).0),
            clip(&entry.req.user_agent, NAME_CAP).0,
        )
    } else {
        (None, String::new())
    };

    let mut changes = Vec::new();
    let mut omitted = 0;
    for (position, c) in entry.changes.0.iter().enumerate() {
        if position >= MAX_CHANGES {
            omitted += 1;
            continue;
        }
        // A secret is recorded as having changed, never as a value. A field whose name says it
        // holds one is a secret, whatever type the caller gave it.
        let secret = c.value_type == ValueType::Secret || redact::is_sensitive_name(&c.field);
        let value_type = if secret {
            ValueType::Secret
        } else {
            c.value_type
        };
        let cap = match value_type {
            ValueType::Diff | ValueType::LongText => DIFF_CAP,
            _ => VALUE_CAP,
        };
        let keep = |v: &Option<String>| match v {
            Some(v) if !secret => {
                // A long text that reaches here whole is hidden as a diff would be.
                let text = if value_type == ValueType::LongText {
                    redact::redact(v)
                } else {
                    v.clone()
                };
                let (v, cut) = clip(&text, cap);
                (Some(v), cut)
            }
            _ => (None, false),
        };
        let (before, before_cut) = keep(&c.before);
        let (after, after_cut) = keep(&c.after);
        changes.push(StoredChange {
            audit_entry_id: 0,
            position: i64::try_from(position).unwrap_or(0),
            field: clip(&c.field, NAME_CAP).0,
            value_type: value_type.as_str().to_owned(),
            before_value: before,
            after_value: after,
            is_secret: secret,
            before_truncated: before_cut,
            after_truncated: after_cut,
        });
    }

    let (target_kind, target_id, target_name) = entry.target.as_ref().map_or_else(
        || (None, None, String::new()),
        |t| {
            (
                Some(t.kind.as_str().to_owned()),
                t.id,
                clip(&t.name, NAME_CAP).0,
            )
        },
    );
    let (project_id, project_name) = entry
        .project
        .as_ref()
        .map_or((None, String::new()), |(id, name)| {
            (Some(*id), clip(name, NAME_CAP).0)
        });
    let stored = Stored {
        id: 0,
        created_at,
        action: clip(&entry.action, NAME_CAP).0,
        category: category.as_str().to_owned(),
        outcome: entry.outcome.as_str().to_owned(),
        error_kind: entry.error_kind.as_str().to_owned(),
        actor_kind: entry.actor.kind.as_str().to_owned(),
        actor_id: entry.actor.id,
        actor_name: clip(&entry.actor.name, NAME_CAP).0,
        actor_role: entry.actor.role.to_owned(),
        actor_is_admin: entry.actor.is_admin,
        via: entry.actor.via.as_str().to_owned(),
        credential_id: entry.actor.credential_id,
        target_kind,
        target_id,
        target_name,
        project_id,
        project_name,
        client_address: address,
        user_agent: agent,
        request_id: clip(&entry.req.id, 32).0,
        note: clip(&entry.note, NAME_CAP * 2).0,
        change_count: i64::try_from(changes.len()).unwrap_or(0),
        changes_omitted: omitted,
        schema_version: SCHEMA_VERSION,
        prev_hash: String::new(),
        entry_hash: String::new(),
    };
    (stored, changes)
}

/// The event as it is stored, at `time`.
pub fn event(ev: &Event, time: i64) -> NewEvent {
    let category = registry::find(Stream::Event, &ev.action)
        .map_or_else(|| registry::guess_category(&ev.action), |d| d.category);
    let (target_kind, target_id, target_name) = ev.target.as_ref().map_or_else(
        || (None, None, String::new()),
        |t| {
            (
                Some(t.kind.as_str().to_owned()),
                t.id,
                clip(&t.name, NAME_CAP).0,
            )
        },
    );
    let (project_id, project_name) = ev
        .project
        .as_ref()
        .map_or((None, String::new()), |(id, name)| {
            (Some(*id), clip(name, NAME_CAP).0)
        });
    NewEvent {
        created_at: time,
        action: ev.action.clone(),
        category: category.as_str().to_owned(),
        actor_kind: ev.actor.kind.as_str().to_owned(),
        actor_id: ev.actor.id,
        actor_name: clip(&ev.actor.name, NAME_CAP).0,
        target_kind,
        target_id,
        target_name,
        project_id,
        project_name,
        value: clip(&ev.value, NAME_CAP * 2).0,
        count: ev.count.max(1),
        duration_secs: ev.duration_secs.map(|d| d.max(0)),
        client_address: ev.address.as_deref().map(|a| clip(a, 64).0),
        request_id: clip(&ev.req.id, 32).0,
        group_key: ev.group.clone(),
    }
}
