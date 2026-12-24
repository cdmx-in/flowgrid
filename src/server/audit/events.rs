//! The event log: what happened in the system. Transitions, never heartbeats: a run was
//! created, started, ended; a runner went offline and came back; polling began to fail and
//! recovered. Floods are counted in one row per window. The rows can be pruned, so nothing
//! that must be kept for good belongs here: that is the audit log.
//!
//! Writing an event never fails the thing that happened. [`emit`] logs and goes on.

use super::types::{ErrorKind, Outcome, TargetKind};
use super::{Actor, Changes, Entry, Req, Subject, change, current, maintain, prepare};
use crate::server::auth::{self, Need};
use crate::server::db::audit::read::Seen;
use crate::server::db::audit::{names, read, write};
use crate::server::db::{self, Access, Conn};
use crate::server::{App, Fail, now};
use axum::http::{Method, StatusCode};
use std::time::Duration;

/// The log keeps itself: what it reads to decide what to write is not any caller's to see.
fn system() -> Access {
    Access::system()
}

/// One event, before it is written.
#[derive(Clone, Debug)]
pub struct Event {
    pub action: String,
    pub actor: Actor,
    pub target: Option<Subject>,
    pub project: Option<(i64, String)>,
    pub value: String,
    pub count: i64,
    pub duration_secs: Option<i64>,
    pub address: Option<String>,
    pub group: Option<String>,
    pub req: Req,
}

impl Event {
    pub fn new(action: &str) -> Self {
        Event {
            action: action.to_owned(),
            actor: Actor::system(),
            target: None,
            project: None,
            value: String::new(),
            count: 1,
            duration_secs: None,
            address: None,
            group: None,
            req: current(),
        }
    }
    pub fn actor(mut self, actor: Actor) -> Self {
        self.actor = actor;
        self
    }
    pub fn target(mut self, target: Subject) -> Self {
        self.target = Some(target);
        self
    }
    pub fn project(mut self, id: i64, name: &str) -> Self {
        self.project = Some((id, name.to_owned()));
        self
    }
    pub fn value(mut self, value: &str) -> Self {
        self.value = value.to_owned();
        self
    }
    pub fn count(mut self, count: i64) -> Self {
        self.count = count;
        self
    }
    pub fn duration(mut self, secs: i64) -> Self {
        self.duration_secs = Some(secs);
        self
    }
    pub fn address(mut self, address: Option<&str>) -> Self {
        self.address = address.map(str::to_owned);
        self
    }
    /// Repeats of this in the same window are counted in its row. `key` says what repeats.
    pub fn grouped(mut self, key: &str, window_secs: i64) -> Self {
        let window = now() / window_secs.max(1);
        self.group = Some(format!("{}:{key}:{window}", self.action));
        self
    }
}

/// Inside the transaction of the thing that happened, if that matters. Otherwise [`emit`].
pub async fn record(db: &impl Conn, ev: Event) -> db::Result<()> {
    put(db, &ev).await
}

/// Every way of signing in writes this one, with the client's address: a person's activity
/// shows from it when, and from where, they signed in.
pub async fn signed_in(db: &impl Conn, who: Actor, address: &str) -> db::Result<()> {
    record(
        db,
        Event::new("auth.signed_in")
            .actor(who)
            .address(Some(address)),
    )
    .await
}

async fn put(c: &impl Conn, ev: &Event) -> db::Result<()> {
    write::insert_event(c, &prepare::event(ev, now())).await
}

/// Writes the event, and only logs a failure to: an event that cannot be written must not
/// undo the run, the sign-in or the poll it describes.
pub async fn emit(app: &App, ev: Event) {
    let action = ev.action.clone();
    if let Err(error) = put(&app.store, &ev).await {
        tracing::warn!(error = %error, action, "event not written");
    }
}

/// Reports a change of state once: writes the event `make` builds if `key` was in another
/// state, and does nothing if it was in this one. The note of the state and the event are
/// one transaction, so a restart neither repeats nor loses it.
pub async fn on_change(
    app: &App,
    key: &str,
    new: &str,
    initial: &str,
    make: impl FnOnce(&str) -> Option<Event>,
) {
    // Most calls find nothing changed: ask first, with no transaction.
    match read::state_of(&app.store, &system(), key).await {
        Ok(old) if old.as_deref().unwrap_or(initial) == new => return,
        Err(error) => {
            tracing::warn!(error = %error, key, "state not read");
            return;
        }
        Ok(_) => {}
    }
    let done = async {
        let tx = app.store.begin().await?;
        let old = write::transition(&tx, key, new, initial, now()).await?;
        if let Some(ev) = old.as_deref().and_then(make) {
            put(&tx, &ev).await?;
        }
        tx.commit().await
    }
    .await;
    if let Err(error) = done {
        tracing::warn!(error = %error, key, "state change not recorded");
    }
}

// ---- Runs.

/// In the transaction that made the run. `value` says what started it.
pub async fn run_created(
    db: &impl Conn,
    run_id: i64,
    trigger: &str,
    state: &str,
    error: &str,
) -> db::Result<()> {
    let Some(facts) = names::run_facts(db, &Access::system(), run_id).await? else {
        return Ok(());
    };
    let base = |action: &str| {
        Event::new(action)
            .target(Subject::run(run_id, facts.number))
            .project(facts.project_id, &facts.project_name)
    };
    put(db, &base("run.created").value(trigger)).await?;
    match state {
        "failure" => put(db, &base("run.failed").value(error).duration(0)).await?,
        "skipped" => put(db, &base("run.skipped").value(error)).await?,
        _ => {}
    }
    Ok(())
}

pub async fn run_started(app: &App, run_id: i64, runner_id: i64) {
    let done = async {
        let Some(facts) = names::run_facts(&app.store, &system(), run_id).await? else {
            return Ok(());
        };
        let name = names::runner_name(&app.store, runner_id).await?;
        let ev = Event::new("run.started")
            .actor(Actor::runner(runner_id, &name))
            .target(Subject::run(run_id, facts.number))
            .project(facts.project_id, &facts.project_name);
        put(&app.store, &ev).await
    }
    .await;
    if let Err(error) = done {
        tracing::warn!(error = %error, run_id, "run start not recorded");
    }
}

/// What a runner was given: after a host is compromised, what to replace. Names, never values.
pub async fn secrets_sent(app: &App, run_id: i64, runner_id: i64, names: &str) {
    let done = async {
        let Some(facts) = names::run_facts(&app.store, &system(), run_id).await? else {
            return Ok(());
        };
        let name = names::runner_name(&app.store, runner_id).await?;
        let ev = Event::new("run.secrets_sent")
            .actor(Actor::runner(runner_id, &name))
            .target(Subject::run(run_id, facts.number))
            .project(facts.project_id, &facts.project_name)
            .value(names);
        put(&app.store, &ev).await
    }
    .await;
    if let Err(error) = done {
        tracing::warn!(error = %error, run_id, "secrets sent not recorded");
    }
}

/// After a run was ended: `state` is how.
pub async fn run_ended(app: &App, run_id: i64, state: &str, error: &str) {
    let action = match state {
        "success" => "run.succeeded",
        "failure" => "run.failed",
        "timed_out" => "run.timed_out",
        "cancelled" => "run.cancelled",
        "lost" => "run.lost",
        _ => return,
    };
    let done = async {
        let Some(facts) = names::run_facts(&app.store, &system(), run_id).await? else {
            return Ok(());
        };
        // From the start the claim wrote to the end `end` wrote; a run that never started has
        // been waiting since it was made.
        let began = facts.started_at.unwrap_or(facts.created_at);
        let ended = facts.finished_at.unwrap_or_else(now);
        let mut ev = Event::new(action)
            .target(Subject::run(run_id, facts.number))
            .project(facts.project_id, &facts.project_name)
            .value(error)
            .duration(ended - began);
        if let (Some(id), Some(name)) = (facts.runner_id, &facts.runner_name) {
            ev = ev.actor(Actor::runner(id, name));
        }
        put(&app.store, &ev).await
    }
    .await;
    if let Err(error) = done {
        tracing::warn!(error = %error, run_id, "run end not recorded");
    }
}

// ---- Transitions found by looking.

/// Runners that came online or went offline, and the forge's rate limit starting and
/// ending. `settled`: the server has been up as long as a lease lasts, so that a runner that
/// has not had the chance to call yet is not called offline.
pub async fn tick(app: &App, settled: bool) {
    let cutoff = now() - app.lease_secs.cast_signed();
    // One statement for what every runner was last seen as; a transaction only for one that
    // changed.
    let (rows, known) = match (
        names::runner_liveness(&app.store, &system()).await,
        read::states(&app.store, &system(), "runner:").await,
    ) {
        (Ok(rows), Ok(known)) => (rows, known),
        _ => return,
    };
    for r in rows {
        let online = !r.revoked && r.last_seen > 0 && r.last_seen >= cutoff;
        if !online && !settled {
            continue;
        }
        let key = format!("runner:{}", r.id);
        let state = if online { "online" } else { "offline" };
        if known.get(&key).map_or("offline", String::as_str) == state {
            continue;
        }
        let target = Subject::runner(r.id, &r.name);
        let action = if online {
            "runner.online"
        } else {
            "runner.offline"
        };
        on_change(app, &key, state, "offline", |_| {
            Some(Event::new(action).target(target))
        })
        .await;
    }
    let blocked = app.github.blocked_until();
    let target = Subject::new(TargetKind::Integration, None, "GitHub");
    on_change(
        app,
        "forge:github:rate_limit",
        if blocked.is_some() {
            "blocked"
        } else {
            "clear"
        },
        "clear",
        |_| {
            Some(match blocked {
                Some(until) => Event::new("forge.rate_limited")
                    .target(target)
                    .duration(until - now()),
                None => Event::new("forge.rate_limit_ended").target(target),
            })
        },
    )
    .await;
}

/// After a poll of a project: its first failure, and its recovery. A failure that goes on
/// is not reported again.
pub async fn poll_result(app: &App, project_id: i64, name: &str, error: &str) {
    let target = Subject::project(project_id, name);
    let value = error.chars().take(300).collect::<String>();
    on_change(
        app,
        &format!("poll:{project_id}"),
        if error.is_empty() { "ok" } else { "failing" },
        "ok",
        |_| {
            Some(if error.is_empty() {
                Event::new("poll.recovered")
                    .target(target)
                    .project(project_id, name)
            } else {
                Event::new("poll.failed")
                    .target(target)
                    .project(project_id, name)
                    .value(&value)
            })
        },
    )
    .await;
}

// ---- The task that keeps the logs.

/// What the server does about its logs, in the background: look for transitions, keep the
/// event log to its bounds, prune the audit log if it was told to, and check the chain.
pub fn start(app: App) {
    let begun = now();
    let looker = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let settled = now() - begun >= looker.lease_secs.cast_signed();
            tick(&looker, settled).await;
        }
    });
    tokio::spawn(async move {
        // Not at once: the server is busy starting.
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            if let Err(error) = maintain::keep(&app).await {
                tracing::warn!(error = format!("{error:#}"), "log maintenance failed");
            }
            tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        }
    });
}

// ---- Sign-in, and being turned away.

/// A flood is one row per window, and the first of it one entry: ten minutes, as the limit.
const WINDOW: i64 = 600;

/// A sign-in that failed. An address that has an account is kept; one that has none is not,
/// because people type passwords into the email field. Those are counted by address.
pub async fn login_failed(app: &App, typed: &str) -> Result<(), Fail> {
    let db = &app.store;
    let sys = system();
    let req = current();
    let since = now() - WINDOW;
    match names::user_by_email(db, typed).await? {
        Some((id, name, disabled)) => {
            let attempts = read::count_since(db, &sys, "auth.login_failed", id, since).await? + 1;
            let mut changes = Changes::default();
            changes.number("attempts", None, Some(attempts));
            // A disabled account answers like a wrong password; the log says which it was.
            let kind = if disabled {
                ErrorKind::Forbidden
            } else {
                ErrorKind::WrongPassword
            };
            let entry = Entry::new("auth.login_failed", Actor::anonymous())
                .target(Subject::user(id, &name))
                .outcome(Outcome::Failed, kind)
                .changes(changes);
            change(db, entry).await?;
        }
        None => {
            let ev = Event::new("auth.unknown_user_attempts")
                .address(req.address.as_deref())
                .grouped(req.address.as_deref().unwrap_or("unknown"), WINDOW);
            put(db, &ev).await?;
            let from_here = Seen {
                address: req.address.as_deref(),
                ..Seen::default()
            };
            let seen = read::seen_since(db, &sys, "auth.login_failed", &from_here, since).await?;
            // One entry for an address and a window, and no more than the hour has room for:
            // addresses are many, and an entry is for ever. The event above counts the rest.
            let room = read::recent_count(
                db,
                &sys,
                "auth.login_failed",
                None,
                now() - HOUR,
                DENIALS_IN_ALL,
            )
            .await?
                < DENIALS_IN_ALL;
            if !seen && room {
                let entry = Entry::new("auth.login_failed", Actor::anonymous())
                    .outcome(Outcome::Failed, ErrorKind::UnknownUser);
                change(db, entry).await?;
            }
        }
    }
    Ok(())
}

/// The limit stopped a sign-in: one entry per account and window, and an event that counts.
pub async fn locked_out(app: &App, typed: &str) {
    let done = async {
        let db = &app.store;
        let sys = system();
        let req = current();
        let since = now() - WINDOW;
        match names::user_by_email(db, typed).await? {
            Some((id, name, _)) => {
                let target = Subject::user(id, &name);
                let ev = Event::new("auth.locked_out")
                    .target(target.clone())
                    .address(req.address.as_deref())
                    .grouped(
                        &format!("{id}|{}", req.address.as_deref().unwrap_or("")),
                        WINDOW,
                    );
                put(db, &ev).await?;
                let about = Seen {
                    target_id: Some(id),
                    address: req.address.as_deref(),
                    ..Seen::default()
                };
                let seen = read::seen_since(db, &sys, "auth.lockout", &about, since).await?;
                if !seen {
                    let entry = Entry::new("auth.lockout", Actor::anonymous())
                        .target(target)
                        .outcome(Outcome::Denied, ErrorKind::LockedOut);
                    change(db, entry).await?;
                }
            }
            None => {
                let ev = Event::new("auth.unknown_user_attempts")
                    .address(req.address.as_deref())
                    .grouped(req.address.as_deref().unwrap_or("unknown"), WINDOW);
                put(db, &ev).await?;
            }
        }
        Ok::<(), db::Error>(())
    }
    .await;
    if let Err(error) = done {
        tracing::warn!(error = %error, "lockout not recorded");
    }
}

/// The most refusals of one person that are listed one by one in an hour, and of everyone:
/// past them the rest are counted in the events, and one entry says so.
const DENIALS_PER_PERSON: i64 = 20;
const DENIALS_IN_ALL: i64 = 200;
const HOUR: i64 = 3600;
const SUPPRESSED: &str = "the rest of this hour is counted in the event log";

/// A signed-in user was refused by the gate of a route: 403 for what they may not do, 404
/// for a project or run they are no member of. Every refusal is counted in an event. A write
/// that was refused is an entry, but only the first of a person and a route in ten minutes, and
/// at most [`DENIALS_PER_PERSON`] a person and [`DENIALS_IN_ALL`] in all in an hour: what
/// someone asks for, and so how many of them there can be, is up to them, and an entry is for
/// ever. Nothing is recorded for a session that does not exist: that is a 401, and anyone can
/// cause it.
pub async fn denied(
    app: &App,
    need: Need,
    method: &Method,
    route: &str,
    user: Option<auth::Caller>,
    id: Option<i64>,
    code: StatusCode,
) {
    let done = async {
        let Some(user) = user else {
            return Ok(());
        };
        let db = &app.store;
        let sys = system();
        let note = format!("{method} {route}");
        let actor = Actor::user(&user);
        // What was asked for, if it is a project or a run that is there. A name is looked up
        // for the first of a window only: the rest of what follows does not need it.
        let key = format!("{}|{note}", user.id);
        let mut ev = Event::new("access.denied")
            .actor(actor.clone())
            .value(&note)
            .address(current().address.as_deref())
            .grouped(&key, WINDOW);
        let target = match (need, id) {
            // The refusal names the project that was refused: the caller may not see it.
            (Need::Project(_), Some(id)) => names::project_name(db, &sys, id)
                .await?
                .map(|name| Subject::project(id, &name)),
            (Need::Run(_), Some(id)) => names::project_of_run(db, &sys, id)
                .await?
                .map(|(p, name)| Subject::project(p, &name)),
            _ => None,
        };
        if let Some(t) = target.clone() {
            ev = ev.target(t);
        }
        put(db, &ev).await?;
        if *method != Method::GET {
            let kind = if code == StatusCode::NOT_FOUND {
                ErrorKind::NotFound
            } else {
                ErrorKind::Forbidden
            };
            list_denial(db, &actor, &note, kind, target).await?;
        }
        Ok::<(), Fail>(())
    }
    .await;
    if done.is_err() {
        tracing::warn!("a refusal was not recorded");
    }
}

/// The entry of a refused write, if the person and the route are new this window and the
/// hour has room. At the end of the room, one entry says that the rest is only counted.
async fn list_denial(
    db: &db::Db,
    actor: &Actor,
    note: &str,
    kind: ErrorKind,
    target: Option<Subject>,
) -> Result<(), Fail> {
    let t = now();
    let who = actor.id;
    let sys = system();
    if read::listed_since(db, &sys, "access.denied", who, note, t - WINDOW).await? {
        return Ok(());
    }
    let mine =
        read::recent_count(db, &sys, "access.denied", who, t - HOUR, DENIALS_PER_PERSON).await?;
    let all = read::recent_count(db, &sys, "access.denied", None, t - HOUR, DENIALS_IN_ALL).await?;
    if mine < DENIALS_PER_PERSON && all < DENIALS_IN_ALL {
        let mut entry = Entry::new("access.denied", actor.clone())
            .outcome(Outcome::Denied, kind)
            .note(note);
        if let Some(t) = target {
            // The audit log is read by admins only, so it may name the project.
            if let (TargetKind::Project, Some(id)) = (t.kind, t.id) {
                entry = entry.project(id, &t.name);
            }
            entry = entry.target(t);
        }
        change(db, entry).await?;
    } else if !read::listed_since(
        db,
        &sys,
        "access.denials_suppressed",
        who,
        SUPPRESSED,
        t - HOUR,
    )
    .await?
    {
        let entry = Entry::new("access.denials_suppressed", actor.clone())
            .outcome(Outcome::Denied, kind)
            .note(SUPPRESSED);
        change(db, entry).await?;
    }
    Ok(())
}

/// A wrong current password when changing one's own: once in a window for a person.
pub async fn password_change_failed(
    app: &App,
    user: &crate::server::auth::Caller,
) -> Result<(), Fail> {
    let db = &app.store;
    let t = now();
    if read::listed_since(
        db,
        &system(),
        "auth.password_change_failed",
        Some(user.id),
        "",
        t - WINDOW,
    )
    .await?
    {
        return Ok(());
    }
    let entry = Entry::new("auth.password_change_failed", Actor::user(user))
        .target(Subject::user(user.id, &user.email))
        .outcome(Outcome::Failed, ErrorKind::WrongPassword);
    change(db, entry).await?;
    Ok(())
}
