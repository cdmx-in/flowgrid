//! Connecting Bitbucket Cloud: an admin pastes an access token, then picks repositories. A
//! second token, one that only reads, is what runners clone with, so that the first, which can
//! set statuses and webhooks, never leaves the server. Both are sealed before they touch the
//! disk, are never logged and are never sent back by any API call.

use super::api::{Id, bad, paused};
use super::auth::Caller;
use super::db::{self, Access};
use super::repo::{
    BITBUCKET_CLONE_PURPOSE, BITBUCKET_PURPOSE, CloneWith, bitbucket_token, clone_warning,
    clone_with,
};
use super::{App, Fail, audit, hooks, poll};
use crate::forge::Error;
use crate::forge::answers::bitbucket::uuid;
use crate::forge::bitbucket::valid_workspace;
use crate::protocol;
use axum::Extension;
use axum::extract::{Json, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub struct Available {
    uuid: String,
    full_name: String,
}

#[derive(Serialize)]
pub struct Bitbucket {
    workspace: String,
    repos: Vec<Available>,
    paused: String,
    note: String,
    /// What runners clone with: `token`, `admin` or `none`.
    clone_with: &'static str,
    /// The scopes Bitbucket said the clone token has. Empty: it did not say.
    clone_scopes: String,
    /// What is wrong with how runners clone, for as long as it is.
    clone_note: &'static str,
}

/// The repositories of the workspace that no project has yet.
async fn available(app: &App, access: &Access, workspace: &str) -> anyhow::Result<Vec<Available>> {
    let token = bitbucket_token(app).await?;
    let (repos, _) = app.bitbucket.repositories(workspace, &token).await?;
    let mut out = Vec::new();
    for repo in repos {
        if !db::bitbucket::repo_taken(&app.store, access, &repo.uuid).await? {
            out.push(Available {
                uuid: repo.uuid,
                full_name: repo.full_name,
            });
        }
    }
    Ok(out)
}

pub async fn show(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Bitbucket>, Fail> {
    let access = Access::of(&user);
    let row = db::bitbucket::workspace(&app.store, &access).await?;
    let with = clone_with(&app).await?;
    let (mut repos, mut note) = (Vec::new(), String::new());
    if let Some(row) = &row {
        match available(&app, &access, &row.slug).await {
            Ok(found) => repos = found,
            Err(error) => note = format!("Cannot list repositories: {error:#}"),
        }
    }
    Ok(Json(Bitbucket {
        clone_scopes: row
            .as_ref()
            .map(|r| r.clone_scopes.clone())
            .unwrap_or_default(),
        clone_with: match with {
            CloneWith::CloneToken => "token",
            CloneWith::AdminToken => "admin",
            CloneWith::Nothing => "none",
        },
        clone_note: clone_warning(with),
        workspace: row.map(|r| r.slug).unwrap_or_default(),
        repos,
        paused: paused("Bitbucket", app.bitbucket.blocked_until()),
        note,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connect {
    workspace: String,
    token: String,
}

#[derive(Serialize)]
pub struct Connected {
    warning: String,
}

/// Scopes that let a token change things, webhooks included. A token that runners clone with
/// must have none.
fn writes(scopes: &str) -> bool {
    scopes
        .split(',')
        .map(str::trim)
        .any(|s| s.ends_with(":write") || s.ends_with(":admin") || s == "admin" || s == "webhook")
}

/// Scopes beyond what Flowgrid itself needs. It reads, sets build statuses and manages hooks,
/// so write and webhook scopes are expected of the admin token, and only these are not.
fn administers(scopes: &str) -> bool {
    scopes
        .split(',')
        .map(str::trim)
        .any(|s| s.ends_with(":admin") || s == "admin")
}

/// Pasting the token again replaces it, which is how it is rotated.
pub async fn connect(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Connect>,
) -> Result<Json<Connected>, Fail> {
    let workspace = form.workspace.trim();
    if !valid_workspace(workspace) {
        return Err(bad("workspace: its name in the Bitbucket address"));
    }
    let token = form.token.trim();
    if token.is_empty() || token.len() > 4096 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad("token: the workspace access token"));
    }
    // Shown to work before it is kept.
    let (_, scopes) = match app.bitbucket.repositories(workspace, token).await {
        Ok(found) => found,
        Err(Error::Status(401 | 403 | 404)) => {
            return Err(bad(
                "Bitbucket did not accept that token for that workspace",
            ));
        }
        Err(error) => {
            tracing::warn!(%error, "Bitbucket could not be asked");
            return Err(Fail::Status(
                StatusCode::BAD_GATEWAY,
                "Bitbucket could not be asked. Try again",
            ));
        }
    };
    let sealed = app.key.seal(BITBUCKET_PURPOSE, token.as_bytes())?;
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    // Another workspace would leave the repositories already connected without a token.
    if db::bitbucket::elsewhere(&tx, &access, workspace).await? {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "repositories of another workspace are connected",
        ));
    }
    db::bitbucket::save_workspace(&tx, &access, workspace, &sealed).await?;
    // The workspace only: what was pasted is never written down but in sealed form.
    let target = audit::Target::default();
    audit::record(
        &tx,
        audit::by(&user),
        "bitbucket_connected",
        target,
        workspace,
    )
    .await?;
    tx.commit().await?;
    let warning = match scopes {
        Some(scopes) if administers(&scopes) => format!(
            "This token can administer things in Bitbucket (scopes: {scopes}). Flowgrid needs \
             to read, set build statuses and manage webhooks. It keeps the token on the server. \
             Use one with fewer scopes."
        ),
        _ => String::new(),
    };
    Ok(Json(Connected { warning }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneToken {
    token: String,
}

/// The token runners clone with. It is refused if Bitbucket says it can write or manage
/// webhooks, because a runner that is lost or rogue would then hold that. If Bitbucket does
/// not say what it can do, it is kept and the admin is told it could not be checked.
pub async fn clone_token(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<CloneToken>,
) -> Result<Json<Connected>, Fail> {
    let token = form.token.trim();
    if token.is_empty() || token.len() > 4096 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad("token: a token that only reads"));
    }
    let workspace = db::bitbucket::workspace(&app.store, &Access::of(&user))
        .await?
        .ok_or_else(|| bad("Bitbucket is not connected"))?
        .slug;
    if token == bitbucket_token(&app).await? {
        return Err(bad(
            "that is the admin token: paste another, that only reads",
        ));
    }
    let (_, scopes) = match app.bitbucket.repositories(&workspace, token).await {
        Ok(found) => found,
        Err(Error::Status(401 | 403 | 404)) => {
            return Err(bad(
                "Bitbucket did not accept that token for that workspace",
            ));
        }
        Err(error) => {
            tracing::warn!(%error, "Bitbucket could not be asked");
            return Err(Fail::Status(
                StatusCode::BAD_GATEWAY,
                "Bitbucket could not be asked. Try again",
            ));
        }
    };
    if scopes.as_deref().is_some_and(writes) {
        return Err(bad(
            "that token can change things in Bitbucket, and runners would hold it: paste one that only reads",
        ));
    }
    let sealed = app.key.seal(BITBUCKET_CLONE_PURPOSE, token.as_bytes())?;
    let known = scopes.clone().unwrap_or_default();
    let tx = app.store.begin().await?;
    // An acceptance of the admin token is over once there is something better.
    db::bitbucket::set_clone_token(&tx, &Access::of(&user), &sealed, &known).await?;
    let detail = if known.is_empty() {
        "scopes not reported".to_owned()
    } else {
        format!("scopes {known}")
    };
    let target = audit::Target::default();
    audit::record(
        &tx,
        audit::by(&user),
        "bitbucket_clone_token_set",
        target,
        &detail,
    )
    .await?;
    tx.commit().await?;
    let warning = if scopes.is_none() {
        "Could not verify the scopes: Bitbucket did not say what this token can do. Make sure it \
         only reads."
            .to_owned()
    } else {
        String::new()
    };
    Ok(Json(Connected { warning }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fallback {
    accept: bool,
}

/// Without a clone token, runs of Bitbucket projects wait. An admin can accept, in writing,
/// that runners get the admin token instead, which can change repositories and webhooks. It is
/// audited, and every project page and this page say so for as long as it holds.
pub async fn clone_fallback(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Fallback>,
) -> Result<StatusCode, Fail> {
    if clone_with(&app).await? == CloneWith::CloneToken {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "a clone token is set, which is better",
        ));
    }
    let time = if form.accept { super::now() } else { 0 };
    let tx = app.store.begin().await?;
    if !db::bitbucket::set_clone_fallback(&tx, &Access::of(&user), time).await? {
        return Err(bad("Bitbucket is not connected"));
    }
    let action = if form.accept {
        "bitbucket_clone_fallback_accepted"
    } else {
        "bitbucket_clone_fallback_withdrawn"
    };
    let detail = if form.accept {
        "runners receive a token that can change repositories and webhooks"
    } else {
        ""
    };
    let target = audit::Target::default();
    audit::record(&tx, audit::by(&user), action, target, detail).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRepo {
    repo: String,
    #[serde(default)]
    labels: String,
}

/// The workspace, and the repository's UUID and name as Bitbucket has them: not from a form.
pub(super) async fn repository(
    app: &App,
    user: &Caller,
    repo: &str,
) -> Result<(String, String, String), Fail> {
    let repo = uuid(repo).ok_or_else(|| bad("repo: a UUID in braces"))?;
    let workspace = db::bitbucket::workspace(&app.store, &Access::of(user))
        .await?
        .ok_or_else(|| bad("Bitbucket is not connected"))?
        .slug;
    let token = bitbucket_token(app).await?;
    let name = app
        .bitbucket
        .name_of(&workspace, &repo, &token)
        .await
        .map_err(|_| bad("the token cannot see that repository"))?;
    Ok((workspace, repo, name))
}

pub async fn add_project(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<NewRepo>,
) -> Result<Json<Id>, Fail> {
    let labels = protocol::labels(&[form.labels])
        .ok_or_else(|| bad("labels: at most 16, of a-z 0-9 - _ ."))?
        .join(",");
    let (_, repo, name) = repository(&app, &user, &form.repo).await?;
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    // The project and its source row, or neither. The database makes the poll row.
    let id = db::forge::add_bitbucket(&tx, &access, &repo, &name, &labels).await?;
    let target = audit::project(id);
    audit::record(&tx, audit::by(&user), "project_added", target, &name).await?;
    tx.commit().await?;
    if let Some(p) = poll::load(&app, &access, Some(id)).await?.pop() {
        hooks::register(&app, &access, &p).await?;
    }
    app.poll_now.notify_one();
    Ok(Json(Id { id }))
}
