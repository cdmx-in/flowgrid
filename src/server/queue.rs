//! Run states, leases and which runner may take which run.

use super::audit::{self, Actor, Entry, Subject, events};
use super::db::audit::names;
use super::db::notify;
use super::db::runs;
use super::db::{self, Access, Tx};
use super::repo::Repo;
use super::{App, now, registries, step_secrets};
use crate::pipeline::{self, Pipeline};
use crate::protocol::{Job, JobStep, State};

/// Most runs that may wait at once, in one pool.
const QUEUE_CAP: i64 = 1000;

/// Most checks of one project that may wait for the changes of its refs: the rest are queued
/// as those are taken, and the other projects keep their room.
pub const PROJECT_CHECKS_CAP: usize = 50;

fn lease_end(app: &App) -> i64 {
    now() + app.lease_secs.cast_signed()
}

/// A run to be made. `kind` is `manual`, `branch`, `tag` or `pr`.
#[derive(Clone, Default)]
pub struct NewRun {
    pub project_id: i64,
    pub kind: &'static str,
    /// Branch, tag or pull request number. With the commit, what makes a change unique.
    pub ref_name: String,
    /// The branch built: of the push, or of the pull request's head.
    pub branch: String,
    pub sha: String,
    pub author: String,
    pub message: String,
    /// `''` for a build, else the gate (`gate::SECURITY`).
    pub gate: &'static str,
    /// For a gate: the commit is at the head of the default branch, since then.
    pub on_default_at: Option<i64>,
    /// For a gate: a person asked for it, so nothing drops it while it waits.
    pub by_hand: bool,
    /// `Pipeline::skips`, worked out before the transaction that makes the run: matching paths
    /// is work, and the database is held while it runs. A step it does not reach is in the job.
    pub skips: Vec<String>,
    /// A pull request from a fork: it is never given a secret.
    pub fork: bool,
}

pub enum Plan {
    Run(Pipeline),
    /// The pipeline file is not acceptable.
    Invalid(String),
    /// Recognised and deliberately not run.
    Skipped(&'static str),
}

/// A run that was made: its id, and the state it was made in. A run that is not `queued` has
/// ended before it began, and is counted by `made` once the transaction is kept.
#[derive(Clone, Copy, Debug)]
pub struct Made {
    pub id: i64,
    pub state: &'static str,
}

/// Inside a transaction, so that a change is recorded and its run made, or neither.
/// `None` if the change already has a run. For the poller and the hooks, which have checked what
/// they may do for a project themselves: the run is made as the system.
pub async fn insert(tx: &Tx, run: &NewRun, plan: &Plan) -> anyhow::Result<Option<Made>> {
    insert_as(tx, &Access::system(), run, plan).await
}

async fn insert_as(
    tx: &Tx,
    access: &Access,
    run: &NewRun,
    plan: &Plan,
) -> anyhow::Result<Option<Made>> {
    // A project without a repository address (one imported from Jenkins that had none) has
    // nothing to clone. Whoever makes the run, by hand or on a schedule, it fails here, where
    // it is seen, and never reaches a runner.
    let no_source = runs::repo_url_is_empty(tx, access, run.project_id)
        .await?
        .unwrap_or(false);
    let (state, error, job) = match plan {
        Plan::Run(_) if no_source => (
            "failure",
            "this project has no repository address: add one under Edit project",
            String::new(),
        ),
        Plan::Run(p) => ("queued", "", serde_json::to_string(p)?),
        Plan::Invalid(e) => ("failure", e.as_str(), String::new()),
        Plan::Skipped(why) => ("skipped", *why, String::new()),
    };
    let time = now();
    // A run that is not queued has ended before it began.
    let finished = (state != "queued").then_some(time);
    // Steps only for a run that will run: under a run that ended at once they would stay
    // `queued` for ever, and nothing would ever move them.
    let left_out = run.skips.iter().map(String::as_str);
    let steps: Vec<(&str, &str)> = match plan {
        Plan::Run(pipeline) if state == "queued" => {
            let names = pipeline.steps.iter().map(|s| s.name.as_str());
            std::iter::once(("checkout", ""))
                .chain(names.zip(left_out.chain(std::iter::repeat(""))))
                .collect()
        }
        _ => Vec::new(),
    };
    let new = runs::NewRun {
        project_id: run.project_id,
        state,
        error,
        job: &job,
        kind: run.kind,
        ref_name: &run.ref_name,
        branch: &run.branch,
        sha: &run.sha,
        author: &run.author,
        message: &run.message,
        fork: run.fork,
        now: time,
        finished,
        gate: run.gate,
        // A check has runners of its own.
        pool: if run.gate.is_empty() {
            "build"
        } else {
            run.gate
        },
        on_default_at: run.on_default_at,
        by_hand: run.by_hand,
    };
    let Some(id) = runs::create(tx, access, &new, &steps).await? else {
        return Ok(None);
    };
    let trigger = super::api::trigger(run.kind, &run.ref_name);
    // The state the run was made in, a refused one included: it says `run.failed` or `run.skipped`.
    events::run_created(tx, id, &trigger, state, error).await?;
    Ok(Some(Made { id, state }))
}

/// Counts a run that was made and has already ended: invalid, refused for want of an address, or
/// skipped. Called after the commit, so that a rolled-back change is not counted.
pub fn made(app: &App, run: Made) {
    if run.state != "queued" {
        app.metrics.run_ended(run.state, None);
    }
}

/// Whether the queue of `pool` (`build`, or a gate) is full.
pub async fn full(tx: &Tx, pool: &str) -> db::Result<bool> {
    Ok(runs::queued_total(tx, pool).await? >= QUEUE_CAP)
}

/// A manual run of a project added by URL, of the pipeline as it is now: the run keeps its own
/// copy. With the hash of that text. `None` if there is no such project, or the queue is full.
///
/// Only tests start a run as the system: `queue.rs` is on the list of files that may make that
/// access, so a route that called this would skip the access check without a word.
#[cfg(test)]
pub async fn create(app: &App, project_id: i64) -> anyhow::Result<Option<(i64, String)>> {
    create_as(app, &Access::system(), project_id, None).await
}

/// The same, started by `actor`, who is `access`: the run and the entry that says so are one
/// transaction.
pub async fn create_as(
    app: &App,
    access: &Access,
    project_id: i64,
    actor: Option<&Actor>,
) -> anyhow::Result<Option<(i64, String)>> {
    let tx = app.store.begin().await?;
    // Only a project by URL has a pipeline text of its own.
    let Some(text) = runs::url_pipeline(&tx, access, project_id).await? else {
        return Ok(None);
    };
    if full(&tx, "build").await? {
        return Ok(None);
    }
    let mut run = NewRun {
        project_id,
        kind: "manual",
        ..NewRun::default()
    };
    // Saved text was valid when saved. The server's limits may be lower by now.
    let plan = match pipeline::parse(text.as_bytes(), app.max_step_timeout) {
        // No path is matched here: nothing says what changed in a run started by hand.
        Ok(pipeline) => {
            run.skips = pipeline.skips(pipeline::Change {
                kind: run.kind,
                ref_name: &run.ref_name,
                files: None,
            });
            Plan::Run(pipeline)
        }
        Err(e) => Plan::Invalid(format!("pipeline line {}: {}", e.line, e.message)),
    };
    let made_run = insert_as(&tx, access, &run, &plan).await?;
    let sha256 = super::auth::hash_token(&text);
    if let (Some(Made { id, .. }), Some(actor)) = (made_run, actor)
        && let Some(facts) = names::run_facts(&tx, access, id).await?
    {
        let entry = Entry::new("run.triggered", actor.clone())
            .target(Subject::run(id, facts.number))
            .project(project_id, &facts.project_name)
            .note(&format!("pipeline {sha256}"));
        audit::change(&tx, entry).await?;
    }
    tx.commit().await?;
    if let Some(run) = made_run {
        made(app, run);
    }
    Ok(made_run.map(|run| (run.id, sha256)))
}

/// What happened to a request to run a check again.
pub enum Again {
    Made {
        id: i64,
    },
    /// No such check, or the access may not start one.
    Missing,
    /// It has not ended yet.
    Unfinished,
    Full,
}

/// A second run of a check, for a commit whose first one broke (a scanner or a download
/// failed) or that has an exception now. The new run's verdict is the commit's status.
pub async fn again(
    app: &App,
    access: &Access,
    run_id: i64,
    actor: &Actor,
) -> anyhow::Result<Again> {
    let tx = app.store.begin().await?;
    let Some(first) = db::gate::again(&tx, access, run_id).await? else {
        return Ok(Again::Missing);
    };
    if matches!(first.state.as_str(), "queued" | "running") {
        return Ok(Again::Unfinished);
    }
    // The queue of all, and this project's share of it: see `PROJECT_CHECKS_CAP`.
    if full(&tx, super::gate::SECURITY).await?
        || db::gate::queued(&tx, access, first.project_id).await?.len() >= PROJECT_CHECKS_CAP
    {
        return Ok(Again::Full);
    }
    let run = NewRun {
        project_id: first.project_id,
        // Not tied to the change that made the first: one check per commit does not apply.
        kind: "manual",
        ref_name: first.ref_name,
        branch: first.branch,
        sha: first.sha,
        author: first.author,
        message: first.message,
        gate: super::gate::SECURITY,
        on_default_at: first.on_default_at,
        by_hand: true,
        // A check runs every step of its own pipeline, and none is made for a fork.
        ..NewRun::default()
    };
    let plan = Plan::Run(super::gate::pipeline());
    // The route asked for an operator; the run is made with that access.
    let Some(made_run) = insert_as(&tx, access, &run, &plan).await? else {
        return Ok(Again::Missing);
    };
    if let Some(facts) = names::run_facts(&tx, access, made_run.id).await? {
        let entry = Entry::new("run.triggered", actor.clone())
            .target(Subject::run(made_run.id, facts.number))
            .project(facts.project_id, &facts.project_name)
            .note("the security check, again");
        audit::change(&tx, entry).await?;
    }
    tx.commit().await?;
    made(app, made_run);
    Ok(Again::Made { id: made_run.id })
}

/// Cancels the checks of a project that still wait: its security check was switched off, or
/// its repository was disconnected. A running one ends by itself.
pub async fn cancel_checks(app: &App, project_id: i64) -> anyhow::Result<()> {
    for id in db::gate::queued(&app.store, &Access::system(), project_id).await? {
        end(app, id, "cancelled", "the security check was switched off").await?;
    }
    Ok(())
}

/// Cancels the waiting checks of a ref that has moved on to a commit of its own: see
/// [`db::gate::superseded`].
pub async fn supersede_checks(
    app: &App,
    project_id: i64,
    kind: &str,
    ref_name: &str,
    heads: &str,
) -> anyhow::Result<()> {
    let access = Access::system();
    for id in db::gate::superseded(&app.store, &access, project_id, kind, ref_name, heads).await? {
        end(app, id, "cancelled", db::gate::SUPERSEDED).await?;
    }
    Ok(())
}

fn has_all(have: &str, want: &str) -> bool {
    want.split(',')
        .filter(|w| !w.is_empty())
        .all(|w| have.split(',').any(|h| h == w))
}

/// A job taken from the queue, and what is needed to mint its clone token.
pub struct Claimed {
    pub job: Job,
    /// Where the repository is, for a project that follows one.
    pub repo: Option<Repo>,
}

/// Gives the oldest run this runner may take to it, if it has room.
/// The pipeline of a run as its job has it: without the steps `when` left out. What a step asks
/// the server for is asked for these only, when the job is made and every time after.
pub async fn job_pipeline(
    c: &impl db::Conn,
    access: &Access,
    run_id: i64,
    job: &str,
) -> anyhow::Result<Pipeline> {
    let mut pipeline: Pipeline = serde_json::from_str(job)?;
    // The first row is the checkout.
    let rows = runs::steps(c, access, run_id).await?;
    let mut left_out = rows.iter().skip(1).map(|row| !row.skip_reason.is_empty());
    pipeline.steps.retain(|_| !left_out.next().unwrap_or(false));
    Ok(pipeline)
}

pub async fn claim(app: &App, runner_id: i64) -> anyhow::Result<Option<Claimed>> {
    let time = now();
    let access = Access::runner(runner_id);
    // A runner may take a run when no label of the run's project is missing from its own: a
    // project without labels is open to every runner. Whole words, as the rows are.
    let Some(run) = runs::next_claimable(&app.store, &access, runner_id, time).await? else {
        return Ok(None);
    };
    // The job is made of the steps `when` did not leave out, and of nothing else: what a step
    // asks the server for (an image, secrets, kept files) is asked for these only.
    let pipeline = job_pipeline(&app.store, &access, run.id, &run.job).await?;
    // Secrets are read now, so that a queued run gets today's values, and before the run is
    // taken, so that a failure here leaves no run stuck.
    let asking = step_secrets::For {
        project_id: run.project_id,
        kind: &run.kind,
        ref_name: &run.ref_name,
        fork: run.fork,
        gate: &run.gate,
    };
    let mut limited = false;
    let mut taken = step_secrets::Taken::new();
    // What a login pulls stays on the runner's daemon, where any project the runner serves can
    // run it, by a registry of its own if need be. So only a runner limited to named projects is
    // given one. Fork runs, once built, must never go to such a runner.
    let logins = if run.restricted {
        registries::held(app, &access, &asking).await?
    } else {
        Vec::new()
    };
    let mut steps = Vec::with_capacity(pipeline.steps.len());
    for s in pipeline.steps {
        let resolved = step_secrets::resolve(app, &access, &asking, &s.secrets, &mut taken).await?;
        limited |= resolved.limited;
        let (mut image, mut login, mut refused) = (s.image, None, resolved.refused);
        // Only a script step's image is the pipeline's: the built-in ones are public.
        if s.uses.is_empty() && refused.is_empty() {
            match registries::signed(app, &logins, &image) {
                Ok(Some((full, found))) => (image, login) = (full, Some(found)),
                Ok(None) => {}
                Err(why) => refused = why,
            }
        }
        steps.push(JobStep {
            image,
            script: s.run,
            timeout_secs: s.timeout_secs,
            on_failure: s.on_failure,
            uses: s.uses,
            with: s.with,
            headers: s.headers,
            artifacts: s.artifacts,
            // A step that will not start is sent none.
            secrets: if refused.is_empty() {
                resolved.given
            } else {
                Vec::new()
            },
            refused,
            login,
        });
    }
    // One statement, so that pause, revoke, cancel, capacity and a change of the runner's scope
    // cannot race with the claim. The start is written by the same statement that takes the run.
    let lease = lease_end(app);
    if !runs::take(
        &app.store,
        &access,
        runner_id,
        run.restricted,
        run.id,
        lease,
        time,
    )
    .await?
    {
        return Ok(None);
    }
    // Neither a kind nor a ref's name has a space in it, so no two make one scope.
    let mut cache_scope = format!("{} {}", run.kind, run.ref_name);
    if !run.cache_of.is_empty() {
        cache_scope = format!("{cache_scope} {}", run.cache_of);
    }
    let mut env = vec![("FLOWGRID_RUN_NUMBER", run.number.to_string())];
    if let Some(url) = &app.external_url {
        env.push(("FLOWGRID_RUN_URL", format!("{url}/runs/{}", run.id)));
    }
    if !run.sha.is_empty() {
        env.push(("FLOWGRID_COMMIT", run.sha.clone()));
    }
    match run.kind.as_str() {
        "branch" => env.push(("FLOWGRID_BRANCH", run.branch)),
        "tag" => env.push(("FLOWGRID_TAG", run.ref_name)),
        "pr" => {
            env.push(("FLOWGRID_BRANCH", run.branch));
            env.push(("FLOWGRID_PR_NUMBER", run.ref_name));
        }
        _ => {}
    }
    Ok(Some(Claimed {
        repo: Repo::of(
            &run.forge,
            run.github_installation,
            run.github_repo_id,
            run.bitbucket_repo,
            run.workspace,
        ),
        job: Job {
            run_id: run.id,
            project_id: run.project_id,
            repo_url: run.repo_url,
            commit: run.sha,
            depth: pipeline.depth,
            clone_token: String::new(),
            // A run with a secret that only some refs are to have starts from nothing, whoever
            // could write the cache.
            cache: if limited || !run.gate.is_empty() {
                Vec::new()
            } else {
                pipeline.cache
            },
            cache_scope,
            env: env.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            steps,
            artifact_max: app.artifacts.max,
        },
    }))
}

/// Puts a claimed run back, to be tried again in a minute.
pub async fn give_back(app: &App, run_id: i64, why: &str) -> anyhow::Result<()> {
    let later = now() + 60;
    // Not started: a run that is given back has not begun. The runner's claim has just taken it.
    runs::give_back(&app.store, &Access::system(), run_id, later, why).await?;
    Ok(())
}

/// Extends the leases of the runs the runner says it holds, and returns those it must stop.
pub async fn heartbeat(app: &App, runner_id: i64, held: &[i64]) -> anyhow::Result<Vec<i64>> {
    let lease = lease_end(app);
    let access = Access::runner(runner_id);
    let mut cancel = Vec::new();
    for &id in held {
        let asked = runs::heartbeat(&app.store, &access, runner_id, id, lease).await?;
        if asked.is_none_or(|asked| asked) {
            cancel.push(id);
        }
    }
    Ok(cancel)
}

/// After a restart the runners have had no chance to call: every lease starts again.
pub async fn renew_all(app: &App) -> anyhow::Result<()> {
    runs::renew_all(&app.store, &Access::system(), lease_end(app)).await?;
    Ok(())
}

/// Ends a run that is `queued` or `running`. Unfinished steps end with it.
/// `false` if it had already ended. Whoever asked (a runner that holds the run, the cancel
/// route, the lease expiring, a revoke) has been checked by then: it ends as the system.
pub async fn end(app: &App, run_id: i64, state: &str, error: &str) -> anyhow::Result<bool> {
    end_as(app, &Access::system(), run_id, state, error).await
}

async fn end_as(
    app: &App,
    access: &Access,
    run_id: i64,
    state: &str,
    error: &str,
) -> anyhow::Result<bool> {
    let time = now();
    let tx = app.store.begin().await?;
    let Some(ended) = runs::end(&tx, access, run_id, state, error, time).await? else {
        return Ok(false);
    };
    // In this transaction: a run that ended has its messages queued, and one that did not has none.
    if let Err(error) = notify::enqueue(&tx, access, run_id, state).await {
        tracing::warn!(
            error = format!("{error:#}"),
            run_id,
            "notifications not queued"
        );
    }
    tx.commit().await?;
    app.maskers.forget(run_id);
    app.metrics
        .run_ended(state, ended.started_at.map(|s| time - s));
    for step in &ended.steps {
        app.metrics.step_ended(step);
    }
    app.notify.wake();
    tracing::info!(run_id, state, "run ended");
    events::run_ended(app, run_id, state, error).await;
    Ok(true)
}

pub async fn finish(app: &App, run_id: i64, state: State, error: &str) -> anyhow::Result<()> {
    // A check is not its runner's to pass.
    let (state, error) = super::gate::verdict(app, run_id, state, error).await?;
    end(app, run_id, state.as_str(), &error).await?;
    // What the model makes of a check's findings. It changes nothing above, and nothing waits.
    super::triage::start(app.clone(), run_id);
    Ok(())
}

/// A queued run is cancelled at once. A running one when its runner hears of it.
///
/// Only tests cancel as the system, for the reason `create` gives.
#[cfg(test)]
pub async fn cancel(app: &App, run_id: i64) -> anyhow::Result<()> {
    cancel_as(app, &Access::system(), run_id, None).await
}

/// The same, asked for by `actor`, who is `access`: the request and the entry that says so are
/// one transaction.
pub async fn cancel_as(
    app: &App,
    access: &Access,
    run_id: i64,
    actor: Option<&Actor>,
) -> anyhow::Result<()> {
    let tx = app.store.begin().await?;
    runs::request_cancel(&tx, access, run_id).await?;
    let state = runs::state_of(&tx, access, run_id).await?;
    let queued = state.as_deref() == Some("queued");
    if let (Some(actor), Some("queued" | "running")) = (actor, state.as_deref())
        && let Some(facts) = names::run_facts(&tx, access, run_id).await?
    {
        let entry = Entry::new("run.cancel_requested", actor.clone())
            .target(Subject::run(run_id, facts.number))
            .project(facts.project_id, &facts.project_name);
        audit::change(&tx, entry).await?;
    }
    tx.commit().await?;
    if queued {
        end_as(app, access, run_id, "cancelled", "").await?;
    }
    Ok(())
}

pub async fn expire(app: &App) -> anyhow::Result<()> {
    for id in runs::expired(&app.store, &Access::system(), now()).await? {
        end(app, id, "lost", "the runner stopped responding").await?;
    }
    Ok(())
}

pub use super::db::runs::Waiter;

/// Why a run of this pool, with these labels, has not started, from the runners as they are. A
/// runner counts as online while a lease it renewed would still be valid, so `cutoff` is now
/// minus a lease.
pub fn why_waiting(runners: &[Waiter], pool: &str, labels: &str, cutoff: i64) -> String {
    let runners: Vec<_> = runners.iter().filter(|r| r.pool == pool).collect();
    // The labels say what a build needs: a gate has its pool instead.
    let (runner, labels) = match pool {
        "build" => ("runner".to_owned(), labels),
        pool => (format!("{pool} runner"), ""),
    };
    let serving: Vec<_> = runners.iter().filter(|r| r.serves).collect();
    let current = |r: &Waiter| u32::try_from(r.protocol).is_ok_and(crate::protocol::supported);
    let online: Vec<_> = serving
        .iter()
        .filter(|r| r.last_seen >= cutoff && current(r))
        .collect();
    let matching: Vec<_> = online
        .iter()
        .filter(|r| has_all(&r.labels, labels))
        .collect();
    if runners.is_empty() {
        format!("no {runner} is registered")
    } else if serving.is_empty() {
        format!("no {runner} serves this project")
    } else if !serving.iter().any(|r| current(r)) {
        format!("every {runner} is outdated: upgrade it")
    } else if online.is_empty() {
        format!("no {runner} is online")
    } else if matching.is_empty() {
        // Stored as "a,b": read as words, and so that it can wrap.
        format!(
            "no online {runner} has every label: {}",
            labels.replace(',', ", ")
        )
    } else if matching.iter().all(|r| r.paused) {
        format!("every matching {runner} is paused")
    } else {
        format!("every matching {runner} is busy")
    }
}

/// A run queued this long has something to wait for: what it is is worth keeping.
const WAITED_SECS: i64 = 10;

/// Keeps why each waiting run waits, so that it can still be told once it has started.
pub async fn note_waiting(app: &App) -> anyhow::Result<()> {
    let system = Access::system();
    let mut reasons = std::collections::HashMap::new();
    for run in runs::queued_before(&app.store, &system, now() - WAITED_SECS).await? {
        let key = (run.project_id, run.pool, run.labels);
        if !reasons.contains_key(&key) {
            let why = waiting_reason(app, key.0, &key.1, &key.2).await?;
            reasons.insert(key.clone(), why);
        }
        runs::set_waited(&app.store, &system, run.id, &reasons[&key]).await?;
    }
    Ok(())
}

/// Why a queued run has not started, for the run page. Asked for a run the caller has been
/// shown, so as the system.
pub async fn waiting_reason(
    app: &App,
    project_id: i64,
    pool: &str,
    labels: &str,
) -> anyhow::Result<String> {
    let cutoff = now() - app.lease_secs.cast_signed();
    let runners = runs::waiters(&app.store, &Access::system(), project_id).await?;
    Ok(why_waiting(&runners, pool, labels, cutoff))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::access_tests::user;
    use crate::server::tests::{page, test_app};
    use crate::server::{fixtures, router};
    use anyhow::Context;
    use axum::http::StatusCode;
    use tower::ServiceExt;

    const STEPS: &str = "steps: [{name: a, image: alpine, run: a}]";

    #[test]
    fn a_runner_needs_every_requested_label() {
        assert!(has_all("arm64,linux", "linux"));
        assert!(has_all("", ""));
        assert!(has_all("linux", ""));
        assert!(!has_all("linux", "linux,arm64"));
        assert!(!has_all("linux2", "linux"));
        assert!(!has_all("linux", "linux2"));
        assert!(!has_all("", "linux"));
        // Supersets, subsets and other orders.
        assert!(has_all("a,b,c,d", "d,a"));
        assert!(!has_all("a,b", "a,b,c"));
        assert!(has_all("b,a", "a,b"));
    }

    fn waiter(labels: &str) -> Waiter {
        Waiter {
            pool: "build".into(),
            labels: labels.into(),
            paused: false,
            protocol: i64::from(crate::protocol::VERSION),
            last_seen: 100,
            serves: true,
        }
    }

    #[test]
    fn a_waiting_run_is_told_what_it_waits_for() {
        let cutoff = 50;
        let why = |runners: &[Waiter], labels| why_waiting(runners, "build", labels, cutoff);
        assert_eq!(why(&[], "a"), "no runner is registered");
        let others = Waiter {
            serves: false,
            ..waiter("")
        };
        assert_eq!(why(&[others], ""), "no runner serves this project");
        let old = Waiter {
            last_seen: 10,
            ..waiter("")
        };
        assert_eq!(why(&[old], ""), "no runner is online");
        let outdated = Waiter {
            protocol: 1,
            ..waiter("")
        };
        assert_eq!(why(&[outdated], ""), "every runner is outdated: upgrade it");
        // Online, but without a label: the project's labels are listed as they are given.
        assert_eq!(
            why(&[waiter("linux")], "arm64,linux"),
            "no online runner has every label: arm64, linux"
        );
        // A label is a whole word: `linux2` is not `linux`.
        assert_eq!(
            why(&[waiter("linux2")], "linux"),
            "no online runner has every label: linux"
        );
        // A runner that has them all, or a project that asks for none.
        assert_eq!(
            why(&[waiter("arm64,linux,x")], "arm64,linux"),
            "every matching runner is busy"
        );
        assert_eq!(why(&[waiter("")], ""), "every matching runner is busy");
        let paused = Waiter {
            paused: true,
            ..waiter("linux")
        };
        assert_eq!(
            why(&[paused, waiter("arm64")], "linux"),
            "every matching runner is paused"
        );
    }

    async fn queued(app: &App, project: i64) -> anyhow::Result<i64> {
        let (id, _) = create(app, project).await?.context("no run was made")?;
        Ok(id)
    }

    #[tokio::test]
    async fn a_runner_takes_a_run_only_when_it_has_every_label_of_its_project() -> anyhow::Result<()>
    {
        let (app, dir) = test_app().await?;
        // (labels of the project, labels of the runner, whether the runner may take the run)
        let cases = [
            ("", "", true),
            ("", "linux", true),
            ("linux", "", false),
            ("linux", "linux", true),
            ("linux", "arm64,linux", true),
            ("arm64,linux", "linux", false),
            ("arm64,linux", "linux,arm64", true),
            ("gpu,linux,x86", "extra,gpu,linux,x86", true),
            ("gpu,linux,x86", "gpu,x86", false),
            ("a.b_c-1", "a.b_c-1", true),
            // Whole words only.
            ("linux", "linux2", false),
            ("linux2", "linux", false),
            ("linux", "linux-arm64", false),
            ("x", "xx,x1", false),
        ];
        for (n, (want, have, takes)) in cases.into_iter().enumerate() {
            let project =
                fixtures::project(&app.db, &format!("p{n}"), "https://h/r", want, STEPS).await?;
            let runner =
                fixtures::runner(&app.db, &format!("r{n}"), have, 1, &format!("h{n}")).await?;
            queued(&app, project).await?;
            let took = claim(&app, runner).await?.is_some();
            assert_eq!(took, takes, "project [{want}], runner [{have}]");
            // The next case starts without the runs of this one.
            sqlx::query("DELETE FROM runs").execute(&app.db).await?;
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// The conditions are worked out before the transaction: making the run takes what was
    /// worked out, and matches nothing itself.
    #[tokio::test]
    async fn making_a_run_takes_the_reasons_it_is_given() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let project = fixtures::project(&app.db, "p", "https://h/r", "", STEPS).await?;
        let file = b"steps: [{name: a, image: alpine, run: a}, {name: b, image: alpine, run: b}]";
        let pipeline = pipeline::parse(file, 3600).ok().context("pipeline")?;
        let run = NewRun {
            project_id: project,
            kind: "manual",
            // None for `b`: a step the reasons do not reach is in the job.
            skips: vec!["as told".into()],
            ..NewRun::default()
        };
        let tx = app.store.begin().await?;
        insert(&tx, &run, &Plan::Run(pipeline)).await?;
        tx.commit().await?;
        let reasons: Vec<String> =
            sqlx::query_scalar("SELECT skip_reason FROM steps ORDER BY step_index")
                .fetch_all(&app.db)
                .await?;
        assert_eq!(reasons, ["", "as told", ""]);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// A step `when` leaves out is in no job, and the runner numbers the steps of the job.
    #[tokio::test]
    async fn a_step_left_out_is_in_no_job_and_takes_no_report() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let file = "steps:\n\
            - {name: a, image: alpine, run: a, when: {trigger: push}}\n\
            - {name: b, image: alpine, run: b}\n\
            - {name: c, image: alpine, run: c, when: {tag: 'v*'}}\n\
            - {name: d, image: alpine, run: d, when: {branch: main, paths: docs/**}}\n";
        let project = fixtures::project(&app.db, "p", "https://h/r", "", file).await?;
        let hash = crate::server::auth::hash_token("fgr_t");
        let runner = fixtures::runner(&app.db, "r", "", 1, &hash).await?;
        let run = queued(&app, project).await?;
        let job = claim(&app, runner).await?.context("no job")?.job;
        let scripts: Vec<_> = job.steps.iter().map(|s| s.script.as_str()).collect();
        assert_eq!(scripts, ["b", "d"]);

        let send = |path: String, body: &'static str| {
            let app = app.clone();
            async move {
                let request =
                    axum::http::Request::post(format!("/api/v1/runner/runs/{run}/{path}"))
                        .header("flowgrid-protocol", crate::protocol::VERSION.to_string())
                        .header("authorization", "Bearer fgr_t")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(body))?;
                anyhow::Ok(router(app).oneshot(request).await?.status())
            }
        };
        let done = r#"{"state":"success","exit_code":0}"#;
        // The runner's 1 is the job's first step, `b`; its 2 is `d`.
        assert_eq!(send("steps/1".into(), done).await?, StatusCode::OK);
        let running = r#"{"state":"running","exit_code":null}"#;
        assert_eq!(send("steps/2".into(), running).await?, StatusCode::OK);
        let log = "steps/2/log?offset=0".to_owned();
        assert_eq!(send(log, "hello").await?, StatusCode::OK);
        for gone in ["steps/3", "steps/-1"] {
            assert_eq!(send(gone.into(), done).await?, StatusCode::NOT_FOUND);
        }
        let steps: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT name, state, skip_reason FROM steps WHERE run_id = ? ORDER BY step_index",
        )
        .bind(run)
        .fetch_all(&app.db)
        .await?;
        let row = |name: &str, state: &str, why: &str| (name.into(), state.into(), why.into());
        assert_eq!(
            steps,
            [
                row("checkout", "queued", ""),
                row("a", "skipped", "only on push"),
                row("b", "success", ""),
                row("c", "skipped", "only for tag v*"),
                row("d", "running", ""),
            ]
        );
        assert!(dir.join(format!("logs/{run}-4.log")).exists());

        // The page says why, and the run of what is left ends like any other.
        let (_, admin) = user(&app, "admin", true).await?;
        let response = router(app.clone())
            .oneshot(page(&format!("/api/v1/runs/{run}"), &admin)?)
            .await?;
        let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
        let json: serde_json::Value = serde_json::from_slice(&body)?;
        assert_eq!(json["steps"][1]["skip_reason"], "only on push");
        assert_eq!(json["steps"][4]["log"], "hello");
        end(&app, run, "success", "").await?;
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn the_oldest_run_the_runner_may_take_goes_first() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let gpu = fixtures::project(&app.db, "gpu", "https://h/r", "gpu", STEPS).await?;
        let open = fixtures::project(&app.db, "open", "https://h/r", "", STEPS).await?;
        let first = queued(&app, gpu).await?;
        let second = queued(&app, open).await?;
        let plain = fixtures::runner(&app.db, "plain", "linux", 4, "a").await?;
        let big = fixtures::runner(&app.db, "big", "gpu,linux", 4, "b").await?;
        // The plain runner passes over the run it cannot take, and takes the next.
        let job = claim(&app, plain).await?.context("nothing for plain")?.job;
        assert_eq!(job.run_id, second);
        assert!(claim(&app, plain).await?.is_none());
        let job = claim(&app, big).await?.context("nothing for big")?.job;
        assert_eq!(job.run_id, first);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn the_run_page_says_which_labels_nobody_online_has() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let (_, admin) = user(&app, "admin", true).await?;
        // Typed in this order, listed sorted.
        let project = fixtures::project(&app.db, "p", "https://h/r", "linux,arm64", STEPS).await?;
        let run = queued(&app, project).await?;
        let note = || async {
            let response = router(app.clone())
                .oneshot(page(&format!("/api/v1/runs/{run}"), &admin)?)
                .await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
            let json: serde_json::Value = serde_json::from_slice(&body)?;
            anyhow::Ok(json["note"].as_str().unwrap_or_default().to_owned())
        };
        assert_eq!(note().await?, "Waiting: no runner is registered.");
        let runner = fixtures::runner(&app.db, "r", "linux", 1, "h").await?;
        sqlx::query("UPDATE runners SET last_seen_at = ? WHERE id = ?")
            .bind(now())
            .bind(runner)
            .execute(&app.db)
            .await?;
        assert_eq!(
            note().await?,
            "Waiting: no online runner has every label: arm64, linux."
        );
        fixtures::runner_labels(&app.db, runner, "arm64").await?;
        assert_eq!(note().await?, "Waiting: every matching runner is busy.");
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn the_tables_hold_each_label_once_and_refuse_what_the_api_refuses() -> anyhow::Result<()>
    {
        let (app, dir) = test_app().await?;
        let project = fixtures::project(&app.db, "p", "https://h/r", "", STEPS).await?;
        let runner = fixtures::runner(&app.db, "r", "", 1, "h").await?;
        let long = "x".repeat(33);
        for bad in [
            "Linux",
            "LINUX",
            "a b",
            "a,b",
            "",
            "ünï",
            "a/b",
            "<x>",
            long.as_str(),
        ] {
            for (sql, owner) in [
                (
                    "INSERT INTO runner_labels (runner_id, label) VALUES (?, ?)",
                    runner,
                ),
                (
                    "INSERT INTO project_labels (project_id, label) VALUES (?, ?)",
                    project,
                ),
            ] {
                let refused = sqlx::query(sql)
                    .bind(owner)
                    .bind(bad)
                    .execute(&app.db)
                    .await;
                assert!(refused.is_err(), "{sql} took {bad:?}");
            }
        }
        // The longest and the odd characters that are allowed.
        let longest = "x".repeat(32);
        for good in ["a.b_c-9", longest.as_str()] {
            sqlx::query("INSERT INTO runner_labels (runner_id, label) VALUES (?, ?)")
                .bind(runner)
                .bind(good)
                .execute(&app.db)
                .await?;
        }
        // A label is there once, whatever is written.
        let twice =
            sqlx::query("INSERT INTO runner_labels (runner_id, label) VALUES (?, 'a.b_c-9')")
                .bind(runner)
                .execute(&app.db)
                .await;
        assert!(twice.is_err());
        let tx = app.store.begin().await?;
        crate::server::db::runners::set_labels(&tx, runner, "b,a,b,a").await?;
        tx.commit().await?;
        let labels: Vec<String> = sqlx::query_scalar(
            "SELECT label FROM runner_labels WHERE runner_id = ? ORDER BY label",
        )
        .bind(runner)
        .fetch_all(&app.db)
        .await?;
        assert_eq!(labels, ["a", "b"]);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
