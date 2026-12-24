//! Secrets of a project's build steps: the routes that set them, and who gets which. A value is
//! write-only: it is sealed as it arrives, no route returns it, and it is opened only for the
//! runner that takes a run which may have it.

use super::api::{bad, missing};
use super::audit::events;
use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::Caller;
use super::db::runs;
use super::db::secrets::{self, Listed, Only, Sealed};
use super::db::{self, Access, Tx};
use super::{App, Fail, now, registries};
use crate::mask::Masker;
use crate::pipeline::{self, Pipeline};
use crate::protocol::{Job, Secret};
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

/// Most secrets one project holds.
const MAX_SECRETS: usize = 100;
/// Most branch and tag patterns one secret is limited to.
const MAX_LIMITS: usize = 20;
const MAX_VALUE: usize = 16 * 1024;
/// Most bytes of values one run is given, each secret counted once: the server holds every form
/// of them in memory, to mask the run's log.
const MAX_RUN_BYTES: usize = 128 * 1024;

/// What a run has been given so far: the bytes of each secret, by name.
pub type Taken = BTreeMap<String, usize>;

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

/// What says whether a run may have a secret.
pub struct For<'a> {
    pub project_id: i64,
    /// `manual`, `branch`, `tag` or `pr`.
    pub kind: &'a str,
    /// The branch, the tag or the pull request's number.
    pub ref_name: &'a str,
    /// A pull request from a fork.
    pub fork: bool,
    /// `""`, or the gate this run judges: such a run builds what nobody has reviewed.
    pub gate: &'a str,
}

/// What one step gets.
#[derive(Default)]
pub struct Resolved {
    pub given: Vec<Secret>,
    /// `""`, or why the step is not to run. It is given nothing then.
    pub refused: String,
    /// One of the given is limited to branches or tags.
    pub limited: bool,
}

/// The secrets a step lists, as the run may have them now. A name that is not set, or not for
/// this run, refuses the step: to run it without would hide the mistake. So does one that would
/// take the run past [`MAX_RUN_BYTES`]. Call it step by step, with the same `taken`.
pub async fn resolve(
    app: &App,
    access: &Access,
    run: &For<'_>,
    names: &[String],
    taken: &mut Taken,
) -> anyhow::Result<Resolved> {
    let mut resolved = Resolved::default();
    if names.is_empty() {
        return Ok(resolved);
    }
    let held = secrets::sealed(&app.store, access, run.project_id).await?;
    // A step that is refused takes nothing, so it counts for nothing.
    let mut after = taken.clone();
    for name in names {
        let found = one(app, run, &held, name).and_then(|(value, limited)| {
            after.insert(name.clone(), value.len());
            if after.values().sum::<usize>() > MAX_RUN_BYTES {
                return Err(format!(
                    "secret {name} takes this run past 128 KiB of secrets, \
                     the most one run is given"
                ));
            }
            Ok((value, limited))
        });
        match found {
            Ok((value, limited)) => {
                resolved.given.push(Secret {
                    name: name.clone(),
                    value,
                });
                resolved.limited |= limited;
            }
            Err(why) => {
                return Ok(Resolved {
                    refused: why,
                    ..Resolved::default()
                });
            }
        }
    }
    *taken = after;
    Ok(resolved)
}

/// The value of one, and whether it is a limited one; or why the run does not get it.
fn one(app: &App, run: &For<'_>, held: &[Sealed], name: &str) -> Result<(String, bool), String> {
    // Before the name is looked up: a fork learns nothing of which secrets there are.
    if run.fork {
        return Err(format!("secret {name}: a fork's pull request gets none"));
    }
    if !run.gate.is_empty() {
        return Err(format!("secret {name}: a gate run gets none"));
    }
    let Some(secret) = held.iter().find(|s| s.name == name) else {
        return Err(format!("secret {name} is not set"));
    };
    let allowed = secret.only.is_empty()
        || secret
            .only
            .iter()
            .any(|o| ref_matches(&o.kind, &o.pattern, run.kind, run.ref_name));
    if !allowed {
        let only: Vec<String> = secret
            .only
            .iter()
            .map(|o| format!("{} {}", o.kind, o.pattern))
            .collect();
        return Err(format!("secret {name} is only for {}", only.join(", ")));
    }
    // Not given back to the queue: with the wrong master key it would be tried for ever.
    app.key
        .open(&purpose(run.project_id, name), &secret.value)
        .ok()
        .and_then(|plain| String::from_utf8(plain).ok())
        .map(|value| (value, !secret.only.is_empty()))
        .ok_or_else(|| {
            format!("secret {name} cannot be read with this server's master key: set it again")
        })
}

/// Whether a ref is one that the limit `(limit, pattern)` names: `limit` is `branch` or `tag`,
/// `*` in the pattern is any text (`/` too), the rest is itself. `kind` and `ref_name` are a
/// run's. A pull request and a run started by hand are neither, so no limit names them.
// ponytail: the same as `pipeline::ref_matches` of the run conditions; keep the one when both are in.
fn ref_matches(limit: &str, pattern: &str, kind: &str, ref_name: &str) -> bool {
    matches!(limit, "branch" | "tag") && limit == kind && glob(pattern, ref_name)
}

/// Whether `text` is the pattern, where `*` is any text (`/` too) and the rest is itself.
pub fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let Some(last) = parts.next_back() else {
        return rest.is_empty(); // no `*` at all
    };
    for part in parts {
        let Some(found) = rest.find(part) else {
            return false;
        };
        rest = &rest[found + part.len()..];
    }
    rest.ends_with(last)
}

/// After a claim is answered for: records which secrets and registry logins went to the runner.
pub async fn sent(app: &App, runner_id: i64, job: &Job) {
    let secrets = job.steps.iter().flat_map(|step| &step.secrets);
    let logins = job.steps.iter().filter_map(|step| step.login.as_ref());
    let mut names: Vec<String> = secrets
        .map(|secret| secret.name.clone())
        .chain(logins.map(|login| format!("{} as {}", login.registry, login.username)))
        .collect();
    names.sort_unstable();
    names.dedup();
    if !names.is_empty() {
        events::secrets_sent(app, job.run_id, runner_id, &names.join(", ")).await;
    }
}

/// The maskers of the runs that are running, by run.
#[derive(Default)]
pub struct Maskers(Mutex<HashMap<i64, Arc<Masker>>>);

impl Maskers {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Arc<Masker>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn keep<'a>(
        &self,
        run_id: i64,
        values: impl IntoIterator<Item = &'a str>,
    ) -> anyhow::Result<Arc<Masker>> {
        let masker = Arc::new(Masker::new(values)?);
        self.lock().insert(run_id, masker.clone());
        Ok(masker)
    }

    #[cfg(test)]
    pub fn kept(&self) -> usize {
        self.lock().len()
    }

    /// The run has ended: nothing more is taken for its log.
    pub fn forget(&self, run_id: i64) {
        self.lock().remove(&run_id);
    }
}

/// Keeps what the server hides in what a run's runner sends: what the run was given, and no
/// more, or a pipeline could test its guesses at a secret by printing them.
pub fn hide(app: &App, job: &Job) -> anyhow::Result<()> {
    app.maskers.keep(job.run_id, job.masked())?;
    Ok(())
}

/// The masker of a run. After a restart there is none: it is made again, by the rules of the
/// claim, from the values of now.
pub async fn masker(app: &App, access: &Access, run_id: i64) -> anyhow::Result<Arc<Masker>> {
    if let Some(masker) = app.maskers.lock().get(&run_id) {
        return Ok(masker.clone());
    }
    // A run that has ended is not kept: nothing would ever drop its masker.
    let Some(run) = runs::built(&app.store, access, run_id).await? else {
        return Ok(Arc::default());
    };
    let mut values = Vec::new();
    if !run.job.is_empty() {
        let pipeline: Pipeline = serde_json::from_str(&run.job)?;
        let asking = For {
            project_id: run.project_id,
            kind: &run.kind,
            ref_name: &run.ref_name,
            fork: run.fork,
            gate: "",
        };
        // Step by step, as the claim decided it.
        // ponytail: a secret deleted since then refuses its step here, so the step's others are
        // no longer hidden by the server. The runner still hides them.
        let mut taken = Taken::new();
        let logins = registries::held(app, access, &asking).await?;
        for step in &pipeline.steps {
            let resolved = resolve(app, access, &asking, &step.secrets, &mut taken).await?;
            values.extend(resolved.given.into_iter().map(|secret| secret.value));
            if step.uses.is_empty()
                && let Ok(Some((_, login))) = registries::signed(app, &logins, &step.image)
            {
                values.push(login.password);
            }
        }
    }
    // ponytail: the clone token of before the restart is not known here. The runner masks it.
    app.maskers.keep(run_id, values.iter().map(String::as_str))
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
    // Spaces and newlines at the ends do not count: what is left without them is masked too.
    if form.value.as_bytes().trim_ascii().len() < crate::mask::MIN
        || form.value.len() > MAX_VALUE
        || form.value.contains('\0')
    {
        return Err(bad(
            "value: 8 bytes to 16 KiB, not counting spaces at the ends for the 8, and no NUL",
        ));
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
    // A project disconnected from its forge can name no branch: a replace would drop the limits.
    if !project.forge && old.is_some_and(|s| !s.only.is_empty()) {
        return Err(bad(
            "this secret is limited to branches or tags, which a project added by URL has not: \
             delete it and add it again",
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
