// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "audit_entries")]
pub struct Model {
    #[sea_orm(primary_key)]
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

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
