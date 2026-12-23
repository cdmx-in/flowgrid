// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "project_hooks")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub project_id: i64,
    pub hook_key: String,
    pub hook_secret: Vec<u8>,
    pub forge_hook_id: String,
    pub last_delivery_at: i64,
}

// Not derived: `{:?}` of a derived one prints a secret, byte by byte.
#[rustfmt::skip]
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("project_id", &self.project_id)
            .field("hook_key", &self.hook_key)
            .field("hook_secret", &format_args!("[redacted]"))
            .field("forge_hook_id", &self.forge_hook_id)
            .field("last_delivery_at", &self.last_delivery_at)
            .finish()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
