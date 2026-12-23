//! The two logs: audit entries (hash-chained) and events. Every statement on `audit_entries`,
//! `audit_changes`, `audit_chain`, `events`, `event_states` and `log_settings` is in this
//! directory, plus the few name and fact lookups the logs and other modules need.
//!
//! * `write`: what is appended. An entry, its changes and the head of the chain go in one nested
//!   transaction ([`Atomic`]), so a failure leaves the caller's transaction as it was.
//! * `read`: the pages, counts and facets of both logs, and the "has this happened lately"
//!   questions that keep a flood from becoming a flood of entries. The audit log is for admins;
//!   the events of a project are for the members of that project (the rule is in the statement).
//! * `maintain`: the chain, the settings, pruning. For admins and the log upkeep.
//! * `names`: what users, projects, runners and runs are called now, and the facts events are
//!   made of.
//!
//! The statements are fixed fragments with bound values, put together by [`Sql`](super::Sql):
//! the lists have filters that come and go, and a test checks the plan of the ones that matter.

pub mod maintain;
pub mod names;
pub mod read;
pub mod write;

use super::{Conn, Result, Tx};
use sea_orm::FromQueryResult;
use serde::Serialize;

/// A [`Db`](super::Db) or a [`Tx`] that can open a transaction of its own: a real one on the
/// database, a savepoint inside a transaction.
pub trait Atomic: Conn {
    fn nested(&self) -> impl Future<Output = Result<Tx>> + Send;
}

impl Atomic for super::Db {
    async fn nested(&self) -> Result<Tx> {
        self.begin().await
    }
}

impl Atomic for Tx {
    async fn nested(&self) -> Result<Tx> {
        use sea_orm::TransactionTrait;
        Ok(Tx(self.0.begin().await?))
    }
}

/// An entry as it is stored: the columns of `audit_entries`.
#[derive(Clone, Debug, Serialize, FromQueryResult)]
#[cfg_attr(test, derive(sqlx::FromRow))]
pub struct Stored {
    pub id: i64,
    pub created_at: i64,
    pub action: String,
    pub category: String,
    pub outcome: String,
    pub error_kind: String,
    pub actor_kind: String,
    pub actor_id: Option<i64>,
    pub actor_name: String,
    pub actor_role: String,
    pub actor_is_admin: bool,
    pub via: String,
    pub credential_id: Option<i64>,
    pub target_kind: Option<String>,
    pub target_id: Option<i64>,
    pub target_name: String,
    pub project_id: Option<i64>,
    pub project_name: String,
    pub client_address: Option<String>,
    pub user_agent: String,
    pub request_id: String,
    pub note: String,
    pub change_count: i64,
    pub changes_omitted: i64,
    pub schema_version: i64,
    pub prev_hash: String,
    pub entry_hash: String,
}

/// A change as it is stored: the columns of `audit_changes` that the hash covers.
#[derive(Clone, Debug, Serialize, FromQueryResult)]
#[cfg_attr(test, derive(sqlx::FromRow))]
pub struct StoredChange {
    #[serde(skip)]
    pub audit_entry_id: i64,
    pub position: i64,
    pub field: String,
    pub value_type: String,
    pub before_value: Option<String>,
    pub after_value: Option<String>,
    pub is_secret: bool,
    pub before_truncated: bool,
    pub after_truncated: bool,
}

/// An event as it is stored.
#[derive(Clone, Debug, Serialize, FromQueryResult)]
#[cfg_attr(test, derive(sqlx::FromRow))]
pub struct EventRow {
    pub id: i64,
    pub created_at: i64,
    /// The column is `last_occurred_at`; the name here and in the JSON stays.
    #[sea_orm(from_alias = "last_occurred_at")]
    #[cfg_attr(test, sqlx(rename = "last_occurred_at"))]
    pub last_at: i64,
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
}

/// The settings of the two logs.
#[derive(Clone, Debug, Serialize, FromQueryResult)]
pub struct Settings {
    pub event_retention_days: i64,
    pub event_max_rows: i64,
    pub audit_retention_days: i64,
}

/// Where the chain stands.
#[derive(Clone, Debug, Serialize, FromQueryResult)]
pub struct Chain {
    pub head_id: i64,
    pub head_hash: String,
    pub anchor_id: i64,
    pub anchor_hash: String,
    pub verified_id: i64,
    pub verified_hash: String,
    pub verified_at: Option<i64>,
    /// The last check that began at the start of the chain.
    pub full_verified_at: Option<i64>,
    pub status: String,
    pub broken_id: Option<i64>,
    pub broken_reason: String,
    pub exported_through_id: i64,
    pub exported_at: Option<i64>,
}
