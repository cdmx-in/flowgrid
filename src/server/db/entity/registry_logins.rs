// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "registry_logins")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub registry: String,
    pub username: String,
    pub password: Vec<u8>,
    pub updated_at: i64,
    pub updated_by_user_id: Option<i64>,
}

// Not derived: `{:?}` of a derived one prints a secret, byte by byte.
#[rustfmt::skip]
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("id", &self.id)
            .field("registry", &self.registry)
            .field("username", &self.username)
            .field("password", &format_args!("[redacted]"))
            .field("updated_at", &self.updated_at)
            .field("updated_by_user_id", &self.updated_by_user_id)
            .finish()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
