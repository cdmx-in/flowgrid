// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "project_hooks")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub project_id: i64,
    pub hook_key: String,
    pub hook_secret: Vec<u8>,
    pub forge_hook_id: String,
    pub last_delivery_at: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
