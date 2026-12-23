//! Moving from Jenkins: connections, scans, jobs and what they found.
//!
//! All of it is admin-only (every route is `Need::Admin`), so each function opens with
//! `access.require_admin()?`. Two things in here touch what projects own:
//!
//! * [`project_names`] shows the name of the project a job became: it applies the visibility rule.
//! * The import makes projects in the caller's transaction, next to [`still_free`] and
//!   [`mark_imported`]; the names are checked against every project, because a name is unique
//!   whoever can see it.
//!
//! A scan runs for minutes and never holds the connection while it waits for Jenkins:
//! [`save_scan`] writes in short transactions of its own.

use super::entity::{
    jenkins_connections, jenkins_job_facts, jenkins_jobs, jenkins_scan_notes, jenkins_scans,
};
use super::{Access, Conn, Db, Error, Raw as _, Result, Sql};
use crate::jenkins::findings::{Finding, Severity};
use crate::jenkins::migrate::Scanned;
use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, QueryTrait};
use std::collections::{HashMap, HashSet};

pub const JOBS_PER_TRANSACTION: usize = 100;

/// A scan that never reports back is `failed` after this long.
pub const STALE_SECS: i64 = 2 * 60 * 60;

#[derive(Clone)]
pub struct Connection {
    pub id: i64,
    pub name: String,
    pub base_url: String,
    pub username: String,
    pub token_sealed: Option<Vec<u8>>,
    pub ca_pem: String,
    pub allow_plain_http: bool,
}

// Not derived: `{:?}` of a derived one prints the sealed token, byte by byte.
impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("username", &self.username)
            .field(
                "token_sealed",
                &self
                    .token_sealed
                    .as_ref()
                    .map(|_| format_args!("[redacted]")),
            )
            .field("ca_pem", &self.ca_pem)
            .field("allow_plain_http", &self.allow_plain_http)
            .finish()
    }
}

impl From<jenkins_connections::Model> for Connection {
    fn from(m: jenkins_connections::Model) -> Self {
        Connection {
            id: m.id,
            name: m.name,
            base_url: m.base_url,
            username: m.username,
            token_sealed: m.token_sealed,
            ca_pem: m.ca_pem,
            allow_plain_http: m.allow_plain_http,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Scan {
    pub state: String,
    pub phase: String,
    pub done: i64,
    pub total: i64,
    pub requests: i64,
    pub error: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

impl From<jenkins_scans::Model> for Scan {
    fn from(m: jenkins_scans::Model) -> Self {
        Scan {
            state: m.state,
            phase: m.phase,
            done: m.jobs_done,
            total: m.jobs_total,
            requests: m.requests,
            error: m.error,
            started_at: m.started_at,
            finished_at: m.finished_at,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConnectionLine {
    pub connection: Connection,
    pub scan: Option<Scan>,
    pub jobs: i64,
    pub imported: i64,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: i64,
    pub path: String,
    pub kind: String,
    pub class: String,
    pub status: String,
    pub disabled: bool,
    pub uses_credentials: bool,
    pub placeholder_image: bool,
    pub scm_url: String,
    pub draft: Option<String>,
    pub draft_edited: bool,
    pub project_id: Option<i64>,
    /// Jenkins label and the runner label that answers it.
    pub labels: Vec<(String, String)>,
    pub plugins: Vec<String>,
    pub findings: Vec<Finding>,
    pub facts: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub id: i64,
    pub path: String,
    pub draft: Option<String>,
    pub scm_url: String,
    pub project_id: Option<i64>,
    pub placeholder_image: bool,
    pub has_secret: bool,
    pub runner_labels: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Inventory {
    pub folders: i64,
    pub version: String,
    pub scanned_at: i64,
    pub notes: Vec<String>,
    pub nodes: Vec<(String, Vec<String>, i64, bool)>,
}

/// The project a job became.
#[derive(Clone, Debug, FromQueryResult)]
pub struct JobProject {
    pub job_id: i64,
    pub name: String,
}

/// What a new connection is made of.
pub struct NewConnection<'a> {
    pub name: &'a str,
    pub base_url: &'a str,
    pub username: &'a str,
    pub ca_pem: &'a str,
    pub allow_plain_http: bool,
}

// ----- connections -----

pub async fn connection(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Connection>> {
    access.require_admin()?;
    let row = jenkins_connections::Entity::find_by_id(id)
        .one(c.raw())
        .await?;
    Ok(row.map(Connection::from))
}

#[derive(FromQueryResult)]
struct Counts {
    jobs: i64,
    imported: i64,
}

/// The newest scan of each connection, and how many jobs there are.
pub async fn connections(c: &impl Conn, access: &Access) -> Result<Vec<ConnectionLine>> {
    access.require_admin()?;
    let rows = jenkins_connections::Entity::find()
        .order_by_asc(jenkins_connections::Column::Name)
        .order_by_asc(jenkins_connections::Column::Id)
        .all(c.raw())
        .await?;
    let mut out = Vec::new();
    for row in rows {
        let id = row.id;
        let counts: Option<Counts> = Sql::new(
            "SELECT COUNT(*) AS jobs, COALESCE(SUM(status = 'imported'), 0) AS imported \
             FROM jenkins_jobs WHERE jenkins_connection_id = ",
        )
        .bind(id)
        .one(c)
        .await?;
        let counts = counts.unwrap_or(Counts {
            jobs: 0,
            imported: 0,
        });
        out.push(ConnectionLine {
            connection: Connection::from(row),
            scan: latest_scan(c, id).await?,
            jobs: counts.jobs,
            imported: counts.imported,
        });
    }
    Ok(out)
}

/// The caller is the one who made it, and who acknowledged plain http if it is allowed.
pub async fn insert_connection(
    c: &impl Conn,
    access: &Access,
    now: i64,
    new: &NewConnection<'_>,
) -> Result<i64> {
    access.require_admin()?;
    let user = access.user();
    let allow_plain_http = new.allow_plain_http;
    let made = jenkins_connections::Entity::insert(jenkins_connections::ActiveModel {
        name: Set(new.name.to_owned()),
        base_url: Set(new.base_url.to_owned()),
        username: Set(new.username.to_owned()),
        ca_pem: Set(new.ca_pem.to_owned()),
        allow_plain_http: Set(allow_plain_http),
        plain_http_acknowledged_at: Set(allow_plain_http.then_some(now)),
        plain_http_acknowledged_by_user_id: Set(if allow_plain_http { user } else { None }),
        created_by_user_id: Set(user),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    })
    .exec(c.raw())
    .await?;
    Ok(made.last_insert_id)
}

pub async fn update_connection(
    c: &impl Conn,
    access: &Access,
    now: i64,
    id: i64,
    name: &str,
    username: &str,
    ca_pem: &str,
) -> Result<()> {
    access.require_admin()?;
    jenkins_connections::Entity::update_many()
        .set(jenkins_connections::ActiveModel {
            name: Set(name.to_owned()),
            username: Set(username.to_owned()),
            ca_pem: Set(ca_pem.to_owned()),
            updated_at: Set(now),
            ..Default::default()
        })
        .filter(jenkins_connections::Column::Id.eq(id))
        .exec(c.raw())
        .await?;
    Ok(())
}

/// `None` forgets the token: it is asked for each time.
pub async fn set_token(
    c: &impl Conn,
    access: &Access,
    id: i64,
    sealed: Option<&[u8]>,
) -> Result<()> {
    access.require_admin()?;
    jenkins_connections::Entity::update_many()
        .col_expr(
            jenkins_connections::Column::TokenSealed,
            Expr::value(sealed.map(<[u8]>::to_vec)),
        )
        .filter(jenkins_connections::Column::Id.eq(id))
        .exec(c.raw())
        .await?;
    Ok(())
}

/// The connection with its jobs, findings and scans. Created projects stay.
pub async fn delete_connection(c: &impl Conn, access: &Access, id: i64) -> Result<bool> {
    access.require_admin()?;
    let done = jenkins_connections::Entity::delete_by_id(id)
        .exec(c.raw())
        .await?;
    Ok(done.rows_affected == 1)
}

// ----- scans -----

async fn latest_scan(c: &impl Conn, connection: i64) -> Result<Option<Scan>> {
    let row = jenkins_scans::Entity::find()
        .filter(jenkins_scans::Column::JenkinsConnectionId.eq(connection))
        .order_by_desc(jenkins_scans::Column::Id)
        .one(c.raw())
        .await?;
    Ok(row.map(Scan::from))
}

pub async fn scan_state(c: &impl Conn, access: &Access, connection: i64) -> Result<Option<Scan>> {
    access.require_admin()?;
    latest_scan(c, connection).await
}

/// `None` if one is running already.
pub async fn start_scan(
    c: &impl Conn,
    access: &Access,
    now: i64,
    connection: i64,
) -> Result<Option<i64>> {
    access.require_admin()?;
    let stale = now - STALE_SECS;
    Sql::new(
        "UPDATE jenkins_scans SET state = 'failed', error = 'the scan did not finish', finished_at = ",
    )
    .bind(now)
    .text(" WHERE jenkins_connection_id = ")
    .bind(connection)
    .text(" AND state = 'running' AND started_at < ")
    .bind(stale)
    .exec(c)
    .await?;
    Sql::new(
        "INSERT INTO jenkins_scans (jenkins_connection_id, state, phase, started_by_user_id, started_at) \
         VALUES (",
    )
    .bind(connection)
    .text(", 'running', 'listing', ")
    .bind(access.user())
    .text(", ")
    .bind(now)
    .text(") ON CONFLICT DO NOTHING RETURNING id")
    .scalar::<i64>(c)
    .await
}

/// At start-up: nothing is running, whatever a stopped server left behind.
pub async fn fail_interrupted(c: &impl Conn, access: &Access, now: i64) -> Result<()> {
    access.require_admin()?;
    jenkins_scans::Entity::update_many()
        .set(jenkins_scans::ActiveModel {
            state: Set("failed".to_owned()),
            error: Set("the server stopped during the scan".to_owned()),
            finished_at: Set(Some(now)),
            ..Default::default()
        })
        .filter(jenkins_scans::Column::State.eq("running"))
        .exec(c.raw())
        .await?;
    Ok(())
}

pub async fn progress(
    c: &impl Conn,
    access: &Access,
    scan: i64,
    phase: &str,
    done: i64,
    total: i64,
    requests: i64,
) -> Result<()> {
    access.require_admin()?;
    jenkins_scans::Entity::update_many()
        .set(jenkins_scans::ActiveModel {
            phase: Set(phase.to_owned()),
            jobs_done: Set(done),
            jobs_total: Set(total),
            requests: Set(requests),
            ..Default::default()
        })
        .filter(jenkins_scans::Column::Id.eq(scan))
        .exec(c.raw())
        .await?;
    Ok(())
}

pub async fn fail_scan(
    c: &impl Conn,
    access: &Access,
    now: i64,
    scan: i64,
    error: &str,
) -> Result<()> {
    access.require_admin()?;
    jenkins_scans::Entity::update_many()
        .set(jenkins_scans::ActiveModel {
            state: Set("failed".to_owned()),
            phase: Set(String::new()),
            error: Set(error.to_owned()),
            finished_at: Set(Some(now)),
            ..Default::default()
        })
        .filter(jenkins_scans::Column::Id.eq(scan))
        .exec(c.raw())
        .await?;
    Ok(())
}

fn inserted(id: Option<i64>) -> Result<i64> {
    id.ok_or(Error::RecordNotInserted)
}

/// Stores what a scan found, a hundred jobs to a transaction so that the one database
/// connection is not held for long. A job's draft that an admin edited is kept as long as
/// the job's configuration is unchanged. `clock` is read when a step starts and when the scan
/// ends, as the time of each.
pub async fn save_scan(
    db: &Db,
    access: &Access,
    clock: fn() -> i64,
    connection: i64,
    scan: i64,
    scanned: &Scanned,
) -> Result<()> {
    access.require_admin()?;
    let started = Sql::new("SELECT started_at FROM jenkins_scans WHERE id = ")
        .bind(scan)
        .scalar::<i64>(db)
        .await?
        .ok_or_else(|| Error::RecordNotFound(format!("scan {scan}")))?;
    let time = clock();
    {
        let tx = db.begin().await?;
        Sql::new("DELETE FROM jenkins_plugins WHERE jenkins_connection_id = ")
            .bind(connection)
            .exec(&tx)
            .await?;
        Sql::new("DELETE FROM jenkins_nodes WHERE jenkins_connection_id = ")
            .bind(connection)
            .exec(&tx)
            .await?;
        for p in &scanned.plugins {
            Sql::new(
                "INSERT OR REPLACE INTO jenkins_plugins (jenkins_connection_id, short_name, version, enabled) VALUES (",
            )
            .bind(connection)
            .text(", ")
            .bind(p.name.clone())
            .text(", ")
            .bind(p.version.clone())
            .text(", ")
            .bind(p.enabled)
            .text(")")
            .exec(&tx)
            .await?;
        }
        for n in &scanned.nodes {
            let id = inserted(
                Sql::new(
                    "INSERT OR REPLACE INTO jenkins_nodes (jenkins_connection_id, name, executors, online) VALUES (",
                )
                .bind(connection)
                .text(", ")
                .bind(n.name.clone())
                .text(", ")
                .bind(i64::from(n.executors))
                .text(", ")
                .bind(n.online)
                .text(") RETURNING id")
                .scalar::<i64>(&tx)
                .await?,
            )?;
            for label in &n.labels {
                Sql::new(
                    "INSERT OR IGNORE INTO jenkins_node_labels (jenkins_node_id, label) VALUES (",
                )
                .bind(id)
                .text(", ")
                .bind(label.clone())
                .text(")")
                .exec(&tx)
                .await?;
            }
        }
        for note in &scanned.notes {
            Sql::new("INSERT INTO jenkins_scan_notes (jenkins_scan_id, note) VALUES (")
                .bind(scan)
                .text(", ")
                .bind(note.clone())
                .text(")")
                .exec(&tx)
                .await?;
        }
        tx.commit().await?;
    }
    for chunk in scanned.jobs.chunks(JOBS_PER_TRANSACTION) {
        let tx = db.begin().await?;
        for job in chunk {
            // Jenkins did not give this job's configuration this time. What an earlier scan
            // stored, drafts and edits included, stays, and the job counts as seen.
            if job.unreadable {
                let kept = Sql::new("UPDATE jenkins_jobs SET seen_at = ")
                    .bind(started)
                    .text(", updated_at = ")
                    .bind(time)
                    .text(" WHERE jenkins_connection_id = ")
                    .bind(connection)
                    .text(" AND path = ")
                    .bind(job.path.clone())
                    .exec(&tx)
                    .await?;
                if kept == 1 {
                    continue;
                }
            }
            let a = &job.analysis;
            let class = a.class();
            let status = crate::jenkins::report::status_of(class, a.draft.is_some());
            let id = inserted(
                Sql::new(
                    "INSERT INTO jenkins_jobs \
                       (jenkins_connection_id, path, jenkins_class, kind, classification, status, disabled, \
                        uses_credentials, placeholder_image, scm_url, draft, draft_edited, config_sha256, \
                        seen_at, updated_at) \
                     VALUES (",
                )
                .bind(connection)
                .text(", ")
                .bind(job.path.clone())
                .text(", ")
                .bind(job.class.clone())
                .text(", ")
                .bind(a.kind.as_str())
                .text(", ")
                .bind(class.as_str())
                .text(", ")
                .bind(status)
                .text(", ")
                .bind(a.disabled)
                .text(", ")
                .bind(a.uses_credentials)
                .text(", ")
                .bind(a.placeholder_image)
                .text(", ")
                .bind(a.scm_url.clone())
                .text(", ")
                .bind(a.draft.clone())
                .text(", 0, ")
                .bind(job.config_sha256.clone())
                .text(", ")
                .bind(started)
                .text(", ")
                .bind(time)
                .text(
                    ") ON CONFLICT (jenkins_connection_id, path) DO UPDATE SET \
                       jenkins_class = excluded.jenkins_class, kind = excluded.kind, \
                       classification = excluded.classification, \
                       status = CASE WHEN jenkins_jobs.status = 'imported' THEN 'imported' ELSE excluded.status END, \
                       disabled = excluded.disabled, uses_credentials = excluded.uses_credentials, \
                       placeholder_image = excluded.placeholder_image, scm_url = excluded.scm_url, \
                       draft = CASE WHEN jenkins_jobs.draft_edited = 1 AND jenkins_jobs.config_sha256 = excluded.config_sha256 \
                                    THEN jenkins_jobs.draft ELSE excluded.draft END, \
                       draft_edited = CASE WHEN jenkins_jobs.draft_edited = 1 AND jenkins_jobs.config_sha256 = excluded.config_sha256 \
                                           THEN 1 ELSE 0 END, \
                       config_sha256 = excluded.config_sha256, seen_at = excluded.seen_at, updated_at = excluded.updated_at \
                     RETURNING id",
                )
                .scalar::<i64>(&tx)
                .await?,
            )?;
            for delete in [
                "DELETE FROM jenkins_job_findings WHERE jenkins_job_id = ",
                "DELETE FROM jenkins_job_facts WHERE jenkins_job_id = ",
                "DELETE FROM jenkins_job_labels WHERE jenkins_job_id = ",
                "DELETE FROM jenkins_job_plugins WHERE jenkins_job_id = ",
            ] {
                Sql::new(delete).bind(id).exec(&tx).await?;
            }
            for (position, f) in (0_i64..).zip(&a.findings) {
                Sql::new(
                    "INSERT INTO jenkins_job_findings (jenkins_job_id, position, code, severity, line, preview, detail) VALUES (",
                )
                .bind(id)
                .text(", ")
                .bind(position)
                .text(", ")
                .bind(f.code.clone())
                .text(", ")
                .bind(f.severity.as_str())
                .text(", ")
                .bind(f.line.map(i64::from))
                .text(", ")
                .bind(f.preview.clone())
                .text(", ")
                .bind(f.detail.clone())
                .text(")")
                .exec(&tx)
                .await?;
            }
            for (position, (label, value)) in (0_i64..).zip(&a.facts) {
                Sql::new(
                    "INSERT INTO jenkins_job_facts (jenkins_job_id, position, fact_label, fact_value) VALUES (",
                )
                .bind(id)
                .text(", ")
                .bind(position)
                .text(", ")
                .bind(label.clone())
                .text(", ")
                .bind(value.clone())
                .text(")")
                .exec(&tx)
                .await?;
            }
            for label in &a.labels {
                let runner = crate::jenkins::analyze::runner_label(label).unwrap_or_default();
                Sql::new(
                    "INSERT OR IGNORE INTO jenkins_job_labels (jenkins_job_id, label, runner_label) VALUES (",
                )
                .bind(id)
                .text(", ")
                .bind(label.clone())
                .text(", ")
                .bind(runner)
                .text(")")
                .exec(&tx)
                .await?;
            }
            for plugin in &a.plugins {
                Sql::new(
                    "INSERT OR IGNORE INTO jenkins_job_plugins (jenkins_job_id, plugin) VALUES (",
                )
                .bind(id)
                .text(", ")
                .bind(plugin.clone())
                .text(")")
                .exec(&tx)
                .await?;
            }
        }
        tx.commit().await?;
    }
    let tx = db.begin().await?;
    // What Jenkins no longer has, unless a project came from it. Not after a partial scan:
    // what is missing then was not looked at.
    if !scanned.truncated {
        Sql::new("DELETE FROM jenkins_jobs WHERE jenkins_connection_id = ")
            .bind(connection)
            .text(" AND seen_at < ")
            .bind(started)
            .text(" AND project_id IS NULL")
            .exec(&tx)
            .await?;
    }
    let finished = clock();
    let folders = i64::try_from(scanned.folders).unwrap_or(0);
    let total = i64::try_from(scanned.jobs.len()).unwrap_or(0);
    let requests = i64::try_from(scanned.requests).unwrap_or(0);
    jenkins_scans::Entity::update_many()
        .set(jenkins_scans::ActiveModel {
            state: Set("done".to_owned()),
            phase: Set(String::new()),
            jobs_done: Set(total),
            jobs_total: Set(total),
            requests: Set(requests),
            folders: Set(folders),
            jenkins_version: Set(scanned.version.clone()),
            finished_at: Set(Some(finished)),
            ..Default::default()
        })
        .filter(jenkins_scans::Column::Id.eq(scan))
        .exec(tx.raw())
        .await?;
    tx.commit().await?;
    Ok(())
}

// ----- what was found -----

fn finding(
    code: String,
    severity: String,
    line: Option<i64>,
    preview: Option<String>,
    detail: String,
) -> Finding {
    Finding {
        code,
        severity: Severity::parse(&severity).unwrap_or(Severity::Warn),
        line: line.and_then(|l| u32::try_from(l).ok()),
        preview,
        detail,
    }
}

/// All the jobs of a connection, with their findings, labels and plugins. Facts are left out:
/// only the preview needs them.
pub async fn jobs(c: &impl Conn, access: &Access, connection: i64) -> Result<Vec<Job>> {
    access.require_admin()?;
    load(c, connection, None).await
}

#[derive(FromQueryResult)]
struct FindingRow {
    job: i64,
    code: String,
    severity: String,
    line: Option<i64>,
    preview: Option<String>,
    detail: String,
}

#[derive(FromQueryResult)]
struct LabelRow {
    job: i64,
    label: String,
    runner_label: String,
}

#[derive(FromQueryResult)]
struct PluginRow {
    job: i64,
    plugin: String,
}

/// All the jobs of a connection, or the one `only` names.
async fn load(c: &impl Conn, connection: i64, only: Option<i64>) -> Result<Vec<Job>> {
    let rows = jenkins_jobs::Entity::find()
        .filter(jenkins_jobs::Column::JenkinsConnectionId.eq(connection))
        .apply_if(only, |q, id| q.filter(jenkins_jobs::Column::Id.eq(id)))
        .order_by_asc(jenkins_jobs::Column::Path)
        .all(c.raw())
        .await?;
    let mut findings: HashMap<i64, Vec<Finding>> = HashMap::new();
    let found: Vec<FindingRow> = Sql::new(
        "SELECT f.jenkins_job_id AS job, f.code, f.severity, f.line, f.preview, f.detail \
         FROM jenkins_job_findings f JOIN jenkins_jobs j ON j.id = f.jenkins_job_id \
         WHERE j.jenkins_connection_id = ",
    )
    .bind(connection)
    .text(" AND (")
    .bind(only)
    .text(" IS NULL OR j.id = ")
    .bind(only)
    .text(") ORDER BY f.jenkins_job_id, f.position")
    .all(c)
    .await?;
    for f in found {
        findings
            .entry(f.job)
            .or_default()
            .push(finding(f.code, f.severity, f.line, f.preview, f.detail));
    }
    let mut labels: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    let found: Vec<LabelRow> = Sql::new(
        "SELECT l.jenkins_job_id AS job, l.label, l.runner_label \
         FROM jenkins_job_labels l JOIN jenkins_jobs j ON j.id = l.jenkins_job_id \
         WHERE j.jenkins_connection_id = ",
    )
    .bind(connection)
    .text(" AND (")
    .bind(only)
    .text(" IS NULL OR j.id = ")
    .bind(only)
    .text(") ORDER BY l.jenkins_job_id, l.label")
    .all(c)
    .await?;
    for l in found {
        labels
            .entry(l.job)
            .or_default()
            .push((l.label, l.runner_label));
    }
    let mut plugins: HashMap<i64, Vec<String>> = HashMap::new();
    let found: Vec<PluginRow> = Sql::new(
        "SELECT p.jenkins_job_id AS job, p.plugin \
         FROM jenkins_job_plugins p JOIN jenkins_jobs j ON j.id = p.jenkins_job_id \
         WHERE j.jenkins_connection_id = ",
    )
    .bind(connection)
    .text(" AND (")
    .bind(only)
    .text(" IS NULL OR j.id = ")
    .bind(only)
    .text(") ORDER BY p.jenkins_job_id, p.plugin")
    .all(c)
    .await?;
    for p in found {
        plugins.entry(p.job).or_default().push(p.plugin);
    }
    Ok(rows
        .into_iter()
        .map(|r| Job {
            findings: findings.remove(&r.id).unwrap_or_default(),
            labels: labels.remove(&r.id).unwrap_or_default(),
            plugins: plugins.remove(&r.id).unwrap_or_default(),
            facts: Vec::new(),
            id: r.id,
            path: r.path,
            kind: r.kind,
            class: r.classification,
            status: r.status,
            disabled: r.disabled,
            uses_credentials: r.uses_credentials,
            placeholder_image: r.placeholder_image,
            scm_url: r.scm_url,
            draft: r.draft,
            draft_edited: r.draft_edited,
            project_id: r.project_id,
        })
        .collect())
}

/// One job, with its facts, and the connection it belongs to. `None` for a job that is not there.
pub async fn job(c: &impl Conn, access: &Access, id: i64) -> Result<Option<(i64, Job)>> {
    access.require_admin()?;
    let Some(connection) = Sql::new("SELECT jenkins_connection_id FROM jenkins_jobs WHERE id = ")
        .bind(id)
        .scalar::<i64>(c)
        .await?
    else {
        return Ok(None);
    };
    let Some(mut job) = load(c, connection, Some(id)).await?.pop() else {
        return Ok(None);
    };
    job.facts = jenkins_job_facts::Entity::find()
        .filter(jenkins_job_facts::Column::JenkinsJobId.eq(id))
        .order_by_asc(jenkins_job_facts::Column::Position)
        .all(c.raw())
        .await?
        .into_iter()
        .map(|f| (f.fact_label, f.fact_value))
        .collect();
    Ok(Some((connection, job)))
}

#[derive(FromQueryResult)]
struct ScanFacts {
    id: i64,
    folders: i64,
    jenkins_version: String,
    at: i64,
}

#[derive(FromQueryResult)]
struct NodeRow {
    id: i64,
    name: String,
    executors: i64,
    online: bool,
}

pub async fn inventory(c: &impl Conn, access: &Access, connection: i64) -> Result<Inventory> {
    access.require_admin()?;
    let scan: Option<ScanFacts> = Sql::new(
        "SELECT id, folders, jenkins_version, COALESCE(finished_at, started_at) AS at \
         FROM jenkins_scans WHERE jenkins_connection_id = ",
    )
    .bind(connection)
    .text(" AND state = 'done' ORDER BY id DESC LIMIT 1")
    .one(c)
    .await?;
    let Some(scan) = scan else {
        return Ok(Inventory {
            folders: 0,
            version: String::new(),
            scanned_at: 0,
            notes: Vec::new(),
            nodes: Vec::new(),
        });
    };
    let notes = jenkins_scan_notes::Entity::find()
        .filter(jenkins_scan_notes::Column::JenkinsScanId.eq(scan.id))
        .order_by_asc(jenkins_scan_notes::Column::Id)
        .all(c.raw())
        .await?
        .into_iter()
        .map(|n| n.note)
        .collect();
    let mut nodes = Vec::new();
    let found: Vec<NodeRow> = Sql::new(
        "SELECT id, name, executors, online FROM jenkins_nodes WHERE jenkins_connection_id = ",
    )
    .bind(connection)
    .text(" ORDER BY name")
    .all(c)
    .await?;
    for n in found {
        let labels: Vec<String> =
            Sql::new("SELECT label FROM jenkins_node_labels WHERE jenkins_node_id = ")
                .bind(n.id)
                .text(" ORDER BY label")
                .column(c)
                .await?;
        nodes.push((n.name, labels, n.executors, n.online));
    }
    Ok(Inventory {
        folders: scan.folders,
        version: scan.jenkins_version,
        scanned_at: scan.at,
        notes,
        nodes,
    })
}

/// The project each job of this connection became, as far as the access sees projects: the one
/// read here of what projects own, so the visibility rule is applied.
pub async fn project_names(
    c: &impl Conn,
    access: &Access,
    connection: i64,
) -> Result<Vec<JobProject>> {
    Sql::new(
        "SELECT j.id AS job_id, p.name AS name \
         FROM jenkins_jobs j JOIN projects p ON p.id = j.project_id \
         WHERE j.jenkins_connection_id = ",
    )
    .bind(connection)
    .within(access, "p.id")
    .all(c)
    .await
}

pub async fn save_draft(
    c: &impl Conn,
    access: &Access,
    now: i64,
    id: i64,
    source: &str,
) -> Result<bool> {
    access.require_admin()?;
    let done = jenkins_jobs::Entity::update_many()
        .set(jenkins_jobs::ActiveModel {
            draft: Set(Some(source.to_owned())),
            draft_edited: Set(true),
            updated_at: Set(now),
            ..Default::default()
        })
        .filter(jenkins_jobs::Column::Id.eq(id))
        .exec(c.raw())
        .await?;
    Ok(done.rows_affected == 1)
}

// ----- import -----

#[derive(FromQueryResult)]
struct CandidateRow {
    id: i64,
    path: String,
    draft: Option<String>,
    scm_url: String,
    placeholder: bool,
    project_id: Option<i64>,
    secret: bool,
}

#[derive(FromQueryResult)]
struct RunnerLabelRow {
    job: i64,
    runner_label: String,
}

/// The jobs of this connection among `ids`, with what the importer needs. Two queries, however
/// many ids, so that the one database connection is not held for long.
pub async fn candidates(
    c: &impl Conn,
    access: &Access,
    connection: i64,
    ids: &[i64],
) -> Result<Vec<Candidate>> {
    access.require_admin()?;
    let list = serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_owned());
    let rows: Vec<CandidateRow> = Sql::new(
        "SELECT j.id AS id, j.path, j.draft, j.scm_url, j.placeholder_image AS placeholder, \
                CASE WHEN p.id IS NULL THEN NULL ELSE p.id END AS project_id, \
                EXISTS (SELECT 1 FROM jenkins_job_findings f WHERE f.jenkins_job_id = j.id \
                        AND f.code = 'possible_secret') AS secret \
         FROM jenkins_jobs j LEFT JOIN projects p ON p.id = j.project_id \
         WHERE j.jenkins_connection_id = ",
    )
    .bind(connection)
    .text(" AND j.id IN (SELECT value FROM json_each(")
    .bind(list.clone())
    .text("))")
    .all(c)
    .await?;
    let labels: Vec<RunnerLabelRow> = Sql::new(
        "SELECT jenkins_job_id AS job, runner_label FROM jenkins_job_labels \
         WHERE runner_label != '' AND jenkins_job_id IN (SELECT value FROM json_each(",
    )
    .bind(list)
    .text(")) ORDER BY runner_label")
    .all(c)
    .await?;
    let mut by_job: HashMap<i64, Vec<String>> = HashMap::new();
    for l in labels {
        by_job.entry(l.job).or_default().push(l.runner_label);
    }
    Ok(rows
        .into_iter()
        .map(|row| Candidate {
            runner_labels: by_job.remove(&row.id).unwrap_or_default(),
            id: row.id,
            path: row.path,
            draft: row.draft,
            scm_url: row.scm_url,
            project_id: row.project_id,
            placeholder_image: row.placeholder,
            has_secret: row.secret,
        })
        .collect())
}

/// Every project name, lower case: what a new project's name must not match. All of them, not
/// the ones the access sees: a name is unique whoever can see it.
pub async fn taken_names(c: &impl Conn, access: &Access) -> Result<HashSet<String>> {
    access.require_admin()?;
    let names: Vec<String> = Sql::new("SELECT lower(name) FROM projects")
        .column(c)
        .await?;
    Ok(names.into_iter().collect())
}

#[derive(FromQueryResult)]
struct Free {
    job_free: bool,
    name_free: bool,
}

/// Inside the import's transaction, just before a project is made: nobody made it first.
pub async fn still_free(c: &impl Conn, access: &Access, job: i64, name: &str) -> Result<bool> {
    access.require_admin()?;
    let row: Option<Free> = Sql::new("SELECT (SELECT project_id FROM jenkins_jobs WHERE id = ")
        .bind(job)
        .text(") IS NULL AS job_free, NOT EXISTS(SELECT 1 FROM projects WHERE lower(name) = lower(")
        .bind(name.to_owned())
        .text(")) AS name_free")
        .one(c)
        .await?;
    Ok(row.is_some_and(|r| r.job_free && r.name_free))
}

/// Records the project a job became, in the transaction that made the project.
pub async fn mark_imported(
    c: &impl Conn,
    access: &Access,
    now: i64,
    job: i64,
    project: i64,
) -> Result<()> {
    access.require_admin()?;
    jenkins_jobs::Entity::update_many()
        .set(jenkins_jobs::ActiveModel {
            status: Set("imported".to_owned()),
            project_id: Set(Some(project)),
            imported_at: Set(Some(now)),
            updated_at: Set(now),
            ..Default::default()
        })
        .filter(jenkins_jobs::Column::Id.eq(job))
        .exec(c.raw())
        .await?;
    Ok(())
}
