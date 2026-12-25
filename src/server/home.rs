//! The personal dashboard: what needs the caller's attention, what runs now, their projects
//! and the last week's numbers, in one read. Every query starts from the projects the caller
//! may see (all for an admin, else those with a membership), so nothing outside them can be
//! counted or named: the access is part of every statement of `db::runs_home`.

use super::auth::{Caller, Role};
use super::db::Access;
use super::db::runs_home as home;
use super::queue::{self, Waiter};
use super::{App, Fail, now};
use axum::Extension;
use axum::extract::{Json, State};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Cards shown. A person with more projects sees the first ones by name, and how many there are.
const MAX_PROJECTS: i64 = 48;
const MAX_ATTENTION: i64 = 20;
const MAX_ACTIVE: i64 = 30;
/// Runs in a project's history strip.
pub const STRIP: i64 = 10;
/// "This week" is the last seven days, counted in epoch seconds: no calendar, no time zone.
pub const WEEK_SECS: i64 = 7 * 24 * 60 * 60;
/// A run waiting longer than this needs attention. A runner takes a run within seconds.
pub const STUCK_SECS: i64 = 120;
/// The median is taken over this many of the newest finished runs of the week.
const MEDIAN_SAMPLE: i64 = 5000;

#[derive(Serialize)]
pub struct Home {
    /// The server's clock, so that the page's durations tick in step with it.
    now: i64,
    attention: Vec<Attention>,
    /// Failed and waiting runs in all: more than `attention` holds when that was capped.
    attention_total: i64,
    active: Vec<Active>,
    active_total: i64,
    projects: Vec<Card>,
    projects_total: i64,
    tiles: Tiles,
}

#[derive(Serialize)]
struct Attention {
    /// `failed`: the project's latest build, or its security check, failed. `stuck`: a run has
    /// waited too long.
    kind: &'static str,
    /// The run is a security check, not a build.
    check: bool,
    project_id: i64,
    project: String,
    run_id: i64,
    number: i64,
    state: String,
    at: i64,
    /// Why it is waiting, or the run's error.
    reason: String,
}

#[derive(Serialize)]
struct Active {
    /// The run is a security check, not a build.
    check: bool,
    run_id: i64,
    number: i64,
    project_id: i64,
    project: String,
    state: String,
    created_at: i64,
    started_at: Option<i64>,
    /// Why a queued run has not started. Empty for a running one.
    reason: String,
}

#[derive(Serialize)]
struct Mark {
    run_id: i64,
    number: i64,
    state: String,
    at: i64,
}

#[derive(Serialize)]
struct Card {
    id: i64,
    name: String,
    source: String,
    /// `github`, `bitbucket`, or empty for a project added by URL.
    forge: String,
    role: String,
    /// Whether the run route would accept this caller: operator or above, and a project that
    /// is not built from a forge.
    can_run: bool,
    /// The newest build that was not skipped.
    last: Option<Mark>,
    /// The security check of the default branch, else the newest one.
    check: Option<Mark>,
    /// Up to ten newest builds, oldest first.
    strip: Vec<Mark>,
}

#[derive(Serialize)]
struct Tiles {
    /// When the week began, in epoch seconds.
    since: i64,
    /// Runs made in the week, not counting skipped ones.
    runs: i64,
    /// Runs that ended as success, failure, timed out or lost.
    finished: i64,
    succeeded: i64,
    failed: i64,
    /// `succeeded / finished`. Absent when nothing finished.
    success_rate: Option<f64>,
    /// Of runs that succeeded, failed or timed out, in seconds. Absent without any.
    median_secs: Option<i64>,
}

pub async fn get(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Home>, Fail> {
    Ok(Json(build(&app, &user, now()).await?))
}

/// The page as of `time`. The queries run one after another and none holds the connection
/// while anything else happens.
pub async fn build(app: &App, user: &Caller, time: i64) -> Result<Home, Fail> {
    let access = &Access::of(user);
    let db = &app.store;
    let since = time - WEEK_SECS;

    let rows = home::cards(db, access, MAX_PROJECTS).await?;
    let projects_total = rows.first().map_or(0, |r| r.total);

    // The ten newest runs of each project shown.
    let marks = home::marks(db, access, MAX_PROJECTS, STRIP).await?;
    let mut strips: HashMap<i64, Vec<Mark>> = HashMap::new();
    for m in marks {
        strips.entry(m.project_id).or_default().push(Mark {
            run_id: m.id,
            number: m.number,
            state: m.state,
            at: m.created_at,
        });
    }

    let failed = home::failed(db, access, MAX_ATTENTION).await?;
    let active = home::active(db, access, MAX_ACTIVE).await?;
    let active_total = active.first().map_or(0, |r| r.total);
    let stuck = home::stuck(db, access, time - STUCK_SECS, MAX_ATTENTION).await?;

    // Why runs wait: the runners once (the run page reads all of them too), the projects each is
    // dedicated to, and then one list of runners per project that has a waiting run.
    let waiting: HashSet<i64> = active
        .iter()
        .filter(|r| r.state == "queued")
        .map(|r| r.project_id)
        .chain(stuck.iter().map(|r| r.project_id))
        .collect();
    let mut waiters: HashMap<i64, Vec<Waiter>> = HashMap::new();
    if !waiting.is_empty() {
        let runners = home::fleet(db).await?;
        let ids: Vec<i64> = waiting.iter().copied().collect();
        let dedicated = home::dedicated(db, access, &ids)
            .await?
            .into_iter()
            .map(|r| (r.runner_id, r.project_id))
            .collect::<HashSet<_>>();
        for &project in &waiting {
            let list = runners.iter().map(|r| Waiter {
                labels: r.labels.clone(),
                paused: r.paused,
                protocol: r.protocol,
                last_seen: r.last_seen,
                serves: !r.restricted || dedicated.contains(&(r.id, project)),
                pool: r.pool.clone(),
            });
            waiters.insert(project, list.collect());
        }
    }
    let cutoff = time - app.lease_secs.cast_signed();
    let why = |project: i64, pool: &str, labels: &str, error: &str| {
        if !error.is_empty() {
            return error.to_owned();
        }
        let list = waiters.get(&project).map_or(&[][..], Vec::as_slice);
        queue::why_waiting(list, pool, labels, cutoff)
    };

    // How many there are, as the lists above are capped.
    let attention_total =
        failed.first().map_or(0, |r| r.total) + stuck.first().map_or(0, |r| r.total);

    let mut attention: Vec<Attention> = stuck
        .iter()
        .map(|r| Attention {
            kind: "stuck",
            check: r.security,
            project_id: r.project_id,
            project: r.name.clone(),
            run_id: r.id,
            number: r.number,
            state: "queued".into(),
            at: r.created_at,
            reason: why(r.project_id, &r.pool, &r.labels, &r.error),
        })
        .collect();
    attention.extend(failed.into_iter().map(|r| Attention {
        kind: "failed",
        check: r.security,
        project_id: r.project_id,
        project: r.name,
        run_id: r.run_id,
        number: r.number,
        state: r.state,
        at: r.at,
        reason: r.error,
    }));

    let tiles = tiles(app, access, since, time).await?;
    let active = active
        .into_iter()
        .map(|r| Active {
            reason: if r.state == "queued" {
                why(r.project_id, &r.pool, &r.labels, &r.error)
            } else {
                String::new()
            },
            check: r.security,
            run_id: r.id,
            number: r.number,
            project_id: r.project_id,
            project: r.name,
            state: r.state,
            created_at: r.created_at,
            started_at: r.started_at,
        })
        .collect();

    let projects = rows
        .into_iter()
        .map(|p| Card {
            can_run: p.forge.is_empty()
                && p.role
                    .as_deref()
                    .and_then(Role::parse)
                    .is_some_and(|r| r >= Role::Operator),
            last: p.last_id.zip(p.last_number).zip(p.last_state).map(
                |((run_id, number), state)| Mark {
                    run_id,
                    number,
                    state,
                    at: p.last_at.unwrap_or_default(),
                },
            ),
            check: p.check_id.zip(p.check_number).zip(p.check_state).map(
                |((run_id, number), state)| Mark {
                    run_id,
                    number,
                    state,
                    at: p.check_at.unwrap_or_default(),
                },
            ),
            strip: strips.remove(&p.id).unwrap_or_default(),
            source: p.repo_url,
            id: p.id,
            name: p.name,
            forge: p.forge,
            role: p.role.unwrap_or_default(),
        })
        .collect();

    Ok(Home {
        now: time,
        attention,
        attention_total,
        active,
        active_total,
        projects,
        projects_total,
        tiles,
    })
}

/// The week's numbers over the projects the caller may see.
async fn tiles(app: &App, access: &Access, since: i64, time: i64) -> Result<Tiles, Fail> {
    let counts = home::counts(&app.store, access, since, time).await?;
    let middle = home::middle_durations(&app.store, access, since, time, MEDIAN_SAMPLE).await?;
    let median_secs = match middle.as_slice() {
        [] => None,
        [one] => Some(*one),
        [a, b, ..] => Some((a + b) / 2),
    };
    Ok(Tiles {
        since,
        runs: counts.runs,
        finished: counts.finished,
        succeeded: counts.succeeded,
        failed: counts.failed,
        success_rate: (counts.finished > 0)
            .then(|| counts.succeeded as f64 / counts.finished as f64),
        median_secs,
    })
}
