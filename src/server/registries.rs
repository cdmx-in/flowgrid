//! Logins to container registries, so that a step can run a private image. Admins add them and
//! grant each to projects, with the repositories it may pull. A password is write-only: it is
//! sealed as it arrives, no route returns it, and it is opened only for the runner that takes a
//! run whose step names an image the grant covers. It signs the pull and is never in a container.

use super::api::{bad, missing};
use super::audit::types::TargetKind;
use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::Caller;
use super::db::registries::{self, Listed, Sealed};
use super::db::{self, Access, Tx};
use super::step_secrets::For;
use super::{App, Fail, now};
use crate::pipeline;
use crate::protocol::Login;
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

const EXISTS: &str = "a login for this registry and user exists: replace it instead";

/// What seals a password: it opens for this registry and user, and nowhere else.
fn purpose(registry: &str, username: &str) -> String {
    format!("registry-login:{registry}:{username}")
}

/// The logins a run may pull with: none for what a fork sent or nobody has reviewed.
pub async fn held(app: &App, access: &Access, run: &For<'_>) -> anyhow::Result<Vec<Sealed>> {
    if run.fork || !run.gate.is_empty() {
        return Ok(Vec::new());
    }
    Ok(registries::sealed(&app.store, access, run.project_id).await?)
}

/// The login to pull `image` with, and the name to pull it by: the full one, so that the runtime
/// reads the same registry out of it as was read here, and the password goes nowhere else.
/// `Ok(None)`: a pull without a login. `Err`: why the step is not to run.
pub fn signed(app: &App, held: &[Sealed], image: &str) -> Result<Option<(String, Login)>, String> {
    let Some(found) = pipeline::image_ref(image) else {
        return Ok(None);
    };
    let covers = |l: &&Sealed| {
        l.registry == found.registry && pipeline::wildcard(&l.pull, &found.repository)
    };
    let Some(login) = held.iter().find(covers) else {
        return Ok(None);
    };
    // Not given back to the queue: with the wrong master key it would be tried for ever.
    let password = app
        .key
        .open(&purpose(&login.registry, &login.username), &login.password)
        .ok()
        .and_then(|plain| String::from_utf8(plain).ok())
        .ok_or_else(|| {
            format!(
                "the login for {} cannot be read with this server's master key: set it again",
                login.registry
            )
        })?;
    Ok(Some((
        found.full(),
        Login {
            registry: login.registry.clone(),
            username: login.username.clone(),
            password,
        },
    )))
}

// No `Debug`: it holds the password.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Add {
    registry: String,
    username: String,
    password: String,
}

// No `Debug`: it holds the password.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replace {
    username: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantForm {
    project_id: i64,
    pull: String,
}

#[derive(Serialize)]
pub struct Added {
    id: i64,
}

#[derive(Serialize)]
pub struct GrantView {
    project_id: i64,
    project: String,
    pull: String,
}

#[derive(Serialize)]
pub struct View {
    id: i64,
    registry: String,
    username: String,
    updated_at: i64,
    updated_by: String,
    grants: Vec<GrantView>,
}

#[derive(Serialize)]
pub struct ProjectView {
    registry: String,
    username: String,
    pull: String,
}

/// The registry as an image names it. Docker Hub's other names are `docker.io`.
fn registry_host(input: &str) -> Result<&str, Fail> {
    let host = match input {
        "index.docker.io" | "registry-1.docker.io" | "registry.hub.docker.com" => "docker.io",
        other => other,
    };
    // Only what an image can start with and be read as a registry's: no login would ever match
    // anything else.
    let read = format!("{host}/x");
    let fine = host.len() <= 255
        && !host.bytes().any(|b| b.is_ascii_uppercase())
        && pipeline::image_ref(&read).is_some_and(|r| r.registry == host);
    if !fine {
        return Err(bad(
            "registry: a host name in lower case, with a port if it has one, such as ghcr.io or registry.example.com:5000",
        ));
    }
    Ok(host)
}

fn check(registry: &str, username: &str, password: &str) -> Result<(), Fail> {
    let plain = |text: &str| text.trim() == text && !text.chars().any(char::is_control);
    if !(1..=255).contains(&username.len()) || !plain(username) || username.contains(':') {
        return Err(bad(
            "username: 1 to 255 bytes on one line, with no colon and no space at either end",
        ));
    }
    if !(crate::mask::MIN..=4096).contains(&password.len()) || !plain(password) {
        return Err(bad(
            "password: 8 bytes to 4 KiB on one line, with no space at either end",
        ));
    }
    if registry == "ghcr.io" && password.starts_with("github_pat_") {
        return Err(bad(
            "a fine-grained token cannot sign in to ghcr.io: GitHub Packages takes only a classic personal access token (ghp_) with read:packages",
        ));
    }
    if registry == "ghcr.io" && password.starts_with("ghs_") {
        return Err(bad(
            "a GitHub App or Actions token is not a way into ghcr.io from here: use a classic personal access token (ghp_) with read:packages",
        ));
    }
    Ok(())
}

/// What an audit entry calls a login.
fn subject(id: i64, registry: &str, username: &str) -> Subject {
    Subject::new(
        TargetKind::Integration,
        Some(id),
        &format!("{registry} as {username}"),
    )
}

async fn one(tx: &Tx, access: &Access, id: i64) -> Result<Listed, Fail> {
    let logins = registries::list(tx, access).await?;
    logins.into_iter().find(|l| l.id == id).ok_or_else(missing)
}

async fn entry(
    tx: &Tx,
    user: &Caller,
    action: &str,
    target: Subject,
    project: Option<(i64, &str)>,
    changes: Changes,
) -> Result<(), Fail> {
    let mut entry = Entry::new(action, Actor::user(user))
        .target(target)
        .changes(changes);
    if let Some((id, name)) = project {
        entry = entry.project(id, name);
    }
    audit::change(tx, entry).await?;
    Ok(())
}

pub async fn list(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Vec<View>>, Fail> {
    let logins = registries::list(&app.store, &Access::of(&user)).await?;
    let view = |l: Listed| View {
        id: l.id,
        registry: l.registry,
        username: l.username,
        updated_at: l.updated_at,
        updated_by: l.updated_by,
        grants: l
            .grants
            .into_iter()
            .map(|g| GrantView {
                project_id: g.project_id,
                project: g.project,
                pull: g.pull,
            })
            .collect(),
    };
    Ok(Json(logins.into_iter().map(view).collect()))
}

pub async fn add(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Add>,
) -> Result<Json<Added>, Fail> {
    let registry = registry_host(&form.registry)?;
    check(registry, &form.username, &form.password)?;
    let access = Access::of(&user);
    let sealed = app
        .key
        .seal(&purpose(registry, &form.username), form.password.as_bytes())?;
    let tx = app.store.begin().await?;
    let id = registries::insert(&tx, &access, registry, &form.username, sealed, now())
        .await?
        .ok_or(Fail::Status(StatusCode::CONFLICT, EXISTS))?;
    let mut changes = Changes::default();
    changes.text("registry", None, Some(registry));
    changes.text("username", None, Some(&form.username));
    changes.secret("password");
    let target = subject(id, registry, &form.username);
    entry(&tx, &user, "registry.created", target, None, changes).await?;
    tx.commit().await?;
    Ok(Json(Added { id }))
}

pub async fn replace(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Replace>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let old = one(&tx, &access, id).await?;
    check(&old.registry, &form.username, &form.password)?;
    let sealed = app.key.seal(
        &purpose(&old.registry, &form.username),
        form.password.as_bytes(),
    )?;
    match registries::replace(&tx, &access, id, &form.username, sealed, now()).await {
        Ok(true) => {}
        Ok(false) => return Err(missing()),
        Err(error) if db::is_unique_violation(&error) => {
            return Err(Fail::Status(StatusCode::CONFLICT, EXISTS));
        }
        Err(error) => return Err(error.into()),
    }
    let mut changes = Changes::default();
    changes.text("username", Some(&old.username), Some(&form.username));
    changes.secret("password");
    let target = subject(id, &old.registry, &form.username);
    entry(&tx, &user, "registry.replaced", target, None, changes).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let old = one(&tx, &access, id).await?;
    if !registries::delete(&tx, &access, id).await? {
        return Err(missing());
    }
    let projects: Vec<String> = old.grants.into_iter().map(|g| g.project).collect();
    let mut changes = Changes::default();
    changes.text("registry", Some(&old.registry), None);
    changes.text("username", Some(&old.username), None);
    changes.list("projects", Some(&projects), None);
    let target = subject(id, &old.registry, &old.username);
    entry(&tx, &user, "registry.deleted", target, None, changes).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn grant(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<GrantForm>,
) -> Result<StatusCode, Fail> {
    let fine = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-/*".contains(&b);
    if !(1..=255).contains(&form.pull.len()) || !form.pull.bytes().all(fine) {
        return Err(bad(
            "pull: a repository or a pattern of them in lower case, such as acme/app or acme/*",
        ));
    }
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let login = one(&tx, &access, id).await?;
    let project = db::projects::settings(&tx, &access, form.project_id)
        .await?
        .ok_or_else(missing)?;
    let held = registries::grant_of(&tx, &access, form.project_id, &login.registry).await?;
    if held.as_ref().is_some_and(|(other, _)| *other != id) {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "this project has another login for this registry: revoke that one first",
        ));
    }
    registries::grant(&tx, &access, form.project_id, id, &form.pull).await?;
    let mut changes = Changes::default();
    let before = held.as_ref().map(|(_, pull)| pull.as_str());
    changes.text("pull", before, Some(&form.pull));
    let target = subject(id, &login.registry, &login.username);
    let project = Some((form.project_id, project.name.as_str()));
    entry(&tx, &user, "registry.granted", target, project, changes).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn revoke(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path((id, project_id)): Path<(i64, i64)>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let login = one(&tx, &access, id).await?;
    let Some(grant) = login.grants.iter().find(|g| g.project_id == project_id) else {
        return Err(missing());
    };
    if !registries::revoke(&tx, &access, id, project_id).await? {
        return Err(missing());
    }
    let mut changes = Changes::default();
    changes.text("pull", Some(&grant.pull), None);
    let target = subject(id, &login.registry, &login.username);
    let project = Some((project_id, grant.project.as_str()));
    entry(&tx, &user, "registry.revoked", target, project, changes).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What a project may pull with, for its maintainers.
pub async fn of_project(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<ProjectView>>, Fail> {
    let granted = registries::of_project(&app.store, &Access::of(&user), id).await?;
    let view = |g: registries::Granted| ProjectView {
        registry: g.registry,
        username: g.username,
        pull: g.pull,
    };
    Ok(Json(granted.into_iter().map(view).collect()))
}
