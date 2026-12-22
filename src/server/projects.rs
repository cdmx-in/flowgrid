//! Projects added by URL: who they are, and the pipeline they run.
//!
//! The split is by permission. Where code comes from and where it runs (name, repository,
//! labels) is for admins. What runs (the pipeline) is for maintainers, on a route of its own.

use super::api::{Id, bad};
use super::auth::{Caller, ProjectAccess};
use super::{App, Fail, audit};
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

fn check_name(name: &str) -> Result<(), Fail> {
    if name.trim().is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
        return Err(bad("name: 1 to 64 bytes, one line"));
    }
    Ok(())
}

fn check_repo(url: &str) -> Result<(), Fail> {
    if !valid_repo_url(url) {
        return Err(bad("repository: an https URL without credentials"));
    }
    Ok(())
}

fn check_labels(labels: String) -> Result<String, Fail> {
    Ok(protocol::labels(&[labels])
        .ok_or_else(|| bad("labels: at most 16, of a-z 0-9 - _ ."))?
        .join(","))
}

#[derive(Serialize)]
struct Problem {
    line: u64,
    message: String,
}

/// The same parser, with the same limits, as a run and `millgate lint`.
fn parse(app: &App, source: &str) -> Result<Pipeline, Problem> {
    pipeline::parse(source.as_bytes(), app.max_step_timeout).map_err(|e| Problem {
        line: e.line,
        message: e.message,
    })
}

fn refused(problem: &Problem) -> Response {
    let error = format!("line {}: {}", problem.line, problem.message);
    let body = serde_json::json!({ "error": error, "line": problem.line });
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
    let mut tx = app.db.begin().await?;
    let row = sqlx::query!(
        r#"INSERT INTO projects (name, repo_url, labels, pipeline)
           VALUES (?, ?, ?, ?) RETURNING id AS "id!""#,
        form.name,
        form.repo_url,
        labels,
        form.pipeline
    )
    .fetch_one(&mut *tx)
    .await?;
    // A hash, never the scripts: the audit log is read by more people than may edit them.
    let detail = format!("pipeline {}", super::auth::hash_token(&form.pipeline));
    let target = audit::project(row.id);
    audit::record(&mut tx, audit::by(&user), "project_added", target, &detail).await?;
    tx.commit().await?;
    Ok(Json(Id { id: row.id }).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    name: Option<String>,
    repo_url: Option<String>,
    labels: Option<String>,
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
    let mut tx = app.db.begin().await?;
    let old = sqlx::query!(
        r#"SELECT name, repo_url, labels, github_repo_id IS NOT NULL AS "github!: bool"
           FROM projects WHERE id = ?"#,
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    if old.github && (form.name.is_some() || form.repo_url.is_some()) {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "name and repository come from GitHub",
        ));
    }
    let changed = [
        ("name", &old.name, &form.name),
        ("repo_url", &old.repo_url, &form.repo_url),
        ("labels", &old.labels, &labels),
    ];
    for (field, was, is) in changed {
        let Some(is) = is.as_ref().filter(|is| *is != was) else {
            continue;
        };
        let detail = format!("{field}: {was} -> {is}");
        let target = audit::project(id);
        audit::record(
            &mut tx,
            audit::by(&user),
            "project_changed",
            target,
            &detail,
        )
        .await?;
    }
    sqlx::query!(
        "UPDATE projects SET name = COALESCE(?, name), repo_url = COALESCE(?, repo_url),
                             labels = COALESCE(?, labels) WHERE id = ?",
        form.name,
        form.repo_url,
        labels,
        id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    source: String,
}

#[derive(Serialize)]
struct StepOutline {
    name: String,
    image: String,
    timeout_secs: Option<u64>,
}

#[derive(Serialize)]
pub struct Checked {
    problem: Option<Problem>,
    steps: Vec<StepOutline>,
}

/// Parses what was typed. Nothing is stored, run or fetched.
pub async fn validate(State(app): State<App>, Json(form): Json<Source>) -> Json<Checked> {
    Json(match parse(&app, &form.source) {
        Ok(p) => Checked {
            problem: None,
            steps: p
                .steps
                .into_iter()
                .map(|s| StepOutline {
                    name: s.name,
                    image: s.image,
                    timeout_secs: s.timeout_secs,
                })
                .collect(),
        },
        Err(problem) => Checked {
            problem: Some(problem),
            steps: Vec::new(),
        },
    })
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
    let mut tx = app.db.begin().await?;
    let old = sqlx::query!(
        r#"SELECT pipeline, github_repo_id IS NOT NULL AS "github!: bool"
           FROM projects WHERE id = ?"#,
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if old.github {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "steps come from .millgate.yml in the repository",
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
        sqlx::query!(
            "UPDATE projects SET pipeline = ? WHERE id = ?",
            form.source,
            id
        )
        .execute(&mut *tx)
        .await?;
        let detail = format!("{was} -> {sha256}, {steps} steps");
        let target = audit::project(id);
        audit::record(
            &mut tx,
            audit::by(&user),
            "pipeline_changed",
            target,
            &detail,
        )
        .await?;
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
