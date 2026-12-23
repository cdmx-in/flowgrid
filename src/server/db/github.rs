//! The GitHub App Flowgrid registered: one row, its key sealed. Settings of the server, not of a
//! project: only an admin asks, except `credentials`, which the server's own forge code reads.

use super::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;

/// What proves we are the app. The key is sealed.
#[derive(Clone, FromQueryResult)]
pub struct Credentials {
    pub client_id: String,
    pub private_key: Vec<u8>,
}

// Not derived: `{:?}` of a derived one prints the sealed key, byte by byte.
impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("client_id", &self.client_id)
            .field("private_key", &format_args!("[redacted]"))
            .finish()
    }
}

/// The app's credentials, `None` while GitHub is not connected. Takes no access: it is the
/// server that signs for the app (the poller, a checkout), and the key leaves here sealed.
pub async fn credentials(c: &impl Conn) -> Result<Option<Credentials>> {
    Sql::new("SELECT github_client_id AS client_id, private_key FROM github_app")
        .one(c)
        .await
}

/// The app's name on GitHub, `None` while GitHub is not connected.
pub async fn slug(c: &impl Conn, access: &Access) -> Result<Option<String>> {
    access.require_admin()?;
    Sql::new("SELECT slug FROM github_app").scalar(c).await
}

/// Whether a project follows this repository already.
pub async fn repo_taken(c: &impl Conn, access: &Access, repo_id: i64) -> Result<bool> {
    access.require_admin()?;
    let found: Option<i64> =
        Sql::new("SELECT project_id FROM project_github_sources WHERE github_repo_id = ")
            .bind(repo_id)
            .scalar(c)
            .await?;
    Ok(found.is_some())
}

/// Keeps the app GitHub made. `false`: one is connected already.
pub async fn connect(
    c: &impl Conn,
    access: &Access,
    app_id: i64,
    slug: &str,
    client_id: &str,
    sealed_key: &[u8],
) -> Result<bool> {
    access.require_admin()?;
    let n = Sql::new(
        "INSERT OR IGNORE INTO github_app (id, github_app_id, slug, github_client_id, private_key)
         VALUES (1, ",
    )
    .bind(app_id)
    .text(", ")
    .bind(slug)
    .text(", ")
    .bind(client_id)
    .text(", ")
    .bind(sealed_key.to_vec())
    .text(")")
    .exec(c)
    .await?;
    Ok(n > 0)
}
