// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "events")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub created_at: i64,
    pub last_occurred_at: i64,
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

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
