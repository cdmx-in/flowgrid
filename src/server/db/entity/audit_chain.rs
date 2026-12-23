// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "audit_chain")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub head_id: i64,
    pub head_hash: String,
    pub anchor_id: i64,
    pub anchor_hash: String,
    pub verified_id: i64,
    pub verified_hash: String,
    pub verified_at: Option<i64>,
    pub full_verified_at: Option<i64>,
    pub status: String,
    pub broken_id: Option<i64>,
    pub broken_reason: String,
    pub exported_through_id: i64,
    pub exported_at: Option<i64>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
