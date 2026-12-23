// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

use sea_orm::entity::prelude::*;

#[derive(Clone, PartialEq, DeriveEntityModel)]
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

// Not derived: `{:?}` of a derived one prints a secret, byte by byte.
#[rustfmt::skip]
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("enabled", &self.enabled)
            .field("all_projects", &self.all_projects)
            .field("dropped", &self.dropped)
            .field("secret", &format_args!("[redacted]"))
            .field("chat_hint", &self.chat_hint)
            .field("mail_host", &self.mail_host)
            .field("mail_port", &self.mail_port)
            .field("mail_tls", &self.mail_tls)
            .field("mail_username", &self.mail_username)
            .field("mail_from", &self.mail_from)
            .field("mail_reply_to", &self.mail_reply_to)
            .field("mail_ca_pem", &self.mail_ca_pem)
            .field("whatsapp_phone_number_id", &self.whatsapp_phone_number_id)
            .field("whatsapp_template", &self.whatsapp_template)
            .field("whatsapp_language", &self.whatsapp_language)
            .finish()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
