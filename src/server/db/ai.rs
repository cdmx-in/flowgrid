//! The AI assistant's one endpoint (`ai_settings`: no row, off), and the switch each project has.

use super::{Access, Conn, Result, Sql};
use crate::server::auth::Role;
use sea_orm::FromQueryResult;

#[derive(Clone, Debug, PartialEq, Eq, FromQueryResult)]
pub struct Settings {
    pub enabled: bool,
    pub base_url: String,
    pub allow_plain_http: bool,
    /// Sealed with `base_url` in its purpose. `None`: the endpoint takes no key.
    pub sealed_key: Option<Vec<u8>>,
    pub model: String,
    pub updated_at: i64,
}

/// The stored endpoint, if an admin ever saved one. No project is in the row: what may be done
/// with it is decided by who asks, at the routes.
pub async fn settings(c: &impl Conn) -> Result<Option<Settings>> {
    Sql::new(
        "SELECT enabled, base_url, allow_plain_http, sealed_key, model, updated_at \
         FROM ai_settings WHERE id = 1",
    )
    .one(c)
    .await
}

pub async fn save(c: &impl Conn, access: &Access, s: &Settings) -> Result<()> {
    access.require_admin()?;
    Sql::new(
        "INSERT INTO ai_settings \
           (id, enabled, base_url, allow_plain_http, sealed_key, model, updated_at) VALUES (1, ",
    )
    .bind(s.enabled)
    .text(", ")
    .bind(s.base_url.as_str())
    .text(", ")
    .bind(s.allow_plain_http)
    .text(", ")
    .bind(s.sealed_key.clone())
    .text(", ")
    .bind(s.model.as_str())
    .text(", ")
    .bind(s.updated_at)
    .text(
        ") ON CONFLICT (id) DO UPDATE SET enabled = excluded.enabled, \
           base_url = excluded.base_url, allow_plain_http = excluded.allow_plain_http, \
           sealed_key = excluded.sealed_key, model = excluded.model, \
           updated_at = excluded.updated_at",
    )
    .exec(c)
    .await?;
    Ok(())
}

/// Whether the assistant may be used on this project. `None`: no such project, for the access.
pub async fn project_allowed(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
) -> Result<Option<bool>> {
    #[derive(FromQueryResult)]
    struct Row {
        ai_allowed: bool,
    }
    let row: Option<Row> = Sql::new("SELECT ai_allowed FROM projects WHERE id = ")
        .bind(project_id)
        .within(access, "id")
        .one(c)
        .await?;
    Ok(row.map(|r| r.ai_allowed))
}

/// An admin's switch. `false`: not changed (no such project, or not an admin).
pub async fn set_project_allowed(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    allowed: bool,
) -> Result<bool> {
    Ok(Sql::new("UPDATE projects SET ai_allowed = ")
        .bind(allowed)
        .text(" WHERE id = ")
        .bind(project_id)
        .within_role(access, "id", Role::Admin)
        .exec(c)
        .await?
        > 0)
}
