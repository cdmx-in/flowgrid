// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "artifacts")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub run_id: i64,
    pub step_index: i64,
    pub name: String,
    pub sha256: String,
    pub size: i64,
    pub created_at: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
