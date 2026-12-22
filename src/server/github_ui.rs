//! Connecting GitHub: the app manifest flow through the admin's browser, then picking
//! repositories.

use super::api::{Id, bad, paused_note};
use super::auth::{self, Caller};
use super::{App, Fail, audit, now, poll};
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
async fn available(app: &App) -> anyhow::Result<Vec<Available>> {
    let jwt = poll::jwt(app).await?;
    let mut out = Vec::new();
    for installation in app.github.installations(&jwt).await? {
        let metadata = json!({"metadata": "read"});
        let token = app.github.mint(&jwt, installation, None, metadata).await?;
        for repo in app.github.repositories(&token).await? {
            let taken = sqlx::query!("SELECT id FROM projects WHERE github_repo_id = ?", repo.id)
                .fetch_optional(&app.db)
                .await?;
            if taken.is_none() {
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

pub async fn show(State(app): State<App>) -> Result<Json<Github>, Fail> {
    let row = sqlx::query!("SELECT slug FROM github_app")
        .fetch_optional(&app.db)
        .await?;
    let (mut repos, mut note) = (Vec::new(), String::new());
    if row.is_some() {
        match available(&app).await {
            Ok(found) => repos = found,
            Err(error) => note = format!("Cannot list repositories: {error:#}"),
        }
    }
    Ok(Json(Github {
        slug: row.map(|r| r.slug).unwrap_or_default(),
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
    let state = auth::random_token("mgstate")?;
    if let Ok(mut pending) = app.manifest_state.lock() {
        *pending = Some((state.clone(), now() + FLOW_SECS));
    }
    // No `hook_attributes` and no events: the app has no webhook.
    let manifest = json!({
        "name": format!("MillGate-{}", &state[state.len() - 8..]),
        "url": url,
        "redirect_url": format!("{url}/github/created"),
        "public": false,
        "default_permissions": {
            "contents": "read",
            "metadata": "read",
            "pull_requests": "read",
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
    let done = sqlx::query!(
        "INSERT OR IGNORE INTO github_app (id, app_id, slug, client_id, private_key)
         VALUES (1, ?, ?, ?, ?)",
        created.id,
        created.slug,
        created.client_id,
        sealed
    )
    .execute(&app.db)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "GitHub is already connected",
        ));
    }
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

pub async fn add_project(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<NewRepo>,
) -> Result<Json<Id>, Fail> {
    let labels = protocol::labels(&[form.labels])
        .ok_or_else(|| bad("labels: at most 16, of a-z 0-9 - _ ."))?
        .join(",");
    // The name comes from GitHub, not from the form.
    let jwt = poll::jwt(&app).await?;
    let metadata = json!({"metadata": "read"});
    let token = app
        .github
        .mint(&jwt, form.installation, Some(form.repo), metadata)
        .await?;
    let repo = app
        .github
        .repositories(&token)
        .await?
        .into_iter()
        .find(|r| r.id == form.repo)
        .ok_or_else(|| bad("the app cannot see that repository"))?;
    let url = format!("https://github.com/{}", repo.full_name);
    let mut tx = app.db.begin().await?;
    let row = sqlx::query!(
        r#"INSERT INTO projects
             (name, repo_url, image, step1, step2, labels, full_name, github_repo_id,
              github_installation)
           VALUES (?1, ?2, '', '', '', ?3, ?1, ?4, ?5) RETURNING id AS "id!""#,
        repo.full_name,
        url,
        labels,
        repo.id,
        form.installation
    )
    .fetch_one(&mut *tx)
    .await?;
    let target = audit::project(row.id);
    audit::record(
        &mut tx,
        audit::by(&user),
        "project_added",
        target,
        &repo.full_name,
    )
    .await?;
    tx.commit().await?;
    app.poll_now.notify_one();
    Ok(Json(Id { id: row.id }))
}
