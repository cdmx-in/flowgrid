// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "api_tokens")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub public_id: String,
    pub secret_hash: String,
    pub scope: String,
    pub all_projects: bool,
    pub expires_at: Option<i64>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub last_used_address: Option<String>,
    pub revoked_at: Option<i64>,
}

// Not derived: `{:?}` of a derived one prints a secret, byte by byte.
#[rustfmt::skip]
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("id", &self.id)
            .field("user_id", &self.user_id)
            .field("name", &self.name)
            .field("public_id", &self.public_id)
            .field("secret_hash", &format_args!("[redacted]"))
            .field("scope", &self.scope)
            .field("all_projects", &self.all_projects)
            .field("expires_at", &self.expires_at)
            .field("created_at", &self.created_at)
            .field("last_used_at", &self.last_used_at)
            .field("last_used_address", &self.last_used_address)
            .field("revoked_at", &self.revoked_at)
            .finish()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
