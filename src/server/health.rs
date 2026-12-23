//! Health: liveness and readiness for a load balancer or a container, and the numbers the
//! health page shows an admin.
//!
//! `/healthz` and `/readyz` answer anybody, so they say only a fixed word and the name of
//! the check that fails: no version, no path, no error text.

use super::db::{self, Access};
use super::metrics::{self, RUNNERS};
use super::{App, Fail};
use crate::protocol;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Readiness is checked at most this often, however many callers ask.
const READY_TTL: Duration = Duration::from_secs(1);
/// What each check may take. The container's own check gives up at 3 seconds.
const READY_TIMEOUT: Duration = Duration::from_secs(1);
/// Durations looked at for the percentiles, newest first.
const SAMPLE: i64 = 5000;

pub struct Ready {
    cache: tokio::sync::Mutex<Option<(Instant, Option<&'static str>)>>,
    pub ttl: Duration,
    pub timeout: Duration,
    /// How many times the checks ran, as opposed to being answered from the cache. For tests.
    pub probes: std::sync::atomic::AtomicU64,
}

impl Default for Ready {
    fn default() -> Self {
        Self {
            cache: tokio::sync::Mutex::new(None),
            ttl: READY_TTL,
            timeout: READY_TIMEOUT,
            probes: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

async fn database(app: &App) -> Option<&'static str> {
    let access = Access::system();
    let asked = db::health::migrated(&app.store, &access);
    match tokio::time::timeout(app.metrics.ready.timeout, asked).await {
        Ok(Ok(version)) if version >= db::latest_migration() => None,
        Ok(Ok(_)) => Some("migrations"),
        _ => Some("database"),
    }
}

/// Can the server still write where it keeps everything?
async fn data_dir(app: &App) -> Option<&'static str> {
    let dir = app.data_dir.clone();
    let wrote = tokio::task::spawn_blocking(move || {
        let probe = dir.join(".readyz");
        std::fs::write(&probe, b"ok")?;
        std::fs::remove_file(&probe)
    });
    match tokio::time::timeout(app.metrics.ready.timeout, wrote).await {
        Ok(Ok(Ok(()))) => None,
        _ => Some("data_dir"),
    }
}

/// `None` if the server is ready, otherwise the name of the check that fails first. One
/// check runs at a time and its answer is kept for a second, so that a flood of callers
/// costs one query and one small write a second, and never queues behind the database.
pub async fn failing(app: &App) -> Option<&'static str> {
    let ready = &app.metrics.ready;
    let mut cache = ready.cache.lock().await;
    if let Some((at, verdict)) = *cache
        && at.elapsed() < ready.ttl
    {
        return verdict;
    }
    ready
        .probes
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let verdict = match database(app).await {
        None => data_dir(app).await,
        failed => failed,
    };
    *cache = Some((Instant::now(), verdict));
    verdict
}

/// Is the process alive? No database, no disk: that is what readiness is for.
pub async fn healthz() -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        r#"{"status":"ok"}"#,
    )
        .into_response()
}

pub async fn readyz(State(app): State<App>) -> Response {
    // The name of a check is one of our own words, so it needs no escaping.
    let (code, body) = match failing(&app).await {
        None => (StatusCode::OK, r#"{"status":"ready"}"#.to_owned()),
        Some(check) => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!(r#"{{"status":"not_ready","failing":"{check}"}}"#),
        ),
    };
    (code, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// Finished runs of one hour or one day, by how they ended.
#[derive(Serialize, Default, Clone, PartialEq, Debug)]
pub struct Bucket {
    /// The start of the hour or day, in Unix seconds, UTC.
    pub t: i64,
    pub success: i64,
    pub failure: i64,
    pub other: i64,
}

impl Bucket {
    fn add(&mut self, class: i64, n: i64) {
        match class {
            0 => self.success += n,
            1 => self.failure += n,
            _ => self.other += n,
        }
    }
}

/// The history the page draws. `rows` are finished runs counted by hour of the day since
/// the epoch and by class. The last 24 hours end with the hour `now` is in, the 7 days with
/// today, so a day that has not ended is a partial one. Empty buckets are there too.
pub struct Series {
    pub hourly: Vec<Bucket>,
    pub daily: Vec<Bucket>,
    /// Runs finished in the 24 hours before the ones in `hourly`.
    pub before: i64,
}

pub fn series(rows: &[(i64, i64, i64)], now: i64) -> Series {
    let hour = now.div_euclid(3600);
    let day = now.div_euclid(86400);
    let mut hourly: Vec<Bucket> = (hour - 23..=hour)
        .map(|h| Bucket {
            t: h * 3600,
            ..Bucket::default()
        })
        .collect();
    let mut daily: Vec<Bucket> = (day - 6..=day)
        .map(|d| Bucket {
            t: d * 86400,
            ..Bucket::default()
        })
        .collect();
    let mut before = 0;
    for &(h, class, n) in rows {
        if let Some(at) = usize::try_from(h - (hour - 23)).ok().filter(|&i| i < 24) {
            hourly[at].add(class, n);
        } else if (hour - 47..hour - 23).contains(&h) {
            before += n;
        }
        if let Some(at) = usize::try_from(h.div_euclid(24) - (day - 6))
            .ok()
            .filter(|&i| i < 7)
        {
            daily[at].add(class, n);
        }
    }
    Series {
        hourly,
        daily,
        before,
    }
}

/// The value that `p` percent of `sorted` are at or below (nearest rank). `sorted` ascending.
pub fn percentile(sorted: &[i64], p: usize) -> Option<i64> {
    let rank = (sorted.len() * p).div_ceil(100);
    sorted.get(rank.checked_sub(1)?).copied()
}

#[derive(Serialize)]
struct Readiness {
    /// The check that fails, if one does.
    failing: Option<&'static str>,
}

#[derive(Serialize)]
struct Server {
    version: &'static str,
    started_at: i64,
    uptime_secs: u64,
    memory_bytes: Option<u64>,
    db_bytes: u64,
    wal_bytes: u64,
    disk_total_bytes: Option<u64>,
    disk_free_bytes: Option<u64>,
    data_dir: String,
    data_bytes: Option<u64>,
    log_bytes: Option<u64>,
}

#[derive(Serialize)]
struct Queue {
    queued: i64,
    awaiting_approval: i64,
    running: i64,
    oldest_wait_secs: Option<i64>,
}

/// A window of finished runs, with how long the ones that ran took.
#[derive(Serialize)]
struct Window {
    success: i64,
    failure: i64,
    other: i64,
    p50_secs: Option<i64>,
    p95_secs: Option<i64>,
}

#[derive(Serialize)]
struct Runs {
    hourly: Vec<Bucket>,
    daily: Vec<Bucket>,
    day: Window,
    /// Finished runs in the 24 hours before `day`.
    day_before: i64,
    week: Window,
}

#[derive(Serialize)]
struct RunnerRow {
    id: i64,
    name: String,
    state: String,
    labels: String,
    capacity: i64,
    in_use: i64,
    restricted: bool,
    /// Seconds since its last heartbeat. `None`: it never called.
    seen_secs_ago: Option<i64>,
}

#[derive(Serialize)]
struct Runners {
    online: i64,
    paused: i64,
    offline: i64,
    outdated: i64,
    revoked: i64,
    /// Slots of the runners that are online and not paused.
    capacity: i64,
    in_use: i64,
    /// Runners not revoked, up to 100.
    listed: Vec<RunnerRow>,
}

#[derive(Serialize)]
struct Forge {
    name: &'static str,
    connected: bool,
    projects: i64,
    failing_projects: i64,
    last_poll_at: Option<i64>,
    last_clean_at: Option<i64>,
    last_poll_millis: i64,
    interval_secs: i64,
    next_poll_at: Option<i64>,
    errors: i64,
    paused_secs: i64,
    budget_left: Option<i64>,
}

#[derive(Serialize)]
struct Security {
    login_failures: u64,
    lockouts: u64,
    hashing_in_use: usize,
    hashing_limit: usize,
}

#[derive(Serialize)]
pub struct Stats {
    now: i64,
    ready: Readiness,
    server: Server,
    queue: Queue,
    runs: Runs,
    runners: Runners,
    forges: Vec<Forge>,
    security: Security,
}

fn window(buckets: &[Bucket], mut secs: Vec<i64>) -> Window {
    secs.sort_unstable();
    Window {
        success: buckets.iter().map(|b| b.success).sum(),
        failure: buckets.iter().map(|b| b.failure).sum(),
        other: buckets.iter().map(|b| b.other).sum(),
        p50_secs: percentile(&secs, 50),
        p95_secs: percentile(&secs, 95),
    }
}

// ponytail: the counts read every run of the week from the index alone (no table rows), and
// the durations the newest 5,000. At a million runs a week keep an hourly rollup instead.
async fn history(app: &App, time: i64) -> anyhow::Result<Runs> {
    let since = (time.div_euclid(86400) - 6) * 86400;
    // Passed: 0. Failed: 1, and a run that was lost or timed out did not pass either.
    // Anything else, such as cancelled or skipped: 2.
    let access = Access::system();
    let rows = db::health::finished_by_hour(&app.store, &access, since).await?;
    let rows: Vec<_> = rows.into_iter().map(|r| (r.hour, r.class, r.n)).collect();
    let series = series(&rows, time);
    // Only runs that ran to their own end say how long a run takes. The index is named because
    // left alone SQLite reads every such run there ever was, by state, and sorts them.
    let took = db::health::durations(&app.store, &access, since, SAMPLE).await?;
    let day_start = series.hourly[0].t;
    let day = took
        .iter()
        .filter(|r| r.finished >= day_start)
        .map(|r| r.secs.max(0));
    Ok(Runs {
        day: window(&series.hourly, day.collect()),
        week: window(&series.daily, took.iter().map(|r| r.secs.max(0)).collect()),
        day_before: series.before,
        hourly: series.hourly,
        daily: series.daily,
    })
}

async fn runner_list(app: &App, time: i64) -> anyhow::Result<Vec<RunnerRow>> {
    let cutoff = time - app.lease_secs.cast_signed();
    let version = i64::from(protocol::VERSION);
    let rows = db::health::runners(&app.store, &Access::system(), version, cutoff).await?;
    Ok(rows
        .into_iter()
        .map(|r| RunnerRow {
            id: r.id,
            name: r.name,
            state: r.state,
            labels: r.labels,
            capacity: r.capacity,
            in_use: r.in_use,
            restricted: r.restricted,
            seen_secs_ago: (r.last_seen > 0).then(|| (time - r.last_seen).max(0)),
        })
        .collect())
}

async fn forge(app: &App, time: i64) -> anyhow::Result<Forge> {
    let access = Access::system();
    let connected = db::health::github_connected(&app.store, &access).await?;
    let projects = db::health::github_projects(&app.store, &access).await?;
    let poll = app.metrics.polling();
    let seen = |at: i64| (at > 0).then_some(at);
    Ok(Forge {
        name: "github",
        connected,
        projects: projects.total,
        failing_projects: projects.failing,
        last_poll_at: seen(poll.ended),
        last_clean_at: seen(poll.clean),
        last_poll_millis: poll.millis,
        interval_secs: poll.interval,
        next_poll_at: seen(poll.ended).map(|at| at + poll.interval),
        errors: poll.errors,
        paused_secs: app
            .github
            .blocked_until()
            .map_or(0, |until| (until - time).max(0)),
        budget_left: app.github.remaining(),
    })
}

async fn collect(app: &App) -> anyhow::Result<Stats> {
    let s = metrics::snapshot(app).await?;
    let runs = history(app, s.at).await?;
    let listed = runner_list(app, s.at).await?;
    let forges = vec![forge(app, s.at).await?];
    let m = &app.metrics;
    let (failed, locked) = m.security();
    let (data_bytes, log_bytes) = m.data_bytes();
    let count = |name: &str| {
        RUNNERS
            .iter()
            .position(|r| *r == name)
            .map_or(0, |at| s.runners[at])
    };
    Ok(Stats {
        now: s.at,
        ready: Readiness {
            failing: failing(app).await,
        },
        server: Server {
            version: env!("CARGO_PKG_VERSION"),
            started_at: m.started_at(),
            uptime_secs: m.uptime(),
            memory_bytes: s.memory,
            db_bytes: s.db_bytes,
            wal_bytes: s.wal_bytes,
            disk_total_bytes: s.disk.as_ref().map(|d| d.total),
            disk_free_bytes: s.disk.as_ref().map(|d| d.free),
            data_dir: app.data_dir.display().to_string(),
            data_bytes,
            log_bytes,
        },
        queue: Queue {
            queued: s.queued,
            awaiting_approval: s.awaiting,
            running: s.running,
            oldest_wait_secs: s.oldest_queued.map(|at| (s.at - at).max(0)),
        },
        runs,
        runners: Runners {
            online: count("online"),
            paused: count("paused"),
            offline: count("offline"),
            outdated: count("outdated"),
            revoked: count("revoked"),
            capacity: s.capacity,
            in_use: s.running,
            listed,
        },
        forges,
        security: Security {
            login_failures: failed,
            lockouts: locked,
            hashing_in_use: super::HASHING_PERMITS - app.hashing.available_permits(),
            hashing_limit: super::HASHING_PERMITS,
        },
    })
}

/// The page's JSON, from the cache while it is fresh. Like the metrics page it is made by one
/// caller at a time and kept for a few seconds, so that any number of open tabs cost one set of
/// queries every few seconds, not each.
async fn page(app: &App) -> anyhow::Result<Arc<str>> {
    let m = &app.metrics;
    let mut cache = m.stats_cache.lock().await;
    if let Some((at, text)) = &*cache
        && at.elapsed() < m.ttl
    {
        return Ok(text.clone());
    }
    let text: Arc<str> = serde_json::to_string(&collect(app).await?)?.into();
    *cache = Some((Instant::now(), text.clone()));
    Ok(text)
}

/// Everything the health page shows, in one call. Admin only, by the route's `Need`.
pub async fn stats(State(app): State<App>) -> Result<Response, Fail> {
    let busy = Fail::Status(
        StatusCode::SERVICE_UNAVAILABLE,
        "the database is busy, try again",
    );
    match tokio::time::timeout(app.metrics.timeout, page(&app)).await {
        Ok(text) => Ok((
            [(header::CONTENT_TYPE, "application/json")],
            text?.to_string(),
        )
            .into_response()),
        Err(_) => Err(busy),
    }
}
