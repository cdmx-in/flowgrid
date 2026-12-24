//! Projects added by URL, their labels and pipeline, and the role of a caller in a project. What
//! belongs to a project that follows a forge (polls, hooks, refs) is in `forge.rs`.

use super::entity::projects;
use super::{Access, Conn, Result, Sql, Tx};
use crate::server::auth::Role;
use sea_orm::{DbErr, EntityTrait, FromQueryResult, QueryFilter, QueryOrder};

/// What every project has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub source_kind: String,
}

impl From<projects::Model> for Project {
    fn from(m: projects::Model) -> Self {
        Project {
            id: m.id,
            name: m.name,
            source_kind: m.source_kind,
        }
    }
}

/// The projects the access sees, by name.
pub async fn list(c: &impl Conn, access: &Access) -> Result<Vec<Project>> {
    let rows = projects::Entity::find()
        .filter(access.condition(projects::Column::Id))
        .order_by_asc(projects::Column::Name)
        .order_by_asc(projects::Column::Id)
        .all(c.raw())
        .await?;
    Ok(rows.into_iter().map(Project::from).collect())
}

/// One project, if the access sees it. A project it may not see is as missing as one that is
/// not there.
pub async fn get(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Project>> {
    let row = projects::Entity::find_by_id(id)
        .filter(access.condition(projects::Column::Id))
        .one(c.raw())
        .await?;
    Ok(row.map(Project::from))
}

#[derive(FromQueryResult)]
struct RoleRow {
    role: Option<String>,
}

/// The role the access has in project `id`, as far as it goes: an admin is `Admin`, a member has
/// the role of the membership, a token no more than its scope allows. `None` for a project that
/// does not exist, one the access cannot see (a member of nothing, a token whose list leaves it
/// out) and for a runner, which has no role. The route gate asks this.
pub async fn role(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Role>> {
    let Some(cap) = access.cap() else {
        return Ok(None);
    };
    let row: Option<RoleRow> = Sql::new("SELECT CASE WHEN ")
        .bind(access.is_admin())
        .text(" THEN 'admin' ELSE (SELECT role FROM members WHERE project_id = p.id AND user_id = ")
        .bind(access.user().unwrap_or(0))
        .text(") END AS role FROM projects p WHERE p.id = ")
        .bind(id)
        .within(access, "p.id")
        .one(c)
        .await?;
    Ok(row
        .and_then(|r| r.role)
        .and_then(|r| Role::parse(&r))
        .map(|r| r.min(cap)))
}

/// The same for the project of run `run_id`: what the gate of a route about a run asks.
pub async fn run_role(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<Role>> {
    let Some(cap) = access.cap() else {
        return Ok(None);
    };
    let row: Option<RoleRow> = Sql::new("SELECT CASE WHEN ")
        .bind(access.is_admin())
        .text(" THEN 'admin' ELSE (SELECT role FROM members m WHERE m.project_id = r.project_id AND m.user_id = ")
        .bind(access.user().unwrap_or(0))
        .text(") END AS role FROM runs r WHERE r.id = ")
        .bind(run_id)
        .within(access, "r.project_id")
        .one(c)
        .await?;
    Ok(row
        .and_then(|r| r.role)
        .and_then(|r| Role::parse(&r))
        .map(|r| r.min(cap)))
}

/// What the settings form edits and the audit log diffs.
#[derive(Clone, Debug, PartialEq, Eq, FromQueryResult)]
pub struct Settings {
    pub name: String,
    pub repo_url: String,
    /// Comma-separated, sorted.
    pub labels: String,
    /// Where the project follows a forge: its name and repository come from there.
    pub forge: bool,
    pub ai_allowed: bool,
    pub security_gate: bool,
}

/// The settings of project `id`, if the access sees it.
pub async fn settings(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Settings>> {
    Sql::new(
        "SELECT p.name, r.repo_url,
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels
                          WHERE project_id = p.id), '') AS labels,
                p.source_kind != 'url' AS forge, p.ai_allowed, p.security_gate
         FROM projects p JOIN project_repo_urls r ON r.project_id = p.id
         WHERE p.id = ",
    )
    .bind(id)
    .within(access, "p.id")
    .one(c)
    .await
}

/// The pipeline text of a project by URL (empty for one that follows a forge), as the editor
/// starts from it.
#[derive(Clone, Debug, PartialEq, Eq, FromQueryResult)]
pub struct Pipeline {
    pub name: String,
    pub pipeline: String,
    pub forge: bool,
}

pub async fn pipeline(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Pipeline>> {
    Sql::new(
        "SELECT p.name, COALESCE(u.pipeline, '') AS pipeline, p.source_kind != 'url' AS forge
         FROM projects p LEFT JOIN project_url_sources u ON u.project_id = p.id
         WHERE p.id = ",
    )
    .bind(id)
    .within(access, "p.id")
    .one(c)
    .await
}

/// Makes a project by URL with its labels and pipeline. Only an admin makes one. Run it in a
/// transaction: the database makes the source row, and the rest fills it.
pub async fn create(
    tx: &Tx,
    access: &Access,
    name: &str,
    repo_url: &str,
    labels: &str,
    pipeline: &str,
) -> Result<i64> {
    access.require_admin()?;
    let id: i64 = Sql::new("INSERT INTO projects (name) VALUES (")
        .bind(name)
        .text(") RETURNING id")
        .scalar(tx)
        .await?
        .ok_or(DbErr::RecordNotInserted)?;
    // The database made the source row, empty.
    Sql::new("UPDATE project_url_sources SET repo_url = ")
        .bind(repo_url)
        .text(", pipeline = ")
        .bind(pipeline)
        .text(" WHERE project_id = ")
        .bind(id)
        .exec(tx)
        .await?;
    set_labels(tx, id, labels).await?;
    Ok(id)
}

/// Changes what was sent (`None` stays as it is). A project that follows a forge has no
/// repository URL of its own, so only its labels change. `false`: not changed, because the
/// access may not (an admin only), or there is no such project.
pub async fn update(
    tx: &Tx,
    access: &Access,
    id: i64,
    name: Option<&str>,
    repo_url: Option<&str>,
    labels: Option<&str>,
) -> Result<bool> {
    let found = Sql::new("UPDATE projects SET name = COALESCE(")
        .bind(name)
        .text(", name) WHERE id = ")
        .bind(id)
        .within_role(access, "id", Role::Admin)
        .exec(tx)
        .await?;
    if found == 0 {
        return Ok(false);
    }
    // A forge project answered 409 before this when it had a repo_url to change: only url rows
    // match.
    Sql::new("UPDATE project_url_sources SET repo_url = COALESCE(")
        .bind(repo_url)
        .text(", repo_url) WHERE project_id = ")
        .bind(id)
        .within_role(access, "project_id", Role::Admin)
        .exec(tx)
        .await?;
    if let Some(labels) = labels {
        set_labels(tx, id, labels).await?;
    }
    Ok(true)
}

/// Replaces the pipeline of a project by URL. `false`: the access is not a maintainer of it, or
/// it follows a forge, or does not exist.
pub async fn save_pipeline(c: &impl Conn, access: &Access, id: i64, source: &str) -> Result<bool> {
    let n = Sql::new("UPDATE project_url_sources SET pipeline = ")
        .bind(source)
        .text(" WHERE project_id = ")
        .bind(id)
        .within_role(access, "project_id", Role::Maintainer)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// Replaces the labels of a project with those of the comma-separated text (sorted, without
/// repeats, as `protocol::labels` made them; the table's own CHECKs refuse anything else). The
/// caller has already checked that the access may change the project.
pub(super) async fn set_labels(c: &impl Conn, project: i64, labels: &str) -> Result<()> {
    Sql::new("DELETE FROM project_labels WHERE project_id = ")
        .bind(project)
        .exec(c)
        .await?;
    for label in labels.split(',').filter(|l| !l.is_empty()) {
        Sql::new("INSERT OR IGNORE INTO project_labels (project_id, label) VALUES (")
            .bind(project)
            .text(", ")
            .bind(label)
            .text(")")
            .exec(c)
            .await?;
    }
    Ok(())
}
