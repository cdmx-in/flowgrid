// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "findings")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub project_id: i64,
    pub fingerprint: String,
    pub tool: String,
    pub rule_name: String,
    pub severity: String,
    pub path: String,
    pub title: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub excepted_by_user_id: Option<i64>,
    pub excepted_reason: String,
    pub excepted_until_at: Option<i64>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
