//! Projects added by URL: who they are, and the pipeline they run.
//!
//! The split is by permission. Where code comes from and where it runs (name, repository,
//! labels) is for admins. What runs (the pipeline) is for maintainers, on a route of its own.

use super::api::{Id, bad};
use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::{Caller, ProjectAccess};
use super::db::{self, Access, Tx};
use super::{App, Fail, queue};
use crate::checks::{self, Checked, Problem};
use crate::pipeline::{self, Pipeline};
use crate::protocol;
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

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

pub(super) fn check_name(name: &str) -> Result<(), Fail> {
    if name.trim().is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
        return Err(bad("name: 1 to 64 bytes, one line"));
    }
    Ok(())
}

pub(super) fn check_repo(url: &str) -> Result<(), Fail> {
    if !valid_repo_url(url) {
        return Err(bad("repository: an https URL without credentials"));
    }
    Ok(())
}

pub(super) fn check_labels(labels: String) -> Result<String, Fail> {
    Ok(protocol::labels(&[labels])
        .ok_or_else(|| bad("labels: at most 16, of a-z 0-9 - _ ."))?
        .join(","))
}

/// The same parser, with the same limits, as a run and `flowgrid lint`.
pub(super) fn parse(app: &App, source: &str) -> Result<Pipeline, Problem> {
    pipeline::parse(source.as_bytes(), app.max_step_timeout).map_err(|e| Problem {
        line: e.line,
        message: e.message,
        step: e.step,
        field: e.field,
    })
}

pub(super) fn refused(problem: &Problem) -> Response {
    let message = format!("line {}: {}", problem.line, problem.message);
    let body = serde_json::json!({
        "error": { "code": "invalid_pipeline", "message": message },
        "line": problem.line
    });
    (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response()
}

// ponytail: the pipeline travels as a JSON string under the 64 KiB body cap, so escaping leaves
// a little less than the parser's 64 KiB. A plain-text body if anyone gets near it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct New {
    name: String,
    repo_url: String,
    #[serde(default)]
    labels: String,
    pipeline: String,
}

pub async fn add(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<New>,
) -> Result<Response, Fail> {
    check_name(&form.name)?;
    check_repo(&form.repo_url)?;
    let labels = check_labels(form.labels)?;
    if let Err(problem) = parse(&app, &form.pipeline) {
        return Ok(refused(&problem));
    }
    let tx = app.store.begin().await?;
    let id = create(
        &tx,
        &user,
        &form.name,
        &form.repo_url,
        &labels,
        &form.pipeline,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Id { id }).into_response())
}

/// How a project by URL is made, for the wizard and for the Jenkins importer (GitHub projects
/// are made in `github_ui`). The caller has run `check_name`, `check_labels` and `parse`, and
/// `check_repo` unless the repository is empty on purpose, as for a job that had none. In the
/// caller's transaction, with the audit entry.
pub(super) async fn create(
    tx: &Tx,
    user: &Caller,
    name: &str,
    repo_url: &str,
    labels: &str,
    pipeline: &str,
) -> Result<i64, Fail> {
    let id = db::projects::create(tx, &Access::of(user), name, repo_url, labels, pipeline).await?;
    // The text, so that a change to it can be shown line by line. Only admins read the log.
    let mut changes = Changes::default();
    changes.text("name", None, Some(name));
    changes.text("repo_url", None, Some(repo_url));
    if !labels.is_empty() {
        changes.csv("labels", None, Some(labels));
    }
    changes.long_text("pipeline", None, Some(pipeline));
    let entry = Entry::new("project.created", Actor::user(user))
        .target(Subject::project(id, name))
        .project(id, name)
        .changes(changes);
    audit::change(tx, entry).await?;
    Ok(id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    name: Option<String>,
    repo_url: Option<String>,
    labels: Option<String>,
    ai_allowed: Option<bool>,
    security_gate: Option<bool>,
}

pub async fn settings(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Settings>,
) -> Result<StatusCode, Fail> {
    if let Some(name) = &form.name {
        check_name(name)?;
    }
    if let Some(url) = &form.repo_url {
        check_repo(url)?;
    }
    let labels = form.labels.map(check_labels).transpose()?;
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    super::auth::still_admin(&tx, &user).await?;
    let old = db::projects::settings(&tx, &access, id)
        .await?
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    if old.forge && (form.name.is_some() || form.repo_url.is_some()) {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "name and repository come from the forge",
        ));
    }
    // What was not sent stays as it is, so it is no change.
    let mut changes = Changes::default();
    changes.text(
        "name",
        Some(&old.name),
        Some(form.name.as_deref().unwrap_or(&old.name)),
    );
    changes.text(
        "repo_url",
        Some(&old.repo_url),
        Some(form.repo_url.as_deref().unwrap_or(&old.repo_url)),
    );
    changes.csv(
        "labels",
        Some(&old.labels),
        Some(labels.as_deref().unwrap_or(&old.labels)),
    );
    changes.bool(
        "ai_allowed",
        Some(old.ai_allowed),
        Some(form.ai_allowed.unwrap_or(old.ai_allowed)),
    );
    changes.bool(
        "security_gate",
        Some(old.security_gate),
        Some(form.security_gate.unwrap_or(old.security_gate)),
    );
    if form.security_gate == Some(true) && !old.forge {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "the security check needs a project connected to GitHub or Bitbucket",
        ));
    }
    // The change first, and its entry only if it was made: the repository asks again, now, and
    // answers `false` for a caller who may not by then.
    if !db::projects::update(
        &tx,
        &access,
        id,
        form.name.as_deref(),
        form.repo_url.as_deref(),
        labels.as_deref(),
    )
    .await?
    {
        return Err(super::auth::refused());
    }
    if let Some(allowed) = form.ai_allowed
        && !db::ai::set_project_allowed(&tx, &access, id, allowed).await?
    {
        return Err(super::auth::refused());
    }
    // Only a change writes: switching off what a URL project never had is nothing.
    if let Some(on) = form.security_gate
        && on != old.security_gate
        && !db::gate::set_enabled(&tx, &access, id, on).await?
    {
        return Err(super::auth::refused());
    }
    let entry = Entry::new("project.updated", Actor::user(&user))
        .target(Subject::project(id, &old.name))
        .project(id, &old.name)
        .changes(changes);
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    if form.security_gate == Some(false) {
        queue::cancel_checks(&app, id).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    source: String,
}

/// The parser and the warnings. Nothing is stored, run or fetched. On a project's own route the
/// warnings are those of that project: one on a forge is not run by hand.
pub async fn validate(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    of: Option<Extension<ProjectAccess>>,
    Json(form): Json<Source>,
) -> Result<Json<Checked>, Fail> {
    let forge = match of {
        Some(Extension(access)) => {
            db::projects::pipeline(&app.store, &Access::of(&user), access.project_id)
                .await?
                .is_some_and(|p| p.forge)
        }
        // A new project, or a draft of an import: added by URL.
        None => false,
    };
    let check = if forge {
        checks::check
    } else {
        checks::check_url
    };
    Ok(Json(check(&form.source, app.max_step_timeout)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSource {
    source: String,
    /// Hash of the text the edit started from, so that two editors cannot overwrite each other.
    base: String,
}

#[derive(Serialize)]
struct Saved {
    sha256: String,
}

pub async fn save(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Extension(access): Extension<ProjectAccess>,
    Json(form): Json<NewSource>,
) -> Result<Response, Fail> {
    let id = access.project_id;
    let who = Access::of(&user);
    let tx = app.store.begin().await?;
    let old = db::projects::pipeline(&tx, &who, id)
        .await?
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    if old.forge {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "steps come from .flowgrid.yml in the repository",
        ));
    }
    let was = super::auth::hash_token(&old.pipeline);
    if form.base != was {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "the pipeline was changed meanwhile: reload before saving",
        ));
    }
    let steps = match parse(&app, &form.source) {
        Ok(p) => p.steps.len(),
        Err(problem) => return Ok(refused(&problem)),
    };
    let sha256 = super::auth::hash_token(&form.source);
    if sha256 != was {
        // `false`: the repository asked again and this caller is no longer a maintainer. Nothing
        // was changed, so nothing is written to the audit log.
        if !db::projects::save_pipeline(&tx, &who, id, &form.source).await? {
            return Err(super::auth::refused());
        }
        let mut changes = Changes::default();
        changes.long_text("pipeline", Some(&old.pipeline), Some(&form.source));
        let entry = Entry::new(
            "project.pipeline_changed",
            Actor::user_in(&user, access.role),
        )
        .target(Subject::project(id, &old.name))
        .project(id, &old.name)
        .note(&format!("{steps} steps"))
        .changes(changes);
        audit::change(&tx, entry).await?;
        tx.commit().await?;
    }
    Ok(Json(Saved { sha256 }).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_urls() {
        assert!(valid_repo_url("https://github.com/octocat/Hello-World"));
        for url in [
            "http://example.com/x",
            "file:///etc",
            "ssh://h/x",
            "--upload-pack=x",
            "https://user:pass@h/x",
            "https://-oProxyCommand=x/y",
            "https:///x",
            "https://h/a b",
        ] {
            assert!(!valid_repo_url(url), "{url}");
        }
    }
}
