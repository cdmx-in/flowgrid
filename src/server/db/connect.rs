//! A project added by URL becomes a forge project in place: the mirror of `forge::disconnect`.
//! The project's row stays, so everything that points at it stays.

use super::{Access, Result, Sql, Tx};
use crate::server::auth::Role;
use sea_orm::FromQueryResult;

/// The repository a project is to follow, as its forge named it.
#[derive(Clone, Copy, Debug)]
pub enum Source<'a> {
    Github { installation: i64, repo_id: i64 },
    Bitbucket { uuid: &'a str },
}

/// The project by URL follows `source` from now on. Its own steps are kept aside, the security
/// check is off, and nothing seen of an earlier repository counts. `false`: it is not a project
/// by URL, the access is not an admin, or there is no such project. That the repository is free
/// is the caller's to ask; the database refuses one taken twice. In a transaction.
pub async fn connect(
    tx: &Tx,
    access: &Access,
    id: i64,
    source: Source<'_>,
    full_name: &str,
) -> Result<bool> {
    // Only a project by URL has a row to keep, so this asks everything at once.
    let kept = Sql::new(
        "INSERT INTO project_former_url_sources (project_id, pipeline)
         SELECT project_id, pipeline FROM project_url_sources WHERE project_id = ",
    )
    .bind(id)
    .within_role(access, "project_id", Role::Admin)
    .text(" ON CONFLICT (project_id) DO UPDATE SET pipeline = excluded.pipeline")
    .exec(tx)
    .await?;
    if kept == 0 {
        return Ok(false);
    }
    // A poll row left behind would say the repository was seen already, and build all of it.
    // The url row goes before the kind changes, as the forge rows do on the way back.
    for table in [
        "DELETE FROM project_hooks WHERE project_id = ",
        "DELETE FROM project_polls WHERE project_id = ",
        "DELETE FROM project_refs WHERE project_id = ",
        "DELETE FROM project_url_sources WHERE project_id = ",
    ] {
        Sql::new(table).bind(id).exec(tx).await?;
    }
    let kind = match source {
        Source::Github { .. } => "github",
        Source::Bitbucket { .. } => "bitbucket",
    };
    Sql::new("UPDATE projects SET security_gate = 0, default_branch = '', source_kind = ")
        .bind(kind)
        .text(" WHERE id = ")
        .bind(id)
        .exec(tx)
        .await?;
    // A check of another repository's default branch is nothing to compare this one's with.
    Sql::new(
        "UPDATE runs SET on_default_at = NULL WHERE on_default_at IS NOT NULL AND project_id = ",
    )
    .bind(id)
    .exec(tx)
    .await?;
    let row = match source {
        Source::Github {
            installation,
            repo_id,
        } => Sql::new(
            "INSERT INTO project_github_sources
               (project_id, github_repo_id, github_installation_id, full_name) VALUES (",
        )
        .bind(id)
        .text(", ")
        .bind(repo_id)
        .text(", ")
        .bind(installation),
        Source::Bitbucket { uuid } => Sql::new(
            "INSERT INTO project_bitbucket_sources
               (project_id, bitbucket_repo_uuid, full_name) VALUES (",
        )
        .bind(id)
        .text(", ")
        .bind(uuid),
    };
    row.text(", ").bind(full_name).text(")").exec(tx).await?;
    Ok(true)
}

/// The secrets of the project that have no limit, each now limited to `branch`; with no
/// `branch`, only named. None if the access is not an admin. In a transaction.
pub async fn limit_open_secrets(
    tx: &Tx,
    access: &Access,
    id: i64,
    branch: &str,
) -> Result<Vec<String>> {
    #[derive(FromQueryResult)]
    struct Open {
        id: i64,
        name: String,
    }
    let open: Vec<Open> = Sql::new(
        "SELECT s.id AS id, s.name AS name FROM project_secrets s
         WHERE NOT EXISTS (SELECT 1 FROM project_secret_refs r WHERE r.project_secret_id = s.id)
           AND s.project_id = ",
    )
    .bind(id)
    .within_role(access, "s.project_id", Role::Admin)
    .text(" ORDER BY s.name")
    .all(tx)
    .await?;
    if !branch.is_empty() {
        for secret in &open {
            Sql::new("INSERT INTO project_secret_refs (project_secret_id, kind, pattern) VALUES (")
                .bind(secret.id)
                .text(", 'branch', ")
                .bind(branch)
                .text(")")
                .exec(tx)
                .await?;
        }
    }
    Ok(open.into_iter().map(|s| s.name).collect())
}
