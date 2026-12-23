// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "event_states")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub state_key: String,
    pub state_value: String,
    pub changed_at: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
