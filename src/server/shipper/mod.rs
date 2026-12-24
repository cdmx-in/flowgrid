//! Log shipping to OpenSearch: step logs, audit events and run events, sent from where they
//! already are (the log files, the audit log, the event log) with a checkpoint for each, so
//! that nothing is copied into a queue and a restart loses nothing.
//!
//! Layout: `config` (settings and their checks), `client` (HTTP and sanitised failures), `docs`
//! (documents), `deliver` (the task), `setup` (the buttons), `api`. The SQL is `db::shipping`.

mod api;
pub(super) mod client;
pub mod config;
mod deliver;
mod docs;
mod setup;

#[cfg(test)]
mod fake_os;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_real;
#[cfg(test)]
mod tests_safety;
#[cfg(test)]
pub(crate) mod tests_setup;

pub use api::routes;
pub use deliver::start;

use client::Failure;
use config::Settings;
use serde::Serialize;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The purpose bound into the sealed secret.
const SECRET_PURPOSE: &str = "log-shipping:1";

/// The timings. Fixed in a real server, short in tests.
#[derive(Clone, Copy)]
pub struct Tuning {
    pub request_timeout: Duration,
    pub connect_timeout: Duration,
    pub backoff_base: Duration,
    pub backoff_cap: Duration,
    /// Largest answer read from the cluster.
    pub max_response: usize,
    /// How long a test event is looked for.
    pub find_for: Duration,
    /// Replaces the flush interval between passes.
    pub idle: Option<Duration>,
    /// How long the page's count of what is waiting is reused: counting takes the one connection.
    pub lag_ttl: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            backoff_base: Duration::from_secs(1),
            backoff_cap: Duration::from_secs(60),
            max_response: 4 * 1024 * 1024,
            find_for: Duration::from_secs(20),
            idle: None,
            lag_ttl: Duration::from_secs(5),
        }
    }
}

#[derive(Clone, Default, Serialize)]
pub struct Stats {
    /// Failures since the last success: the newest.
    pub last_error: Option<Failure>,
    pub last_error_at: Option<i64>,
    /// Documents sent again after a failed or partial answer, since the server started.
    pub retried: u64,
    /// Documents refused for good and skipped, since the server started.
    pub skipped_since_start: u64,
    pub last_skip: Option<String>,
    /// Bytes of the batch in memory now, and the most there has been.
    pub buffered_bytes: usize,
    pub buffered_peak: usize,
    /// What the last connection test found: name, version, health.
    pub cluster: Option<String>,
    #[serde(skip)]
    pub state: &'static str,
}

/// What is waiting: bytes of log lines, steps they are in, and rows of the other two kinds.
pub type Lag = (u64, usize, i64);

/// What the rest of the server holds of the shipper.
pub struct Shipping {
    /// Wakes the task: settings changed, or a pause was lifted.
    pub wake: tokio::sync::Notify,
    tuning: Mutex<Tuning>,
    /// Changes when checkpoints are reset, so that a batch in flight does not put them back.
    generation: AtomicU64,
    stats: Mutex<Stats>,
    /// The index and `_id` of the last test event: the only document "Remove" may delete.
    pub test_event: Mutex<Option<(String, String)>>,
    /// The last count of what is waiting, and when it was made.
    lag: Mutex<Option<(std::time::Instant, Lag)>>,
    /// Setup steps running now. They wait on a cluster, so only a few at once.
    slots: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Default for Shipping {
    fn default() -> Self {
        Self {
            wake: tokio::sync::Notify::new(),
            tuning: Mutex::new(Tuning::default()),
            generation: AtomicU64::new(0),
            stats: Mutex::default(),
            test_event: Mutex::default(),
            lag: Mutex::default(),
            slots: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
        }
    }
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shipping {
    /// A place for one setup step, or `None` when too many are waiting on a cluster.
    pub fn slot(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.slots.clone().try_acquire_owned().ok()
    }

    /// The count of what is waiting, from `make` unless one was made less than `lag_ttl` ago.
    pub async fn lag_cached<F, E>(&self, make: F) -> Result<Lag, E>
    where
        F: std::future::Future<Output = Result<Lag, E>>,
    {
        let ttl = self.tuning().lag_ttl;
        if let Some((at, lag)) = *locked(&self.lag)
            && at.elapsed() < ttl
        {
            return Ok(lag);
        }
        let lag = make.await?;
        *locked(&self.lag) = Some((std::time::Instant::now(), lag));
        Ok(lag)
    }

    pub fn note_cluster(&self, text: String) {
        locked(&self.stats).cluster = Some(text);
    }

    pub fn tuning(&self) -> Tuning {
        *locked(&self.tuning)
    }

    #[cfg(test)]
    pub fn set_tuning(&self, tuning: Tuning) {
        *locked(&self.tuning) = tuning;
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub fn bump_generation(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn stats(&self) -> Stats {
        locked(&self.stats).clone()
    }

    pub fn set_state(&self, state: &'static str) {
        locked(&self.stats).state = state;
    }

    pub fn note_error(&self, failure: &Failure) {
        let mut stats = locked(&self.stats);
        stats.last_error = Some(failure.clone());
        stats.last_error_at = Some(crate::server::now());
    }

    pub fn note_ok(&self) {
        locked(&self.stats).last_error = None;
    }

    pub fn note_retried(&self, n: u64) {
        locked(&self.stats).retried += n;
    }

    pub fn note_skip(&self, status: u16, error_type: &str) {
        let mut stats = locked(&self.stats);
        stats.skipped_since_start += 1;
        stats.last_skip = Some(format!("HTTP {status} {error_type}"));
    }

    pub fn note_buffered(&self, bytes: usize) {
        let mut stats = locked(&self.stats);
        stats.buffered_bytes = bytes;
        stats.buffered_peak = stats.buffered_peak.max(bytes);
    }
}

/// `off`, `paused`, `not_configured` or `on`.
pub fn state_of(s: &Settings) -> &'static str {
    if !s.enabled {
        "off"
    } else if s.paused {
        "paused"
    } else if s.url.is_empty() || !s.kinds.any() {
        "not_configured"
    } else {
        "on"
    }
}
