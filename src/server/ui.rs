//! HTML pages. Templates escape everything by default, and no template turns that off.

use super::auth::{self, Admin};
use super::{App, Fail, logs, now, queue};
use crate::pipeline::valid_image;
use crate::protocol;
use askama::Template;
use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Redirect, Response};
use futures_util::Stream;
use serde::Deserialize;
use std::convert::Infallible;
use std::time::Duration;

const REGISTRATION_SECS: i64 = 60 * 60;

pub fn page(template: &impl Template) -> Result<Html<String>, Fail> {
    Ok(Html(template.render()?))
}

pub fn bad(message: &'static str) -> Fail {
    Fail::Status(StatusCode::BAD_REQUEST, message)
}

fn missing() -> Fail {
    Fail::Status(StatusCode::NOT_FOUND, "not found")
}

pub async fn css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css")],
        include_str!("../../static/app.css"),
    )
}

pub async fn js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript")],
        include_str!("../../static/app.js"),
    )
}

#[derive(Template)]
#[template(path = "setup.html")]
struct SetupPage {
    error: &'static str,
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    error: &'static str,
}

pub async fn setup_page(State(app): State<App>) -> Result<Response, Fail> {
    if auth::has_users(&app.db).await? {
        return Ok(Redirect::to("/login").into_response());
    }
    Ok(page(&SetupPage { error: "" })?.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setup {
    token: String,
    username: String,
    password: String,
}

pub async fn setup(State(app): State<App>, Form(form): Form<Setup>) -> Result<Response, Fail> {
    let given = auth::hash_token(form.token.trim());
    let expected = app.setup_token.lock().ok().and_then(|t| t.clone());
    let refuse = |code, error| -> Result<Response, Fail> {
        Ok((code, page(&SetupPage { error })?).into_response())
    };
    // Comparing hashes, so timing says nothing about the token.
    if expected != Some(given) {
        return refuse(StatusCode::FORBIDDEN, "Wrong or used setup token.");
    }
    if form.username.is_empty() || form.username.len() > 64 {
        return refuse(StatusCode::BAD_REQUEST, "Username: 1 to 64 characters.");
    }
    if !(12..=256).contains(&form.password.len()) {
        return refuse(StatusCode::BAD_REQUEST, "Password: 12 to 256 characters.");
    }
    let hash = auth::hash_password(&app, form.password).await?;
    let made = sqlx::query!(
        "INSERT INTO users (username, password_hash)
         SELECT ?, ? WHERE NOT EXISTS (SELECT 1 FROM users)",
        form.username,
        hash
    )
    .execute(&app.db)
    .await?;
    if made.rows_affected() == 0 {
        return refuse(StatusCode::FORBIDDEN, "An admin already exists.");
    }
    if let Ok(mut token) = app.setup_token.lock() {
        *token = None;
    }
    tracing::info!("admin created");
    Ok(Redirect::to("/login").into_response())
}

pub async fn login_page() -> Result<Html<String>, Fail> {
    page(&LoginPage { error: "" })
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
    Form(form): Form<Login>,
) -> Result<Response, Fail> {
    // ponytail: no rate limit beyond the hashing semaphore. Per account and address in Phase 3.
    if form.password.len() <= 256
        && let Some(cookie) = auth::login(&app, &form.username, form.password).await?
    {
        auth::end_session(&app, &headers).await?;
        return Ok(([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response());
    }
    let error = "Wrong username or password.";
    Ok((StatusCode::UNAUTHORIZED, page(&LoginPage { error })?).into_response())
}

pub async fn logout(admin: Admin, State(app): State<App>) -> Result<Response, Fail> {
    sqlx::query!(
        "DELETE FROM sessions WHERE token_hash = ?",
        admin.session_hash
    )
    .execute(&app.db)
    .await?;
    let cookie = auth::cookie("", 0);
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to("/login")).into_response())
}

struct ProjectRow {
    id: i64,
    name: String,
    repo_url: String,
}

#[derive(Template)]
#[template(path = "projects.html")]
struct ProjectsPage {
    projects: Vec<ProjectRow>,
}

pub async fn projects(_: Admin, State(app): State<App>) -> Result<Html<String>, Fail> {
    let projects = sqlx::query_as!(
        ProjectRow,
        r#"SELECT id AS "id!", name, repo_url FROM projects ORDER BY name"#
    )
    .fetch_all(&app.db)
    .await?;
    page(&ProjectsPage { projects })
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
    _: Admin,
    State(app): State<App>,
    Form(form): Form<NewProject>,
) -> Result<Redirect, Fail> {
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
    // A form sends CRLF line ends, which a shell does not accept.
    let step1 = form.step1.replace("\r\n", "\n");
    let step2 = form.step2.replace("\r\n", "\n");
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
    .fetch_one(&app.db)
    .await?;
    Ok(Redirect::to(&format!("/projects/{}", row.id)))
}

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

#[derive(Template)]
#[template(path = "project.html")]
struct ProjectPage {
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
}

pub async fn project(
    _: Admin,
    State(app): State<App>,
    Path(id): Path<i64>,
) -> Result<Html<String>, Fail> {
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
    page(&ProjectPage {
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
    })
}

pub async fn start_run(
    _: Admin,
    State(app): State<App>,
    Path(id): Path<i64>,
) -> Result<Redirect, Fail> {
    let run = queue::create(&app, id).await?.ok_or(Fail::Status(
        StatusCode::CONFLICT,
        "no such project, or the queue is full",
    ))?;
    Ok(Redirect::to(&format!("/runs/{run}")))
}

struct StepView {
    idx: i64,
    name: String,
    state: String,
    exit_code: Option<i64>,
    log: String,
}

#[derive(Template)]
#[template(path = "run.html")]
struct RunPage {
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

pub async fn run(
    _: Admin,
    State(app): State<App>,
    Path(id): Path<i64>,
) -> Result<Html<String>, Fail> {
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
        let (log, end) = logs::read(&app, id, row.idx, 0).await?;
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
        let reason = queue::waiting_reason(&app, &run.labels).await?;
        if run.error.is_empty() {
            format!("Waiting: {reason}.")
        } else {
            format!("Waiting: {}.", run.error)
        }
    } else {
        run.error
    };
    page(&RunPage {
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
    })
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
    admin: Admin,
    State(app): State<App>,
    Path(id): Path<i64>,
    Query(since): Query<Since>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Fail> {
    signature(&app, id).await?;
    let from = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or(&since.offsets);
    let offsets: Vec<u64> = from
        .split(',')
        .take(crate::pipeline::MAX_STEPS + 1)
        .map(|o| o.parse().unwrap_or(0))
        .collect();
    let session = admin.session_hash;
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
                // The stream outlives the request that opened it, but not the session.
                if !auth::session_valid(app, &session).await.unwrap_or(false) {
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
    _: Admin,
    State(app): State<App>,
    Path(id): Path<i64>,
) -> Result<Redirect, Fail> {
    queue::cancel(&app, id).await?;
    Ok(Redirect::to(&format!("/runs/{id}")))
}

struct RunnerView {
    id: i64,
    name: String,
    labels: String,
    capacity: i64,
    status: &'static str,
    paused: bool,
    revoked: bool,
}

#[derive(Template)]
#[template(path = "runners.html")]
struct RunnersPage {
    runners: Vec<RunnerView>,
    token: String,
}

async fn runners_page(app: &App, token: String) -> Result<Html<String>, Fail> {
    let cutoff = now() - app.lease_secs.cast_signed();
    let rows = sqlx::query!(
        r#"SELECT id AS "id!", name, labels, capacity, paused AS "paused!: bool",
                  revoked AS "revoked!: bool", protocol, last_seen
           FROM runners ORDER BY id"#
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
        })
        .collect();
    page(&RunnersPage { runners, token })
}

pub async fn runners(_: Admin, State(app): State<App>) -> Result<Html<String>, Fail> {
    runners_page(&app, String::new()).await
}

/// Shown once. Only its hash is stored.
pub async fn registration_token(_: Admin, State(app): State<App>) -> Result<Html<String>, Fail> {
    let token = auth::random_token("mgreg")?;
    let hash = auth::hash_token(&token);
    let time = now();
    let expires = time + REGISTRATION_SECS;
    sqlx::query!("DELETE FROM registration_tokens WHERE expires_at < ?", time)
        .execute(&app.db)
        .await?;
    sqlx::query!(
        "INSERT INTO registration_tokens (token_hash, expires_at) VALUES (?, ?)",
        hash,
        expires
    )
    .execute(&app.db)
    .await?;
    runners_page(&app, token).await
}

async fn set_paused(app: &App, id: i64, paused: bool) -> Result<Redirect, Fail> {
    sqlx::query!("UPDATE runners SET paused = ? WHERE id = ?", paused, id)
        .execute(&app.db)
        .await?;
    Ok(Redirect::to("/runners"))
}

pub async fn pause(
    _: Admin,
    State(app): State<App>,
    Path(id): Path<i64>,
) -> Result<Redirect, Fail> {
    set_paused(&app, id, true).await
}

pub async fn resume(
    _: Admin,
    State(app): State<App>,
    Path(id): Path<i64>,
) -> Result<Redirect, Fail> {
    set_paused(&app, id, false).await
}

/// The credential stops working with this request, and the runner's runs are lost.
pub async fn revoke(
    _: Admin,
    State(app): State<App>,
    Path(id): Path<i64>,
) -> Result<Redirect, Fail> {
    sqlx::query!("UPDATE runners SET revoked = 1 WHERE id = ?", id)
        .execute(&app.db)
        .await?;
    let held = sqlx::query!(
        r#"SELECT id AS "id!" FROM runs WHERE runner_id = ? AND state = 'running'"#,
        id
    )
    .fetch_all(&app.db)
    .await?;
    for run in held {
        queue::end(&app, run.id, "lost", "the runner was revoked").await?;
    }
    Ok(Redirect::to("/runners"))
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
