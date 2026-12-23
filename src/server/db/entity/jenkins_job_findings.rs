// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "jenkins_job_findings")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub jenkins_job_id: i64,
    pub position: i64,
    pub code: String,
    pub severity: String,
    pub line: Option<i64>,
    pub preview: Option<String>,
    pub detail: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
