//! Secrets of a project's build steps: the routes that set them. A value is write-only: it is
//! sealed as it arrives, and no route ever returns it.

use super::api::{bad, missing};
use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::Caller;
use super::db::secrets::{self, Listed, Only};
use super::db::{self, Access, Tx};
use super::{App, Fail, now};
use crate::pipeline;
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

/// Most secrets one project holds.
const MAX_SECRETS: usize = 100;
/// Most branch and tag patterns one secret is limited to.
const MAX_LIMITS: usize = 20;
const MAX_VALUE: usize = 16 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    kind: String,
    pattern: String,
}

#[derive(Serialize)]
pub struct View {
    name: String,
    only: Vec<Limit>,
    updated_at: i64,
    updated_by: String,
}

/// What seals the value: it opens for this project under this name, and nowhere else.
fn purpose(project_id: i64, name: &str) -> String {
    format!("project-secret:{project_id}:{name}")
}

pub async fn list(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<View>>, Fail> {
    let listed = secrets::list(&app.store, &Access::of(&user), id).await?;
    let view = |s: Listed| View {
        name: s.name,
        only: s
            .only
            .into_iter()
            .map(|o| Limit {
                kind: o.kind,
                pattern: o.pattern,
            })
            .collect(),
        updated_at: s.updated_at,
        updated_by: s.updated_by,
    };
    Ok(Json(listed.into_iter().map(view).collect()))
}

// No `Debug`: it holds the value.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Set {
    name: String,
    value: String,
    /// Said every time, also when it is empty: who a secret reaches is chosen, not defaulted.
    only: Vec<Limit>,
    #[serde(default)]
    replace: bool,
}

fn check(form: &Set) -> Result<Vec<Only>, Fail> {
    pipeline::secret_name(&form.name).map_err(bad)?;
    if !(crate::mask::MIN..=MAX_VALUE).contains(&form.value.len()) || form.value.contains('\0') {
        return Err(bad("value: 8 bytes to 16 KiB, and no NUL"));
    }
    let fine = |limit: &Limit| {
        matches!(limit.kind.as_str(), "branch" | "tag")
            && (1..=255).contains(&limit.pattern.len())
            && !limit.pattern.chars().any(char::is_control)
    };
    if form.only.len() > MAX_LIMITS || !form.only.iter().all(fine) {
        return Err(bad(
            "only: at most 20 branch or tag patterns, each of 1 to 255 bytes on one line",
        ));
    }
    let mut only: Vec<Only> = form
        .only
        .iter()
        .map(|limit| Only {
            kind: limit.kind.clone(),
            pattern: limit.pattern.clone(),
        })
        .collect();
    only.sort_by(|a, b| (&a.kind, &a.pattern).cmp(&(&b.kind, &b.pattern)));
    only.dedup();
    Ok(only)
}

/// The limits as the audit log shows them.
fn shown(only: &[Only]) -> Vec<String> {
    if only.is_empty() {
        return vec!["every branch, tag and pull request".to_owned()];
    }
    only.iter()
        .map(|o| format!("{} {}", o.kind, o.pattern))
        .collect()
}

async fn entry(
    tx: &Tx,
    user: &Caller,
    action: &str,
    project_id: i64,
    project: &str,
    name: &str,
    changes: Changes,
) -> Result<(), Fail> {
    let entry = Entry::new(action, Actor::user(user))
        .target(Subject::project(project_id, project))
        .project(project_id, project)
        // The sentence's `{value}` where the change holds no new name, as for a deletion.
        .note(name)
        .changes(changes);
    audit::change(tx, entry).await?;
    Ok(())
}

pub async fn set(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Set>,
) -> Result<StatusCode, Fail> {
    let only = check(&form)?;
    let access = Access::of(&user);
    let sealed = app
        .key
        .seal(&purpose(id, &form.name), form.value.as_bytes())?;
    let tx = app.store.begin().await?;
    let project = db::projects::settings(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    if !project.forge && !only.is_empty() {
        return Err(bad(
            "only: a project added by URL has no branches or tags to limit a secret to",
        ));
    }
    let held = secrets::list(&tx, &access, id).await?;
    let old = held.iter().find(|s| s.name == form.name);
    if old.is_some() && !form.replace {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "a secret of this name exists: replace it on purpose",
        ));
    }
    if old.is_none() && held.len() >= MAX_SECRETS {
        return Err(bad("a project holds at most 100 secrets"));
    }
    // The role is asked again by the statement itself, in the transaction of the entry.
    if !secrets::save(&tx, &access, id, &form.name, sealed, &only, now()).await? {
        return Err(missing());
    }
    let mut changes = Changes::default();
    changes.text("name", None, Some(&form.name));
    changes.list(
        "only_for",
        old.map(|s| shown(&s.only)).as_deref(),
        Some(&shown(&only)),
    );
    changes.secret("value");
    let action = match old {
        Some(_) => "secret.replaced",
        None => "secret.created",
    };
    entry(&tx, &user, action, id, &project.name, &form.name, changes).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path((id, name)): Path<(i64, String)>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let project = db::projects::settings(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    if !secrets::delete(&tx, &access, id, &name).await? {
        return Err(missing());
    }
    let mut changes = Changes::default();
    changes.text("name", Some(&name), None);
    let action = "secret.deleted";
    entry(&tx, &user, action, id, &project.name, &name, changes).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
