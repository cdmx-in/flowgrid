//! Change detection: list branches, tags and pull requests, compare with what was seen
//! last, make one run per change, and tell the forge how each run went. The same code serves
//! GitHub and Bitbucket Cloud (`repo.rs` holds what differs). A webhook only asks for a
//! repository to be polled now (`ask`), and a repository whose hook has delivered is polled
//! rarely (`interval`). Nothing here reads a webhook's payload.

use super::db::runs::{self, Like};
use super::db::{self, Access};
use super::queue::PROJECT_CHECKS_CAP;
use super::repo::{Repo, Status};
use super::{App, gate, hooks, now, queue};
use crate::forge::{Error, answers, other};
use crate::pipeline;
use anyhow::Context;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// What the sealed private key is bound to.
pub const KEY_PURPOSE: &str = "github_app.private_key";
/// A token that proves we are the app. The key is opened for each, and not kept.
pub async fn jwt(app: &App) -> anyhow::Result<String> {
    let creds = db::github::credentials(&app.store)
        .await?
        .context("GitHub is not connected")?;
    let pem = String::from_utf8(app.key.open(KEY_PURPOSE, &creds.private_key)?)?;
    crate::forge::github::jwt(&creds.client_id, &pem)
}

/// For one checkout: a token for this repository, reading its content, nothing else, and
/// where the repository is now. The URL a run was queued under is not trusted.
pub async fn clone_access(
    app: &App,
    installation: i64,
    repo: i64,
) -> anyhow::Result<(String, String)> {
    let jwt = jwt(app).await?;
    let read = json!({"contents": "read"});
    let token = app
        .github
        .mint(&jwt, installation, Some(repo), read)
        .await?;
    let name = app.github.name_of(repo, &token).await?;
    Ok((token, format!("https://github.com/{name}")))
}

pub struct Project {
    pub id: i64,
    pub full_name: String,
    pub repo: Repo,
    pub baselined: bool,
    /// A hook is registered and has delivered, so polling is only a safety net.
    pub hooked: bool,
    /// A hook is registered, whether or not it has delivered.
    pub has_hook: bool,
    /// Whether every new commit gets a security run.
    pub security_gate: bool,
}

/// What the poller remembers between rounds. In memory: after a restart everything is polled
/// once, which also catches what a hook missed while the server was down.
#[derive(Default)]
pub struct Clock {
    /// Repositories a hook asked for and that were not polled since.
    pub asked: HashSet<i64>,
    /// Project to when it was last polled.
    pub polled: HashMap<i64, i64>,
    /// Project to when it was last polled because a hook asked.
    pub hook_polled: HashMap<i64, i64>,
    /// Project to when a hook was last registered for it, or tried.
    pub hook_tried: HashMap<i64, i64>,
    /// Project to the default branch of its repository, and when the forge was asked.
    pub default_branches: HashMap<i64, (String, i64)>,
    /// Refs, at a commit, whose build is dealt with and whose check still waits for room: the
    /// pipeline file is not fetched again at every poll, which the forge would count.
    pub built: HashSet<(i64, &'static str, String, String)>,
    /// Correctly signed deliveries of the last hour, by signature, to drop exact replays.
    pub deliveries: HashMap<String, i64>,
    /// What Bitbucket may be asked for watching, polls by timer and polls a hook asked for.
    pub bitbucket: Bucket,
}

/// How long the name of a default branch is believed.
const DEFAULT_BRANCH_KEEP_SECS: i64 = 3600;

/// How long a delivery is remembered, and how many are.
const DELIVERY_KEEP_SECS: i64 = 3600;
const DELIVERY_MAX: usize = 4096;

impl Clock {
    /// `false` if this very delivery, byte for byte, was seen within the hour: a replay, or the
    /// forge trying again. Only correctly signed ones are asked about, so only the forge fills
    /// this, and it is cleared if it ever fills up.
    pub fn fresh(&mut self, tag: &[u8], time: i64) -> bool {
        let key: String = tag.iter().map(|b| format!("{b:02x}")).collect();
        if self.deliveries.len() >= DELIVERY_MAX {
            self.deliveries
                .retain(|_, at| time - *at < DELIVERY_KEEP_SECS);
            if self.deliveries.len() >= DELIVERY_MAX {
                self.deliveries.clear();
            }
        }
        match self.deliveries.get(&key) {
            Some(at) if time - *at < DELIVERY_KEEP_SECS => false,
            _ => {
                self.deliveries.insert(key, time);
                true
            }
        }
    }
}

/// Bitbucket's budget for watching, as a token bucket: `BITBUCKET_WATCH` requests an hour and
/// a burst of `BITBUCKET_BURST`, so that no hour sees more than the two together. Every poll of
/// a Bitbucket repository takes `BITBUCKET_COST` from it, whether the timer or a hook asked.
pub struct Bucket {
    pub tokens: f64,
    pub at: i64,
}

impl Default for Bucket {
    fn default() -> Self {
        Self {
            tokens: BITBUCKET_BURST,
            at: now(),
        }
    }
}

impl Bucket {
    /// Takes `n`, or says in how many seconds there will be that many.
    pub fn take(&mut self, n: f64, time: i64) -> Result<(), i64> {
        let rate = BITBUCKET_WATCH as f64 / 3600.0;
        self.tokens = (self.tokens + (time - self.at).max(0) as f64 * rate).min(BITBUCKET_BURST);
        self.at = time;
        if self.tokens >= n {
            self.tokens -= n;
            return Ok(());
        }
        Err(((n - self.tokens) / rate).ceil() as i64)
    }
}

// Seconds between two polls of one repository, by what is known of its hook. With a hook
// that has delivered, polling is a safety net for lost deliveries. Without one it is the
// only way a change is seen.
//
//                 | no proven hook                                  | proven hook
//  GitHub         | --poll-secs: an unchanged repository costs      | 15 minutes
//                 | no rate limit (conditional requests)            |
//  Bitbucket      | --poll-secs, not faster than 700 requests an    | 1 hour
//                 | hour allow for all such repositories            |
const GITHUB_SAFETY_SECS: u64 = 15 * 60;
const BITBUCKET_SAFETY_SECS: u64 = 60 * 60;
/// Requests an hour kept for watching: 1,000 less 300 for what runs cost (PLAN.md).
const BITBUCKET_WATCH: u64 = 700;
/// One poll of a Bitbucket repository: branches, tags and pull requests, one page each.
const BITBUCKET_COST: u64 = 3;
/// How many requests the bucket holds at most: twenty polls.
const BITBUCKET_BURST: f64 = 60.0;

/// The fewest seconds between polls of a Bitbucket repository without a proven hook, when
/// there are `unhooked` of them and `hooked` that are polled once an hour.
fn bitbucket_floor(unhooked: u64, hooked: u64) -> u64 {
    let left = BITBUCKET_WATCH
        .saturating_sub(BITBUCKET_COST * hooked)
        .max(BITBUCKET_COST);
    (BITBUCKET_COST * unhooked * 3600).div_ceil(left)
}

fn interval(project: &Project, poll_secs: u64, floor: u64) -> u64 {
    match (&project.repo, project.hooked) {
        (Repo::Github { .. }, true) => poll_secs.max(GITHUB_SAFETY_SECS),
        (Repo::Bitbucket { .. }, true) => poll_secs.max(BITBUCKET_SAFETY_SECS),
        (Repo::Github { .. }, false) => poll_secs,
        (Repo::Bitbucket { .. }, false) => poll_secs.max(floor),
    }
}

/// The fewest seconds between two polls that hooks asked for. A replayed delivery, or a busy
/// repository, can cost no more than this allows.
// ponytail: a replayed delivery is not remembered, so one captured delivery can still cost a
// fetch every gap. Keep a ring of recent signatures if that ever matters.
fn gap(repo: &Repo) -> i64 {
    match repo {
        Repo::Github { .. } => 5,
        Repo::Bitbucket { .. } => 30,
    }
}

/// A hook says this project changed. It is polled at the next round, which starts now.
pub fn ask(app: &App, project: i64) {
    if let Ok(mut clock) = app.clock.lock() {
        clock.asked.insert(project);
    }
    app.poll_now.notify_one();
}

/// Every project that follows a forge and the access sees, or just this one.
pub async fn load(app: &App, access: &Access, only: Option<i64>) -> anyhow::Result<Vec<Project>> {
    let rows = db::forge::followed(&app.store, access, only).await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            Some(Project {
                id: r.id,
                full_name: r.full_name,
                repo: Repo::of(
                    &r.forge,
                    r.installation,
                    r.github_repo_id,
                    r.bitbucket_uuid,
                    r.workspace,
                )?,
                baselined: r.baselined,
                hooked: !r.forge_hook_id.is_empty() && r.last_delivery_at > 0,
                has_hook: !r.forge_hook_id.is_empty(),
                security_gate: r.security_gate,
            })
        })
        .collect())
}

/// One branch, tag or pull request as it is now.
pub struct Seen {
    pub kind: &'static str,
    pub name: String,
    pub sha: String,
    pub pull: Option<answers::Pull>,
}

/// The paths a push or a pull request changed, for steps that run only `when` some did.
/// `None` when that cannot be told, and then no step is left out for its paths.
async fn changed(
    app: &App,
    access: &Access,
    project: &Project,
    repo: &str,
    seen: &Seen,
    head: &str,
    token: &str,
) -> Result<Option<Vec<String>>, Error> {
    let base = match &seen.pull {
        Some(pull) => pull.base.clone(),
        // Since the last commit of this branch that was built and passed, not the last one
        // seen: what failed, or was not built, since then is not forgotten.
        None if seen.kind == "branch" => {
            let like = Like {
                project_id: project.id,
                before: i64::MAX,
                kind: seen.kind,
                ref_name: &seen.name,
                gate: "",
                pool: "build",
                limit: 1,
            };
            let last = runs::baseline(&app.store, access, like).await;
            let last = last.map_err(other)?.into_iter().next();
            last.map(|run| run.sha).unwrap_or_default()
        }
        // A tag says nothing about what it is new against.
        None => String::new(),
    };
    // The same commit again (a branch put back) would read as no change at all.
    if base.is_empty() || base == head {
        return Ok(None);
    }
    match project
        .repo
        .changed(app, repo, &base, head, seen.pull.as_ref(), token)
        .await
    {
        Ok(files) => Ok(files),
        Err(error @ Error::RateLimited(_)) => Err(error),
        Err(error) => {
            tracing::warn!(
                project_id = project.id,
                %error,
                "changed files unknown: no step is left out for its paths"
            );
            Ok(None)
        }
    }
}

/// A change as the forge lists it, made whole: the branch, and the commit in full.
struct Change {
    /// `run.fork`: nothing of a fork is fetched or parsed. Approval arrives with roles.
    run: queue::NewRun,
    /// The commit, once it has been asked for.
    commit: Option<answers::Commit>,
}

impl Change {
    async fn of(
        app: &App,
        project: &Project,
        repo: &str,
        seen: &Seen,
        token: &str,
    ) -> Result<Change, Error> {
        let mut run = queue::NewRun {
            project_id: project.id,
            kind: seen.kind,
            ref_name: seen.name.clone(),
            sha: seen.sha.clone(),
            branch: if seen.kind == "branch" {
                seen.name.clone()
            } else {
                String::new()
            },
            ..queue::NewRun::default()
        };
        if let Some(pull) = &seen.pull {
            run.branch.clone_from(&pull.branch);
            run.author.clone_from(&pull.author);
            run.message.clone_from(&pull.title);
            run.fork = pull.fork;
        }
        // A head that is only the start of a hash (Bitbucket's pull requests) is made whole
        // first.
        let mut commit = None;
        if !run.fork && run.sha.len() < 40 {
            let (full, found) = project.repo.commit(app, repo, &run.sha, token).await?;
            // What the forge says must still be the commit the list named.
            if !full.starts_with(&run.sha) {
                return Err(other(anyhow::anyhow!(
                    "the forge named another commit than the head"
                )));
            }
            run.sha = full;
            commit = Some(found);
        }
        Ok(Change { run, commit })
    }

    /// Fills in the commit's author and message, asking once.
    async fn describe(
        &mut self,
        app: &App,
        project: &Project,
        repo: &str,
        token: &str,
    ) -> Result<(), Error> {
        if self.commit.is_none() {
            let (_, commit) = project.repo.commit(app, repo, &self.run.sha, token).await?;
            self.commit = Some(commit);
        }
        if let Some(commit) = &self.commit {
            self.run.author.clone_from(&commit.author);
            self.run.message.clone_from(&commit.message);
        }
        Ok(())
    }

    /// What the change becomes by the repository's pipeline file. `None` if the commit has
    /// none. Which steps it leaves out is written into the run.
    async fn build(
        &mut self,
        app: &App,
        access: &Access,
        project: &Project,
        repo: &str,
        seen: &Seen,
        token: &str,
    ) -> Result<Option<queue::Plan>, Error> {
        if self.run.fork {
            let why = "pull request from a fork: not run";
            return Ok(Some(queue::Plan::Skipped(why)));
        }
        let file = project
            .repo
            .file(app, repo, pipeline::FILE, &self.run.sha, token);
        let Some(file) = file.await? else {
            return Ok(None);
        };
        self.describe(app, project, repo, token).await?;
        // A build's alone: a commit does not ask out of its check.
        if self.commit.as_ref().is_some_and(|c| c.skip_ci) {
            let why = "[skip ci] in the commit message: nothing is built";
            return Ok(Some(queue::Plan::Skipped(why)));
        }
        Ok(Some(match pipeline::parse(&file, app.max_step_timeout) {
            Ok(p) => {
                // Asked only when a step wants to know.
                let files = if p.steps.iter().any(|s| !s.when.paths.is_empty()) {
                    changed(app, access, project, repo, seen, &self.run.sha, token).await?
                } else {
                    None
                };
                self.run.skips = p.skips(pipeline::Change {
                    kind: self.run.kind,
                    ref_name: &self.run.ref_name,
                    files: files.as_deref(),
                });
                queue::Plan::Run(p)
            }
            Err(e) => queue::Plan::Invalid(e.to_string()),
        }))
    }

    /// The security run of the change's commit, unless the commit has one already. It is made
    /// before the pipeline file is looked for, and nothing in the repository decides whether.
    /// A commit gets another when that is due, as [`db::gate::due`] says. `on_default`: the
    /// commit is at the head of the default branch.
    async fn check(
        &mut self,
        app: &App,
        project: &Project,
        repo: &str,
        token: &str,
        on_default: bool,
    ) -> Result<bool, Error> {
        if self.run.fork {
            return Ok(false);
        }
        let again = checked(app, project.id, &self.run.sha)
            .await
            .map_err(other)?;
        if again
            && !due(app, project.id, &self.run.sha, on_default)
                .await
                .map_err(other)?
        {
            return Ok(false);
        }
        // The default branch's check is never held back: what "new" is measured against.
        if !on_default && waiting(app, project.id).await.map_err(other)? >= PROJECT_CHECKS_CAP {
            return Err(other(anyhow::anyhow!(
                "this project has {PROJECT_CHECKS_CAP} checks waiting: the rest are queued as \
                 those are taken"
            )));
        }
        self.describe(app, project, repo, token).await?;
        let run = queue::NewRun {
            // A commit has one check that is not made by hand.
            kind: if again { "manual" } else { self.run.kind },
            gate: gate::SECURITY,
            on_default_at: on_default.then(now),
            ..self.run.clone()
        };
        queue_check(app, &run).await.map_err(other)
    }
}

async fn checked(app: &App, project_id: i64, sha: &str) -> anyhow::Result<bool> {
    let access = Access::system();
    Ok(db::gate::checked(&app.store, &access, project_id, sha).await?)
}

async fn due(app: &App, project_id: i64, sha: &str, on_default: bool) -> anyhow::Result<bool> {
    let access = Access::system();
    Ok(db::gate::due(&app.store, &access, project_id, sha, on_default, now()).await?)
}

async fn waiting(app: &App, project_id: i64) -> anyhow::Result<usize> {
    let access = Access::system();
    Ok(db::gate::queued(&app.store, &access, project_id)
        .await?
        .len())
}

/// `false`: the commit got one in the meantime.
async fn queue_check(app: &App, run: &queue::NewRun) -> anyhow::Result<bool> {
    let tx = app.store.begin().await?;
    // Not recorded as seen by the caller, so it is picked up when there is room.
    if queue::full(&tx, gate::SECURITY).await? {
        anyhow::bail!("the queue of security checks is full");
    }
    let made = queue::insert(&tx, run, &queue::Plan::Run(gate::pipeline())).await?;
    tx.commit().await?;
    if let Some(made) = made {
        tracing::info!(
            run_id = made.id,
            project_id = run.project_id,
            "security run created"
        );
        queue::made(app, made);
    }
    Ok(made.is_some())
}

/// The default branch of the repository, asked of the forge at most once an hour.
async fn default_branch(app: &App, project: &Project, token: &str) -> Result<String, Error> {
    let time = now();
    if let Ok(clock) = app.clock.lock()
        && let Some((name, asked)) = clock.default_branches.get(&project.id)
        && time - asked < DEFAULT_BRANCH_KEEP_SECS
    {
        return Ok(name.clone());
    }
    let name = project.repo.default_branch(app, token).await?;
    if let Ok(mut clock) = app.clock.lock() {
        clock
            .default_branches
            .insert(project.id, (name.clone(), time));
    }
    Ok(name)
}

/// The check of the default branch's head, which is queued ahead of the changes: the first one,
/// also when the check was switched on after the last push, and another when that is due.
async fn check_head(
    app: &App,
    access: &Access,
    project: &Project,
    repo: &str,
    seen: &[Seen],
    token: &str,
    default: &str,
) -> Result<(), Error> {
    let head = seen
        .iter()
        .find(|s| s.kind == "branch" && s.name == default);
    let Some(head) = head else {
        return Ok(());
    };
    let mut change = Change::of(app, project, repo, head, token).await?;
    let sha = &change.run.sha;
    db::gate::mark_default(&app.store, access, project.id, sha, now())
        .await
        .map_err(other)?;
    change.check(app, project, repo, token, true).await?;
    Ok(())
}

/// Polls one repository. How many runs it made of what changed: the default branch's check is
/// not one, since no webhook would have announced it.
pub async fn project(app: &App, access: &Access, project: &Project) -> anyhow::Result<usize> {
    let token = project.repo.token(app).await?;
    // GitHub by ID, every time: a freed name may belong to somebody else by now. Bitbucket is
    // asked by UUID, so its name is only for show.
    let name = match &project.repo {
        Repo::Github { .. } => {
            let name = project.repo.name(app, &token).await?;
            if name != project.full_name {
                // The clone address follows `full_name`, and so does a name nobody changed.
                let tx = app.store.begin().await?;
                db::forge::github_renamed(&tx, access, project.id, &project.full_name, &name)
                    .await?;
                tx.commit().await?;
                tracing::info!(project_id = project.id, "repository renamed");
            }
            name
        }
        Repo::Bitbucket { .. } => project.full_name.clone(),
    };
    let seen = project.repo.list(app, &name, &token).await?;
    let known: HashMap<(String, String), String> = db::forge::refs(&app.store, access, project.id)
        .await?
        .into_iter()
        .map(|r| ((r.kind, r.ref_name), r.sha))
        .collect();

    // The lists were asked for by name. Nothing in them counts unless the name still is
    // this repository's.
    let differs = !project.baselined
        || seen.len() != known.len()
        || seen
            .iter()
            .any(|s| known.get(&(s.kind.to_owned(), s.name.clone())) != Some(&s.sha));
    if differs
        && matches!(project.repo, Repo::Github { .. })
        && project.repo.name(app, &token).await? != name
    {
        anyhow::bail!("the repository was renamed during the poll");
    }
    // One lookup for the check and for the quota's column, which is written when something
    // changed: runs follow changes, and their kept files follow runs.
    let mut default = String::new();
    let mut failed = None;
    if differs || project.security_gate {
        let head = async {
            default = default_branch(app, project, &token).await?;
            if differs {
                db::forge::default_branch(&app.store, access, project.id, &default)
                    .await
                    .map_err(other)?;
            }
            if project.security_gate {
                check_head(app, access, project, &name, &seen, &token, &default).await?;
            }
            Ok::<_, Error>(())
        };
        match head.await {
            Ok(()) => {}
            // Only the quota reads it here, so a forge that will not say stops no build:
            // what is stored stays.
            Err(error) if !project.security_gate => {
                tracing::warn!(%error, project_id = project.id, "default branch not read");
            }
            Err(error @ Error::RateLimited(_)) => return Err(error.into()),
            // The builds go on.
            Err(error) => failed = Some(anyhow::anyhow!("the default branch's check: {error}")),
        }
    }

    if !project.baselined {
        // What is already there is recorded and not built.
        let tx = app.store.begin().await?;
        for item in &seen {
            db::forge::remember_ref(&tx, access, project.id, item.kind, &item.name, &item.sha)
                .await?;
        }
        db::forge::baselined(&tx, access, project.id).await?;
        tx.commit().await?;
        return failed.map_or(Ok(0), Err);
    }

    let mut present = std::collections::HashSet::new();
    let mut made = 0;
    let heads: Vec<&str> = seen.iter().map(|s| s.sha.as_str()).collect();
    let heads = serde_json::to_string(&heads)?;
    for item in &seen {
        let key = (item.kind.to_owned(), item.name.clone());
        present.insert(key.clone());
        if known.get(&key) == Some(&item.sha) {
            continue;
        }
        if project.security_gate {
            queue::supersede_checks(app, project.id, item.kind, &item.name, &heads).await?;
        }
        // One change that cannot be read must not hold back the others. It is not recorded as
        // seen, so the next cycle tries it again.
        macro_rules! or_next {
            ($read:expr) => {
                match $read {
                    Ok(read) => read,
                    Err(error @ Error::RateLimited(_)) => return Err(error.into()),
                    Err(error) => {
                        failed = Some(anyhow::anyhow!("{} {}: {error}", item.kind, item.name));
                        continue;
                    }
                }
            };
        }
        let mut change = or_next!(Change::of(app, project, &name, item, &token).await);
        // A check that cannot be queued does not hold back the build. The change is then not
        // recorded as seen, so the check is tried again: the build is made once all the same.
        let mut unchecked = false;
        if project.security_gate {
            let on_default = item.kind == "branch" && item.name == default;
            match change.check(app, project, &name, &token, on_default).await {
                Ok(queued) => made += usize::from(queued),
                Err(error @ Error::RateLimited(_)) => return Err(error.into()),
                Err(error) => {
                    failed = Some(anyhow::anyhow!("{} {}: {error}", item.kind, item.name));
                    unchecked = true;
                }
            }
        }
        let ref_at = (project.id, item.kind, item.name.clone(), item.sha.clone());
        if unchecked && app.clock.lock().is_ok_and(|c| c.built.contains(&ref_at)) {
            continue;
        }
        let plan = or_next!(
            change
                .build(app, access, project, &name, item, &token)
                .await
        );
        let tx = app.store.begin().await?;
        let mut inserted = None;
        if let Some(plan) = &plan {
            // Not recorded as seen, so it is picked up when there is room.
            if queue::full(&tx, "build").await? {
                anyhow::bail!("the queue is full");
            }
            inserted = queue::insert(&tx, &change.run, plan).await?;
        }
        if !unchecked {
            db::forge::remember_ref(&tx, access, project.id, item.kind, &item.name, &item.sha)
                .await?;
        }
        tx.commit().await?;
        if let Ok(mut clock) = app.clock.lock() {
            if unchecked {
                clock.built.insert(ref_at);
            } else {
                clock.built.remove(&ref_at);
            }
        }
        if let Some(run) = inserted {
            made += 1;
            tracing::info!(run_id = run.id, project_id = project.id, "run created");
            queue::made(app, run);
        }
    }
    for (kind, name) in known.keys().filter(|k| !present.contains(*k)) {
        db::forge::forget_ref(&app.store, access, project.id, kind, name).await?;
    }
    failed.map_or(Ok(made), Err)
}

/// Whether a project is polled in this round.
enum Due {
    No,
    /// `by_hook`: because a delivery asked, which is what a hooked repository waits for.
    Yes {
        by_hook: bool,
    },
    /// A hook asked, too soon after the last time: in this many seconds.
    Wait(i64),
}

impl Clock {
    fn due(&self, p: &Project, time: i64, secs: u64) -> Due {
        let ago = |map: &HashMap<i64, i64>| time - map.get(&p.id).copied().unwrap_or(0);
        if self.asked.contains(&p.id) {
            let left = gap(&p.repo) - ago(&self.hook_polled);
            return if left <= 0 {
                Due::Yes { by_hook: true }
            } else {
                Due::Wait(left)
            };
        }
        if ago(&self.polled) >= secs.cast_signed() {
            Due::Yes { by_hook: false }
        } else {
            Due::No
        }
    }
}

/// One round over every connected repository, one after the other. A round that a rate limit
/// cuts short is taken up again at the repository it was cut off in, unless that one already
/// had the first turn: so none is left out for good, and none holds the others up.
#[cfg(test)]
pub async fn cycle(app: &App) -> anyhow::Result<()> {
    poll_all(app, None).await.map(drop)
}

/// The same, for the repositories that are due: `Some(seconds between polls)` is what
/// `--poll-secs` says. A repository a hook asked for goes first in line, and one asked too
/// soon after the last time comes back as the time to wait.
/// The first of the answer is `true` if every repository was polled without an error.
pub(super) async fn poll_all(
    app: &App,
    secs: Option<u64>,
) -> anyhow::Result<(bool, Option<Duration>)> {
    let access = Access::system();
    let mut projects = load(app, &access, None).await?;
    let cursor = app.poll_cursor.load(Ordering::Relaxed);
    projects.sort_by_key(|p| (p.id <= cursor, p.id));
    let count = |bitbucket: bool, hooked: bool| {
        let n = projects
            .iter()
            .filter(|p| matches!(p.repo, Repo::Bitbucket { .. }) == bitbucket && p.hooked == hooked)
            .count();
        n as u64
    };
    let floor = bitbucket_floor(count(true, false), count(true, true));
    let mut wait: Option<i64> = None;
    let mut clean = true;
    for (turn, p) in projects.into_iter().enumerate() {
        if p.repo.blocked_until(app).is_some() {
            clean = false;
            continue;
        }
        let mut by_hook = false;
        if let Some(secs) = secs {
            let due = app
                .clock
                .lock()
                .map_or(Due::No, |c| c.due(&p, now(), interval(&p, secs, floor)));
            match due {
                Due::No => continue,
                Due::Wait(left) => {
                    wait = Some(wait.map_or(left, |w| w.min(left)));
                    continue;
                }
                Due::Yes { by_hook: asked } => by_hook = asked,
            }
        }
        // A poll of Bitbucket spends its budget, whoever asked. Short of it, the poll waits.
        if matches!(p.repo, Repo::Bitbucket { .. }) {
            let cost = BITBUCKET_COST as f64;
            let taken = app
                .clock
                .lock()
                .map_or(Ok(()), |mut c| c.bitbucket.take(cost, now()));
            if let Err(left) = taken {
                wait = Some(wait.map_or(left, |w| w.min(left)));
                continue;
            }
        }
        app.poll_cursor.store(p.id, Ordering::Relaxed);
        if let Ok(mut clock) = app.clock.lock() {
            let time = now();
            clock.polled.insert(p.id, time);
            if by_hook {
                clock.asked.remove(&p.id);
                clock.hook_polled.insert(p.id, time);
            }
        }
        let error = match project(app, &access, &p).await {
            Ok(made) => {
                // A change nobody announced: the hook is not doing its work.
                if made > 0 && p.hooked && secs.is_some() && !by_hook {
                    tracing::warn!(project_id = p.id, "a hook missed a change: polling faster");
                    db::forge::hook_missed(&app.store, &access, p.id).await?;
                }
                String::new()
            }
            Err(error) => {
                if by_hook && let Ok(mut clock) = app.clock.lock() {
                    // Not lost: asked again at the next round.
                    clock.asked.insert(p.id);
                }
                // A token that was revoked early must not be used for its full hour.
                if let Some(Error::Status(401)) = error.downcast_ref() {
                    p.repo.forget_token(app);
                }
                tracing::warn!(
                    error = format!("{error:#}"),
                    project_id = p.id,
                    "poll failed"
                );
                clean = false;
                format!("{error:#}")
            }
        };
        super::audit::events::poll_result(app, p.id, &p.full_name, &error).await;
        db::forge::poll_result(&app.store, &access, p.id, &error).await?;
        if turn > 0 && p.repo.blocked_until(app).is_some() {
            app.poll_cursor.store(p.id - 1, Ordering::Relaxed);
        }
    }
    let wait = wait.map(|w| Duration::from_secs(w.max(1).unsigned_abs()));
    Ok((clean, wait))
}

fn status_of(state: &str) -> &'static str {
    match state {
        "queued" | "running" => "pending",
        "success" => "success",
        "failure" | "timed_out" => "failure",
        _ => "error",
    }
}

/// Sends the commit statuses the forge does not have yet. Driven by the database, so a restart
/// or a rate limit loses none.
pub async fn statuses(app: &App) -> anyhow::Result<()> {
    let access = Access::system();
    let rows = db::forge::statuses_due(&app.store, &access).await?;
    for row in rows {
        let Some(repo) = Repo::of(
            &row.forge,
            row.installation,
            row.github_repo_id,
            row.bitbucket_uuid,
            row.workspace,
        ) else {
            continue;
        };
        // One repository that cannot be reached, such as after the app was uninstalled,
        // must not hold back the statuses of the others.
        if repo.blocked_until(app).is_some() || app.status_paused(row.project) {
            continue;
        }
        // What is recorded is the run's own status; what is sent may be that of the run that
        // holds it back. That run is due whenever it moves, and finds nothing to hold it then,
        // so the success goes out from there.
        let status = status_of(&row.state);
        let (run, number, state) = match (row.held_by, row.held_number, &row.held_state) {
            (Some(run), Some(number), Some(state)) => (run, number, state.as_str()),
            _ => (row.run, row.number, row.state.as_str()),
        };
        // A check has one status a commit, whatever showed the commit, and says what it found.
        let (context, description) = if row.gate.is_empty() {
            (row.kind.as_str(), format!("run #{number}: {state}"))
        } else {
            // Only the server's own words are published: a runner's error can name its hosts.
            let said = match (row.judged, row.state.as_str()) {
                (true, "failure") => &row.error,
                (_, "failure") => "the check did not finish",
                (_, state) => state,
            };
            // A forge takes 140 characters.
            let said: String = said.chars().take(120).collect();
            (row.gate.as_str(), format!("run #{}: {said}", row.number))
        };
        let update = Status {
            state: status_of(state),
            context: format!("flowgrid/{context}"),
            description,
            url: app
                .external_url
                .as_ref()
                .map(|url| format!("{url}/runs/{run}")),
        };
        let sent = async {
            let token = repo.token(app).await?;
            repo.status(app, &row.full_name, &row.sha, &token, &update)
                .await
                // Refused for good, such as a commit that is gone: do not ask for ever.
                .or_else(|error| match error {
                    Error::Status(code @ (400 | 403 | 404 | 422)) => {
                        tracing::warn!(code, run_id = row.run, "commit status refused");
                        Ok(())
                    }
                    error => Err(error),
                })
        }
        .await;
        match sent {
            Ok(()) => {
                db::forge::status_sent(&app.store, &access, row.run, status).await?;
            }
            Err(error @ Error::RateLimited(_)) => return Err(error.into()),
            Err(error) => {
                if let Error::Status(401) = error {
                    repo.forget_token(app);
                }
                tracing::warn!(error = %error, run_id = row.run, "commit status failed");
                app.pause_status(row.project);
            }
        }
    }
    Ok(())
}

/// The two loops: changes when they are due, statuses as soon as a run moves. `interval` is
/// `--poll-secs`.
pub fn start(app: App, interval: Duration) {
    let poller = app.clone();
    tokio::spawn(async move {
        loop {
            let began = std::time::Instant::now();
            hooks::ensure(&poller).await;
            let (clean, wait) = match poll_all(&poller, Some(interval.as_secs())).await {
                Ok(done) => done,
                Err(error) => {
                    tracing::error!(error = format!("{error:#}"), "poll cycle failed");
                    (false, None)
                }
            };
            poller.metrics.polled(began.elapsed(), clean, interval);
            tokio::select! {
                () = tokio::time::sleep(wait.map_or(interval, |w| w.min(interval))) => {}
                () = poller.poll_now.notified() => {}
            }
        }
    });
    tokio::spawn(async move {
        let mut wait = 1;
        loop {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            wait = 1;
            if let Err(error) = statuses(&app).await {
                tracing::warn!(
                    error = format!("{error:#}"),
                    at = now(),
                    "commit status failed"
                );
                wait = 30;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(repo: Repo, hooked: bool) -> Project {
        Project {
            id: 1,
            full_name: String::new(),
            repo,
            baselined: true,
            hooked,
            has_hook: hooked,
            security_gate: false,
        }
    }

    #[test]
    fn the_interval_follows_the_forge_and_the_hook() {
        let github = || Repo::Github {
            installation: 1,
            id: 1,
        };
        let bitbucket = || Repo::Bitbucket {
            workspace: "w".into(),
            uuid: "u".into(),
        };
        let at =
            |repo, hooked, poll_secs, floor| interval(&project(repo, hooked), poll_secs, floor);
        assert_eq!(at(github(), false, 30, 999), 30);
        assert_eq!(at(github(), true, 30, 999), 900);
        // Never faster than `--poll-secs`, whatever else says.
        assert_eq!(at(github(), true, 3600, 999), 3600);
        assert_eq!(at(bitbucket(), false, 30, 155), 155);
        assert_eq!(at(bitbucket(), false, 600, 155), 600);
        assert_eq!(at(bitbucket(), true, 30, 155), 3600);
    }

    #[test]
    fn the_bucket_empties_and_refills_at_the_budget_rate() {
        let mut bucket = Bucket {
            tokens: BITBUCKET_BURST,
            at: 1000,
        };
        // The burst, and not one request more.
        let polls = (0..100)
            .take_while(|_| bucket.take(3.0, 1000).is_ok())
            .count();
        assert_eq!(polls, 20);
        // 700 an hour is one request in a little over five seconds: three takes 16.
        assert_eq!(bucket.take(3.0, 1000), Err(16));
        assert_eq!(bucket.take(3.0, 1010), Err(6));
        assert_eq!(bucket.take(3.0, 1016), Ok(()));
        // A long quiet time does not store up more than the burst.
        assert!(bucket.take(BITBUCKET_BURST, 1_000_000).is_ok());
        assert_eq!(bucket.take(3.0, 1_000_000), Err(16));
    }

    #[test]
    fn a_delivery_is_new_once_an_hour() {
        let mut clock = Clock::default();
        assert!(clock.fresh(b"one", 100));
        assert!(!clock.fresh(b"one", 100 + DELIVERY_KEEP_SECS - 1));
        assert!(clock.fresh(b"two", 200));
        assert!(clock.fresh(b"one", 100 + DELIVERY_KEEP_SECS));
        // However many arrive, the memory is bounded.
        for n in 0..(DELIVERY_MAX * 2) {
            clock.fresh(n.to_string().as_bytes(), 300);
        }
        assert!(clock.deliveries.len() <= DELIVERY_MAX);
    }

    /// The table in docs/PLAN.md: three requests each, 700 an hour.
    #[test]
    fn bitbucket_polls_no_faster_than_its_budget_allows() {
        let minutes = |n| bitbucket_floor(n, 0) as f64 / 60.0;
        assert_eq!(
            [10, 25, 50].map(|n| (minutes(n) * 10.0).round() / 10.0),
            [2.6, 6.4, 12.9]
        );
        // Hooked ones use some of the budget too, and none is no wait at all.
        assert!(bitbucket_floor(10, 20) > bitbucket_floor(10, 0));
        assert_eq!(bitbucket_floor(0, 5), 0);
        // However many hooked ones, the answer is finite.
        assert!(bitbucket_floor(1, 10_000) > 0);
    }
}
