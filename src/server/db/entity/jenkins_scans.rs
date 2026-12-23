// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "jenkins_scans")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub jenkins_connection_id: i64,
    pub state: String,
    pub phase: String,
    pub jobs_done: i64,
    pub jobs_total: i64,
    pub requests: i64,
    pub folders: i64,
    pub jenkins_version: String,
    pub error: String,
    pub started_by_user_id: Option<i64>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
