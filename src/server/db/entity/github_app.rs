// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "github_app")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub github_app_id: i64,
    pub slug: String,
    pub github_client_id: String,
    pub private_key: Vec<u8>,
}

// Not derived: `{:?}` of a derived one prints a secret, byte by byte.
#[rustfmt::skip]
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("id", &self.id)
            .field("github_app_id", &self.github_app_id)
            .field("slug", &self.slug)
            .field("github_client_id", &self.github_client_id)
            .field("private_key", &format_args!("[redacted]"))
            .finish()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
