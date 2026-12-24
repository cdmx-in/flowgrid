// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "runners")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub name: String,
    pub capacity: i64,
    pub credential_hash: String,
    pub protocol_version: i64,
    pub paused: bool,
    pub revoked: bool,
    pub restricted: bool,
    pub last_seen_at: i64,
    pub pool: String,
}

// Not derived: `{:?}` of a derived one prints a secret, byte by byte.
#[rustfmt::skip]
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("capacity", &self.capacity)
            .field("credential_hash", &format_args!("[redacted]"))
            .field("protocol_version", &self.protocol_version)
            .field("paused", &self.paused)
            .field("revoked", &self.revoked)
            .field("restricted", &self.restricted)
            .field("last_seen_at", &self.last_seen_at)
            .field("pool", &self.pool)
            .finish()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
