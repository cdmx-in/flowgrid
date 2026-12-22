//! The JSON API the web UI calls. Only what the UI needs.

use super::auth::{self, Caller, ProjectAccess, Role, RunAccess};
use super::{App, Fail, audit, logs, now, queue};
use crate::pipeline::valid_image;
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

fn missing() -> Fail {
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
    user: Option<Caller>,
}

pub fn password_ok(password: &str) -> Result<(), Fail> {
    if (12..=256).contains(&password.len()) {
        Ok(())
    } else {
        Err(bad("Password: 12 to 256 characters."))
    }
}

/// The client's address, as the connection shows it.
pub fn address(peer: Option<Extension<ConnectInfo<SocketAddr>>>) -> String {
    peer.map_or_else(|| "unknown".to_owned(), |p| p.0.0.ip().to_string())
}

pub fn too_many(wait: i64) -> Response {
    let error = serde_json::json!({ "error": "Too many attempts. Try again later." });
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, wait.to_string())],
        Json(error),
    )
        .into_response()
}

/// Public: the UI asks this to choose between setup, login and the app.
pub async fn session(State(app): State<App>, headers: HeaderMap) -> Result<Json<Session>, Fail> {
    let user = auth::caller(&app, &headers).await?;
    Ok(Json(Session {
        authenticated: user.is_some(),
        needs_setup: !auth::has_users(&app.db).await?,
        user,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    token: String,
    username: String,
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
    if form.username.is_empty() || form.username.len() > 64 {
        return refuse(StatusCode::BAD_REQUEST, "Username: 1 to 64 characters.");
    }
    password_ok(&form.password)?;
    let hash = auth::hash_password(&app, form.password).await?;
    let mut tx = app.db.begin().await?;
    let made = sqlx::query!(
        r#"INSERT INTO users (username, password_hash, is_admin)
           SELECT ?, ?, 1 WHERE NOT EXISTS (SELECT 1 FROM users) RETURNING id AS "id!""#,
        form.username,
        hash
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(made) = made else {
        return refuse(StatusCode::FORBIDDEN, "An admin already exists.");
    };
    audit::record(&mut tx, None, "setup", audit::user(made.id), "").await?;
    tx.commit().await?;
    if let Ok(mut token) = app.setup_token.lock() {
        *token = None;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    username: String,
    password: String,
}

pub async fn login(
    State(app): State<App>,
    headers: HeaderMap,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(form): Json<Login>,
) -> Result<Response, Fail> {
    let address = address(peer);
    if let Err(wait) = app.limiter.attempt(&form.username, &address, now()) {
        tracing::warn!(address, "too many logins");
        return Ok(too_many(wait));
    }
    let name = form.username.clone();
    if form.password.len() <= 256
        && let Some((id, cookie)) = auth::login(&app, &name, form.password).await?
    {
        app.limiter.forgive(&name, &address);
        auth::end_session(&app, &headers).await?;
        let mut db = app.db.acquire().await?;
        audit::record(&mut db, Some((id, &name)), "login", audit::user(id), "").await?;
        return Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response());
    }
    // Only a name that exists is kept: people type passwords into the username field.
    let known = sqlx::query!(r#"SELECT id AS "id!" FROM users WHERE username = ?"#, name)
        .fetch_optional(&app.db)
        .await?;
    if let Some(user) = known {
        let mut db = app.db.acquire().await?;
        audit::record(&mut db, None, "login_failed", audit::user(user.id), "").await?;
    }
    Err(Fail::Status(
        StatusCode::UNAUTHORIZED,
        "Wrong username or password.",
    ))
}

pub async fn logout(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Response, Fail> {
    sqlx::query!(
        "DELETE FROM sessions WHERE token_hash = ?",
        user.session_hash
    )
    .execute(&app.db)
    .await?;
    let cookie = auth::cookie("", 0);
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

#[derive(Serialize)]
pub struct ProjectRow {
    id: i64,
    name: String,
    repo_url: String,
    /// State of the newest run, if there is one.
    last_state: Option<String>,
    role: String,
}

/// The projects the caller may see: all of them for an admin, else those with a membership.
pub async fn projects(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Vec<ProjectRow>>, Fail> {
    let projects = sqlx::query_as!(
        ProjectRow,
        r#"SELECT p.id AS "id!", p.name, p.repo_url,
                  (SELECT state FROM runs r WHERE r.project_id = p.id ORDER BY id DESC LIMIT 1)
                    AS "last_state?: String",
                  CASE WHEN ?1 THEN 'admin' ELSE m.role END AS "role!: String"
           FROM projects p
             LEFT JOIN members m ON m.project_id = p.id AND m.user_id = ?2
           WHERE ?1 OR m.role IS NOT NULL ORDER BY p.name"#,
        user.admin,
        user.id
    )
    .fetch_all(&app.db)
    .await?;
    Ok(Json(projects))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    name: String,
    repo_url: String,
    image: String,
    step1: String,
    step2: String,
    #[serde(default)]
    labels: String,
}

/// Only `https` URLs without credentials. No plain `http:`, no `file:`, no `ssh:`, nothing git would read as an option.
fn valid_repo_url(url: &str) -> bool {
    let rest = url.strip_prefix("https://");
    url.len() <= 512
        && url.bytes().all(|b| b.is_ascii_graphic())
        && rest.is_some_and(|r| {
            let host = r.split('/').next().unwrap_or("");
            !host.is_empty() && !host.contains('@') && !host.starts_with('-')
        })
}

pub async fn add_project(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<NewProject>,
) -> Result<Json<Id>, Fail> {
    if form.name.trim().is_empty() || form.name.len() > 64 {
        return Err(bad("name: 1 to 64 characters"));
    }
    if !valid_repo_url(&form.repo_url) {
        return Err(bad("repository: an https URL without credentials"));
    }
    if !valid_image(&form.image) {
        return Err(bad("image: not a valid image reference"));
    }
    for script in [&form.step1, &form.step2] {
        if script.trim().is_empty() || script.len() > 16 * 1024 || script.contains('\0') {
            return Err(bad("steps: 1 byte to 16 KiB each"));
        }
    }
    let labels = protocol::labels(&[form.labels])
        .ok_or_else(|| bad("labels: at most 16, of a-z 0-9 - _ ."))?
        .join(",");
    // A shell does not accept CRLF line ends.
    let step1 = form.step1.replace("\r\n", "\n");
    let step2 = form.step2.replace("\r\n", "\n");
    let mut tx = app.db.begin().await?;
    let row = sqlx::query!(
        r#"INSERT INTO projects (name, repo_url, image, step1, step2, labels)
           VALUES (?, ?, ?, ?, ?, ?) RETURNING id AS "id!""#,
        form.name,
        form.repo_url,
        form.image,
        step1,
        step2,
        labels
    )
    .fetch_one(&mut *tx)
    .await?;
    let target = audit::project(row.id);
    audit::record(&mut tx, audit::by(&user), "project_added", target, "").await?;
    tx.commit().await?;
    Ok(Json(Id { id: row.id }))
}

#[derive(Serialize)]
struct RunRow {
    id: i64,
    number: i64,
    state: String,
    trigger: String,
    message: String,
}

/// What started a run, in words.
fn trigger(kind: &str, ref_name: &str) -> String {
    match kind {
        "branch" => format!("push to branch {ref_name}"),
        "tag" => format!("tag {ref_name}"),
        "pr" => format!("pull request #{ref_name}"),
        _ => "started by hand".to_owned(),
    }
}

/// "Polling is paused", while a rate limit holds.
pub fn paused_note(app: &App) -> String {
    app.github.blocked_until().map_or_else(String::new, |until| {
        format!(
            "GitHub rate limit: polling and commit statuses are paused for {} more seconds. Nothing is lost.",
            (until - now()).max(0)
        )
    })
}

#[derive(Serialize)]
pub struct Project {
    id: i64,
    name: String,
    repo_url: String,
    image: String,
    step1: String,
    step2: String,
    labels: String,
    github: bool,
    baselined: bool,
    poll_error: String,
    paused: String,
    runs: Vec<RunRow>,
    role: Role,
}

pub async fn project(
    State(app): State<App>,
    Extension(access): Extension<ProjectAccess>,
) -> Result<Json<Project>, Fail> {
    let id = access.project_id;
    let p = sqlx::query!(
        r#"SELECT name, repo_url, image, step1, step2, labels, poll_error,
                  github_repo_id IS NOT NULL AS "github!: bool", baselined AS "baselined!: bool"
           FROM projects WHERE id = ?"#,
        id
    )
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(missing)?;
    let runs = sqlx::query!(
        r#"SELECT id AS "id!", number, state, kind, ref_name, message
           FROM runs WHERE project_id = ? ORDER BY id DESC LIMIT 50"#,
        id
    )
    .fetch_all(&app.db)
    .await?
    .into_iter()
    .map(|r| RunRow {
        id: r.id,
        number: r.number,
        state: r.state,
        trigger: trigger(&r.kind, &r.ref_name),
        message: r.message,
    })
    .collect();
    Ok(Json(Project {
        id,
        name: p.name,
        repo_url: p.repo_url,
        image: p.image,
        step1: p.step1,
        step2: p.step2,
        labels: p.labels,
        github: p.github,
        baselined: p.baselined,
        poll_error: p.poll_error,
        paused: if p.github {
            paused_note(&app)
        } else {
            String::new()
        },
        runs,
        role: access.role,
    }))
}

pub async fn start_run(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<ProjectAccess>,
) -> Result<Json<Id>, Fail> {
    let id = access.project_id;
    // Its own task: a client that hangs up drops this handler, not the pair of writes.
    tokio::spawn(async move {
        let run = queue::create(&app, id).await?.ok_or(Fail::Status(
            StatusCode::CONFLICT,
            "this project builds from GitHub, or the queue is full",
        ))?;
        let mut db = app.db.acquire().await?;
        let detail = format!("run {run}");
        audit::record(
            &mut db,
            audit::by(&user),
            "run_started",
            audit::project(id),
            &detail,
        )
        .await?;
        Ok(Json(Id { id: run }))
    })
    .await?
}

#[derive(Serialize)]
struct StepView {
    idx: i64,
    name: String,
    state: String,
    exit_code: Option<i64>,
    /// Text after the offset asked for, plain. The UI renders it as text, never as markup.
    log: String,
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
}

/// Changes when anything but log text changes, which tells the open page to reload.
async fn signature(app: &App, run_id: i64) -> Result<(String, bool), Fail> {
    let run = sqlx::query!(
        r#"SELECT state, cancel_requested AS "cancel!: bool" FROM runs WHERE id = ?"#,
        run_id
    )
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(missing)?;
    let steps = sqlx::query!(
        "SELECT state FROM steps WHERE run_id = ? ORDER BY idx",
        run_id
    )
    .fetch_all(&app.db)
    .await?;
    let live = run.state == "queued" || run.state == "running";
    let mut signature = format!("{}{}", run.state, u8::from(run.cancel));
    for step in steps {
        signature.push('.');
        signature.push_str(&step.state);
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
    Extension(access): Extension<RunAccess>,
    Query(from): Query<From>,
) -> Result<Json<Run>, Fail> {
    let id = access.run_id;
    let from = parse_offsets(&from.offsets);
    // Read first: a change after this reloads the page rather than being missed.
    let (signature, live) = signature(&app, id).await?;
    let run = sqlx::query!(
        r#"SELECT r.state, r.error, r.cancel_requested AS "cancel!: bool", r.number, r.kind,
                  r.ref_name, r.sha, r.author, r.message,
                  p.id AS "project_id!", p.name, p.labels
           FROM runs r JOIN projects p ON p.id = r.project_id WHERE r.id = ?"#,
        id
    )
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(missing)?;
    let rows = sqlx::query!(
        "SELECT idx, name, state, exit_code FROM steps WHERE run_id = ? ORDER BY idx",
        id
    )
    .fetch_all(&app.db)
    .await?;
    let mut steps = Vec::new();
    let mut offsets = Vec::new();
    for row in rows {
        let at = from.get(steps.len()).copied().unwrap_or(0);
        let (log, end) = logs::read(&app, id, row.idx, at).await?;
        offsets.push(end.to_string());
        steps.push(StepView {
            idx: row.idx,
            name: row.name,
            state: row.state,
            exit_code: row.exit_code,
            log,
        });
    }
    let note = if run.state == "queued" {
        let reason = queue::waiting_reason(&app, run.project_id, &run.labels).await?;
        if run.error.is_empty() {
            format!("Waiting: {reason}.")
        } else {
            format!("Waiting: {}.", run.error)
        }
    } else {
        run.error
    };
    Ok(Json(Run {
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
    let session = user.session_hash;
    let state = (app, since.signature, offsets, Vec::<Event>::new(), false);
    // ponytail: each open page polls the files and the database. Fan out from one
    // watcher per run if many people watch.
    let stream = futures_util::stream::unfold(state, move |mut s| {
        let session = session.clone();
        async move {
            loop {
                let (app, sig, offsets, pending, done) = &mut s;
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
                let changed = match signature(app, id).await {
                    Ok((now, _)) => now != *sig,
                    Err(_) => return None,
                };
                if changed {
                    pending.push(Event::default().event("reload").data("-"));
                    *done = true;
                    continue;
                }
                let mut chunks = Vec::new();
                for (step, offset) in offsets.iter_mut().enumerate() {
                    let Ok((text, end)) = logs::read(app, id, step as i64, *offset).await else {
                        return None;
                    };
                    *offset = end;
                    if !text.is_empty() {
                        chunks.push(Chunk { step, text });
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

pub async fn cancel(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<RunAccess>,
) -> Result<StatusCode, Fail> {
    let id = access.run_id;
    tokio::spawn(async move {
        queue::cancel(&app, id).await?;
        let project = sqlx::query!("SELECT project_id FROM runs WHERE id = ?", id)
            .fetch_one(&app.db)
            .await?
            .project_id;
        let mut db = app.db.acquire().await?;
        let detail = format!("run {id}");
        audit::record(
            &mut db,
            audit::by(&user),
            "run_cancelled",
            audit::project(project),
            &detail,
        )
        .await?;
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
    projects: Vec<i64>,
}

pub async fn runners(State(app): State<App>) -> Result<Json<Vec<RunnerView>>, Fail> {
    let cutoff = now() - app.lease_secs.cast_signed();
    let rows = sqlx::query!(
        r#"SELECT id AS "id!", name, labels, capacity, paused AS "paused!: bool",
                  revoked AS "revoked!: bool", protocol, last_seen,
                  restricted AS "restricted!: bool"
           FROM runners ORDER BY id"#
    )
    .fetch_all(&app.db)
    .await?;
    let listed = sqlx::query!(
        r#"SELECT runner_id AS "runner_id!", project_id AS "project_id!" FROM runner_projects"#
    )
    .fetch_all(&app.db)
    .await?;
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
}

/// Shown once. Only its hash is stored.
pub async fn registration_token(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    form: Option<Json<NewToken>>,
) -> Result<Json<Token>, Fail> {
    let restricted = form.unwrap_or_default().restricted;
    let token = auth::random_token("mgreg")?;
    let hash = auth::hash_token(&token);
    let time = now();
    let expires = time + REGISTRATION_SECS;
    let mut tx = app.db.begin().await?;
    sqlx::query!("DELETE FROM registration_tokens WHERE expires_at < ?", time)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "INSERT INTO registration_tokens (token_hash, expires_at, restricted) VALUES (?, ?, ?)",
        hash,
        expires,
        restricted
    )
    .execute(&mut *tx)
    .await?;
    let detail = if restricted { "dedicated" } else { "shared" };
    let target = audit::Target::default();
    audit::record(
        &mut tx,
        audit::by(&user),
        "runner_token_created",
        target,
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Token { token }))
}

async fn set_paused(app: &App, user: &Caller, id: i64, paused: bool) -> Result<StatusCode, Fail> {
    let mut tx = app.db.begin().await?;
    let done = sqlx::query!("UPDATE runners SET paused = ? WHERE id = ?", paused, id)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() > 0 {
        let action = if paused {
            "runner_paused"
        } else {
            "runner_resumed"
        };
        audit::record(&mut tx, audit::by(user), action, audit::runner(id), "").await?;
    }
    tx.commit().await?;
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
    let mut tx = app.db.begin().await?;
    let done = sqlx::query!("UPDATE runners SET revoked = 1 WHERE id = ?", id)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() > 0 {
        let target = audit::runner(id);
        audit::record(&mut tx, audit::by(&user), "runner_revoked", target, "").await?;
    }
    tx.commit().await?;
    let held = sqlx::query!(
        r#"SELECT id AS "id!" FROM runs WHERE runner_id = ? AND state = 'running'"#,
        id
    )
    .fetch_all(&app.db)
    .await?;
    for run in held {
        queue::end(&app, run.id, "lost", "the runner was revoked").await?;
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
    let mut tx = app.db.begin().await?;
    let done = sqlx::query!(
        "UPDATE runners SET restricted = ? WHERE id = ?",
        form.restricted,
        id
    )
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(missing());
    }
    sqlx::query!("DELETE FROM runner_projects WHERE runner_id = ?", id)
        .execute(&mut *tx)
        .await?;
    for project in &form.projects {
        let added = sqlx::query!(
            "INSERT OR IGNORE INTO runner_projects (runner_id, project_id)
             SELECT ?, id FROM projects WHERE id = ?",
            id,
            project
        )
        .execute(&mut *tx)
        .await?;
        if added.rows_affected() == 0 {
            return Err(bad("projects: each one once, and existing"));
        }
    }
    let detail = if form.restricted {
        format!("projects {:?}", form.projects)
    } else {
        "shared".to_owned()
    };
    let target = audit::runner(id);
    audit::record(
        &mut tx,
        audit::by(&user),
        "runner_scope_set",
        target,
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_urls_and_images() {
        assert!(valid_repo_url("https://github.com/octocat/Hello-World"));
        for url in [
            "http://github.com/octocat/Hello-World",
            "file:///etc",
            "ssh://git@host/x",
            "https://user:pw@host/x",
            "https://-oProxyCommand=x/y",
            "--upload-pack=x",
            "https://host/a b",
            "https://",
        ] {
            assert!(!valid_repo_url(url), "{url}");
        }
        assert!(valid_image("docker.io/library/alpine@sha256:abc"));
        assert!(!valid_image("-v /:/host"));
    }
}
