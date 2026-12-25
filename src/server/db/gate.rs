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

// ---- What a commit's checks say ----------------------------------------------------------------

/// Whether the check `n` says something of its commit. The server's own second check of one
/// (`manual`, not by hand) does not while it has no verdict and the commit has one from before:
/// so the daily check of the default branch's head neither turns a passed commit `pending` nor,
/// dropped or broken, `error`. An SQL condition on a `runs n`.
macro_rules! has_a_say {
    () => {
        "(n.kind != 'manual' OR n.by_hand = 1 OR n.judged_at IS NOT NULL OR NOT EXISTS (\
           SELECT 1 FROM runs j WHERE j.gate != '' AND j.gate = n.gate \
             AND j.project_id = n.project_id AND j.sha = n.sha AND j.judged_at IS NOT NULL))"
    };
}
pub const HAS_A_SAY: &str = has_a_say!();

/// The id of the check that stands for the project `p` on a list of projects: the newest of its
/// default branch that has a say, else the newest of all. `NULL` where the check is off. A
/// cancelled one (its ref moved on) is no result.
pub const CHECK_OF_P: &str = concat!(
    "CASE WHEN p.security_gate THEN COALESCE(\
       (SELECT n.id FROM runs n WHERE n.project_id = p.id AND n.on_default_at IS NOT NULL \
          AND n.gate = 'security' AND n.state != 'cancelled' AND ",
    has_a_say!(),
    " ORDER BY n.on_default_at DESC, n.id DESC LIMIT 1), \
       (SELECT n.id FROM runs n WHERE n.project_id = p.id AND n.gate != '' \
          AND n.gate = 'security' AND n.state != 'cancelled' AND ",
    has_a_say!(),
    " ORDER BY n.id DESC LIMIT 1)) END"
);

// ---- The default branch ------------------------------------------------------------------------

/// Whether the commit has a check already. The first is never a manual one, and saying so here
/// lets the index of `runs_gate_once` answer.
pub async fn checked(c: &impl Conn, access: &Access, project_id: i64, sha: &str) -> Result<bool> {
    Ok(Sql::new(
        "SELECT id FROM runs WHERE gate != '' AND kind != 'manual' AND gate = 'security' \
             AND project_id = ",
    )
    .bind(project_id)
    .text(" AND sha = ")
    .bind(sha)
    .within(access, "project_id")
    .scalar::<i64>(c)
    .await?
    .is_some())
}

/// How old a verdict of the default branch's head may be, and how many checks of it that end
/// without one are made in that time.
const STANDS_SECS: i64 = 86_400;
const TRIES: i64 = 3;

/// What a check ends with when its ref has moved on before a runner took it.
pub const SUPERSEDED: &str = "the ref moved on before this commit was checked";

/// Whether a commit that has a check is due for another. Any head is when its newest was
/// superseded: a ref is back at it. The default branch's head (`on_default`), which is what
/// "new" is measured against, also is when it has no check made as that branch's, when that
/// verdict is old (the scanners' databases move), or when its newest ended without one. Not
/// while one waits or runs.
pub async fn due(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    sha: &str,
    on_default: bool,
    now: i64,
) -> Result<bool> {
    #[derive(FromQueryResult)]
    struct Newest {
        state: String,
        error: String,
        judged_at: Option<i64>,
        broken: i64,
        of_default: bool,
    }
    // `gate != ''` is what lets the index of a commit's checks answer.
    let mut q = Sql::new(
        "SELECT r.state AS state, r.error AS error, r.judged_at AS judged_at, \
                r.on_default_at IS NOT NULL AS of_default, \
                (SELECT COUNT(*) FROM runs b WHERE b.project_id = r.project_id AND b.sha = r.sha \
                   AND b.gate != '' AND b.gate = r.gate AND b.judged_at IS NULL \
                   AND +b.created_at > ",
    )
    .bind(now - STANDS_SECS)
    .text(") AS broken FROM runs r WHERE r.gate != '' AND r.gate = 'security' AND r.project_id = ")
    .bind(project_id)
    .text(" AND r.sha = ")
    .bind(sha)
    .within(access, "r.project_id");
    // For the default branch, the newest of the checks made as its own, if there is one.
    q.push(if on_default {
        " ORDER BY r.on_default_at IS NULL, r.id DESC LIMIT 1"
    } else {
        " ORDER BY r.id DESC LIMIT 1"
    });
    let newest: Option<Newest> = q.one(c).await?;
    Ok(newest.is_some_and(|n| {
        let over = !matches!(n.state.as_str(), "queued" | "running")
            && n.judged_at
                .map_or(n.broken < TRIES, |at| at <= now - STANDS_SECS);
        n.error == SUPERSEDED || on_default && (!n.of_default || over)
    }))
}

/// The waiting checks of a ref whose commit is no longer any ref's head. `heads` is the JSON
/// list of every head there is, some of them only the start of a hash. The server's own second
/// check of a commit is `manual`, and one of them too.
pub async fn superseded(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    kind: &str,
    ref_name: &str,
    heads: &str,
) -> Result<Vec<i64>> {
    #[derive(FromQueryResult)]
    struct Id {
        id: i64,
    }
    // A check somebody asked for stays.
    let found: Vec<Id> = Sql::new(
        "SELECT id FROM runs WHERE state = 'queued' AND gate != '' AND by_hand = 0 \
             AND project_id = ",
    )
    .bind(project_id)
    .text(" AND kind IN ('manual', ")
    .bind(kind)
    .text(")")
    .text(" AND ref_name = ")
    .bind(ref_name)
    .text(" AND NOT EXISTS (SELECT 1 FROM json_each(")
    .bind(heads)
    .text(") h WHERE substr(runs.sha, 1, length(h.value)) = h.value)")
    .within(access, "project_id")
    .all(c)
    .await?;
    Ok(found.into_iter().map(|r| r.id).collect())
}

/// The checks of a project that wait for a runner.
pub async fn queued(c: &impl Conn, access: &Access, project_id: i64) -> Result<Vec<i64>> {
    #[derive(FromQueryResult)]
    struct Id {
        id: i64,
    }
    let found: Vec<Id> =
        Sql::new("SELECT id FROM runs WHERE state = 'queued' AND gate != '' AND project_id = ")
            .bind(project_id)
            .within(access, "project_id")
            .all(c)
            .await?;
    Ok(found.into_iter().map(|r| r.id).collect())
}

/// Says that `sha` is at the head of the default branch: the checks made of it as that branch's
/// are now its newest, which is what "new" is measured against. A branch's or pull request's
/// check never becomes one of them. Writes only when that changes.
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
        .text(" AND on_default_at IS NOT NULL")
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

/// One scanner's report as it is kept.
#[derive(Clone, Copy, Debug)]
pub struct Scanned<'a> {
    pub tool: &'a str,
    /// `sarif::Found` as a JSON list.
    pub found: &'a str,
    /// The files the scanner did not scan to the end.
    pub unscanned: usize,
}

/// The newest check of the default branch that passed: of the commit `sha`, or of another.
async fn passed(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    sha: &str,
    same: bool,
) -> Result<Option<i64>> {
    Sql::new(
        "SELECT id FROM runs WHERE gate = 'security' AND state = 'success' \
         AND judged_at IS NOT NULL AND on_default_at IS NOT NULL AND project_id = ",
    )
    .bind(project_id)
    .text(if same { " AND sha = " } else { " AND sha != " })
    .bind(sha)
    .within(access, "project_id")
    .text(" ORDER BY on_default_at DESC, id DESC LIMIT 1")
    .scalar(c)
    .await
}

/// Keeps one scanner's findings and marks the step as reported. In a transaction. `false`:
/// nothing was written (not a check, or not the access's).
///
/// New is what the newest passed check of the default branch, of another commit, saw less often
/// or not at all. A red one is not compared with: what it found would pass the next time. With
/// none to compare with, everything is new, unless this check is of the default branch itself:
/// then it is where the comparing starts. A later check of a commit that passed there compares
/// with that pass, and nothing is new: the code is the same. What passed only by an exception
/// stays new for as long as that lasts and after, so that it blocks again.
pub async fn record(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    step_index: i64,
    report: Scanned<'_>,
    now: i64,
) -> Result<bool> {
    let Scanned {
        tool,
        found,
        unscanned,
    } = report;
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
    let own = if run.on_default {
        passed(c, access, run.project_id, &run.sha, true).await?
    } else {
        None
    };
    let same = own.is_some();
    let baseline = match own {
        Some(id) => Some(id),
        None => passed(c, access, run.project_id, &run.sha, false).await?,
    };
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
    // What a finding of the default branch is called, and how much it weighs, is not for
    // another branch to say: a title can quote the code.
    .text(
        ") j WHERE true ON CONFLICT (project_id, fingerprint) DO UPDATE \
         SET last_seen_at = excluded.last_seen_at, (severity, title) = (SELECT \
             CASE WHEN k.keep THEN findings.severity ELSE excluded.severity END, \
             CASE WHEN k.keep THEN findings.title ELSE excluded.title END \
             FROM (SELECT NOT ",
    )
    .bind(run.on_default)
    .text(
        " AND EXISTS (SELECT 1 FROM run_findings rf JOIN runs r ON r.id = rf.run_id \
                          WHERE rf.finding_id = findings.id AND r.on_default_at IS NOT NULL) \
             AS keep) k)",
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
        // A weighty finding that is new in a passed check had an exception. One taken away
        // leaves its end at 0, not NULL.
        .text(
            " WHEN f.excepted_until_at IS NOT NULL AND EXISTS (SELECT 1 FROM run_findings b \
                     WHERE b.finding_id = f.id AND b.is_new = 1 AND b.run_id = ",
        )
        .bind(baseline)
        .text(") THEN 1 WHEN ")
        .bind(same)
        .text(
            " THEN 0 ELSE j.value ->> 'count' > COALESCE((SELECT b.occurrences FROM run_findings b \
                     WHERE b.finding_id = f.id AND b.run_id = ",
        )
        .bind(baseline)
        .text("), 0) END FROM json_each(")
        .bind(found)
        .text(
            // CROSS JOIN: SQLite keeps the report outside, and finds each finding by its index.
            // The other way round, it reads the whole report once for every finding.
            ") j CROSS JOIN findings f ON f.fingerprint = j.value ->> 'fingerprint' AND f.project_id = ",
        )
        .bind(run.project_id)
        .text(" WHERE true ON CONFLICT (run_id, finding_id) DO NOTHING")
        .exec(c)
        .await?;
    Sql::new("UPDATE steps SET reported_at = ")
        .bind(now)
        .text(", unscanned = ")
        .bind(i64::try_from(unscanned).unwrap_or(i64::MAX))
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
    /// How many files a scanner did not scan to the end.
    pub unscanned: i64,
}

const CHECK: &str = "SELECT id, number, state, sha, error, judged_at, created_at, \
                     (SELECT COALESCE(SUM(unscanned), 0) FROM steps WHERE run_id = runs.id) \
                     AS unscanned FROM runs WHERE gate = 'security'";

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
    pub ai_verdict: Option<String>,
    pub ai_fixable: bool,
    pub ai_reason: String,
    pub ai_fix: String,
    pub ai_line: i64,
    pub ai_model: String,
    pub ai_right: Option<bool>,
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
                COALESCE(NULLIF(u.name, ''), u.email) AS excepted_by, f.ai_verdict AS ai_verdict, \
                f.ai_fixable AS ai_fixable, f.ai_reason AS ai_reason, f.ai_fix AS ai_fix, \
                f.ai_line AS ai_line, f.ai_model AS ai_model, \
                CASE f.ai_rating WHEN 'right' THEN 1 WHEN 'wrong' THEN 0 END AS ai_right, \
                COUNT(*) OVER () AS total \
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

/// A maintainer's exception, with its reason and its end; `None` takes it away, which leaves
/// the end at 0: there was one (see [`record`]). `false`: no such finding in the project, or
/// the access may not.
pub async fn except(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    finding_id: i64,
    exception: Option<(&str, i64)>,
) -> Result<bool> {
    let (reason, until) = exception.unwrap_or(("", 0));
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

// ---- The model's opinion -----------------------------------------------------------------------

/// A check with its verdict, and where its files are read.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Triaging {
    pub project_id: i64,
    pub project: String,
    pub number: i64,
    pub sha: String,
    pub on_default: bool,
    pub forge: String,
    pub full_name: String,
    pub installation: Option<i64>,
    pub github_repo_id: Option<i64>,
    pub bitbucket_uuid: Option<String>,
    pub workspace: Option<String>,
}

/// `None`: not a check that has its verdict, for the access.
pub async fn triaging(c: &impl Conn, access: &Access, run_id: i64) -> Result<Option<Triaging>> {
    Sql::new(
        "SELECT r.project_id AS project_id, p.name AS project, r.number AS number, r.sha AS sha, \
                r.on_default_at IS NOT NULL AS on_default, p.source_kind AS forge, \
                COALESCE(g.full_name, b.full_name, '') AS full_name, \
                g.github_installation_id AS installation, g.github_repo_id AS github_repo_id, \
                b.bitbucket_repo_uuid AS bitbucket_uuid, \
                (SELECT slug FROM bitbucket_workspace) AS workspace \
         FROM runs r JOIN projects p ON p.id = r.project_id \
           LEFT JOIN project_github_sources g ON g.project_id = p.id \
           LEFT JOIN project_bitbucket_sources b ON b.project_id = p.id \
         WHERE r.gate = 'security' AND r.judged_at IS NOT NULL AND r.id = ",
    )
    .bind(run_id)
    .within(access, "r.project_id")
    .one(c)
    .await
}

/// A finding to ask about.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Candidate {
    pub id: i64,
    pub tool: String,
    pub rule: String,
    pub severity: String,
    pub path: String,
    pub line: i64,
    pub title: String,
    /// What was made of it last time, and what a person said to that.
    pub ai_verdict: Option<String>,
    pub ai_right: Option<bool>,
    /// Why a person once let it through, if one did.
    pub excepted_reason: String,
}

/// The findings of a check that have no opinion that still stands, new and worst first. Not the
/// leaked secrets, not a file Semgrep did not read (`flowgrid.not-scanned`, the runner's: there
/// is no line to ask about), and not what has an exception. An opinion formed on another branch
/// does not stand for the default branch: that branch's own files are read. And once the default
/// branch has seen a finding, only its checks ask about it: another branch's files are its
/// author's to write, and must not decide what is shown there.
pub async fn to_triage(
    c: &impl Conn,
    access: &Access,
    run_id: i64,
    now: i64,
    stale_before: i64,
    limit: i64,
) -> Result<Vec<Candidate>> {
    Sql::new(
        "SELECT f.id AS id, f.tool AS tool, f.rule_name AS rule, f.severity AS severity, \
                f.path AS path, rf.line AS line, f.title AS title, f.ai_verdict AS ai_verdict, \
                CASE f.ai_rating WHEN 'right' THEN 1 WHEN 'wrong' THEN 0 END AS ai_right, \
                f.excepted_reason AS excepted_reason \
         FROM run_findings rf \
           JOIN findings f ON f.id = rf.finding_id \
           JOIN runs r ON r.id = rf.run_id \
         WHERE f.tool != 'gitleaks' AND f.rule_name != 'flowgrid.not-scanned' \
           AND COALESCE(f.excepted_until_at, 0) <= ",
    )
    .bind(now)
    .text(" AND (f.ai_at IS NULL OR f.ai_at <= ")
    .bind(stale_before)
    .text(
        " OR (f.ai_from_default = 0 AND r.on_default_at IS NOT NULL)) \
         AND (r.on_default_at IS NOT NULL OR NOT EXISTS (SELECT 1 FROM run_findings d \
                JOIN runs dr ON dr.id = d.run_id \
                WHERE d.finding_id = f.id AND dr.on_default_at IS NOT NULL)) AND rf.run_id = ",
    )
    .bind(run_id)
    .within(access, "f.project_id")
    .text(
        " ORDER BY rf.is_new DESC, \
           CASE f.severity WHEN 'critical' THEN 1 WHEN 'high' THEN 2 WHEN 'medium' THEN 3 \
                ELSE 4 END, f.id LIMIT ",
    )
    .bind(limit)
    .all(c)
    .await
}

/// The files of a check in which a secret scanner, or a rule about secrets, found something.
pub async fn secret_paths(c: &impl Conn, access: &Access, run_id: i64) -> Result<Vec<String>> {
    #[derive(FromQueryResult)]
    struct Path {
        path: String,
    }
    let found: Vec<Path> = Sql::new(
        "SELECT DISTINCT f.path AS path FROM run_findings rf JOIN findings f ON f.id = rf.finding_id \
         WHERE (f.tool = 'gitleaks' OR instr(lower(f.rule_name), 'secret') > 0) AND rf.run_id = ",
    )
    .bind(run_id)
    .within(access, "f.project_id")
    .all(c)
    .await?;
    Ok(found.into_iter().map(|p| p.path).collect())
}

/// The project of each finding a model has been asked about since `since`, of those the access
/// sees: for the limit of a day, which keeps them few.
pub async fn asked_since(c: &impl Conn, access: &Access, since: i64) -> Result<Vec<i64>> {
    #[derive(FromQueryResult)]
    struct Asked {
        project_id: i64,
    }
    let found: Vec<Asked> =
        Sql::new("SELECT project_id FROM findings WHERE ai_model != '' AND ai_at > ")
            .bind(since)
            .within(access, "project_id")
            .all(c)
            .await?;
    Ok(found.into_iter().map(|a| a.project_id).collect())
}

/// An opinion as it is kept.
#[derive(Clone, Debug, Default)]
pub struct Opinion {
    pub verdict: &'static str,
    pub fixable: bool,
    pub reason: String,
    pub fix: String,
    pub line: i64,
    /// `""`: decided without a call.
    pub model: String,
    pub from_default: bool,
}

/// Keeps an opinion in place of the last one, and of what a person said to that one. Not one
/// formed on another branch about a finding the default branch has seen (see [`to_triage`]).
pub async fn keep_opinion(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    finding_id: i64,
    opinion: &Opinion,
    now: i64,
) -> Result<bool> {
    Ok(Sql::new("UPDATE findings SET ai_verdict = ")
        .bind(opinion.verdict)
        .text(", ai_fixable = ")
        .bind(opinion.fixable)
        .text(", ai_reason = ")
        .bind(opinion.reason.as_str())
        .text(", ai_fix = ")
        .bind(opinion.fix.as_str())
        .text(", ai_line = ")
        .bind(opinion.line)
        .text(", ai_model = ")
        .bind(opinion.model.as_str())
        .text(", ai_from_default = ")
        .bind(opinion.from_default)
        .text(", ai_at = ")
        .bind(now)
        .text(", ai_rating = '', ai_rated_by_user_id = NULL WHERE (")
        .bind(opinion.from_default)
        .text(
            " OR NOT EXISTS (SELECT 1 FROM run_findings d JOIN runs dr ON dr.id = d.run_id \
                  WHERE d.finding_id = findings.id AND dr.on_default_at IS NOT NULL)) AND id = ",
        )
        .bind(finding_id)
        .text(" AND project_id = ")
        .bind(project_id)
        .within_role(access, "project_id", Role::Admin)
        .exec(c)
        .await?
        > 0)
}

/// A maintainer says whether the opinion was right. `false`: no opinion to answer, or the access
/// may not.
pub async fn rate(
    c: &impl Conn,
    access: &Access,
    project_id: i64,
    finding_id: i64,
    right: bool,
) -> Result<bool> {
    Ok(Sql::new("UPDATE findings SET ai_rating = ")
        .bind(if right { "right" } else { "wrong" })
        .text(", ai_rated_by_user_id = ")
        .bind(access.user())
        .text(" WHERE ai_verdict IS NOT NULL AND id = ")
        .bind(finding_id)
        .text(" AND project_id = ")
        .bind(project_id)
        .within_role(access, "project_id", Role::Maintainer)
        .exec(c)
        .await?
        > 0)
}

/// Of the opinions a person has answered, how many were right.
#[derive(Clone, Copy, Debug, Default, FromQueryResult, serde::Serialize)]
pub struct Ratings {
    pub right: i64,
    pub rated: i64,
}

pub async fn ratings(c: &impl Conn, access: &Access, project_id: i64) -> Result<Ratings> {
    Ok(Sql::new(
        "SELECT COALESCE(SUM(ai_rating = 'right'), 0) AS \"right\", \
                COALESCE(SUM(ai_rating != ''), 0) AS rated FROM findings WHERE project_id = ",
    )
    .bind(project_id)
    .within(access, "project_id")
    .one(c)
    .await?
    .unwrap_or_default())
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
