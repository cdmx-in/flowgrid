//! Prometheus metrics: counters kept in memory, gauges read from the database, one text page.
//!
//! `/metrics` is off (404) unless a token is configured. Every label is one of a few fixed
//! words, so the number of series does not grow with projects, runs, runners or users. A
//! scrape reads the database with a few indexed queries, one scrape at a time, and the text
//! is kept for a few seconds.

use super::db::{self, Access};
use super::{App, Fail, health, now};
use crate::protocol;
use aws_lc_rs::{constant_time, digest};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::fmt::{Display, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The final states of a run and of a step.
pub const FINAL: [&str; 6] = [
    "success",
    "failure",
    "cancelled",
    "timed_out",
    "lost",
    "skipped",
];
/// The states a run waits or works in. The others are in `FINAL`.
const ACTIVE: [&str; 3] = ["queued", "awaiting_approval", "running"];
/// Runner states. A runner is the first of them it fits: revoked, then a protocol the server
/// does not speak, then silent for longer than the lease, then paused.
pub const RUNNERS: [&str; 5] = ["online", "paused", "offline", "outdated", "revoked"];
/// Route groups: the label of the request counter. Never a path.
const GROUPS: [&str; 5] = ["ui", "api", "runner", "health", "metrics"];
const CLASSES: [&str; 4] = ["2xx", "3xx", "4xx", "5xx"];
/// Upper bounds of the run duration histogram, in seconds.
const BUCKETS: [u64; 11] = [1, 5, 15, 30, 60, 120, 300, 600, 1800, 3600, 7200];
const MIN_TOKEN: usize = 32;
const MAX_TOKEN: usize = 512;
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";
/// How often the data directory is measured again, in the background.
const WALK_EVERY: Duration = Duration::from_secs(300);
/// Not measured yet.
const UNKNOWN: u64 = u64::MAX;

/// The metrics token, kept as a digest. Nothing here can print it.
pub struct Token([u8; 32]);

impl Token {
    /// `Err` says what is wrong with the token, never the token.
    fn new(text: &str) -> anyhow::Result<Self> {
        let length = text.chars().count();
        anyhow::ensure!(
            length >= MIN_TOKEN,
            "the metrics token must be at least {MIN_TOKEN} characters, this one has {length}"
        );
        anyhow::ensure!(
            length <= MAX_TOKEN && text.chars().all(|c| c.is_ascii_graphic()),
            "the metrics token must be printable ASCII without spaces, at most {MAX_TOKEN} characters"
        );
        Ok(Self(digest_of(text)))
    }

    /// Both sides are hashed first, so length and content do not show in the time taken.
    fn matches(&self, given: &str) -> bool {
        constant_time::verify_slices_are_equal(&self.0, &digest_of(given)).is_ok()
    }
}

fn digest_of(text: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(digest::digest(&digest::SHA256, text.as_bytes()).as_ref());
    out
}

/// Most of a token file that is read: a token is at most 512 characters.
const MAX_FILE: u64 = 1024;

/// The token in a file, and whether the file lets group or others read it.
pub(super) fn read_token_file(path: &Path) -> anyhow::Result<(String, bool)> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    // The kind of error, never the text of one: it could carry a path or a name.
    let failed =
        |e: std::io::Error| anyhow::anyhow!("cannot read the metrics token file: {}", e.kind());
    let file = std::fs::File::open(path).map_err(failed)?;
    let open = file.metadata().map_err(failed)?.mode() & 0o077 != 0;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "the metrics token file is longer than {MAX_FILE} bytes"
    );
    let text = String::from_utf8(bytes)
        .map_err(|_| anyhow::anyhow!("the metrics token file is not text"))?;
    Ok((text.trim().to_owned(), open))
}

/// The token from the environment variable or from a file, if either is set.
pub fn load_token(inline: Option<String>, file: Option<&Path>) -> anyhow::Result<Option<String>> {
    match (inline, file) {
        (Some(_), Some(_)) => anyhow::bail!("set the metrics token or its file, not both"),
        (Some(token), None) => Ok(Some(token)),
        (None, Some(path)) => {
            let (token, open) = read_token_file(path)?;
            if open {
                tracing::warn!(
                    file = %path.display(),
                    "the metrics token file is readable by group or others: run chmod 600 on it"
                );
            }
            Ok(Some(token))
        }
        (None, None) => Ok(None),
    }
}

#[derive(Default)]
struct Poll {
    ended: AtomicI64,
    clean: AtomicI64,
    millis: AtomicU64,
    interval: AtomicU64,
    cycles: AtomicU64,
    errors: AtomicU64,
}

/// How polling a forge has gone since the server started. Times are Unix seconds, 0: never.
pub struct PollStats {
    /// When the last round ended, and when the last one without an error did.
    pub ended: i64,
    pub clean: i64,
    /// How long the last round took, in milliseconds.
    pub millis: i64,
    /// Seconds between rounds.
    pub interval: i64,
    pub cycles: i64,
    /// Rounds with an error, or cut short by a rate limit.
    pub errors: i64,
}

#[derive(Default)]
struct Histogram {
    /// Runs of at most `BUCKETS[i]` seconds, and of more than the bucket before. The last
    /// holds the rest (`+Inf`).
    buckets: [AtomicU64; BUCKETS.len() + 1],
    sum: AtomicU64,
}

pub struct Metrics {
    started: Instant,
    started_at: i64,
    token: Option<Token>,
    /// Longest a scrape waits for the database.
    pub timeout: Duration,
    /// How long a rendered page is served again.
    pub ttl: Duration,
    pub ready: health::Ready,
    cache: tokio::sync::Mutex<Option<(Instant, Arc<str>)>>,
    /// The same for the health page's JSON, which `ttl` also governs.
    pub(super) stats_cache: tokio::sync::Mutex<Option<(Instant, Arc<str>)>>,
    /// How many times the database was read for a page. For tests.
    pub collections: AtomicU64,
    collect_millis: AtomicU64,
    runs: [AtomicU64; FINAL.len()],
    steps: [AtomicU64; FINAL.len()],
    duration: Histogram,
    logins_failed: AtomicU64,
    lockouts: AtomicU64,
    http: [[AtomicU64; CLASSES.len()]; GROUPS.len()],
    poll: Poll,
    /// Bytes of the data directory and of its logs. `UNKNOWN` until the first walk ends.
    data_bytes: AtomicU64,
    log_bytes: AtomicU64,
    walking: AtomicBool,
}

impl Metrics {
    /// `token` is the one `/metrics` asks for. `None` leaves `/metrics` off.
    pub fn new(token: Option<&str>) -> anyhow::Result<Self> {
        Ok(Self {
            started: Instant::now(),
            started_at: now(),
            token: token.map(Token::new).transpose()?,
            timeout: Duration::from_secs(5),
            ttl: Duration::from_secs(5),
            ready: health::Ready::default(),
            cache: tokio::sync::Mutex::new(None),
            stats_cache: tokio::sync::Mutex::new(None),
            collections: AtomicU64::new(0),
            collect_millis: AtomicU64::new(0),
            runs: Default::default(),
            steps: Default::default(),
            duration: Histogram::default(),
            logins_failed: AtomicU64::new(0),
            lockouts: AtomicU64::new(0),
            http: Default::default(),
            poll: Poll::default(),
            data_bytes: AtomicU64::new(UNKNOWN),
            log_bytes: AtomicU64::new(UNKNOWN),
            walking: AtomicBool::new(false),
        })
    }

    pub fn started_at(&self) -> i64 {
        self.started_at
    }

    pub fn uptime(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// A run reached a final state. `secs` is how long it ran, if it ever started.
    pub fn run_ended(&self, state: &str, secs: Option<i64>) {
        if let Some(at) = FINAL.iter().position(|s| *s == state) {
            self.runs[at].fetch_add(1, Relaxed);
        }
        // Only a run that ran to its own end says how long a run takes.
        if let (Some(secs), "success" | "failure" | "timed_out") = (secs, state) {
            self.observe(u64::try_from(secs).unwrap_or(0));
        }
    }

    pub fn observe(&self, secs: u64) {
        let at = BUCKETS
            .iter()
            .position(|&le| secs <= le)
            .unwrap_or(BUCKETS.len());
        self.duration.buckets[at].fetch_add(1, Relaxed);
        self.duration.sum.fetch_add(secs, Relaxed);
    }

    pub fn step_ended(&self, state: &str) {
        if let Some(at) = FINAL.iter().position(|s| *s == state) {
            self.steps[at].fetch_add(1, Relaxed);
        }
    }

    pub fn login_failed(&self) {
        self.logins_failed.fetch_add(1, Relaxed);
    }

    pub fn locked_out(&self) {
        self.lockouts.fetch_add(1, Relaxed);
    }

    /// Failed logins and refused attempts since the server started.
    pub fn security(&self) -> (u64, u64) {
        (
            self.logins_failed.load(Relaxed),
            self.lockouts.load(Relaxed),
        )
    }

    /// One answered request. Groups and classes are the fixed lists, never the path.
    pub fn answered(&self, path: &str, status: StatusCode) {
        let group = match path {
            p if p.starts_with("/api/v1/runner/") => 2,
            p if p.starts_with("/api/") => 1,
            "/healthz" | "/readyz" => 3,
            "/metrics" => 4,
            _ => 0,
        };
        // Only final answers count. An informational 1xx is none.
        if let Some(class) = usize::from(status.as_u16() / 100)
            .checked_sub(2)
            .filter(|&c| c < CLASSES.len())
        {
            self.http[group][class].fetch_add(1, Relaxed);
        }
    }

    /// A round of polling ended.
    pub fn polled(&self, took: Duration, clean: bool, interval: Duration) {
        let p = &self.poll;
        let time = now();
        p.cycles.fetch_add(1, Relaxed);
        p.ended.store(time, Relaxed);
        p.millis
            .store(u64::try_from(took.as_millis()).unwrap_or(u64::MAX), Relaxed);
        p.interval.store(interval.as_secs(), Relaxed);
        if clean {
            p.clean.store(time, Relaxed);
        } else {
            p.errors.fetch_add(1, Relaxed);
        }
    }

    pub fn polling(&self) -> PollStats {
        let p = &self.poll;
        let n = |v: &AtomicU64| i64::try_from(v.load(Relaxed)).unwrap_or(i64::MAX);
        PollStats {
            ended: p.ended.load(Relaxed),
            clean: p.clean.load(Relaxed),
            millis: n(&p.millis),
            interval: n(&p.interval),
            cycles: n(&p.cycles),
            errors: n(&p.errors),
        }
    }

    /// Bytes below the data directory, and below its logs, as of the last walk.
    pub fn data_bytes(&self) -> (Option<u64>, Option<u64>) {
        let known = |v: &AtomicU64| Some(v.load(Relaxed)).filter(|&n| n != UNKNOWN);
        (known(&self.data_bytes), known(&self.log_bytes))
    }

    /// Measures the data directory now and then, off the request path. It may take long on a
    /// directory of many logs, and nothing waits for it.
    // ponytail: a walk every five minutes. Count in `logs::append` if that is too stale.
    pub fn measure(&self, app: &App) {
        if self.walking.swap(true, Relaxed) {
            return;
        }
        let app = app.clone();
        tokio::spawn(async move {
            loop {
                let dir = app.data_dir.clone();
                if let Ok((data, logs)) = tokio::task::spawn_blocking(move || walk(&dir)).await {
                    app.metrics.data_bytes.store(data, Relaxed);
                    app.metrics.log_bytes.store(logs, Relaxed);
                }
                tokio::time::sleep(WALK_EVERY).await;
            }
        });
    }
}

/// Bytes of all files below `dir`, and of those below its `logs` directory. Symbolic links
/// are not followed.
pub fn walk(dir: &Path) -> (u64, u64) {
    fn below(dir: &Path, depth: u32) -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        entries
            .flatten()
            .map(|entry| match entry.file_type() {
                Ok(t) if t.is_file() => entry.metadata().map_or(0, |m| m.len()),
                Ok(t) if t.is_dir() && depth < 4 => below(&entry.path(), depth + 1),
                _ => 0,
            })
            .sum()
    }
    (below(dir, 0), below(&dir.join("logs"), 1))
}

/// What the database and the disk say right now.
pub struct Snapshot {
    pub at: i64,
    pub queued: i64,
    pub awaiting: i64,
    pub running: i64,
    /// When the oldest queued run was made.
    pub oldest_queued: Option<i64>,
    /// Runners by `RUNNERS`, in that order.
    pub runners: [i64; RUNNERS.len()],
    /// Slots of the runners that are online and not paused.
    pub capacity: i64,
    /// Seconds since the newest and the oldest heartbeat, of runners not revoked.
    pub heartbeat_min: Option<i64>,
    pub heartbeat_max: Option<i64>,
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub disk: Option<Disk>,
    pub memory: Option<u64>,
}

pub struct Disk {
    pub total: u64,
    pub free: u64,
}

async fn size(path: PathBuf) -> u64 {
    tokio::fs::metadata(path).await.map_or(0, |m| m.len())
}

pub(super) async fn disk(path: PathBuf) -> Option<Disk> {
    // A call into the kernel that a stuck mount can hold up: not on the async threads.
    tokio::task::spawn_blocking(move || {
        let stat = rustix::fs::statvfs(&path).ok()?;
        Some(Disk {
            total: stat.f_blocks.saturating_mul(stat.f_frsize),
            free: stat.f_bavail.saturating_mul(stat.f_frsize),
        })
    })
    .await
    .ok()?
}

/// Resident memory from `/proc`, on Linux. `None` elsewhere.
async fn resident() -> Option<u64> {
    let text = tokio::fs::read_to_string("/proc/self/status").await.ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib * 1024)
}

/// Reads the database and the disk. Each query takes the one connection by itself and gives it
/// back, so that a scrape never holds up the rest for longer than one of them.
pub async fn snapshot(app: &App) -> anyhow::Result<Snapshot> {
    app.metrics.collections.fetch_add(1, Relaxed);
    let began = Instant::now();
    let time = now();
    let access = Access::system();
    let active = db::health::active_runs(&app.store, &access).await?;
    let count = |name: &str| active.iter().find(|r| r.state == name).map_or(0, |r| r.n);
    let oldest_queued = db::health::oldest_queued(&app.store, &access).await?;
    // A runner counts as online while a lease it renewed would still be valid.
    let cutoff = time - app.lease_secs.cast_signed();
    let version = i64::from(protocol::VERSION);
    let groups = db::health::runner_groups(&app.store, &access, time, version, cutoff).await?;
    let mut runners = [0; RUNNERS.len()];
    let (mut capacity, mut newest, mut oldest) = (0, None::<i64>, None::<i64>);
    for group in groups {
        if let Some(at) = RUNNERS.iter().position(|s| *s == group.state) {
            runners[at] = group.n;
        }
        if group.state == "online" {
            capacity = group.capacity;
        }
        if group.state != "revoked" {
            newest = newest.into_iter().chain(group.newest).min();
            oldest = oldest.into_iter().chain(group.oldest).max();
        }
    }
    let snapshot = Snapshot {
        at: time,
        queued: count("queued"),
        awaiting: count("awaiting_approval"),
        running: count("running"),
        oldest_queued,
        runners,
        capacity,
        heartbeat_min: newest,
        heartbeat_max: oldest,
        db_bytes: size(app.data_dir.join("flowgrid.db")).await,
        wal_bytes: size(app.data_dir.join("flowgrid.db-wal")).await,
        disk: disk(app.data_dir.clone()).await,
        memory: resident().await,
    };
    let took = u64::try_from(began.elapsed().as_millis()).unwrap_or(0);
    app.metrics.collect_millis.store(took, Relaxed);
    Ok(snapshot)
}

/// The text format, written by hand: a family is its HELP and TYPE lines, then its samples.
pub(super) struct Page(pub(super) String);

impl Page {
    pub(super) fn family(&mut self, name: &str, kind: &str, help: &str) {
        let help = help.replace('\\', "\\\\").replace('\n', "\\n");
        let _ = write!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}\n");
    }

    pub(super) fn sample(&mut self, name: &str, labels: &[(&str, &str)], value: impl Display) {
        self.0.push_str(name);
        for (i, (key, text)) in labels.iter().enumerate() {
            let text = text
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n");
            let open = if i == 0 { '{' } else { ',' };
            let _ = write!(self.0, "{open}{key}=\"{text}\"");
        }
        if !labels.is_empty() {
            self.0.push('}');
        }
        let _ = writeln!(self.0, " {value}");
    }

    /// A family of one sample.
    fn one(&mut self, name: &str, kind: &str, help: &str, value: impl Display) {
        self.family(name, kind, help);
        self.sample(name, &[], value);
    }
}

fn render(app: &App, s: &Snapshot, ready: bool) -> String {
    let m = &app.metrics;
    let mut p = Page(String::with_capacity(8 * 1024));
    p.family(
        "flowgrid_build_info",
        "gauge",
        "The version of this server, as a label. Always 1.",
    );
    let version = [("version", env!("CARGO_PKG_VERSION"))];
    p.sample("flowgrid_build_info", &version, 1);
    p.one(
        "flowgrid_process_start_time_seconds",
        "gauge",
        "When the server started, in seconds since the Unix epoch.",
        m.started_at,
    );
    p.one(
        "flowgrid_process_uptime_seconds",
        "gauge",
        "Seconds since the server started.",
        m.uptime(),
    );
    if let Some(bytes) = s.memory {
        p.one(
            "flowgrid_process_resident_memory_bytes",
            "gauge",
            "Resident memory of the server, from /proc. Absent where there is no /proc.",
            bytes,
        );
    }

    p.one(
        "flowgrid_ready",
        "gauge",
        "1 while the server is ready, as /readyz says: database, data directory and migrations. 0 when not.",
        u8::from(ready),
    );
    p.family(
        "flowgrid_runs",
        "gauge",
        "Runs not finished, by state. The queue depth is the queued state.",
    );
    for (state, n) in ACTIVE.iter().zip([s.queued, s.awaiting, s.running]) {
        p.sample("flowgrid_runs", &[("state", state)], n);
    }
    let waited = s.oldest_queued.map_or(0, |at| (s.at - at).max(0));
    p.one(
        "flowgrid_queue_oldest_age_seconds",
        "gauge",
        "Seconds the oldest queued run has waited. 0 when nothing is queued.",
        waited,
    );
    p.family(
        "flowgrid_runs_finished_total",
        "counter",
        "Runs that reached a final state since the server started, by state.",
    );
    for (state, n) in FINAL.iter().zip(&m.runs) {
        let labels = [("state", *state)];
        p.sample("flowgrid_runs_finished_total", &labels, n.load(Relaxed));
    }
    p.family(
        "flowgrid_run_duration_seconds",
        "histogram",
        "How long runs that succeeded, failed or timed out took, from claim to end, since the server started.",
    );
    let mut so_far = 0;
    for (le, n) in BUCKETS.iter().zip(&m.duration.buckets) {
        so_far += n.load(Relaxed);
        let le = le.to_string();
        p.sample(
            "flowgrid_run_duration_seconds_bucket",
            &[("le", &le)],
            so_far,
        );
    }
    so_far += m.duration.buckets[BUCKETS.len()].load(Relaxed);
    p.sample(
        "flowgrid_run_duration_seconds_bucket",
        &[("le", "+Inf")],
        so_far,
    );
    p.sample(
        "flowgrid_run_duration_seconds_sum",
        &[],
        m.duration.sum.load(Relaxed),
    );
    p.sample("flowgrid_run_duration_seconds_count", &[], so_far);
    p.family(
        "flowgrid_steps_finished_total",
        "counter",
        "Steps that reached a final state since the server started, by state.",
    );
    for (state, n) in FINAL.iter().zip(&m.steps) {
        let labels = [("state", *state)];
        p.sample("flowgrid_steps_finished_total", &labels, n.load(Relaxed));
    }

    p.family(
        "flowgrid_runners",
        "gauge",
        "Runners by state: revoked, outdated protocol, offline (no heartbeat within the lease), paused, online.",
    );
    for (state, n) in RUNNERS.iter().zip(s.runners) {
        p.sample("flowgrid_runners", &[("state", state)], n);
    }
    p.one(
        "flowgrid_runner_capacity_slots",
        "gauge",
        "Runs at once that the online runners that are not paused can take.",
        s.capacity,
    );
    p.one(
        "flowgrid_runner_slots_in_use",
        "gauge",
        "Runs being run now.",
        s.running,
    );
    if let (Some(min), Some(max)) = (s.heartbeat_min, s.heartbeat_max) {
        let name = "flowgrid_runner_heartbeat_age_seconds";
        p.family(
            name,
            "gauge",
            "Seconds since the newest and the oldest heartbeat of the runners that are not revoked. Absent without runners.",
        );
        p.sample(name, &[("stat", "min")], min);
        p.sample(name, &[("stat", "max")], max);
    }

    let poll = m.polling();
    let forge = [("forge", "github")];
    p.family(
        "flowgrid_poll_cycles_total",
        "counter",
        "Rounds of polling a forge since the server started.",
    );
    p.sample("flowgrid_poll_cycles_total", &forge, poll.cycles);
    p.family(
        "flowgrid_poll_errors_total",
        "counter",
        "Rounds that had an error, or were cut short by a rate limit, since the server started.",
    );
    p.sample("flowgrid_poll_errors_total", &forge, poll.errors);
    let name = "flowgrid_poll_last_success_timestamp_seconds";
    p.family(
        name,
        "gauge",
        "When the last round without an error ended, in seconds since the Unix epoch. 0: none yet.",
    );
    p.sample(name, &forge, poll.clean);
    p.family(
        "flowgrid_poll_duration_seconds",
        "gauge",
        "How long the last round of polling took.",
    );
    let took = poll.millis as f64 / 1000.0;
    p.sample("flowgrid_poll_duration_seconds", &forge, took);
    let paused = app
        .github
        .blocked_until()
        .map_or(0, |until| (until - s.at).max(0));
    let name = "flowgrid_forge_rate_limit_pause_seconds";
    p.family(
        name,
        "gauge",
        "Seconds left of a pause for a forge's rate limit. 0: not paused.",
    );
    p.sample(name, &forge, paused);
    if let Some(left) = app.github.remaining() {
        let name = "flowgrid_forge_rate_limit_remaining";
        p.family(
            name,
            "gauge",
            "What the forge's last answer said was left of the request budget.",
        );
        p.sample(name, &forge, left);
    }

    p.one(
        "flowgrid_database_size_bytes",
        "gauge",
        "Size of the database file.",
        s.db_bytes,
    );
    p.one(
        "flowgrid_database_wal_size_bytes",
        "gauge",
        "Size of the database's write-ahead log.",
        s.wal_bytes,
    );
    let (data, logs) = m.data_bytes();
    if let Some(bytes) = data {
        p.one(
            "flowgrid_data_dir_used_bytes",
            "gauge",
            "Bytes of files in the data directory, measured every few minutes.",
            bytes,
        );
    }
    if let Some(bytes) = logs {
        p.one(
            "flowgrid_log_stored_bytes",
            "gauge",
            "Bytes of step logs on disk, measured every few minutes.",
            bytes,
        );
    }
    if let Some(disk) = &s.disk {
        p.one(
            "flowgrid_data_dir_filesystem_size_bytes",
            "gauge",
            "Size of the file system that holds the data directory.",
            disk.total,
        );
        p.one(
            "flowgrid_data_dir_filesystem_free_bytes",
            "gauge",
            "Bytes free for the server on the file system that holds the data directory.",
            disk.free,
        );
    }

    let (failed, locked) = m.security();
    p.one(
        "flowgrid_login_failures_total",
        "counter",
        "Logins with a wrong email or password since the server started.",
        failed,
    );
    p.one(
        "flowgrid_login_lockouts_total",
        "counter",
        "Logins refused because of too many attempts since the server started.",
        locked,
    );
    p.one(
        "flowgrid_password_hashing_permits_in_use",
        "gauge",
        "Password hashes being computed now.",
        super::HASHING_PERMITS - app.hashing.available_permits(),
    );
    p.one(
        "flowgrid_password_hashing_permits_limit",
        "gauge",
        "Most password hashes computed at once.",
        super::HASHING_PERMITS,
    );

    p.family(
        "flowgrid_http_requests_total",
        "counter",
        "Requests answered since the server started, by route group and status class.",
    );
    for (group, row) in GROUPS.iter().zip(&m.http) {
        for (class, n) in CLASSES.iter().zip(row) {
            let labels = [("group", *group), ("class", *class)];
            p.sample("flowgrid_http_requests_total", &labels, n.load(Relaxed));
        }
    }
    let took = m.collect_millis.load(Relaxed) as f64 / 1000.0;
    p.one(
        "flowgrid_scrape_collect_seconds",
        "gauge",
        "How long reading the database and disk for the last page took.",
        took,
    );
    p.0
}

/// The page, from the cache while it is fresh. Whoever finds it stale makes the next one, and
/// the others wait for that, so that scrapes never run side by side.
async fn page(app: &App) -> anyhow::Result<Arc<str>> {
    let m = &app.metrics;
    let mut cache = m.cache.lock().await;
    if let Some((at, text)) = &*cache
        && at.elapsed() < m.ttl
    {
        return Ok(text.clone());
    }
    let ready = health::failing(app).await.is_none();
    let text: Arc<str> = render(app, &snapshot(app).await?, ready).into();
    *cache = Some((Instant::now(), text.clone()));
    Ok(text)
}

pub async fn scrape(State(app): State<App>) -> Result<Response, Fail> {
    let busy = Fail::Status(
        StatusCode::SERVICE_UNAVAILABLE,
        "metrics are not available right now",
    );
    // Giving up drops the waiting query, so that the connection is free for logins.
    match tokio::time::timeout(app.metrics.timeout, page(&app)).await {
        Ok(Ok(text)) => {
            Ok(([(header::CONTENT_TYPE, CONTENT_TYPE)], text.to_string()).into_response())
        }
        Ok(Err(error)) => {
            tracing::warn!(error = format!("{error:#}"), "metrics failed");
            Err(busy)
        }
        Err(_) => {
            tracing::warn!("metrics timed out");
            Err(busy)
        }
    }
}

/// The gate for `/metrics`: 404 while there is no token. With a token, a bearer credential
/// decides alone, and without one an admin's session is enough, for a browser.
pub async fn admit(app: &App, headers: &HeaderMap) -> Result<(), Fail> {
    let login = || Fail::Status(StatusCode::UNAUTHORIZED, "log in first, or send the token");
    let Some(token) = &app.metrics.token else {
        return Err(Fail::Status(StatusCode::NOT_FOUND, "not found"));
    };
    // An empty header is none: a client that always sends one is not sending a wrong token.
    if let Some(given) = headers.get(header::AUTHORIZATION).filter(|v| !v.is_empty()) {
        let right = given
            .to_str()
            .ok()
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|given| token.matches(given));
        return if right { Ok(()) } else { Err(login()) };
    }
    match super::auth::caller(app, headers).await? {
        None => Err(login()),
        Some(user) if user.admin => Ok(()),
        Some(_) => Err(Fail::Status(
            StatusCode::FORBIDDEN,
            "you do not have permission for this",
        )),
    }
}
