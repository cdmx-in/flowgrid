// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "log_shipping_destinations")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub kind: String,
    pub enabled: bool,
    pub paused: bool,
    pub url: String,
    pub auth_kind: String,
    pub username: String,
    pub sealed_secret: Option<Vec<u8>>,
    pub secret_hint: String,
    pub ca_pem: String,
    pub index_prefix: String,
    pub rotation: String,
    pub instance_name: String,
    pub ship_step_logs: bool,
    pub ship_audit_events: bool,
    pub ship_run_events: bool,
    pub ship_existing: bool,
    pub batch_documents: i64,
    pub batch_bytes: i64,
    pub flush_seconds: i64,
    pub gzip: bool,
    pub index_shards: i64,
    pub index_replicas: i64,
    pub refresh_seconds: i64,
    pub retention_days: i64,
    pub dashboards_url: String,
    pub first_run_id: i64,
    pub documents_shipped: i64,
    pub documents_skipped: i64,
    pub last_success_at: Option<i64>,
    pub updated_at: i64,
}

// Not derived: `{:?}` of a derived one prints a secret, byte by byte.
#[rustfmt::skip]
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("enabled", &self.enabled)
            .field("paused", &self.paused)
            .field("url", &self.url)
            .field("auth_kind", &self.auth_kind)
            .field("username", &self.username)
            .field("sealed_secret", &format_args!("[redacted]"))
            .field("secret_hint", &self.secret_hint)
            .field("ca_pem", &self.ca_pem)
            .field("index_prefix", &self.index_prefix)
            .field("rotation", &self.rotation)
            .field("instance_name", &self.instance_name)
            .field("ship_step_logs", &self.ship_step_logs)
            .field("ship_audit_events", &self.ship_audit_events)
            .field("ship_run_events", &self.ship_run_events)
            .field("ship_existing", &self.ship_existing)
            .field("batch_documents", &self.batch_documents)
            .field("batch_bytes", &self.batch_bytes)
            .field("flush_seconds", &self.flush_seconds)
            .field("gzip", &self.gzip)
            .field("index_shards", &self.index_shards)
            .field("index_replicas", &self.index_replicas)
            .field("refresh_seconds", &self.refresh_seconds)
            .field("retention_days", &self.retention_days)
            .field("dashboards_url", &self.dashboards_url)
            .field("first_run_id", &self.first_run_id)
            .field("documents_shipped", &self.documents_shipped)
            .field("documents_skipped", &self.documents_skipped)
            .field("last_success_at", &self.last_success_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
