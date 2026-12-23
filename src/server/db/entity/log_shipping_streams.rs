// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "log_shipping_streams")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub log_shipping_destination_id: i64,
    #[sea_orm(primary_key, auto_increment = false)]
    pub stream: String,
    pub last_shipped_id: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
