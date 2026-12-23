// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "jenkins_connections")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub name: String,
    pub base_url: String,
    pub username: String,
    pub token_sealed: Option<Vec<u8>>,
    pub ca_pem: String,
    pub allow_plain_http: bool,
    pub plain_http_acknowledged_at: Option<i64>,
    pub plain_http_acknowledged_by_user_id: Option<i64>,
    pub created_by_user_id: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

// Not derived: `{:?}` of a derived one prints a secret, byte by byte.
#[rustfmt::skip]
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("username", &self.username)
            .field("token_sealed", &format_args!("[redacted]"))
            .field("ca_pem", &self.ca_pem)
            .field("allow_plain_http", &self.allow_plain_http)
            .field("plain_http_acknowledged_at", &self.plain_http_acknowledged_at)
            .field("plain_http_acknowledged_by_user_id", &self.plain_http_acknowledged_by_user_id)
            .field("created_by_user_id", &self.created_by_user_id)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
