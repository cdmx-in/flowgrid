//! The Bitbucket Cloud workspace: one row with the admin token and the token runners clone with,
//! both sealed. Settings of the server, not of a project: only an admin asks, except the three
//! credential reads, which the server's own forge code makes.

use super::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;

#[derive(Clone, Debug, FromQueryResult)]
pub struct Workspace {
    pub slug: String,
    /// What Bitbucket said the clone token can do, as it listed it: "a, b". Empty: it did not say.
    pub clone_scopes: String,
}

/// The connected workspace, `None` while Bitbucket is not connected.
pub async fn workspace(c: &impl Conn, access: &Access) -> Result<Option<Workspace>> {
    access.require_admin()?;
    Sql::new(
        "SELECT slug, COALESCE((SELECT group_concat(scope, ', ' ORDER BY position)
                                FROM bitbucket_clone_scopes
                                WHERE bitbucket_workspace_id = id), '') AS clone_scopes
         FROM bitbucket_workspace",
    )
    .one(c)
    .await
}

/// Whether a project follows this repository already.
pub async fn repo_taken(c: &impl Conn, access: &Access, uuid: &str) -> Result<bool> {
    access.require_admin()?;
    let found: Option<i64> =
        Sql::new("SELECT project_id FROM project_bitbucket_sources WHERE bitbucket_repo_uuid = ")
            .bind(uuid)
            .scalar(c)
            .await?;
    Ok(found.is_some())
}

/// Whether repositories of a workspace other than `workspace` are connected: another workspace
/// would leave them without a token.
pub async fn elsewhere(c: &impl Conn, access: &Access, workspace: &str) -> Result<bool> {
    access.require_admin()?;
    let found: Option<i64> = Sql::new(
        "SELECT 1 FROM projects WHERE source_kind = 'bitbucket'
           AND (SELECT slug FROM bitbucket_workspace) != ",
    )
    .bind(workspace)
    .scalar(c)
    .await?;
    Ok(found.is_some())
}

/// Keeps the workspace and its admin token. What was made for another workspace (the clone
/// token, its scopes, an acceptance of the admin token) is no use in this one, so it goes.
pub async fn save_workspace(
    c: &impl Conn,
    access: &Access,
    workspace: &str,
    sealed: &[u8],
) -> Result<()> {
    access.require_admin()?;
    Sql::new(
        "DELETE FROM bitbucket_clone_scopes
         WHERE (SELECT slug FROM bitbucket_workspace WHERE id = 1) != ",
    )
    .bind(workspace)
    .exec(c)
    .await?;
    // The slug is bound twice: `?1` of the statement is two placeholders here.
    Sql::new("INSERT INTO bitbucket_workspace (id, slug, token) VALUES (1, ")
        .bind(workspace)
        .text(", ")
        .bind(sealed.to_vec())
        .text(
            ") ON CONFLICT (id) DO UPDATE SET slug = excluded.slug, token = excluded.token,
               clone_token = CASE WHEN slug = ",
        )
        .bind(workspace)
        .text(" THEN clone_token END, clone_fallback_at = CASE WHEN slug = ")
        .bind(workspace)
        .text(" THEN clone_fallback_at ELSE 0 END")
        .exec(c)
        .await?;
    Ok(())
}

/// The token runners clone with, and the scopes Bitbucket reported for it (one row each; its
/// text is "a, b"). An acceptance of the admin token is over once there is something better.
pub async fn set_clone_token(
    c: &impl Conn,
    access: &Access,
    sealed: &[u8],
    scopes: &str,
) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE bitbucket_workspace SET clone_token = ")
        .bind(sealed.to_vec())
        .text(", clone_fallback_at = 0")
        .exec(c)
        .await?;
    Sql::new("DELETE FROM bitbucket_clone_scopes WHERE bitbucket_workspace_id = 1")
        .exec(c)
        .await?;
    let listed = scopes.split(',').map(str::trim).filter(|s| !s.is_empty());
    for (position, scope) in (0_i64..).zip(listed) {
        Sql::new("INSERT INTO bitbucket_clone_scopes (bitbucket_workspace_id, position, scope) VALUES (1, ")
            .bind(position)
            .text(", ")
            .bind(scope)
            .text(")")
            .exec(c)
            .await?;
    }
    Ok(())
}

/// An admin accepted (`at`, the time) or withdrew (0) that runners clone with the admin token.
/// `false`: Bitbucket is not connected.
pub async fn set_clone_fallback(c: &impl Conn, access: &Access, at: i64) -> Result<bool> {
    access.require_admin()?;
    let n = Sql::new("UPDATE bitbucket_workspace SET clone_fallback_at = ")
        .bind(at)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// The sealed admin token. Takes no access: the server's own forge code (the poller, a checkout)
/// opens it, and it never leaves the server.
pub async fn admin_token(c: &impl Conn) -> Result<Option<Vec<u8>>> {
    Sql::new("SELECT token FROM bitbucket_workspace")
        .scalar(c)
        .await
}

/// The sealed token runners clone with, if one was given. No access, as `admin_token`.
pub async fn clone_token(c: &impl Conn) -> Result<Option<Vec<u8>>> {
    let row: Option<Option<Vec<u8>>> = Sql::new("SELECT clone_token FROM bitbucket_workspace")
        .scalar(c)
        .await?;
    Ok(row.flatten())
}

/// What runners clone with, as the row says: `(a clone token is set, when the admin token was
/// accepted instead)`; `None` while Bitbucket is not connected. No access, as `admin_token`.
pub async fn clone_state(c: &impl Conn) -> Result<Option<(bool, i64)>> {
    #[derive(FromQueryResult)]
    struct State {
        has_token: bool,
        accepted_at: i64,
    }
    let row: Option<State> = Sql::new(
        "SELECT clone_token IS NOT NULL AS has_token, clone_fallback_at AS accepted_at
         FROM bitbucket_workspace",
    )
    .one(c)
    .await?;
    Ok(row.map(|r| (r.has_token, r.accepted_at)))
}
