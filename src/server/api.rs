//! The JSON API the web UI calls. Only what the UI needs.

use super::audit::events::{self, Event as LogEvent};
use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::{self, Caller, ProjectAccess, Role, RunAccess};
use super::db::artifacts;
use super::db::audit::names;
use super::db::runners as fleet;
use super::db::runs;
use super::db::{self, Access};
use super::repo::{clone_warning, clone_with};
use super::sessions_list::Client;
use super::tokens::Via;
use super::{App, Fail, error_response, logs, now, page, queue};
use crate::protocol;
use axum::Extension;
use axum::extract::{ConnectInfo, Json, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

const REGISTRATION_SECS: i64 = 60 * 60;

pub fn bad(message: &'static str) -> Fail {
    Fail::Status(StatusCode::BAD_REQUEST, message)
}

pub(super) fn missing() -> Fail {
    Fail::Status(StatusCode::NOT_FOUND, "not found")
}

#[derive(Serialize)]
pub struct Id {
    pub id: i64,
}

#[derive(Serialize)]
pub struct Session {
    authenticated: bool,
    needs_setup: bool,
    user: Option<SignedIn>,
    /// The ways to sign in besides a password. Only for someone who is not signed in.
    sso: Vec<super::sso::Button>,
    /// Whether a password gets anyone in: what the sign-in page asks for.
    password: bool,
    /// The version of this server, for the foot of the sidebar.
    version: &'static str,
}

pub fn password_ok(password: &str) -> Result<(), Fail> {
    if (12..=256).contains(&password.len()) {
        Ok(())
    } else {
        Err(bad("Password: 12 to 256 characters."))
    }
}

/// The address a user signs in with, as it is stored: trimmed, in lower case, ASCII. `None`:
/// not an address. Every way an address gets into `users` goes through here.
pub fn email_address(typed: &str) -> Option<String> {
    let email = typed.trim().to_ascii_lowercase();
    let (local, domain) = email.split_once('@')?;
    let label = |l: &str| {
        !l.is_empty()
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let ok = email.len() <= 254
        && (1..=64).contains(&local.len())
        && local.bytes().all(|b| b.is_ascii_graphic())
        && domain.contains('.')
        && domain.split('.').all(label);
    ok.then_some(email)
}

/// [`email_address`] of a form's field, or the answer that says what was wanted.
pub fn email_ok(typed: &str) -> Result<String, Fail> {
    email_address(typed).ok_or_else(|| bad("Email: an address such as name@example.com."))
}

/// The longest display name, in characters.
const NAME_MAX: usize = 100;

/// A display name a person typed: trimmed, short, with no control character. It may be empty.
pub fn name_ok(typed: &str) -> Result<String, Fail> {
    let name = typed.trim();
    if name.chars().count() > NAME_MAX || name.chars().any(char::is_control) {
        return Err(bad("Name: at most 100 characters."));
    }
    Ok(name.to_owned())
}

/// A display name as a provider sends it: made to fit, never refused.
pub fn clean_name(sent: &str) -> String {
    let plain: String = sent.chars().filter(|c| !c.is_control()).collect();
    let cut: String = plain.trim().chars().take(NAME_MAX).collect();
    cut.trim_end().to_owned()
}

/// Where the UI finds a user's picture. The version changes with the bytes.
pub fn avatar_url(id: i64, version: Option<String>) -> Option<String> {
    version.map(|v| format!("/api/v1/users/{id}/avatar?v={v}"))
}

/// The signed-in user, with what they are shown as.
#[derive(Serialize)]
struct SignedIn {
    #[serde(flatten)]
    caller: Caller,
    name: String,
    avatar: Option<String>,
}

/// The client's address, as the connection shows it.
pub fn address(peer: Option<Extension<ConnectInfo<SocketAddr>>>) -> String {
    peer.map_or_else(|| "unknown".to_owned(), |p| p.0.0.ip().to_string())
}

pub fn too_many(wait: i64) -> Response {
    let mut response = error_response(
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
        "Too many attempts. Try again later.",
    );
    if let Ok(wait) = wait.to_string().parse() {
        response.headers_mut().insert(header::RETRY_AFTER, wait);
    }
    response
}

/// Public: the UI asks this to choose between setup, login and the app.
pub async fn session(State(app): State<App>, headers: HeaderMap) -> Result<Json<Session>, Fail> {
    let user = auth::caller(&app, &headers).await?;
    let sso = if user.is_none() {
        super::sso::buttons(&app).await?
    } else {
        Vec::new()
    };
    let user = match user {
        Some(caller) => {
            let shown = db::users::profile(&app.store, &Access::of(&caller)).await?;
            Some(SignedIn {
                name: shown.name,
                avatar: avatar_url(caller.id, shown.avatar),
                caller,
            })
        }
        None => None,
    };
    Ok(Json(Session {
        authenticated: user.is_some(),
        needs_setup: !auth::has_users(&app.store).await?,
        user,
        sso,
        password: super::sso::password_login(&app).await?,
        version: env!("CARGO_PKG_VERSION"),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    token: String,
    email: String,
    password: String,
}

pub async fn setup(State(app): State<App>, Json(form): Json<Setup>) -> Result<StatusCode, Fail> {
    let given = auth::hash_token(form.token.trim());
    let expected = app.setup_token.lock().ok().and_then(|t| t.clone());
    let refuse = |code, error| Err(Fail::Status(code, error));
    // Comparing hashes, so timing says nothing about the token.
    if expected != Some(given) {
        return refuse(StatusCode::FORBIDDEN, "Wrong or used setup token.");
    }
    let email = email_ok(&form.email)?;
    password_ok(&form.password)?;
    let hash = auth::hash_password(&app, form.password).await?;
    let tx = app.store.begin().await?;
    let Some(made) = db::users::create_first_admin(&tx, &email, &hash).await? else {
        return refuse(StatusCode::FORBIDDEN, "An admin already exists.");
    };
    // Nobody is signed in yet, so the system is the actor and the new admin what it did.
    let admin = Subject::user(made, &email);
    let mut changes = Changes::default();
    changes.text("email", None, Some(&email));
    let entry = Entry::new("auth.setup_completed", Actor::system())
        .target(admin.clone())
        .changes(changes);
    audit::change(&tx, entry).await?;
    events::record(&tx, LogEvent::new("system.setup_completed").target(admin)).await?;
    tx.commit().await?;
    if let Ok(mut token) = app.setup_token.lock() {
        *token = None;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    email: String,
    password: String,
}

pub async fn login(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(form): Json<Login>,
) -> Result<Response, Fail> {
    // Before anything else: no password is looked at while they are turned off.
    if !super::sso::password_login(&app).await? {
        return Err(Fail::Status(
            StatusCode::FORBIDDEN,
            "Password sign-in is turned off.",
        ));
    }
    let address = address(peer);
    // As stored, before anything counts it: another case or a space must not be a fresh budget.
    let email = form.email.trim().to_ascii_lowercase();
    if let Err(wait) = app.limiter.attempt(&email, &address, now()) {
        tracing::warn!(address, "too many logins");
        app.metrics.locked_out();
        events::locked_out(&app, &email).await;
        return Ok(too_many(wait));
    }
    if form.password.len() <= 256
        && let Some((id, cookie)) = auth::login(
            &app,
            &email,
            form.password,
            &Client::new(&headers, address.clone()),
        )
        .await?
    {
        app.limiter.forgive(&email, &address);
        auth::end_session(&app, &headers).await?;
        let admin = names::user_is_admin(&app.store, id).await?;
        let actor = Actor::signed_in(id, &email, admin);
        let entry = Entry::new("auth.login", actor.clone()).target(Subject::user(id, &email));
        audit::change(&app.store, entry).await?;
        events::signed_in(&app.store, actor, &address).await?;
        return Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response());
    }
    app.metrics.login_failed();
    events::login_failed(&app, &email).await?;
    Err(Fail::Status(
        StatusCode::UNAUTHORIZED,
        "Wrong email or password.",
    ))
}

pub async fn logout(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Response, Fail> {
    // A session from a provider that has a logout of its own: the UI goes there next.
    let end = super::sso::end(&app, &user.session_hash).await?;
    let actor = Actor::user(&user);
    let target = Subject::user(user.id, &user.email);
    audit::change(
        &app.store,
        Entry::new("auth.logout", actor.clone()).target(target),
    )
    .await?;
    events::record(&app.store, LogEvent::new("auth.signed_out").actor(actor)).await?;
    let cookie = auth::cookie("", 0);
    Ok(match end {
        Some(redirect) => (
            [(header::SET_COOKIE, cookie)],
            Json(serde_json::json!({ "redirect": redirect })),
        )
            .into_response(),
        None => (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response(),
    })
}

#[derive(Serialize)]
pub struct ProjectRow {
    id: i64,
    name: String,
    repo_url: String,
    /// State of the newest run, if there is one, and its number and when it was made.
    last_state: Option<String>,
    last_number: Option<i64>,
    last_at: Option<i64>,
    /// State of the security check of the default branch (else the newest one). `None` when the
    /// check is off or has not run.
    check_state: Option<String>,
    role: String,
    /// The labels a runner needs to take its runs, comma separated.
    labels: String,
    /// How many steps the pipeline has. `None` when it is read from the repository, or does
    /// not parse.
    steps: Option<usize>,
    /// `github`, `bitbucket`, or empty for a project added by URL.
    forge: String,
}

/// The projects the caller may see: all of them for an admin, else those with a membership. An
/// API token sees those its project list and scope allow. Without `limit` all of them, as the UI
/// asks; with it, a page, and the headers that name the next.
pub async fn projects(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Query(params): Query<page::Params>,
) -> Result<(HeaderMap, Json<Vec<ProjectRow>>), Fail> {
    let limit = params.limit(None)?;
    let after = params.cursor::<(String, i64)>()?;
    let mut projects: Vec<ProjectRow> = runs::projects(&app.store, &Access::of(&user))
        .await?
        .into_iter()
        .map(|p| ProjectRow {
            id: p.id,
            name: p.name,
            repo_url: p.repo_url,
            last_state: p.last_state,
            last_number: p.last_number,
            last_at: p.last_at,
            check_state: p.check_state,
            role: p.role.unwrap_or_default(),
            labels: p.labels,
            forge: p.forge,
            // ponytail: parsed on every list; keep the count with the pipeline if a server
            // holds thousands.
            steps: super::projects::parse(&app, &p.pipeline)
                .ok()
                .map(|p| p.steps.len()),
        })
        .collect();
    if let Some(token) = user.via.token() {
        for project in &mut projects {
            if let Some(role) = token.clamp(&project.role) {
                project.role = role.to_owned();
            }
        }
    }
    // ponytail: paged in memory, since the list is small. In SQL if a server holds thousands.
    projects.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
    if let Some((name, id)) = &after {
        projects.retain(|p| (&p.name, p.id) > (name, *id));
    }
    let mut headers = HeaderMap::new();
    if let Some(limit) = limit
        && projects.len() > limit
    {
        projects.truncate(limit);
        if let Some(last) = projects.last() {
            headers = page::next("/api/v1/projects", limit, &(&last.name, last.id));
        }
    }
    Ok((headers, Json(projects)))
}

#[derive(Serialize)]
pub struct RunRow {
    id: i64,
    number: i64,
    state: String,
    trigger: String,
    message: String,
    /// `''` for a build, `security` for the server's own check.
    gate: String,
    /// Unix seconds, as are the two below.
    created_at: i64,
    started_at: Option<i64>,
    finished_at: Option<i64>,
}

/// What started a run, in words.
pub fn trigger(kind: &str, ref_name: &str) -> String {
    match kind {
        "branch" => format!("push to branch {ref_name}"),
        "tag" => format!("tag {ref_name}"),
        "pr" => format!("pull request #{ref_name}"),
        _ => "started by hand".to_owned(),
    }
}

/// "Polling is paused", while a rate limit holds.
pub fn paused(forge: &str, until: Option<i64>) -> String {
    until.map_or_else(String::new, |until| {
        format!(
            "{forge} rate limit: polling and commit statuses are paused for {} more seconds. Nothing is lost.",
            (until - now()).max(0)
        )
    })
}

pub fn paused_note(app: &App) -> String {
    paused("GitHub", app.github.blocked_until())
}

#[derive(Serialize)]
pub struct Project {
    id: i64,
    name: String,
    repo_url: String,
    /// The text a run of a URL project starts from. Empty for a GitHub project.
    pipeline: String,
    pipeline_sha256: String,
    /// Steps, problem and warnings of `pipeline`, for those who may read it but not call
    /// `validate`. `null` without a text.
    check: Option<crate::checks::Checked>,
    labels: String,
    /// Follows a repository on a forge: its steps come from `.flowgrid.yml`.
    github: bool,
    /// `github`, `bitbucket`, or empty for a project added by URL.
    forge: String,
    /// `none`, `waiting` (registered, nothing delivered yet) or `active`.
    hook: &'static str,
    hook_error: String,
    /// For a Bitbucket project: what is wrong with how runners clone it, for as long as it is.
    clone_warning: &'static str,
    baselined: bool,
    poll_error: String,
    paused: String,
    runs: Vec<RunRow>,
    role: Role,
    /// An admin's switch: whether the AI assistant may be asked about this project's runs.
    ai_allowed: bool,
    /// An admin's switch: whether every new commit gets a security run.
    security_gate: bool,
    /// The steps the project had before it was connected in place, which it no longer runs.
    #[serde(skip_serializing_if = "String::is_empty")]
    former_pipeline: String,
}

pub async fn project(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<ProjectAccess>,
) -> Result<Json<Project>, Fail> {
    let id = access.project_id;
    let reader = Access::of(&user);
    let p = runs::project(&app.store, &reader, id)
        .await?
        .ok_or_else(missing)?;
    let runs = runs::project_runs(&app.store, &reader, id, i64::MAX, 50)
        .await?
        .into_iter()
        .map(|r| RunRow {
            id: r.id,
            number: r.number,
            state: r.state,
            trigger: trigger(&r.kind, &r.ref_name),
            message: r.message,
            gate: r.gate,
            created_at: r.created_at,
            started_at: r.started_at,
            finished_at: r.finished_at,
        })
        .collect();
    Ok(Json(Project {
        ai_allowed: p.ai_allowed,
        security_gate: p.security_gate,
        former_pipeline: p.former_pipeline,
        id,
        name: p.name,
        repo_url: p.repo_url,
        pipeline_sha256: auth::hash_token(&p.pipeline),
        check: (!p.pipeline.is_empty())
            .then(|| crate::checks::check_url(&p.pipeline, app.max_step_timeout)),
        pipeline: p.pipeline,
        labels: p.labels,
        github: !p.forge.is_empty(),
        hook: match (p.registered, p.delivered) {
            (false, _) => "none",
            (true, false) => "waiting",
            (true, true) => "active",
        },
        hook_error: p.hook_error,
        clone_warning: if p.forge == "bitbucket" {
            clone_warning(clone_with(&app).await?)
        } else {
            ""
        },
        baselined: p.baselined,
        poll_error: p.poll_error,
        paused: match p.forge.as_str() {
            "github" => paused_note(&app),
            "bitbucket" => paused("Bitbucket", app.bitbucket.blocked_until()),
            _ => String::new(),
        },
        forge: p.forge,
        runs,
        role: access.role,
    }))
}

/// A page of the project's runs, newest first. The cursor is the id of the last run seen, so
/// runs started meanwhile do not move the next page.
pub async fn runs(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<ProjectAccess>,
    Query(params): Query<page::Params>,
) -> Result<(HeaderMap, Json<Vec<RunRow>>), Fail> {
    let limit = params.limit(Some(50))?.unwrap_or(50);
    let before = params.cursor::<i64>()?.unwrap_or(i64::MAX);
    let take = i64::try_from(limit + 1).unwrap_or(51);
    let mut rows: Vec<(i64, RunRow)> = runs::project_runs(
        &app.store,
        &Access::of(&user),
        access.project_id,
        before,
        take,
    )
    .await?
    .into_iter()
    .map(|r| {
        let run = RunRow {
            id: r.id,
            number: r.number,
            state: r.state,
            trigger: trigger(&r.kind, &r.ref_name),
            message: r.message,
            gate: r.gate,
            created_at: r.created_at,
            started_at: r.started_at,
            finished_at: r.finished_at,
        };
        (r.id, run)
    })
    .collect();
    let mut headers = HeaderMap::new();
    if rows.len() > limit {
        rows.truncate(limit);
        if let Some((last, _)) = rows.last() {
            let path = format!("/api/v1/projects/{}/runs", access.project_id);
            headers = page::next(&path, limit, last);
        }
    }
    let runs = rows.into_iter().map(|(_, run)| run).collect();
    Ok((headers, Json(runs)))
}

pub async fn start_run(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<ProjectAccess>,
) -> Result<Json<Id>, Fail> {
    let id = access.project_id;
    let actor = Actor::user_in(&user, access.role);
    let reader = Access::of(&user);
    // Its own task: a client that hangs up drops this handler, not the run and its entry.
    audit::spawn(async move {
        let (run, _) = queue::create_as(&app, &reader, id, Some(&actor))
            .await?
            .ok_or(Fail::Status(
                StatusCode::CONFLICT,
                "this project builds from a connected repository, or the queue is full",
            ))?;
        Ok(Json(Id { id: run }))
    })
    .await?
}

#[derive(Serialize)]
struct ArtifactView {
    size: i64,
    sha256: String,
    /// Unix seconds, when retention removes it. `null`: it stays until someone deletes it.
    expires_at: Option<i64>,
}

#[derive(Serialize)]
struct StepView {
    idx: i64,
    name: String,
    /// The pipeline's `stage`. `""`: none, as for the checkout.
    stage: String,
    /// The pipeline's `on_failure`: `""`, `continue` or `ignore`.
    on_failure: String,
    /// Why the step's `when` left it out of this run. `""`: it is part of the run.
    skip_reason: String,
    state: String,
    exit_code: Option<i64>,
    /// Text after the offset asked for, plain. The UI renders it as text, never as markup. At
    /// most `logs::STEP_VIEW` bytes, and the share of `logs::RUN_VIEW` that the run's steps get.
    log: String,
    /// Bytes of the log, from the offset asked for, that `log` does not hold because more than
    /// the cap was waiting: the newest part is sent. The whole log is at `.../steps/{idx}/log`.
    skipped: u64,
    /// The paths the step was to keep (`artifacts:`).
    artifacts: Vec<String>,
    /// The stored archive of what was found there, at `.../steps/{idx}/artifact`.
    artifact: Option<ArtifactView>,
}

#[derive(Serialize)]
pub struct Run {
    id: i64,
    number: i64,
    trigger: String,
    commit: String,
    author: String,
    message: String,
    project_id: i64,
    project: String,
    state: String,
    note: String,
    live: bool,
    cancelling: bool,
    steps: Vec<StepView>,
    signature: String,
    offsets: String,
    role: Role,
    /// Whether this caller may ask the AI assistant about the run.
    ai: bool,
    /// `''` for a build, `security` for the server's own check.
    gate: String,
    /// Unix seconds. `started_at` is `null` until a runner takes the run.
    created_at: i64,
    started_at: Option<i64>,
}

/// Changes when anything but log text changes, which tells the open page to reload.
async fn signature(app: &App, access: &Access, run_id: i64) -> Result<(String, bool), Fail> {
    let run = runs::signature(&app.store, access, run_id)
        .await?
        .ok_or_else(missing)?;
    let live = run.state == "queued" || run.state == "running";
    let mut signature = format!("{}{}", run.state, u8::from(run.cancel));
    for step in run.steps {
        signature.push('.');
        signature.push_str(&step);
    }
    Ok((signature, live))
}

#[derive(Deserialize)]
pub struct From {
    /// Where each step's log was read up to, comma separated. Absent: from the start.
    #[serde(default)]
    offsets: String,
}

fn parse_offsets(text: &str) -> Vec<u64> {
    text.split(',')
        .take(crate::pipeline::MAX_STEPS + 1)
        .map(|o| o.parse().unwrap_or(0))
        .collect()
}

pub async fn run(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<RunAccess>,
    Query(from): Query<From>,
) -> Result<Json<Run>, Fail> {
    let id = access.run_id;
    let reader = Access::of(&user);
    let from = parse_offsets(&from.offsets);
    // Read first: a change after this reloads the page rather than being missed.
    let (signature, live) = signature(&app, &reader, id).await?;
    let run = runs::detail(&app.store, &reader, id)
        .await?
        .ok_or_else(missing)?;
    let rows = runs::steps(&app.store, &reader, id).await?;
    let kept = artifacts::of_run(&app.store, &reader, id).await?;
    let mut steps = Vec::new();
    let mut offsets = Vec::new();
    let plan = serde_json::from_str::<crate::pipeline::Pipeline>(&run.job).ok();
    // The steps share what one response may hold of logs.
    let share = (logs::RUN_VIEW / rows.len().max(1)).min(logs::STEP_VIEW);
    for row in rows {
        let at = from.get(steps.len()).copied().unwrap_or(0);
        let piece = logs::read_newest(&app, id, row.idx, at, share).await?;
        offsets.push(piece.end.to_string());
        // Step 0 is the checkout, which is not the pipeline's.
        let planned = plan
            .as_ref()
            .and_then(|p| p.steps.get(usize::try_from(row.idx - 1).ok()?));
        let stage = planned.map(|s| s.stage.clone()).unwrap_or_default();
        let on_failure = planned.map(|s| s.on_failure.clone()).unwrap_or_default();
        // A step left out of the run was to keep nothing.
        let asked = planned.filter(|_| row.skip_reason.is_empty());
        let asked = asked.map(|s| s.artifacts.clone()).unwrap_or_default();
        let artifact = kept
            .iter()
            .find(|a| a.step_index == row.idx)
            .map(|a| ArtifactView {
                size: a.size,
                sha256: a.sha256.clone(),
                expires_at: app.artifacts.expires_at(a.created_at),
            });
        steps.push(StepView {
            artifacts: asked,
            artifact,
            idx: row.idx,
            stage,
            on_failure,
            name: row.name,
            skip_reason: row.skip_reason,
            state: row.state,
            exit_code: row.exit_code,
            log: piece.text,
            skipped: piece.skipped,
        });
    }
    let note = if run.state == "queued" {
        let reason = queue::waiting_reason(&app, run.project_id, &run.pool, &run.labels).await?;
        if run.error.is_empty() {
            format!("Waiting: {reason}.")
        } else {
            format!("Waiting: {}.", run.error)
        }
    } else {
        run.error
    };
    // Asking is for people signed in here: it sends data out, and no token does that.
    let ai = matches!(user.via, Via::Session)
        && access.role >= Role::Operator
        && super::ai::offered(&app, &reader, run.project_id).await?;
    Ok(Json(Run {
        ai,
        gate: run.gate,
        created_at: run.created_at,
        started_at: run.started_at,
        id,
        number: run.number,
        trigger: trigger(&run.kind, &run.ref_name),
        commit: run.sha,
        author: run.author,
        message: run.message,
        project_id: run.project_id,
        project: run.name,
        cancelling: run.cancel && run.state == "running",
        state: run.state,
        note,
        live,
        steps,
        signature,
        offsets: offsets.join(","),
        role: access.role,
    }))
}

#[derive(Deserialize)]
pub struct Since {
    signature: String,
    offsets: String,
}

#[derive(serde::Serialize)]
struct Chunk {
    step: usize,
    text: String,
}

/// Live log text over server-sent events. The event ID carries the offsets, so a
/// reconnecting browser resumes where it was.
pub async fn events(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<RunAccess>,
    Query(since): Query<Since>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Fail> {
    let id = access.run_id;
    let from = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or(&since.offsets);
    let offsets = parse_offsets(from);
    let session = user.session_hash.clone();
    let reader = Access::of(&user);
    // A stream lasts, so there are only so many of them: this one is counted until it ends.
    let room = app
        .limits
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            Fail::Status(
                StatusCode::SERVICE_UNAVAILABLE,
                "too many log streams are open",
            )
        })?;
    let state = (
        app,
        since.signature,
        offsets,
        Vec::<Event>::new(),
        false,
        room,
    );
    // ponytail: each open page polls the files and the database. Fan out from one
    // watcher per run if many people watch.
    let stream = futures_util::stream::unfold(state, move |mut s| {
        let session = session.clone();
        async move {
            loop {
                let (app, sig, offsets, pending, done, _room) = &mut s;
                if let Some(event) = pending.pop() {
                    return Some((Ok(event), s));
                }
                if *done {
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
                // The stream outlives the request that opened it, but not the right to read.
                if !auth::still_reads(app, &session, id).await {
                    return None;
                }
                // State before logs, so that a final reload never skips the last lines.
                let changed = match signature(app, &reader, id).await {
                    Ok((now, _)) => now != *sig,
                    Err(_) => return None,
                };
                if changed {
                    pending.push(Event::default().event("reload").data("-"));
                    *done = true;
                    continue;
                }
                let mut chunks = Vec::new();
                // A fixed amount a tick: a log of megabytes reaches the page over many ticks,
                // and nobody can ask for it all at once.
                let mut budget = logs::STREAM_TICK;
                for (step, offset) in offsets.iter_mut().enumerate() {
                    let limit = budget.min(logs::STREAM_STEP);
                    if limit == 0 {
                        break;
                    }
                    let Ok(piece) = logs::read(app, id, step as i64, *offset, limit).await else {
                        return None;
                    };
                    *offset = piece.end;
                    budget = budget.saturating_sub(piece.text.len());
                    if !piece.text.is_empty() {
                        chunks.push(Chunk {
                            step,
                            text: piece.text,
                        });
                    }
                }
                let at: Vec<String> = offsets.iter().map(u64::to_string).collect();
                for chunk in chunks.into_iter().rev() {
                    if let Ok(event) = Event::default()
                        .event("log")
                        .id(at.join(","))
                        .json_data(chunk)
                    {
                        pending.push(event);
                    }
                }
            }
        }
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// The whole log of one step, as a file. The run page shows the newest part only; this is how
/// to get all of it, with a browser or a token of read scope.
pub async fn step_log(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<RunAccess>,
    Path((_, idx)): Path<(i64, i64)>,
) -> Result<Response, Fail> {
    let id = access.run_id;
    let steps = runs::steps(&app.store, &Access::of(&user), id).await?;
    if !steps.iter().any(|s| s.idx == idx) {
        return Err(missing());
    }
    let file = logs::open(&app, id, idx).await?;
    let body = logs::stream(file);
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"run-{id}-step-{idx}.log\""),
            ),
        ],
        body,
    )
        .into_response())
}

pub async fn cancel(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<RunAccess>,
) -> Result<StatusCode, Fail> {
    let id = access.run_id;
    let actor = Actor::user_in(&user, access.role);
    let reader = Access::of(&user);
    audit::spawn(async move {
        queue::cancel_as(&app, &reader, id, Some(&actor)).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await?
}

#[derive(Serialize)]
pub struct RunnerView {
    id: i64,
    name: String,
    labels: String,
    capacity: i64,
    status: &'static str,
    paused: bool,
    revoked: bool,
    restricted: bool,
    /// Which runs it takes: `build` or `security`.
    pool: String,
    projects: Vec<i64>,
    /// The version of the protocol it speaks.
    protocol: i64,
    /// When the server last heard from it (Unix seconds), 0 for never.
    last_seen: i64,
    /// How many runs it holds now.
    in_use: i64,
}

pub async fn runners(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Vec<RunnerView>>, Fail> {
    let cutoff = now() - app.lease_secs.cast_signed();
    let access = Access::of(&user);
    let rows = fleet::list(&app.store, &access).await?;
    let listed = fleet::project_links(&app.store, &access).await?;
    let runners = rows
        .into_iter()
        .map(|r| RunnerView {
            status: if r.revoked {
                "revoked"
            } else if !u32::try_from(r.protocol).is_ok_and(protocol::supported) {
                "outdated"
            } else if r.last_seen < cutoff {
                "offline"
            } else if r.paused {
                "online, paused"
            } else {
                "online"
            },
            id: r.id,
            name: r.name,
            labels: r.labels,
            capacity: r.capacity,
            paused: r.paused,
            revoked: r.revoked,
            restricted: r.restricted,
            pool: r.pool,
            protocol: r.protocol,
            last_seen: r.last_seen,
            in_use: r.in_use,
            projects: listed
                .iter()
                .filter(|l| l.runner_id == r.id)
                .map(|l| l.project_id)
                .collect(),
        })
        .collect();
    Ok(Json(runners))
}

#[derive(Serialize)]
pub struct Token {
    token: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewToken {
    /// The runner registered with it serves no project until it is given some.
    #[serde(default)]
    restricted: bool,
    /// The runs the runner will take: `build` (the default) or `security`. An admin's choice,
    /// which the runner cannot change: a runner that runs repository code never gets a check.
    #[serde(default)]
    pool: Option<String>,
}

/// Shown once. Only its hash is stored.
pub async fn registration_token(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    form: Option<Json<NewToken>>,
) -> Result<Json<Token>, Fail> {
    let NewToken { restricted, pool } = form.map(|f| f.0).unwrap_or_default();
    let pool = pool.unwrap_or_else(|| "build".into());
    if !matches!(pool.as_str(), "build" | "security") {
        return Err(Fail::Status(
            StatusCode::BAD_REQUEST,
            "pool: build or security",
        ));
    }
    let token = auth::random_token("fgreg")?;
    let hash = auth::hash_token(&token);
    let time = now();
    let expires = time + REGISTRATION_SECS;
    let tx = app.store.begin().await?;
    auth::still_admin(&tx, &user).await?;
    let access = Access::of(&user);
    fleet::create_registration_token(&tx, &access, &hash, time, expires, restricted, &pool).await?;
    // Who made it and for whom, never the token: only its hash is stored, and not here.
    let mut changes = Changes::default();
    changes.text(
        "scope",
        None,
        Some(if restricted { "dedicated" } else { "shared" }),
    );
    changes.text("pool", None, Some(&pool));
    let entry = Entry::new("runner.token_created", Actor::user(&user)).changes(changes);
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    Ok(Json(Token { token }))
}

async fn set_paused(app: &App, user: &Caller, id: i64, paused: bool) -> Result<StatusCode, Fail> {
    let access = Access::of(user);
    let tx = app.store.begin().await?;
    auth::still_admin(&tx, user).await?;
    let (name, was) = names::runner_state(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    if !fleet::set_paused(&tx, &access, id, paused).await? {
        return Err(missing());
    }
    let action = if paused {
        "runner.paused"
    } else {
        "runner.resumed"
    };
    let mut changes = Changes::default();
    changes.bool("paused", Some(was.paused), Some(paused));
    let entry = Entry::new(action, Actor::user(user))
        .target(Subject::runner(id, &name))
        .changes(changes);
    let written = audit::change(&tx, entry).await?;
    tx.commit().await?;
    if written.is_some() {
        let ev = LogEvent::new(action)
            .actor(Actor::user(user))
            .target(Subject::runner(id, &name));
        events::emit(app, ev).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn pause(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    set_paused(&app, &user, id, true).await
}

pub async fn resume(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    set_paused(&app, &user, id, false).await
}

/// The credential stops working with this request, and the runner's runs are lost.
pub async fn revoke(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    auth::still_admin(&tx, &user).await?;
    // A runner that is not there is a 404 here, and the transaction ends with the request:
    // `held_runs` below waits for the one connection, which a live `tx` would hold.
    let (name, was) = names::runner_state(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    if !fleet::revoke(&tx, &access, id).await? {
        return Err(missing());
    }
    let mut changes = Changes::default();
    changes.bool("revoked", Some(was.revoked), Some(true));
    let entry = Entry::new("runner.revoked", Actor::user(&user))
        .target(Subject::runner(id, &name))
        .changes(changes);
    let written = audit::change(&tx, entry).await?;
    tx.commit().await?;
    if written.is_some() {
        let ev = LogEvent::new("runner.revoked")
            .actor(Actor::user(&user))
            .target(Subject::runner(id, &name));
        events::emit(&app, ev).await;
    }
    for run in fleet::held_runs(&app.store, &access, id).await? {
        queue::end(&app, run, "lost", "the runner was revoked").await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    restricted: bool,
    #[serde(default)]
    projects: Vec<i64>,
}

/// Which projects' runs a runner may take.
pub async fn runner_scope(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Scope>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    auth::still_admin(&tx, &user).await?;
    let (name, was) = names::runner_state(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    let old_ids = names::runner_project_ids(&tx, &access, id).await?;
    let old_names = names::project_names(&tx, &access, &old_ids).await?;
    if !fleet::set_scope(&tx, &access, id, form.restricted, &form.projects).await? {
        return Err(bad("projects: each one once, and existing"));
    }
    let new_names = names::project_names(&tx, &access, &form.projects).await?;
    let mut changes = Changes::default();
    changes.bool("dedicated", Some(was.restricted), Some(form.restricted));
    changes.list("projects", Some(&old_names), Some(&new_names));
    let entry = Entry::new("runner.scope_changed", Actor::user(&user))
        .target(Subject::runner(id, &name))
        .changes(changes);
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    // A run it holds for a project it no longer serves is over: nobody stopped responding, an
    // admin took the project away. Its runner is told to stop at its next heartbeat.
    for run in fleet::held_outside_scope(&app.store, &access, id).await? {
        queue::end(
            &app,
            run,
            "cancelled",
            "the runner no longer serves this project",
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use crate::server::access_tests::user;
    use crate::server::tests::{page, test_app};
    use crate::server::{App, fixtures, now, router};
    use axum::http::StatusCode;
    use serde_json::Value;
    use std::time::Duration;
    use tower::ServiceExt;

    async fn get(app: &App, cookie: &str, uri: &str) -> anyhow::Result<Value> {
        let response = router(app.clone()).oneshot(page(uri, cookie)?).await?;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
        Ok(serde_json::from_slice(&body)?)
    }

    #[test]
    fn an_address_is_trimmed_lowercased_and_checked() {
        let ok = |typed: &str| super::email_address(typed);
        assert_eq!(
            ok(" Bob.O'Brien+ci@Sub-1.Example.COM\n").as_deref(),
            Some("bob.o'brien+ci@sub-1.example.com")
        );
        let long = format!("{}@example.com", "a".repeat(64));
        assert_eq!(ok(&long), Some(long.clone()));
        let too_long = format!("a@{}.com", "a".repeat(249));
        assert_eq!(too_long.len(), 255);
        for no in [
            "",
            "bob",
            "bob@",
            "@example.com",
            "bob@localhost",
            "bob@@example.com",
            "a@b@example.com",
            "bo b@example.com",
            "bo\tb@example.com",
            "bob@exa mple.com",
            "bob@example..com",
            "bob@example.com.",
            "bob@ex_ample.com",
            "bob@<example>.com",
            "\u{212A}ev@example.com",
            "bob@\u{212A}ite.example",
            &format!("a{long}"),
            &too_long,
        ] {
            assert_eq!(ok(no), None, "{no:?}");
        }
    }

    #[tokio::test]
    async fn the_project_list_says_the_last_run_and_the_steps_and_never_the_text()
    -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let (_, admin) = user(&app, "admin", true).await?;
        let (_, stranger) = user(&app, "stranger", false).await?;
        let steps = "steps: [{name: a, image: alpine, run: 'echo pipeline-text'}]";
        fixtures::project(&app.db, "a", "https://git.example/a", "", steps).await?;
        fixtures::project(&app.db, "b", "https://git.example/b", "", "steps: []").await?;
        fixtures::github_project(&app.db, "o/r", 5, 6).await?;
        for number in [1, 2] {
            sqlx::query(
                "INSERT INTO runs (number, project_id, state, created_at, job)
                 VALUES (?, 1, 'success', ?, '{}')",
            )
            .bind(number)
            .bind(100 + number)
            .execute(&app.db)
            .await?;
        }
        let list = get(&app, &admin, "/api/v1/projects").await?;
        let row = |name: &str| {
            list.as_array()
                .and_then(|rows| rows.iter().find(|r| r["name"] == name))
                .map(|r| {
                    serde_json::json!([r["last_number"], r["last_at"], r["steps"], r["pipeline"]])
                })
        };
        assert_eq!(row("a"), Some(serde_json::json!([2, 102, 1, null])));
        // Does not parse, and read from the repository.
        for name in ["b", "o/r"] {
            assert_eq!(row(name), Some(serde_json::json!([null, null, null, null])));
        }
        assert!(!list.to_string().contains("pipeline-text"));
        let theirs = get(&app, &stranger, "/api/v1/projects").await?;
        assert_eq!(theirs, serde_json::json!([]));
        // The page's `check` is the text's, and there is none without a text.
        let shown = get(&app, &admin, "/api/v1/projects/1").await?;
        assert_eq!(shown["check"]["steps"][0]["run"], "echo pipeline-text");
        assert_eq!(shown["check"]["problem"], Value::Null);
        let github = get(&app, &admin, "/api/v1/projects/3").await?;
        assert_eq!(github["check"], Value::Null);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn projects_and_runners_read_the_same_as_before_the_schema_was_split()
    -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let (_, admin) = user(&app, "admin", true).await?;
        // By URL: its address, its text and its labels come from three tables.
        let steps = "steps: [{name: a, image: alpine, run: a}]";
        fixtures::project(
            &app.db,
            "by-url",
            "https://git.example/r",
            "linux,gpu",
            steps,
        )
        .await?;
        let shown = get(&app, &admin, "/api/v1/projects/1").await?;
        assert_eq!(shown["repo_url"], "https://git.example/r");
        assert_eq!(shown["labels"], "gpu,linux");
        assert_eq!(shown["pipeline"], steps);
        assert_eq!(shown["forge"], "");
        assert_eq!(shown["github"], false);
        assert_eq!(shown["hook"], "none");
        assert_eq!(shown["baselined"], false);
        assert_eq!(shown["poll_error"], "");
        // On GitHub: the address is derived, the text is the repository's, the rest is its poll
        // and its hook.
        let github = fixtures::github_project(&app.db, "acme/app", 5, 6).await?;
        let uri = format!("/api/v1/projects/{github}");
        let shown = get(&app, &admin, &uri).await?;
        assert_eq!(shown["repo_url"], "https://github.com/acme/app");
        assert_eq!(shown["pipeline"], "");
        assert_eq!(shown["labels"], "");
        assert_eq!(
            (shown["forge"].as_str(), shown["github"].as_bool()),
            (Some("github"), Some(true))
        );
        assert_eq!(shown["hook"], "none");
        sqlx::query(
            "UPDATE project_polls SET baselined = 1, poll_error = 'boom', hook_error = 'nope'
             WHERE project_id = ?",
        )
        .bind(github)
        .execute(&app.db)
        .await?;
        sqlx::query(
            "INSERT INTO project_hooks (project_id, hook_key, hook_secret) VALUES (?, 'k', x'00')",
        )
        .bind(github)
        .execute(&app.db)
        .await?;
        let shown = get(&app, &admin, &uri).await?;
        assert_eq!(
            (
                shown["baselined"].as_bool(),
                shown["poll_error"].as_str(),
                shown["hook_error"].as_str()
            ),
            (Some(true), Some("boom"), Some("nope"))
        );
        // A registration under way is not a hook yet.
        assert_eq!(shown["hook"], "none");
        for (hook_id, delivered, hook) in [("7", 0, "waiting"), ("7", 1, "active")] {
            sqlx::query("UPDATE project_hooks SET forge_hook_id = ?, last_delivery_at = ?")
                .bind(hook_id)
                .bind(delivered)
                .execute(&app.db)
                .await?;
            assert_eq!(get(&app, &admin, &uri).await?["hook"], hook);
        }
        // The list has the same address and labels.
        let list = get(&app, &admin, "/api/v1/projects").await?;
        let row = |name: &str| {
            list.as_array()
                .and_then(|l| l.iter().find(|p| p["name"] == name))
        };
        assert_eq!(
            row("by-url").map(|p| &p["labels"]),
            Some(&Value::from("gpu,linux"))
        );
        assert_eq!(
            row("acme/app").map(|p| &p["repo_url"]),
            Some(&Value::from("https://github.com/acme/app"))
        );
        // A runner: its labels as one sorted text, and the names the UI has always read.
        let runner = fixtures::runner(&app.db, "r", "x86,linux", 2, "h").await?;
        let seen = now();
        sqlx::query("UPDATE runners SET last_seen_at = ? WHERE id = ?")
            .bind(seen)
            .bind(runner)
            .execute(&app.db)
            .await?;
        let runners = get(&app, &admin, "/api/v1/runners").await?;
        let r = &runners[0];
        assert_eq!(r["labels"], "linux,x86");
        assert_eq!(r["protocol"], i64::from(crate::protocol::VERSION));
        assert_eq!(r["last_seen"], seen);
        assert_eq!(r["status"], "online");
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// A running run with `steps` steps (step 0 is the checkout), and the files of their logs.
    async fn run_with_logs(app: &App, steps: i64) -> anyhow::Result<i64> {
        fixtures::project_with_id(&app.db, 1, "p", "https://h/r", "", "").await?;
        sqlx::query(
            "INSERT INTO runs (id, project_id, state, created_at) VALUES (1, 1, 'running', 0)",
        )
        .execute(&app.db)
        .await?;
        for index in 0..steps {
            sqlx::query("INSERT INTO steps (run_id, step_index, name) VALUES (1, ?, 'step')")
                .bind(index)
                .execute(&app.db)
                .await?;
        }
        Ok(1)
    }

    fn log_file(app: &App, step: i64) -> std::path::PathBuf {
        app.data_dir.join(format!("logs/1-{step}.log"))
    }

    /// The reviewer's case: 33 steps of 10 MiB each, which used to be a 2 GiB answer (a NUL
    /// is six bytes of JSON). Sparse files: they cost no disk and read as NULs.
    #[tokio::test]
    async fn a_run_page_over_huge_logs_stays_small() -> anyhow::Result<()> {
        use crate::protocol::LOG_CAP;
        use crate::server::logs;
        let (app, dir) = test_app().await?;
        let (_, viewer) = user(&app, "viewer", true).await?;
        run_with_logs(&app, 33).await?;
        for step in 0..33 {
            std::fs::File::create(log_file(&app, step))?.set_len(LOG_CAP)?;
        }
        let response = router(app.clone())
            .oneshot(page("/api/v1/runs/1", &viewer)?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 64 << 20).await?;
        let json: Value = serde_json::from_slice(&body)?;
        // 2 MiB of log text, six bytes of JSON for each NUL, and the rest of the page.
        let most = logs::RUN_VIEW * 6 + (64 << 10);
        assert!(body.len() <= most, "{} bytes", body.len());
        let steps = json["steps"].as_array().map_or(0, Vec::len);
        assert_eq!(steps, 33);
        for step in json["steps"].as_array().into_iter().flatten() {
            let shown = step["log"].as_str().map_or(0, str::len) as u64;
            assert!(shown <= logs::STEP_VIEW as u64);
            // Everything is accounted for: what is shown and what is said to be left out.
            assert_eq!(shown + step["skipped"].as_u64().unwrap_or(0), LOG_CAP);
        }
        // Where the next read starts: the end of each file, not the end of the cut.
        let at: Vec<String> = (0..33).map(|_| LOG_CAP.to_string()).collect();
        assert_eq!(json["offsets"], at.join(","));
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn a_long_log_shows_its_newest_part_and_says_so() -> anyhow::Result<()> {
        use crate::server::logs;
        let (app, dir) = test_app().await?;
        let (_, viewer) = user(&app, "viewer", true).await?;
        run_with_logs(&app, 2).await?;
        // 40,000 lines with a three-byte character in each, over 1 MiB.
        let text: String = (0..40_000).map(|n| format!("line € {n}\n")).collect();
        std::fs::write(log_file(&app, 1), &text)?;
        std::fs::write(log_file(&app, 0), "short\n")?;
        let json = get(&app, &viewer, "/api/v1/runs/1").await?;
        let (short, long) = (&json["steps"][0], &json["steps"][1]);
        assert_eq!(
            (short["log"].as_str(), short["skipped"].as_u64()),
            (Some("short\n"), Some(0))
        );
        let shown = long["log"].as_str().unwrap_or_default();
        assert!(shown.len() <= logs::STEP_VIEW && shown.len() > logs::STEP_VIEW - 64);
        // The newest lines, from a whole character and a whole line or at least a whole character.
        assert!(shown.ends_with("line € 39999\n"));
        assert!(!shown.contains('\u{FFFD}'));
        let left_out = long["skipped"].as_u64().unwrap_or(0);
        assert_eq!(left_out + shown.len() as u64, text.len() as u64);
        assert_eq!(json["offsets"], format!("6,{}", text.len()));
        // Asking again from the end finds nothing new, and nothing is left out.
        let again = get(
            &app,
            &viewer,
            &format!("/api/v1/runs/1?offsets=6,{}", text.len()),
        )
        .await?;
        assert_eq!(
            (
                again["steps"][1]["log"].as_str(),
                again["steps"][1]["skipped"].as_u64()
            ),
            (Some(""), Some(0))
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn the_whole_log_of_a_step_is_a_download() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let (_, viewer) = user(&app, "viewer", true).await?;
        let (_, stranger) = user(&app, "stranger", false).await?;
        run_with_logs(&app, 2).await?;
        let text: String = (0..60_000).map(|n| format!("line {n}\n")).collect();
        std::fs::write(log_file(&app, 1), &text)?;
        let uri = "/api/v1/runs/1/steps/1/log";
        let response = router(app.clone()).oneshot(page(uri, &viewer)?).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers().clone();
        assert_eq!(headers["content-type"], "text/plain; charset=utf-8");
        assert!(
            headers["content-disposition"]
                .to_str()?
                .starts_with("attachment;")
        );
        let body = axum::body::to_bytes(response.into_body(), 64 << 20).await?;
        assert_eq!(body.as_ref(), text.as_bytes());
        // A step that has written nothing is an empty file; one that does not exist is not found;
        // a user who may not see the project is told the run does not exist.
        let empty = router(app.clone())
            .oneshot(page("/api/v1/runs/1/steps/0/log", &viewer)?)
            .await?;
        assert_eq!(empty.status(), StatusCode::OK);
        for (uri, who) in [
            ("/api/v1/runs/1/steps/9/log", &viewer),
            (uri, &stranger),
            ("/api/v1/runs/2/steps/1/log", &viewer),
        ] {
            let code = router(app.clone()).oneshot(page(uri, who)?).await?.status();
            assert_eq!(code, StatusCode::NOT_FOUND, "{uri}");
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// The live stream sends a fixed amount a tick, from where the page left off, and loses
    /// nothing: the next ticks carry the rest.
    #[tokio::test]
    async fn the_live_stream_sends_a_log_in_pieces() -> anyhow::Result<()> {
        use crate::server::logs;
        use futures_util::StreamExt;
        let (app, dir) = test_app().await?;
        let (_, viewer) = user(&app, "viewer", true).await?;
        run_with_logs(&app, 1).await?;
        let text: String = (0..30_000).map(|n| format!("line {n}\n")).collect();
        std::fs::write(log_file(&app, 0), &text)?;
        let uri = "/api/v1/runs/1/events?signature=running0.queued&offsets=0";
        let response = router(app.clone()).oneshot(page(uri, &viewer)?).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = response.into_body().into_data_stream();
        let mut got = String::new();
        let mut events = 0;
        while got.len() < text.len() {
            let frame = tokio::time::timeout(Duration::from_secs(10), stream.next())
                .await?
                .ok_or_else(|| anyhow::anyhow!("the stream ended"))??;
            let frame = String::from_utf8_lossy(&frame).into_owned();
            for line in frame.lines().filter_map(|l| l.strip_prefix("data: ")) {
                let Ok(chunk) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                let piece = chunk["text"].as_str().unwrap_or_default();
                assert!(
                    piece.len() <= logs::STREAM_STEP,
                    "{} bytes in one event",
                    piece.len()
                );
                got.push_str(piece);
                events += 1;
            }
        }
        assert!(events >= text.len() / logs::STREAM_STEP);
        assert_eq!(got, text);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// The request that used to freeze the server for 30 s and then answer 500: the transaction
    /// of `revoke` was alive while `held_runs` waited for the one connection. A guard of 5 s
    /// makes a regression fail at once instead of at the pool's own 30 s.
    #[tokio::test]
    async fn revoking_a_runner_that_does_not_exist_is_a_404_and_does_not_stall()
    -> anyhow::Result<()> {
        use crate::server::tests::form;
        let (app, dir) = test_app().await?;
        let (_, admin) = user(&app, "admin", true).await?;
        let post = |uri: &str| form(uri, &admin, "");
        for uri in [
            "/api/v1/runners/999/revoke",
            "/api/v1/runners/999/pause",
            "/api/v1/runners/999/resume",
        ] {
            let answered = tokio::time::timeout(
                Duration::from_secs(5),
                router(app.clone()).oneshot(post(uri)?),
            )
            .await
            .map_err(|_| anyhow::anyhow!("{uri} did not answer in 5 s: a transaction is held"))??;
            assert_eq!(answered.status(), StatusCode::NOT_FOUND, "{uri}");
        }
        // The server is not stuck: the next request on the one connection is answered.
        let runner = fixtures::runner(&app.db, "r", "", 1, "h").await?;
        let revoked = router(app.clone())
            .oneshot(post(&format!("/api/v1/runners/{runner}/revoke"))?)
            .await?;
        assert_eq!(revoked.status(), StatusCode::NO_CONTENT);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// Taking a project away from a runner that is building it: the run ends as cancelled, for
    /// the reason it has, and not, a minute later, as lost because "the runner stopped
    /// responding". Its other runs go on.
    #[tokio::test]
    async fn narrowing_a_runner_ends_the_runs_it_no_longer_serves_as_cancelled()
    -> anyhow::Result<()> {
        use crate::server::{queue, tests::form};
        let (app, dir) = test_app().await?;
        let (_, admin) = user(&app, "admin", true).await?;
        let steps = "steps: [{name: a, image: alpine, run: a}]";
        for (id, name) in [(1, "one"), (2, "two")] {
            fixtures::project_with_id(&app.db, id, name, "https://h/r", "", steps).await?;
        }
        let runner = fixtures::runner(&app.db, "r", "", 2, "h").await?;
        let first = queue::create(&app, 1).await?.map(|r| r.0);
        let second = queue::create(&app, 2).await?.map(|r| r.0);
        for _ in 0..2 {
            queue::claim(&app, runner).await?;
        }
        let state = |run: Option<i64>| {
            let db = app.db.clone();
            async move {
                sqlx::query_as::<_, (String, String)>("SELECT state, error FROM runs WHERE id = ?")
                    .bind(run)
                    .fetch_one(&db)
                    .await
            }
        };
        assert_eq!(state(first).await?.0, "running");
        assert_eq!(state(second).await?.0, "running");
        let body = serde_json::json!({"restricted": true, "projects": [2]}).to_string();
        let uri = format!("/api/v1/runners/{runner}/projects");
        let answered = router(app.clone())
            .oneshot(form(&uri, &admin, body)?)
            .await?;
        assert_eq!(answered.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            state(first).await?,
            (
                "cancelled".to_owned(),
                "the runner no longer serves this project".to_owned()
            )
        );
        assert_eq!(state(second).await?.0, "running");
        // Every project again: nothing more is taken away.
        let body = serde_json::json!({"restricted": false, "projects": []}).to_string();
        router(app.clone())
            .oneshot(form(&uri, &admin, body)?)
            .await?;
        assert_eq!(state(second).await?.0, "running");
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
