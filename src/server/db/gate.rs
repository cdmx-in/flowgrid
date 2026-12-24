//! The security check's rows: which commits have a check, what the scanners found, the verdict's
//! count, and the exceptions people make.
//!
//! A function that reads applies [`Sql::within`] to the run's or finding's project. What a
//! runner does for the run it holds takes [`guard`]; anything a person changes needs a role.

use super::{Access, Conn, Result, Sql};
use crate::server::auth::Role;
use sea_orm::FromQueryResult;

/// The rule of something a runner may do for a project it serves, and a user only as an admin.
fn guard(q: &mut Sql, access: &Access) {
    if matches!(access, Access::Runner { .. }) {
        q.push_within(access, "project_id");
    } else {
        q.push_within_role(access, "project_id", Role::Admin);
    }
}

// ---- The switch --------------------------------------------------------------------------------

/// An admin's switch, for a project that follows a forge. `false`: not changed.
pub async fn set_enabled(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    on: bool,
) -> Result<bool> {
    Ok(Sql::new("UPDATE projects SET security_gate = ")
        .bind(on)
        .text(" WHERE source_kind != 'url' AND id = ")
        .bind(project_id)
        .within_role(access, "id", Role::Admin)
        .exec(c)
        .await?
        > 0)
}

// ---- The default branch ------------------------------------------------------------------------

/// Whether the commit has a check already.
pub async fn checked(c: &impl Conn, access: &Access, project_id: i64, sha: &str) -> Result<bool> {
    Ok(
        Sql::new("SELECT id FROM runs WHERE gate = 'security' AND project_id = ")
            .bind(project_id)
            .text(" AND sha = ")
            .bind(sha)
            .within(access, "project_id")
            .scalar::<i64>(c)
            .await?
            .is_some(),
    )
}

/// Says that `sha` is at the head of the default branch: its checks are now the newest of that
/// branch, which is what "new" is measured against. Writes only when that changes.
pub async fn mark_default(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    sha: &str,
    now: i64,
) -> Result<bool> {
    let newest = Sql::new(
        "SELECT sha FROM runs WHERE gate = 'security' AND on_default_at IS NOT NULL \
         AND project_id = ",
    )
    .bind(project_id)
    .within(access, "project_id")
    .text(" ORDER BY on_default_at DESC, id DESC LIMIT 1")
    .scalar::<String>(c)
    .await?;
    if newest.as_deref() == Some(sha) {
        return Ok(false);
    }
    Ok(Sql::new("UPDATE runs SET on_default_at = ")
        .bind(now)
        .text(" WHERE gate = 'security' AND project_id = ")
        .bind(project_id)
        .text(" AND sha = ")
        .bind(sha)
        .within_role(access, "project_id", Role::Admin)
        .exec(c)
        .await?
        > 0)
}

// ---- A report ----------------------------------------------------------------------------------

/// The check a report is for.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Reporting {
    /// The run's pipeline, which says what each step is.
    pub job: String,
    /// The step already has its report: this is a repeat.
    pub reported: bool,
}

/// `None`: no such step of a security run, for the access.
pub async fn reporting(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    step_index: i64,
) -> Result<Option<Reporting>> {
    Sql::new(
        "SELECT r.job AS job, s.reported_at IS NOT NULL AS reported \
         FROM steps s JOIN runs r ON r.id = s.run_id \
         WHERE r.gate = 'security' AND r.id = ",
    )
    .bind(run_id)
    .text(" AND s.step_index = ")
    .bind(step_index)
    .within(access, "r.project_id")
    .one(c)
    .await
}

/// Keeps one scanner's findings, `found` being `sarif::Found` as a JSON list, and marks the
/// step as reported. In a transaction. `false`: nothing was written (not a check, or not the
/// access's).
///
/// New is what the newest judged check of the default branch, of another commit, saw less
/// often or not at all. With none to compare with, everything is new, unless this check is of
/// the default branch itself: then it is where the comparing starts.
pub async fn record(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    step_index: i64,
    tool: &str,
    found: &str,
    now: i64,
) -> Result<bool> {
    #[derive(FromQueryResult)]
    struct Run {
        project_id: i64,
        sha: String,
        on_default: bool,
    }
    let mut q = Sql::new(
        "SELECT project_id, sha, on_default_at IS NOT NULL AS on_default FROM runs \
         WHERE gate = 'security' AND id = ",
    )
    .bind(run_id);
    guard(&mut q, access);
    let Some(run) = q.one::<Run>(c).await? else {
        return Ok(false);
    };
    let baseline = Sql::new(
        "SELECT id FROM runs WHERE gate = 'security' AND judged_at IS NOT NULL \
         AND on_default_at IS NOT NULL AND project_id = ",
    )
    .bind(run.project_id)
    .text(" AND sha != ")
    .bind(run.sha)
    .within(access, "project_id")
    .text(" ORDER BY on_default_at DESC, id DESC LIMIT 1")
    .scalar::<i64>(c)
    .await?;
    Sql::new(
        "INSERT INTO findings (project_id, fingerprint, tool, rule_name, severity, path, title, \
                               first_seen_at, last_seen_at) \
         SELECT ",
    )
    .bind(run.project_id)
    .text(", j.value ->> 'fingerprint', ")
    .bind(tool)
    .text(
        ", j.value ->> 'rule', j.value ->> 'severity', j.value ->> 'path', \
         j.value ->> 'title', ",
    )
    .bind(now)
    .text(", ")
    .bind(now)
    .text(" FROM json_each(")
    .bind(found)
    .text(
        ") j WHERE true ON CONFLICT (project_id, fingerprint) DO UPDATE \
         SET severity = excluded.severity, title = excluded.title, \
             last_seen_at = excluded.last_seen_at",
    )
    .exec(c)
    .await?;
    Sql::new("INSERT INTO run_findings (run_id, finding_id, line, occurrences, is_new) SELECT ")
        .bind(run_id)
        .text(
            ", f.id, j.value ->> 'line', j.value ->> 'count', \
             CASE WHEN ",
        )
        .bind(baseline)
        .text(" IS NULL THEN ")
        .bind(!run.on_default)
        .text(
            " ELSE j.value ->> 'count' > COALESCE((SELECT b.occurrences FROM run_findings b \
                     WHERE b.finding_id = f.id AND b.run_id = ",
        )
        .bind(baseline)
        .text("), 0) END FROM json_each(")
        .bind(found)
        .text(
            ") j JOIN findings f ON f.fingerprint = j.value ->> 'fingerprint' AND f.project_id = ",
        )
        .bind(run.project_id)
        .text(" WHERE true ON CONFLICT (run_id, finding_id) DO NOTHING")
        .exec(c)
        .await?;
    Sql::new("UPDATE steps SET reported_at = ")
        .bind(now)
        .text(" WHERE run_id = ")
        .bind(run_id)
        .text(" AND step_index = ")
        .bind(step_index)
        .exec(c)
        .await?;
    Ok(true)
}

// ---- The verdict -------------------------------------------------------------------------------

/// What the server makes of a check whose runner says it succeeded.
#[derive(Debug, PartialEq)]
pub enum Judged {
    /// A step did not succeed, or a report is missing: not a pass.
    Incomplete,
    /// How many findings block the commit. 0: it passes.
    Blocking(i64),
}

/// Judges the check and marks it judged when every report is in. `None`: not a security run.
pub async fn judge(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    reports: i64,
    now: i64,
) -> Result<Option<Judged>> {
    let mut q = Sql::new("SELECT gate FROM runs WHERE gate = 'security' AND id = ").bind(run_id);
    guard(&mut q, access);
    if q.scalar::<String>(c).await?.is_none() {
        return Ok(None);
    }
    #[derive(FromQueryResult)]
    struct Steps {
        reports: i64,
        broken: i64,
    }
    let steps: Option<Steps> = Sql::new(
        "SELECT COALESCE(SUM(reported_at IS NOT NULL), 0) AS reports, \
                COALESCE(SUM(state != 'success'), 0) AS broken \
         FROM steps WHERE run_id = ",
    )
    .bind(run_id)
    .one(c)
    .await?;
    if !steps.is_some_and(|s| s.reports == reports && s.broken == 0) {
        return Ok(Some(Judged::Incomplete));
    }
    // New High or Critical, and any new secret, without an exception that still holds.
    let blocking = Sql::new(
        "SELECT COUNT(*) FROM run_findings rf JOIN findings f ON f.id = rf.finding_id \
         WHERE rf.is_new = 1 AND (f.tool = 'gitleaks' OR f.severity IN ('critical', 'high')) \
           AND COALESCE(f.excepted_until_at, 0) <= ",
    )
    .bind(now)
    .text(" AND rf.run_id = ")
    .bind(run_id)
    .scalar::<i64>(c)
    .await?
    .unwrap_or(0);
    let mut q = Sql::new("UPDATE runs SET judged_at = ")
        .bind(now)
        .text(" WHERE id = ")
        .bind(run_id);
    guard(&mut q, access);
    q.exec(c).await?;
    Ok(Some(Judged::Blocking(blocking)))
}

// ---- What the pages read -----------------------------------------------------------------------

/// A check, as the findings are shown for it.
#[derive(Clone, Debug, FromQueryResult, serde::Serialize)]
pub struct Check {
    pub id: i64,
    pub number: i64,
    pub state: String,
    pub sha: String,
    pub error: String,
    pub judged_at: Option<i64>,
    pub created_at: i64,
}

const CHECK: &str = "SELECT id, number, state, sha, error, judged_at, created_at \
                     FROM runs WHERE gate = 'security'";

/// The security run `run_id`. `None`: no such run, or it is not a check.
pub async fn check(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<Check>> {
    Sql::new(CHECK)
        .text(" AND id = ")
        .bind(run_id)
        .within(access, "project_id")
        .one(c)
        .await
}

/// The newest check of the default branch, or the newest one with a verdict.
pub async fn default_check(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    judged: bool,
) -> Result<Option<Check>> {
    let mut q = Sql::new(CHECK)
        .text(" AND on_default_at IS NOT NULL AND project_id = ")
        .bind(project_id)
        .within(access, "project_id");
    if judged {
        q.push(" AND judged_at IS NOT NULL");
    }
    q.text(" ORDER BY on_default_at DESC, id DESC LIMIT 1")
        .one(c)
        .await
}

/// One finding of a check.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Row {
    pub id: i64,
    pub tool: String,
    pub rule: String,
    pub severity: String,
    pub path: String,
    pub line: i64,
    pub title: String,
    pub occurrences: i64,
    pub is_new: bool,
    pub excepted_until_at: Option<i64>,
    pub excepted_reason: String,
    pub excepted_by: Option<String>,
    /// How many findings the check has in all, whatever `limit` cut.
    pub total: i64,
}

/// The findings of a check, new ones first and the worst first, at most `limit`.
pub async fn findings(c: &impl Conn, access: &Access, run_id: i64, limit: i64) -> Result<Vec<Row>> {
    Sql::new(
        "SELECT f.id AS id, f.tool AS tool, f.rule_name AS rule, f.severity AS severity, \
                f.path AS path, rf.line AS line, f.title AS title, rf.occurrences AS occurrences, \
                rf.is_new AS is_new, f.excepted_until_at AS excepted_until_at, \
                f.excepted_reason AS excepted_reason, \
                COALESCE(NULLIF(u.name, ''), u.email) AS excepted_by, COUNT(*) OVER () AS total \
         FROM run_findings rf \
           JOIN findings f ON f.id = rf.finding_id \
           LEFT JOIN users u ON u.id = f.excepted_by_user_id \
         WHERE rf.run_id = ",
    )
    .bind(run_id)
    .within(access, "f.project_id")
    .text(
        " ORDER BY rf.is_new DESC, \
           CASE WHEN f.tool = 'gitleaks' THEN 0 WHEN f.severity = 'critical' THEN 1 \
                WHEN f.severity = 'high' THEN 2 WHEN f.severity = 'medium' THEN 3 ELSE 4 END, \
           f.path, rf.line, f.id LIMIT ",
    )
    .bind(limit)
    .all(c)
    .await
}

// ---- Exceptions --------------------------------------------------------------------------------

/// What an entry of the audit log says a finding is.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Named {
    pub tool: String,
    pub rule: String,
    pub path: String,
}

pub async fn named(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    finding_id: i64,
) -> Result<Option<Named>> {
    Sql::new("SELECT tool, rule_name AS rule, path FROM findings WHERE id = ")
        .bind(finding_id)
        .text(" AND project_id = ")
        .bind(project_id)
        .within(access, "project_id")
        .one(c)
        .await
}

/// A maintainer's exception, with its reason and its end; `None` takes it away. `false`: no
/// such finding in the project, or the access may not.
pub async fn except(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    finding_id: i64,
    exception: Option<(&str, i64)>,
) -> Result<bool> {
    let (reason, until) = exception.map_or(("", None), |(r, u)| (r, Some(u)));
    let user = exception.and_then(|_| access.user());
    Ok(Sql::new("UPDATE findings SET excepted_by_user_id = ")
        .bind(user)
        .text(", excepted_reason = ")
        .bind(reason)
        .text(", excepted_until_at = ")
        .bind(until)
        .text(" WHERE id = ")
        .bind(finding_id)
        .text(" AND project_id = ")
        .bind(project_id)
        .within_role(access, "project_id", Role::Maintainer)
        .exec(c)
        .await?
        > 0)
}

// ---- Running a check again ---------------------------------------------------------------------

/// What a second run of a check is made from.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Again {
    pub project_id: i64,
    pub state: String,
    pub ref_name: String,
    pub branch: String,
    pub sha: String,
    pub author: String,
    pub message: String,
    pub on_default_at: Option<i64>,
}

/// `None`: not a security run, or the access may not start one in its project.
pub async fn again(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<Again>> {
    Sql::new(
        "SELECT project_id, state, ref_name, branch, sha, author, message, on_default_at \
         FROM runs WHERE gate = 'security' AND id = ",
    )
    .bind(run_id)
    .within_role(access, "project_id", Role::Operator)
    .one(c)
    .await
}
