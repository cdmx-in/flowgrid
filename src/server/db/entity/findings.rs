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
    pub ai_verdict: Option<String>,
    pub ai_fixable: bool,
    pub ai_reason: String,
    pub ai_fix: String,
    pub ai_line: i64,
    pub ai_model: String,
    pub ai_at: Option<i64>,
    pub ai_from_default: bool,
    pub ai_rating: String,
    pub ai_rated_by_user_id: Option<i64>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
