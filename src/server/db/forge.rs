//! Projects that follow a forge (GitHub or Bitbucket Cloud): the repositories polled, what was
//! seen of them, their webhooks and the commit statuses still to be sent. The forge's own
//! configuration (the app, the workspace) is in `github.rs` and `bitbucket.rs`.
//!
//! The poller and the webhook upkeep are background work (`Access::system()`); an admin's request
//! reaches `followed`, `add_*` and `disconnect` with the admin's access. Writes want `Role::Admin`:
//! an admin or the system, nobody else.

use super::gate::HAS_A_SAY;
use super::{Access, Conn, Result, Sql, Tx, projects};
use crate::server::auth::Role;
use sea_orm::{DbErr, FromQueryResult};

/// A project that follows a forge, as the poller needs it.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Followed {
    pub id: i64,
    pub full_name: String,
    /// `github` or `bitbucket`.
    pub forge: String,
    pub installation: Option<i64>,
    pub github_repo_id: Option<i64>,
    pub bitbucket_uuid: Option<String>,
    pub baselined: bool,
    /// The forge's number of our hook. Empty: none registered yet.
    pub forge_hook_id: String,
    pub last_delivery_at: i64,
    /// The Bitbucket workspace, once one is connected.
    pub workspace: Option<String>,
    /// Whether every new commit gets a security run.
    pub security_gate: bool,
}

/// Every project that follows a forge, or just `only`, that the access sees. By id.
pub async fn followed(c: &impl Conn, access: &Access, only: Option<i64>) -> Result<Vec<Followed>> {
    let mut q = Sql::new(
        "SELECT p.id, COALESCE(g.full_name, b.full_name, '') AS full_name,
                p.source_kind AS forge, g.github_installation_id AS installation,
                g.github_repo_id, b.bitbucket_repo_uuid AS bitbucket_uuid,
                pp.baselined AS baselined, p.security_gate AS security_gate,
                COALESCE(h.forge_hook_id, '') AS forge_hook_id,
                COALESCE(h.last_delivery_at, 0) AS last_delivery_at,
                (SELECT slug FROM bitbucket_workspace) AS workspace
         FROM projects p
         JOIN project_polls pp ON pp.project_id = p.id
         LEFT JOIN project_github_sources g ON g.project_id = p.id
         LEFT JOIN project_bitbucket_sources b ON b.project_id = p.id
         LEFT JOIN project_hooks h ON h.project_id = p.id
         WHERE p.source_kind != 'url'",
    );
    if let Some(id) = only {
        q.push(" AND p.id = ").push_bind(id);
    }
    q.push_within(access, "p.id");
    q.push(" ORDER BY p.id").all(c).await
}

// ---- Making and ending -------------------------------------------------------------------------

/// A GitHub project and its source row; the database makes the poll row. Only an admin makes
/// one. In a transaction: the schema cannot say that a project has its source row.
pub async fn add_github(
    tx: &Tx,
    access: &Access,
    installation: i64,
    repo_id: i64,
    full_name: &str,
    labels: &str,
) -> Result<i64> {
    access.require_admin()?;
    let id: i64 = Sql::new("INSERT INTO projects (name, source_kind) VALUES (")
        .bind(full_name)
        .text(", 'github') RETURNING id")
        .scalar(tx)
        .await?
        .ok_or(DbErr::RecordNotInserted)?;
    Sql::new(
        "INSERT INTO project_github_sources
           (project_id, github_repo_id, github_installation_id, full_name) VALUES (",
    )
    .bind(id)
    .text(", ")
    .bind(repo_id)
    .text(", ")
    .bind(installation)
    .text(", ")
    .bind(full_name)
    .text(")")
    .exec(tx)
    .await?;
    projects::set_labels(tx, id, labels).await?;
    Ok(id)
}

/// A Bitbucket project and its source row, as `add_github`.
pub async fn add_bitbucket(
    tx: &Tx,
    access: &Access,
    uuid: &str,
    full_name: &str,
    labels: &str,
) -> Result<i64> {
    access.require_admin()?;
    let id: i64 = Sql::new("INSERT INTO projects (name, source_kind) VALUES (")
        .bind(full_name)
        .text(", 'bitbucket') RETURNING id")
        .scalar(tx)
        .await?
        .ok_or(DbErr::RecordNotInserted)?;
    Sql::new(
        "INSERT INTO project_bitbucket_sources (project_id, bitbucket_repo_uuid, full_name) VALUES (",
    )
    .bind(id)
    .text(", ")
    .bind(uuid)
    .text(", ")
    .bind(full_name)
    .text(")")
    .exec(tx)
    .await?;
    projects::set_labels(tx, id, labels).await?;
    Ok(id)
}

/// The project stops following its forge and keeps its address, as an ordinary one by URL: the
/// hook, poll, refs and source rows go, then the kind goes back. `false`: it does not follow
/// one, the access is not an admin, or there is no such project. In a transaction.
pub async fn disconnect(tx: &Tx, access: &Access, id: i64) -> Result<bool> {
    let url: Option<String> = Sql::new(
        "SELECT r.repo_url FROM project_repo_urls r JOIN projects p ON p.id = r.project_id
         WHERE p.id = ",
    )
    .bind(id)
    .text(" AND p.source_kind != 'url'")
    .within_role(access, "p.id", Role::Admin)
    .scalar(tx)
    .await?;
    let Some(url) = url else {
        return Ok(false);
    };
    // The project keeps its address, as an ordinary one by URL. The forge's rows go first: the
    // source row must be gone before the kind changes.
    for table in [
        "DELETE FROM project_hooks WHERE project_id = ",
        "DELETE FROM project_polls WHERE project_id = ",
        "DELETE FROM project_refs WHERE project_id = ",
        "DELETE FROM project_github_sources WHERE project_id = ",
        "DELETE FROM project_bitbucket_sources WHERE project_id = ",
    ] {
        Sql::new(table).bind(id).exec(tx).await?;
    }
    // The security check needs a forge: connecting again does not switch it back on by itself.
    Sql::new("UPDATE projects SET source_kind = 'url', security_gate = 0 WHERE id = ")
        .bind(id)
        .exec(tx)
        .await?;
    // The steps it had before it was connected, if it was added by URL first.
    Sql::new("UPDATE project_url_sources SET repo_url = ")
        .bind(url)
        .text(
            ", pipeline = COALESCE((SELECT f.pipeline FROM project_former_url_sources f
                WHERE f.project_id = project_url_sources.project_id), '') WHERE project_id = ",
        )
        .bind(id)
        .exec(tx)
        .await?;
    Ok(true)
}

// ---- What the poller keeps ---------------------------------------------------------------------

/// One branch, tag or pull request ('pr') as it was last seen.
#[derive(Clone, Debug, PartialEq, Eq, FromQueryResult)]
pub struct Ref {
    pub kind: String,
    pub ref_name: String,
    pub sha: String,
}

pub async fn refs(c: &impl Conn, access: &Access, project: i64) -> Result<Vec<Ref>> {
    Sql::new("SELECT kind, ref_name, sha FROM project_refs WHERE project_id = ")
        .bind(project)
        .within(access, "project_id")
        .all(c)
        .await
}

/// Records what was seen of a ref. `false`: the access may not, or there is no such project.
pub async fn remember_ref(
    c: &impl Conn,
    access: &Access,
    project: i64,
    kind: &str,
    name: &str,
    sha: &str,
) -> Result<bool> {
    let n = Sql::new("INSERT INTO project_refs (project_id, kind, ref_name, sha) SELECT p.id, ")
        .bind(kind)
        .text(", ")
        .bind(name)
        .text(", ")
        .bind(sha)
        .text(" FROM projects p WHERE p.id = ")
        .bind(project)
        .within_role(access, "p.id", Role::Admin)
        .text(" ON CONFLICT (project_id, kind, ref_name) DO UPDATE SET sha = excluded.sha")
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// A ref that is gone from the forge.
pub async fn forget_ref(
    c: &impl Conn,
    access: &Access,
    project: i64,
    kind: &str,
    name: &str,
) -> Result<bool> {
    let n = Sql::new("DELETE FROM project_refs WHERE project_id = ")
        .bind(project)
        .text(" AND kind = ")
        .bind(kind)
        .text(" AND ref_name = ")
        .bind(name)
        .within_role(access, "project_id", Role::Admin)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// What was in the repository when it was connected has been recorded.
pub async fn baselined(c: &impl Conn, access: &Access, project: i64) -> Result<bool> {
    let n = Sql::new("UPDATE project_polls SET baselined = 1 WHERE project_id = ")
        .bind(project)
        .within_role(access, "project_id", Role::Admin)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// Why the last poll failed; empty when it did not.
pub async fn poll_result(
    c: &impl Conn,
    access: &Access,
    project: i64,
    error: &str,
) -> Result<bool> {
    let n = Sql::new("UPDATE project_polls SET poll_error = ")
        .bind(error)
        .text(" WHERE project_id = ")
        .bind(project)
        .within_role(access, "project_id", Role::Admin)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// What the forge calls the project's default branch, as last seen. `true`: a row was written.
pub async fn default_branch(
    c: &impl Conn,
    access: &Access,
    project: i64,
    name: &str,
) -> Result<bool> {
    let n = Sql::new("UPDATE projects SET default_branch = ")
        .bind(name)
        .text(" WHERE id = ")
        .bind(project)
        .within_role(access, "id", Role::Admin)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// The repository of a GitHub project was renamed: its name follows, unless somebody named the
/// project otherwise. In a transaction.
pub async fn github_renamed(
    tx: &Tx,
    access: &Access,
    project: i64,
    old: &str,
    new: &str,
) -> Result<bool> {
    let n = Sql::new("UPDATE projects SET name = CASE name WHEN ")
        .bind(old)
        .text(" THEN ")
        .bind(new)
        .text(" ELSE name END WHERE id = ")
        .bind(project)
        .within_role(access, "id", Role::Admin)
        .exec(tx)
        .await?;
    if n == 0 {
        return Ok(false);
    }
    Sql::new("UPDATE project_github_sources SET full_name = ")
        .bind(new)
        .text(" WHERE project_id = ")
        .bind(project)
        .exec(tx)
        .await?;
    Ok(true)
}

// ---- Webhooks ----------------------------------------------------------------------------------

/// A delivery's hook, found by the key in its address.
#[derive(Clone, FromQueryResult)]
pub struct Hook {
    pub project: i64,
    pub forge: String,
    /// Sealed.
    pub secret: Vec<u8>,
}

// Not derived: `{:?}` of a derived one prints the sealed secret, byte by byte.
impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hook")
            .field("project", &self.project)
            .field("forge", &self.forge)
            .field("secret", &format_args!("[redacted]"))
            .finish()
    }
}

/// The hook of a project that follows a forge, by its key. Takes no access: a delivery is
/// public and proves itself by its signature.
pub async fn hook_by_key(c: &impl Conn, key: &str) -> Result<Option<Hook>> {
    Sql::new(
        "SELECT h.project_id AS project, p.source_kind AS forge, h.hook_secret AS secret
         FROM project_hooks h JOIN projects p ON p.id = h.project_id
         WHERE h.hook_key = ",
    )
    .bind(key)
    .text(" AND p.source_kind != 'url'")
    .one(c)
    .await
}

/// A correctly signed delivery arrived for this hook. Takes no access, as `hook_by_key`; the key
/// is what proves the caller.
pub async fn hook_delivered(c: &impl Conn, project: i64, key: &str, time: i64) -> Result<bool> {
    let n = Sql::new("UPDATE project_hooks SET last_delivery_at = ")
        .bind(time)
        .text(" WHERE project_id = ")
        .bind(project)
        .text(" AND hook_key = ")
        .bind(key)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// The deliveries were not enough (a change nobody announced): polling goes back to its own rate.
pub async fn hook_missed(c: &impl Conn, access: &Access, project: i64) -> Result<bool> {
    let n = Sql::new("UPDATE project_hooks SET last_delivery_at = 0 WHERE project_id = ")
        .bind(project)
        .within_role(access, "project_id", Role::Admin)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// The forge's number of the hook of a project; `None` for none.
pub async fn hook_forge_id(c: &impl Conn, access: &Access, project: i64) -> Result<Option<String>> {
    Sql::new("SELECT forge_hook_id FROM project_hooks WHERE project_id = ")
        .bind(project)
        .within(access, "project_id")
        .scalar(c)
        .await
}

/// A hook is about to be registered with the forge: its key and sealed secret go in first,
/// because the forge may call before it has finished answering. Only while the project still
/// follows this very repository (`repo`: its forge id or UUID as text) and has no hook the forge
/// confirmed. `false`: not started. In a transaction.
pub async fn hook_start(
    tx: &Tx,
    access: &Access,
    project: i64,
    repo: &str,
    key: &str,
    sealed: &[u8],
) -> Result<bool> {
    let started =
        Sql::new("INSERT INTO project_hooks (project_id, hook_key, hook_secret) SELECT p.id, ")
            .bind(key)
            .text(", ")
            .bind(sealed.to_vec())
            .text(
                " FROM projects p
         LEFT JOIN project_github_sources g ON g.project_id = p.id
         LEFT JOIN project_bitbucket_sources b ON b.project_id = p.id
         LEFT JOIN project_hooks h ON h.project_id = p.id
         WHERE p.id = ",
            )
            .bind(project)
            .text(
                " AND p.source_kind != 'url' AND COALESCE(h.forge_hook_id, '') = ''
           AND COALESCE(CAST(g.github_repo_id AS TEXT), b.bitbucket_repo_uuid) = ",
            )
            .bind(repo)
            .within_role(access, "p.id", Role::Admin)
            .text(
                " ON CONFLICT (project_id) DO UPDATE SET hook_key = excluded.hook_key,
                                                hook_secret = excluded.hook_secret",
            )
            .exec(tx)
            .await?;
    if started == 0 {
        return Ok(false);
    }
    Sql::new("UPDATE project_polls SET hook_error = '' WHERE project_id = ")
        .bind(project)
        .exec(tx)
        .await?;
    Ok(true)
}

/// The forge made the hook: its number is kept. `false`: the registration is not ours any more
/// (a newer one, or a disconnect); the caller removes the hook it made.
pub async fn hook_made(
    c: &impl Conn,
    access: &Access,
    project: i64,
    key: &str,
    forge_hook_id: &str,
) -> Result<bool> {
    let n = Sql::new("UPDATE project_hooks SET forge_hook_id = ")
        .bind(forge_hook_id)
        .text(" WHERE project_id = ")
        .bind(project)
        .text(" AND hook_key = ")
        .bind(key)
        .within_role(access, "project_id", Role::Admin)
        .exec(c)
        .await?;
    Ok(n > 0)
}

/// The forge turned the hook down: the registration goes and the reason is kept for the project
/// page, but only if the registration is still ours. In a transaction.
pub async fn hook_failed(
    tx: &Tx,
    access: &Access,
    project: i64,
    key: &str,
    reason: &str,
) -> Result<bool> {
    let gone = Sql::new("DELETE FROM project_hooks WHERE project_id = ")
        .bind(project)
        .text(" AND hook_key = ")
        .bind(key)
        .within_role(access, "project_id", Role::Admin)
        .exec(tx)
        .await?;
    if gone == 0 {
        return Ok(false);
    }
    Sql::new("UPDATE project_polls SET hook_error = ")
        .bind(reason)
        .text(" WHERE project_id = ")
        .bind(project)
        .exec(tx)
        .await?;
    Ok(true)
}

// ---- Commit statuses ---------------------------------------------------------------------------

/// A run of a forge project whose commit status the forge does not have yet.
#[derive(Clone, Debug, FromQueryResult)]
pub struct StatusDue {
    pub run: i64,
    pub state: String,
    pub number: i64,
    pub kind: String,
    pub sha: String,
    pub project: i64,
    pub full_name: String,
    pub forge: String,
    pub installation: Option<i64>,
    pub github_repo_id: Option<i64>,
    pub bitbucket_uuid: Option<String>,
    pub workspace: Option<String>,
    /// `''` for a build, else the gate, which names the status. `error` is what a gate says.
    pub gate: String,
    pub error: String,
    /// A gate run the server gave a verdict: a failure's `error` is then its own words.
    pub judged: bool,
    /// Set for a build that passed while another build of the same kind and commit has not: a
    /// forge keeps one status per kind and commit, so that other run's status is the one to send.
    /// Never for a check: of a commit's checks only the newest that has a say is here at all.
    pub held_by: Option<i64>,
    pub held_number: Option<i64>,
    pub held_state: Option<String>,
}

/// The runs of the projects the access sees whose status differs from what was sent, by run.
/// A deploy says nothing about its commit, so it has none.
///
/// A commit's check status is that of its newest check that has a say ([`HAS_A_SAY`]), so that
/// an older one that ends later does not overwrite it.
pub async fn statuses_due(c: &impl Conn, access: &Access) -> Result<Vec<StatusDue>> {
    Sql::new(
        "SELECT r.id AS run, r.state, r.number, r.kind, r.sha, r.gate, r.error,
                r.judged_at IS NOT NULL AS judged,
                p.id AS project, COALESCE(g.full_name, b.full_name, '') AS full_name,
                p.source_kind AS forge, g.github_installation_id AS installation, g.github_repo_id,
                b.bitbucket_repo_uuid AS bitbucket_uuid,
                (SELECT slug FROM bitbucket_workspace) AS workspace,
                h.id AS held_by, h.number AS held_number, h.state AS held_state
         FROM runs r JOIN projects p ON p.id = r.project_id
         LEFT JOIN project_github_sources g ON g.project_id = p.id
         LEFT JOIN project_bitbucket_sources b ON b.project_id = p.id
         LEFT JOIN runs h ON h.id = CASE WHEN r.state = 'success' AND r.gate = '' THEN (
             SELECT s.id FROM runs s
             WHERE s.sha = r.sha AND s.project_id = r.project_id AND s.kind = r.kind
               -- A check and a deploy of the commit have no part in a build's status.
               AND s.pool = r.pool AND s.state NOT IN ('success', 'skipped')
             ORDER BY CASE
               WHEN s.state IN ('failure', 'timed_out') THEN 0
               WHEN s.state IN ('queued', 'running') THEN 2
               ELSE 1 END, s.id DESC
             LIMIT 1) END
         WHERE p.source_kind != 'url' AND r.sha != '' AND r.state != 'skipped'
           AND r.pool != 'deploy'
           AND (r.gate = '' OR r.id = (
             SELECT n.id FROM runs n
             WHERE n.gate != '' AND n.gate = r.gate AND n.project_id = r.project_id
               AND n.sha = r.sha AND ",
    )
    .text(HAS_A_SAY)
    .text(
        " ORDER BY n.id DESC LIMIT 1))
           AND r.status_sent != CASE
             WHEN r.state IN ('queued', 'running') THEN 'pending'
             WHEN r.state = 'success' THEN 'success'
             WHEN r.state IN ('failure', 'timed_out') THEN 'failure'
             ELSE 'error' END",
    )
    .within(access, "p.id")
    .text(" ORDER BY r.id")
    .all(c)
    .await
}

/// The forge accepted the status of a run.
pub async fn status_sent(c: &impl Conn, access: &Access, run: i64, status: &str) -> Result<bool> {
    let n = Sql::new("UPDATE runs SET status_sent = ")
        .bind(status)
        .text(" WHERE id = ")
        .bind(run)
        .within_role(access, "project_id", Role::Admin)
        .exec(c)
        .await?;
    Ok(n > 0)
}
