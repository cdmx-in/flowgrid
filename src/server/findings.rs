//! What the security check found, as the pages show it; the exceptions a maintainer makes; and
//! running a check again.

use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::{Caller, ProjectAccess, RunAccess};
use super::db::Access;
use super::db::audit::names;
use super::db::gate::{self, Check, Ratings, Row};
use super::{App, Fail, now, queue, triage};
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

/// Most findings one answer holds: the new and the worst come first.
const LISTED: i64 = 2_000;
/// The longest an exception lasts.
const MAX_DAYS: i64 = 365;

#[derive(Serialize)]
struct Excepted {
    /// `None`: the person is gone. The audit log keeps the name.
    by: Option<String>,
    reason: String,
    until: i64,
}

/// The model's opinion, and what follows from it.
#[derive(Serialize)]
struct Ai {
    /// `None`: a leaked secret, about which no model is asked.
    verdict: Option<String>,
    would_pr: bool,
    why: &'static str,
    reason: String,
    fix: String,
    /// The line it quoted. 0: none.
    line: i64,
    model: String,
    /// What a person said of it.
    right: Option<bool>,
}

#[derive(Serialize)]
struct Finding {
    id: i64,
    tool: String,
    rule: String,
    severity: String,
    path: String,
    line: i64,
    title: String,
    count: i64,
    /// New against the default branch, when the check ran.
    new: bool,
    /// Whether it keeps a commit from passing, as the exceptions are now.
    blocks: bool,
    excepted: Option<Excepted>,
    ai: Option<Ai>,
}

impl Finding {
    fn of(row: Row, time: i64) -> Self {
        let excepted = row
            .excepted_until_at
            .filter(|&until| until > time)
            .map(|until| Excepted {
                by: row.excepted_by,
                reason: row.excepted_reason,
                until,
            });
        // The rule of `db::gate::judge`, for what the page shows.
        let weighty =
            row.tool == "gitleaks" || matches!(row.severity.as_str(), "critical" | "high");
        let opinion = row.ai_verdict.as_deref().map(|v| (v, row.ai_fixable));
        let ai = triage::advice(&row.tool, &row.severity, opinion).map(|(would_pr, why)| Ai {
            verdict: row.ai_verdict,
            would_pr,
            why,
            reason: row.ai_reason,
            fix: row.ai_fix,
            line: row.ai_line,
            model: row.ai_model,
            right: row.ai_right,
        });
        Finding {
            ai,
            blocks: row.is_new && weighty && excepted.is_none(),
            id: row.id,
            tool: row.tool,
            rule: row.rule,
            severity: row.severity,
            path: row.path,
            line: row.line,
            title: row.title,
            count: row.occurrences,
            new: row.is_new,
            excepted,
        }
    }
}

#[derive(Serialize)]
pub struct Findings {
    /// The check the findings are of. `None`: there is none yet.
    check: Option<Check>,
    /// The default branch's newest check, when it is not `check`: still to run, or broken.
    latest: Option<Check>,
    /// How many findings `check` has, listed or not.
    total: i64,
    findings: Vec<Finding>,
    /// Of the project's opinions that a person answered, how many were right. Not of one run.
    ratings: Option<Ratings>,
}

async fn listed(
    app: &App,
    access: &Access,
    check: Option<Check>,
    latest: Option<Check>,
    ratings: Option<Ratings>,
) -> Result<Json<Findings>, Fail> {
    let rows = match &check {
        Some(check) => gate::findings(&app.store, access, check.id, LISTED).await?,
        None => Vec::new(),
    };
    let time = now();
    Ok(Json(Findings {
        latest: latest.filter(|l| check.as_ref().is_none_or(|c| c.id != l.id)),
        check,
        ratings,
        total: rows.first().map_or(0, |r| r.total),
        findings: rows.into_iter().map(|r| Finding::of(r, time)).collect(),
    }))
}

/// The findings of one security run. A build has none, and no `check`.
pub async fn of_run(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(run): Extension<RunAccess>,
) -> Result<Json<Findings>, Fail> {
    let access = Access::of(&user);
    let check = gate::check(&app.store, &access, run.run_id).await?;
    listed(&app, &access, check, None, None).await
}

/// The findings of the default branch: what there is to work through.
pub async fn of_project(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(project): Extension<ProjectAccess>,
) -> Result<Json<Findings>, Fail> {
    let access = Access::of(&user);
    let id = project.project_id;
    let check = gate::default_check(&app.store, &access, id, true).await?;
    let latest = gate::default_check(&app.store, &access, id, false).await?;
    let ratings = gate::ratings(&app.store, &access, id).await?;
    listed(&app, &access, check, latest, Some(ratings)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exception {
    reason: String,
    days: i64,
}

/// Makes, or with `None` removes, a finding's exception, and the entry that says so.
async fn set(
    app: App,
    user: Caller,
    project: ProjectAccess,
    finding: i64,
    exception: Option<(String, i64)>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&user);
    let actor = Actor::user_in(&user, project.role);
    let id = project.project_id;
    // Its own task: a client that hangs up drops this handler, not the change and its entry.
    audit::spawn(async move {
        let tx = app.store.begin().await?;
        let missing = || Fail::Status(StatusCode::NOT_FOUND, "no such finding");
        let named = gate::named(&tx, &access, id, finding)
            .await?
            .ok_or_else(missing)?;
        let until = exception
            .as_ref()
            .map(|(reason, days)| (reason.as_str(), now() + days * 86_400));
        if !gate::except(&tx, &access, id, finding, until).await? {
            return Err(super::auth::refused());
        }
        let name = names::project_name(&tx, &access, id)
            .await?
            .ok_or_else(missing)?;
        let what = format!("{} {} in {}", named.tool, named.rule, named.path);
        let entry = match &exception {
            // The reason is a change of its own: a note is cut, and a path can fill it.
            Some((reason, days)) => {
                let mut changes = Changes::default();
                changes.text("reason", None, Some(reason));
                Entry::new("finding.excepted", actor)
                    .note(&format!("for {days} days: {what}"))
                    .changes(changes)
            }
            None => Entry::new("finding.exception_removed", actor).note(&what),
        };
        let entry = entry.target(Subject::project(id, &name)).project(id, &name);
        audit::change(&tx, entry).await?;
        tx.commit().await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await?
}

/// A maintainer says a finding is to be let through until a date, and why. It counts from the
/// next run of a check.
pub async fn except(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(project): Extension<ProjectAccess>,
    Path((_, finding)): Path<(i64, i64)>,
    Json(form): Json<Exception>,
) -> Result<StatusCode, Fail> {
    let reason = form.reason.trim().to_owned();
    if !(3..=500).contains(&reason.chars().count()) || !(1..=MAX_DAYS).contains(&form.days) {
        return Err(Fail::Status(
            StatusCode::BAD_REQUEST,
            "a reason of 3 to 500 characters and 1 to 365 days",
        ));
    }
    set(app, user, project, finding, Some((reason, form.days))).await
}

pub async fn unexcept(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(project): Extension<ProjectAccess>,
    Path((_, finding)): Path<(i64, i64)>,
) -> Result<StatusCode, Fail> {
    set(app, user, project, finding, None).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rating {
    right: bool,
}

/// A maintainer says whether the model's opinion of a finding was right.
pub async fn rate(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(project): Extension<ProjectAccess>,
    Path((_, finding)): Path<(i64, i64)>,
    Json(rating): Json<Rating>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&user);
    let actor = Actor::user_in(&user, project.role);
    let id = project.project_id;
    audit::spawn(async move {
        let tx = app.store.begin().await?;
        let missing = || Fail::Status(StatusCode::NOT_FOUND, "no such finding");
        let named = gate::named(&tx, &access, id, finding)
            .await?
            .ok_or_else(missing)?;
        if !gate::rate(&tx, &access, id, finding, rating.right).await? {
            return Err(Fail::Status(
                StatusCode::CONFLICT,
                "the AI has given no answer on this finding",
            ));
        }
        let name = names::project_name(&tx, &access, id)
            .await?
            .ok_or_else(missing)?;
        let was = if rating.right { "right" } else { "wrong" };
        let note = format!(
            "{} {} in {}: the answer was {was}",
            named.tool, named.rule, named.path
        );
        let entry = Entry::new("finding.rated", actor)
            .note(&note)
            .target(Subject::project(id, &name))
            .project(id, &name);
        audit::change(&tx, entry).await?;
        tx.commit().await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await?
}

#[derive(Serialize)]
pub struct Id {
    id: i64,
}

/// Runs a check again: after a scanner or a download failed, or after an exception.
pub async fn rerun(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(run): Extension<RunAccess>,
) -> Result<Json<Id>, Fail> {
    let access = Access::of(&user);
    let actor = Actor::user_in(&user, run.role);
    audit::spawn(async move {
        let why = match queue::again(&app, &access, run.run_id, &actor).await? {
            queue::Again::Made { id } => return Ok(Json(Id { id })),
            queue::Again::Missing => "only a security check can be run again",
            queue::Again::Unfinished => "this check has not ended yet",
            queue::Again::Full => "too many checks are waiting",
        };
        Err(Fail::Status(StatusCode::CONFLICT, why))
    })
    .await?
}
