// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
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

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
