// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "projects")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub name: String,
    pub source_kind: String,
    pub ai_allowed: bool,
    pub security_gate: bool,
    pub default_branch: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
