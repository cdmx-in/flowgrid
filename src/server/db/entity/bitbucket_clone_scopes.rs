// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "bitbucket_clone_scopes")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub bitbucket_workspace_id: i64,
    #[sea_orm(primary_key, auto_increment = false)]
    pub position: i64,
    pub scope: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
