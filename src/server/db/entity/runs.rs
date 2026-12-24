// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "runs")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub project_id: i64,
    pub number: i64,
    pub state: String,
    pub kind: String,
    pub ref_name: String,
    pub branch: String,
    pub sha: String,
    pub author: String,
    pub message: String,
    pub job: String,
    pub runner_id: Option<i64>,
    pub cancel_requested: bool,
    pub lease_expires_at: i64,
    pub available_at: i64,
    pub status_sent: String,
    pub error: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub waited: String,
    pub gate: String,
    pub pool: String,
    pub judged_at: Option<i64>,
    pub on_default_at: Option<i64>,
    pub by_hand: bool,
    pub fork: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
