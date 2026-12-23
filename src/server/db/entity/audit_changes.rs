// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "audit_changes")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub audit_entry_id: i64,
    pub position: i64,
    pub field: String,
    pub value_type: String,
    pub before_value: Option<String>,
    pub after_value: Option<String>,
    pub is_secret: bool,
    pub before_truncated: bool,
    pub after_truncated: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
