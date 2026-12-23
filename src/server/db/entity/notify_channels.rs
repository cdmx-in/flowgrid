// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "notify_channels")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub all_projects: bool,
    pub dropped: i64,
    pub secret: Vec<u8>,
    pub chat_hint: Option<String>,
    pub mail_host: Option<String>,
    pub mail_port: Option<i64>,
    pub mail_tls: Option<String>,
    pub mail_username: Option<String>,
    pub mail_from: Option<String>,
    pub mail_reply_to: String,
    pub mail_ca_pem: String,
    pub whatsapp_phone_number_id: Option<String>,
    pub whatsapp_template: Option<String>,
    pub whatsapp_language: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
