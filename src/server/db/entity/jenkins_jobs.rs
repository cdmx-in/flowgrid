// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "jenkins_jobs")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub jenkins_connection_id: i64,
    pub path: String,
    pub jenkins_class: String,
    pub kind: String,
    pub classification: String,
    pub status: String,
    pub disabled: bool,
    pub uses_credentials: bool,
    pub placeholder_image: bool,
    pub scm_url: String,
    pub draft: Option<String>,
    pub draft_edited: bool,
    pub config_sha256: String,
    pub project_id: Option<i64>,
    pub imported_at: Option<i64>,
    pub seen_at: i64,
    pub updated_at: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
