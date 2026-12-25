//! Connecting GitHub: the app manifest flow through the admin's browser, then picking
//! repositories.

use super::api::{Id, bad, paused_note};
use super::audit::{self, Actor, Changes, Entry, Subject, types::TargetKind};
use super::auth::{self, Caller};
use super::db::{self, Access};
use super::{App, Fail, hooks, now, poll};
use crate::protocol;
use axum::Extension;
use axum::extract::{Json, Query, State};
use axum::http::StatusCode;
use axum::response::Redirect;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// GitHub gives the whole manifest flow an hour.
const FLOW_SECS: i64 = 60 * 60;

#[derive(Serialize)]
pub struct Available {
    installation: i64,
    id: i64,
    full_name: String,
}

#[derive(Serialize)]
pub struct Github {
    slug: String,
    repos: Vec<Available>,
    paused: String,
    note: String,
}

/// The repositories the app is installed on and no project has yet.
async fn available(app: &App, access: &Access) -> anyhow::Result<Vec<Available>> {
    let jwt = poll::jwt(app).await?;
    let mut out = Vec::new();
    for installation in app.github.installations(&jwt).await? {
        let metadata = json!({"metadata": "read"});
        let token = app.github.mint(&jwt, installation, None, metadata).await?;
        for repo in app.github.repositories(&token).await? {
            if !db::github::repo_taken(&app.store, access, repo.id).await? {
                out.push(Available {
                    installation,
                    id: repo.id,
                    full_name: repo.full_name,
                });
            }
        }
    }
    Ok(out)
}

pub async fn show(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Github>, Fail> {
    let access = Access::of(&user);
    let slug = db::github::slug(&app.store, &access).await?;
    let (mut repos, mut note) = (Vec::new(), String::new());
    if slug.is_some() {
        match available(&app, &access).await {
            Ok(found) => repos = found,
            Err(error) => note = format!("Cannot list repositories: {error:#}"),
        }
    }
    Ok(Json(Github {
        slug: slug.unwrap_or_default(),
        repos,
        paused: paused_note(&app),
        note,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connect {
    #[serde(default)]
    organization: String,
}

/// What the browser posts to GitHub.
#[derive(Serialize)]
pub struct Manifest {
    action: String,
    manifest: String,
}

pub async fn connect(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Json(form): Json<Connect>,
) -> Result<Json<Manifest>, Fail> {
    let Some(url) = &app.external_url else {
        return Err(bad(
            "start the server with --external-url, the address you open in the browser",
        ));
    };
    let org = form.organization.trim();
    if org.len() > 39 || !org.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(bad("organization: its GitHub name"));
    }
    let state = auth::random_token("fgstate")?;
    if let Ok(mut pending) = app.manifest_state.lock() {
        *pending = Some((state.clone(), now() + FLOW_SECS));
    }
    let entry = Entry::new("github.connect_started", Actor::user(&by));
    audit::change(&app.store, entry).await?;
    // No `hook_attributes` and no events: the app has no webhook of its own. It may manage
    // one per connected repository, with a secret made for that repository.
    let manifest = json!({
        "name": format!("Flowgrid-{}", &state[state.len() - 8..]),
        "url": url,
        "redirect_url": format!("{url}/github/created"),
        "public": false,
        "default_permissions": {
            "contents": "read",
            "metadata": "read",
            "pull_requests": "read",
            "repository_hooks": "write",
            "statuses": "write",
        },
        "default_events": [],
    });
    let base = if org.is_empty() {
        "https://github.com/settings/apps/new".to_owned()
    } else {
        format!("https://github.com/organizations/{org}/settings/apps/new")
    };
    Ok(Json(Manifest {
        action: format!("{base}?state={state}"),
        manifest: manifest.to_string(),
    }))
}

#[derive(Deserialize)]
pub struct Created {
    code: String,
    state: String,
}

/// Where GitHub sends the browser back. It changes state on a GET, because GitHub's redirect
/// is one: the single-use `state` is what stops a forged visit.
pub async fn created(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Query(query): Query<Created>,
) -> Result<Redirect, Fail> {
    let expected = app.manifest_state.lock().ok().and_then(|mut pending| {
        pending
            .take_if(|(state, until)| *state == query.state && *until >= now())
            .map(drop)
    });
    if expected.is_none() {
        return Err(Fail::Status(
            StatusCode::FORBIDDEN,
            "this link is not from a connection you started, or it expired. Start again",
        ));
    }
    let code = query.code;
    if code.is_empty()
        || code.len() > 128
        || !code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(bad("not a GitHub code"));
    }
    let created = app.github.convert(&code).await?;
    // Sealed before it touches the disk.
    let sealed = app.key.seal(poll::KEY_PURPOSE, created.pem.as_bytes())?;
    let tx = app.store.begin().await?;
    let done = db::github::connect(
        &tx,
        &Access::of(&by),
        created.id,
        &created.slug,
        &created.client_id,
        &sealed,
    )
    .await?;
    if !done {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "GitHub is already connected",
        ));
    }
    // The app's name, never its key.
    let mut changes = Changes::default();
    changes.text("slug", None, Some(&created.slug));
    let target = Subject::new(TargetKind::GithubApp, Some(created.id), &created.slug);
    audit::change(
        &tx,
        Entry::new("github.app_connected", Actor::user(&by))
            .target(target)
            .changes(changes),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(app_id = created.id, "GitHub app registered");
    Ok(Redirect::to("/github"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRepo {
    installation: i64,
    repo: i64,
    #[serde(default)]
    labels: String,
}

/// The repository as GitHub has it: a project's name and address come from GitHub, not from a
/// form.
pub(super) async fn repository(
    app: &App,
    installation: i64,
    id: i64,
) -> Result<crate::forge::answers::Repo, Fail> {
    let jwt = poll::jwt(app).await?;
    let metadata = json!({"metadata": "read"});
    let token = app
        .github
        .mint(&jwt, installation, Some(id), metadata)
        .await?;
    app.github
        .repositories(&token)
        .await?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| bad("the app cannot see that repository"))
}

pub async fn add_project(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<NewRepo>,
) -> Result<Json<Id>, Fail> {
    let labels = protocol::labels(&[form.labels])
        .ok_or_else(|| bad("labels: at most 16, of a-z 0-9 - _ ."))?
        .join(",");
    let repo = repository(&app, form.installation, form.repo).await?;
    let url = format!("https://github.com/{}", repo.full_name);
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    // The project and its source row, or neither. The database makes the poll row.
    let id = db::forge::add_github(
        &tx,
        &access,
        form.installation,
        repo.id,
        &repo.full_name,
        &labels,
    )
    .await?;
    let mut changes = Changes::default();
    changes.text("name", None, Some(&repo.full_name));
    changes.text("repo_url", None, Some(&url));
    if !labels.is_empty() {
        changes.csv("labels", None, Some(&labels));
    }
    let entry = Entry::new("project.github_connected", Actor::user(&user))
        .target(Subject::project(id, &repo.full_name))
        .project(id, &repo.full_name)
        .changes(changes);
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    if let Some(p) = poll::load(&app, &access, Some(id)).await?.pop() {
        hooks::register(&app, &access, &p).await?;
    }
    app.poll_now.notify_one();
    Ok(Json(Id { id }))
}
