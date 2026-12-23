//! The hash of an audit entry, and the encoding it is a hash of.
//!
//! Each entry stores the hash of the one before it (`prev_hash`) and its own (`entry_hash`):
//!
//! ```text
//! entry_hash = hex( SHA-256( encoding of the entry, its prev_hash, and its changes ) )
//! ```
//!
//! **Encoding, version 1** (`schema_version = 1`). A sequence of items. A text item is its
//! UTF-8 bytes, preceded by their count as four bytes, big-endian. A number is the text of
//! its decimal digits. An optional item is one byte, `0` for none, or `1` followed by the item.
//! The items, in this order:
//!
//! 1. the label `flowgrid.audit.v1` and `prev_hash` (empty for the first entry of the chain)
//! 2. `id`, `created_at`, `action`, `category`, `outcome`, `error_kind`
//! 3. `actor_kind`, optional `actor_id`, `actor_name`, `actor_role`, `actor_is_admin` (0 or 1),
//!    `via`, optional `credential_id`
//! 4. optional `target_kind`, optional `target_id`, `target_name`, optional `project_id`,
//!    `project_name`
//! 5. optional `client_address`, `user_agent`, `request_id`, `note`
//! 6. `change_count`, `changes_omitted`, `schema_version`
//! 7. for each change, ordered by `position`: `position`, `field`, `value_type`, optional
//!    `before_value`, optional `after_value`, `is_secret`, `before_truncated`, `after_truncated`
//!
//! Changing the encoding means a new `schema_version` and a verifier that knows both.

pub const SCHEMA_VERSION: i64 = 1;
// Part of every stored hash, so it keeps the product's first name: a new value reads as tampering.
const LABEL: &str = "millgate.audit.v1";

pub use crate::server::db::audit::{Stored, StoredChange};

fn text(buf: &mut Vec<u8>, s: &str) {
    let len = u32::try_from(s.len()).unwrap_or(u32::MAX);
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn number(buf: &mut Vec<u8>, n: i64) {
    text(buf, &n.to_string());
}

fn optional(buf: &mut Vec<u8>, s: Option<&str>) {
    match s {
        None => buf.push(0),
        Some(s) => {
            buf.push(1);
            text(buf, s);
        }
    }
}

fn optional_number(buf: &mut Vec<u8>, n: Option<i64>) {
    optional(buf, n.map(|n| n.to_string()).as_deref());
}

/// The hash this entry must have, given `entry.prev_hash`.
pub fn entry_hash(entry: &Stored, changes: &[StoredChange]) -> String {
    let mut buf = Vec::with_capacity(512);
    text(&mut buf, LABEL);
    text(&mut buf, &entry.prev_hash);
    number(&mut buf, entry.id);
    number(&mut buf, entry.created_at);
    for s in [
        &entry.action,
        &entry.category,
        &entry.outcome,
        &entry.error_kind,
        &entry.actor_kind,
    ] {
        text(&mut buf, s);
    }
    // The order above puts actor_kind before its id, as the list in the docs does.
    optional_number(&mut buf, entry.actor_id);
    text(&mut buf, &entry.actor_name);
    text(&mut buf, &entry.actor_role);
    number(&mut buf, i64::from(entry.actor_is_admin));
    text(&mut buf, &entry.via);
    optional_number(&mut buf, entry.credential_id);
    optional(&mut buf, entry.target_kind.as_deref());
    optional_number(&mut buf, entry.target_id);
    text(&mut buf, &entry.target_name);
    optional_number(&mut buf, entry.project_id);
    text(&mut buf, &entry.project_name);
    optional(&mut buf, entry.client_address.as_deref());
    text(&mut buf, &entry.user_agent);
    text(&mut buf, &entry.request_id);
    text(&mut buf, &entry.note);
    number(&mut buf, entry.change_count);
    number(&mut buf, entry.changes_omitted);
    number(&mut buf, entry.schema_version);
    let mut ordered: Vec<&StoredChange> = changes.iter().collect();
    ordered.sort_by_key(|c| c.position);
    for c in ordered {
        number(&mut buf, c.position);
        text(&mut buf, &c.field);
        text(&mut buf, &c.value_type);
        optional(&mut buf, c.before_value.as_deref());
        optional(&mut buf, c.after_value.as_deref());
        number(&mut buf, i64::from(c.is_secret));
        number(&mut buf, i64::from(c.before_truncated));
        number(&mut buf, i64::from(c.after_truncated));
    }
    crate::hash::sha256_hex(&buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Stored {
        Stored {
            id: 1,
            created_at: 100,
            action: "user.disabled".into(),
            category: "users".into(),
            outcome: "success".into(),
            error_kind: String::new(),
            actor_kind: "user".into(),
            actor_id: Some(1),
            actor_name: "admin".into(),
            actor_role: "admin".into(),
            actor_is_admin: true,
            via: "session".into(),
            credential_id: None,
            target_kind: Some("user".into()),
            target_id: Some(2),
            target_name: "raj".into(),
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
        }
    }

    #[test]
    fn every_stored_field_is_part_of_the_hash() {
        let base = entry_hash(&entry(), &[]);
        assert_eq!(base.len(), 64);
        let mut changed: Vec<Stored> = Vec::new();
        macro_rules! tweak {
            ($($f:ident = $v:expr),+) => {$({ let mut e = entry(); e.$f = $v; changed.push(e); })+};
        }
        tweak!(
            id = 2,
            created_at = 101,
            action = "user.enabled".into(),
            category = "auth".into(),
            outcome = "failed".into(),
            error_kind = "forbidden".into(),
            actor_kind = "runner".into(),
            actor_id = None,
            actor_name = "x".into(),
            actor_role = "viewer".into(),
            actor_is_admin = false,
            via = "sso".into(),
            credential_id = Some(1),
            target_kind = None,
            target_id = Some(3),
            target_name = "y".into(),
            project_id = Some(1),
            project_name = "p".into(),
            client_address = Some("1.2.3.4".into()),
            user_agent = "ua".into(),
            request_id = "r".into(),
            note = "n".into(),
            change_count = 1,
            changes_omitted = 1,
            schema_version = 2,
            prev_hash = "ab".into()
        );
        for e in changed {
            assert_ne!(entry_hash(&e, &[]), base, "{e:?}");
        }
    }

    #[test]
    fn the_changes_and_their_order_are_part_of_the_hash() {
        let change = |position, after: &str| StoredChange {
            audit_entry_id: 1,
            position,
            field: "f".into(),
            value_type: "text".into(),
            before_value: None,
            after_value: Some(after.into()),
            is_secret: false,
            before_truncated: false,
            after_truncated: false,
        };
        let e = entry();
        let one = entry_hash(&e, &[change(0, "a")]);
        assert_ne!(one, entry_hash(&e, &[]));
        assert_ne!(one, entry_hash(&e, &[change(0, "b")]));
        assert_ne!(one, entry_hash(&e, &[change(1, "a")]));
        let (a, b) = (change(0, "a"), change(1, "b"));
        assert_eq!(
            entry_hash(&e, &[a.clone(), b.clone()]),
            entry_hash(&e, &[b, a])
        );
    }

    #[test]
    fn a_boundary_between_two_texts_cannot_move() {
        let mut a = entry();
        let mut b = entry();
        (a.actor_name, a.actor_role) = ("ab".into(), "c".into());
        (b.actor_name, b.actor_role) = ("a".into(), "bc".into());
        assert_ne!(entry_hash(&a, &[]), entry_hash(&b, &[]));
    }
}
