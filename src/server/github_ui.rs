//! Connecting GitHub: the app manifest flow through the admin's browser, then picking
//! repositories.

use super::auth::{self, Admin};
use super::ui::{bad, page, paused_note};
use super::{App, Fail, now, poll};
use crate::protocol;
use askama::Template;
use axum::extract::{Form, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;

/// GitHub gives the whole manifest flow an hour.
const FLOW_SECS: i64 = 60 * 60;

struct Available {
    installation: i64,
    id: i64,
    full_name: String,
}

#[derive(Template)]
#[template(path = "github.html")]
struct GithubPage {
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

async fn render(app: &App) -> Result<Html<String>, Fail> {
    let row = sqlx::query!("SELECT slug FROM github_app")
        .fetch_optional(&app.db)
        .await?;
    let (mut repos, mut note) = (Vec::new(), String::new());
    if row.is_some() {
        match available(app).await {
            Ok(found) => repos = found,
            Err(error) => note = format!("Cannot list repositories: {error:#}"),
        }
    }
    page(&GithubPage {
        slug: row.map(|r| r.slug).unwrap_or_default(),
        repos,
        paused: paused_note(app),
        note,
    })
}

pub async fn show(_: Admin, State(app): State<App>) -> Result<Html<String>, Fail> {
    render(&app).await
}

#[derive(Template)]
#[template(path = "github_manifest.html")]
struct ManifestPage {
    action: String,
    manifest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connect {
    #[serde(default)]
    organization: String,
}

pub async fn connect(
    _: Admin,
    State(app): State<App>,
    Form(form): Form<Connect>,
) -> Result<Response, Fail> {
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
        "name": format!("millgate-{}", &state[state.len() - 8..]),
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
    let html = page(&ManifestPage {
        action: format!("{base}?state={state}"),
        manifest: manifest.to_string(),
    })?;
    // The one page whose form leaves this origin.
    let policy = "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; \
                  form-action 'self' https://github.com";
    Ok(([(header::CONTENT_SECURITY_POLICY, policy)], html).into_response())
}

#[derive(Deserialize)]
pub struct Created {
    code: String,
    state: String,
}

/// Where GitHub sends the browser back. It changes state on a GET, because GitHub's redirect
/// is one: the single-use `state` is what stops a forged visit.
pub async fn created(
    _: Admin,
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
    _: Admin,
    State(app): State<App>,
    Form(form): Form<NewRepo>,
) -> Result<Redirect, Fail> {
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
    .fetch_one(&app.db)
    .await?;
    app.poll_now.notify_one();
    Ok(Redirect::to(&format!("/projects/{}", row.id)))
}
