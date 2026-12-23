//! Limits on API tokens, kept in memory: a bucket per token for requests, and a count of
//! failed attempts per client address. Both take the time as an argument, so tests need no clock.
// ponytail: a restart clears both, and behind a proxy every client shares its address. Move them
// into the database only if someone relies on a limit across restarts.

use aws_lc_rs::constant_time;
use axum::http::{HeaderMap, HeaderValue};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// A token may send this many requests at once, then `per_minute` more every minute.
pub const BURST: u32 = 20;
pub const DEFAULT_PER_MINUTE: u32 = 60;
const MAX_KEYS: usize = 10_000;

/// What a request has left, for the response headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub limit: u32,
    pub remaining: u32,
    /// Seconds until the bucket is full again.
    pub reset: u32,
}

impl Rate {
    pub fn apply(self, headers: &mut HeaderMap) {
        for (name, value) in [
            ("x-ratelimit-limit", self.limit),
            ("x-ratelimit-remaining", self.remaining),
            ("x-ratelimit-reset", self.reset),
        ] {
            headers.insert(name, HeaderValue::from(value));
        }
    }
}

/// A token bucket for each token.
pub struct Buckets {
    per_minute: AtomicU32,
    burst: AtomicU32,
    map: Mutex<HashMap<i64, (f64, f64)>>,
}

impl Buckets {
    pub fn new(per_minute: u32) -> Self {
        Self {
            per_minute: AtomicU32::new(per_minute),
            burst: AtomicU32::new(BURST),
            map: Mutex::default(),
        }
    }

    pub fn per_minute(&self) -> u32 {
        self.per_minute.load(Relaxed)
    }

    #[cfg(test)]
    pub fn set_rate(&self, per_minute: u32) {
        self.per_minute.store(per_minute, Relaxed);
    }

    /// For tests that send more requests than a real token may.
    #[cfg(test)]
    pub fn relax(&self) {
        self.per_minute.store(6_000_000, Relaxed);
        self.burst.store(1_000_000, Relaxed);
    }

    /// Takes one request from the bucket of `token` at time `at` (seconds, any origin). `Err`
    /// carries the whole seconds to wait.
    pub fn take(&self, token: i64, at: f64) -> Result<Rate, u32> {
        let per_minute = self.per_minute();
        let burst = f64::from(self.burst.load(Relaxed));
        let per_sec = f64::from(per_minute) / 60.0;
        let Ok(mut map) = self.map.lock() else {
            return Err(60);
        };
        if map.len() >= MAX_KEYS {
            // A full bucket is the same as none.
            map.retain(|_, (level, _)| *level < burst);
        }
        let entry = map.entry(token).or_insert((burst, at));
        let level = (entry.0 + (at - entry.1).max(0.0) * per_sec).min(burst);
        *entry = (level, at);
        let wait = |level: f64| ((1.0 - level) / per_sec).ceil().max(1.0) as u32;
        if level < 1.0 {
            return Err(wait(level));
        }
        entry.0 = level - 1.0;
        Ok(Rate {
            limit: per_minute,
            remaining: entry.0.floor() as u32,
            reset: ((burst - entry.0) / per_sec).ceil() as u32,
        })
    }
}

/// How the client of a failed attempt is counted: an IPv6 customer holds a whole /64.
fn address_key(address: &str) -> String {
    super::super::auth::address_group(address)
}

const WINDOW_SECS: i64 = 600;
/// Attempts with a malformed or unknown public id that one address may make in a window, before
/// it is answered 429. Nothing else counts against an address.
const SPRAY_BUDGET: u32 = 300;
/// The same attempts from anywhere, in one second. Many addresses cannot make the counters above
/// evict each other, or the database, one lookup at a time.
const FLOOD_PER_SEC: u32 = 50;
/// Wrong secrets for one public id in `GUESS_WINDOW_SECS`, before that id is locked.
const GUESS_BUDGET: u32 = 10;
const GUESS_WINDOW_SECS: i64 = 60;
const LOCK_SECS: i64 = 60;

/// What to do with an attempt, before any lookup.
#[derive(Debug, PartialEq, Eq)]
pub enum Check {
    Go,
    /// The id has had too many wrong secrets lately. Answered like any bad token, without a lookup.
    Locked,
    /// Too many ids that do not exist, from this address or from everywhere. The seconds to wait.
    Limited(i64),
}

/// Limits on failed attempts. A 256-bit secret cannot be guessed, so these are not about guessing:
/// they keep a flood of bad tokens from using the one database connection, without letting one
/// person lock out another.
///
/// - An address is counted only for ids that do not exist or are not shaped like one. A script that
///   presents a real token that has expired, or was revoked, is not an attacker and counts for nothing.
/// - A wrong secret is counted for its public id, which is not secret: ten in a minute lock that id for
///   a minute, with the answer every bad token gets.
/// - **The holder of the right secret is never limited.** Every time an id is found in the database,
///   its stored hash is remembered for ten minutes, and a request whose secret has that hash goes
///   on to the lookup whatever limit applies. Nobody can lock out the owner by guessing, and a token
///   that was never used is as safe as one that was, as soon as the server has looked it up once.
/// - Nothing that works for one id lifts a limit for another.
pub struct Guard {
    state: Mutex<GuardState>,
    flood_per_sec: AtomicU32,
}

impl Default for Guard {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            flood_per_sec: AtomicU32::new(FLOOD_PER_SEC),
        }
    }
}

#[derive(Default)]
struct GuardState {
    sprays: HashMap<String, (u32, i64)>,
    ids: HashMap<String, Known>,
    /// The second, and the attempts with an unknown id in it.
    flood: (i64, u32),
}

/// What is remembered of an id that exists.
struct Known {
    /// The hash the database holds for it.
    hash: String,
    seen_until: i64,
    count: u32,
    since: i64,
    locked_until: i64,
}

/// Makes room for one more: drops what is over, and then the oldest.
fn make_room<V>(map: &mut HashMap<String, V>, over: impl Fn(&V) -> bool, age: impl Fn(&V) -> i64) {
    if map.len() < MAX_KEYS {
        return;
    }
    map.retain(|_, v| !over(v));
    if map.len() >= MAX_KEYS
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, v)| age(v))
            .map(|(k, _)| k.clone())
    {
        map.remove(&oldest);
    }
}

impl Guard {
    /// `public_id` is `None` for a token that is not shaped like one. `secret_hash` is the hash of
    /// what was presented.
    pub fn check(
        &self,
        address: &str,
        public_id: Option<&str>,
        secret_hash: &str,
        now: i64,
    ) -> Check {
        let limit = self.flood_per_sec.load(Relaxed);
        let Ok(state) = self.state.lock() else {
            return Check::Limited(WINDOW_SECS);
        };
        let known = public_id.and_then(|id| state.ids.get(id));
        let right = known.is_some_and(|k| {
            (k.seen_until > now || k.locked_until > now)
                && constant_time::verify_slices_are_equal(k.hash.as_bytes(), secret_hash.as_bytes())
                    .is_ok()
        });
        if right {
            return Check::Go;
        }
        if known.is_some_and(|k| k.locked_until > now) {
            return Check::Locked;
        }
        if state.flood.0 == now && state.flood.1 >= limit {
            return Check::Limited(1);
        }
        match state.sprays.get(&address_key(address)) {
            Some((count, since)) if now - since < WINDOW_SECS && *count >= SPRAY_BUDGET => {
                Check::Limited(since + WINDOW_SECS - now)
            }
            _ => Check::Go,
        }
    }

    /// An attempt with an id that does not exist, or none.
    pub fn sprayed(&self, address: &str, now: i64) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.flood.0 != now {
            state.flood = (now, 0);
        }
        state.flood.1 += 1;
        make_room(
            &mut state.sprays,
            |(_, since)| now - since >= WINDOW_SECS,
            |(_, since)| *since,
        );
        let entry = state.sprays.entry(address_key(address)).or_insert((0, now));
        if now - entry.1 >= WINDOW_SECS {
            *entry = (0, now);
        }
        entry.0 += 1;
    }

    /// The id exists, and this is the hash the database holds for it.
    pub fn known(&self, public_id: &str, stored_hash: &str, now: i64) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        remember(&mut state.ids, public_id, stored_hash, now);
    }

    /// A wrong secret for an id that exists.
    pub fn guessed(&self, public_id: &str, stored_hash: &str, now: i64) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let k = remember(&mut state.ids, public_id, stored_hash, now);
        if now - k.since >= GUESS_WINDOW_SECS {
            (k.count, k.since) = (0, now);
        }
        k.count += 1;
        if k.count >= GUESS_BUDGET {
            (k.count, k.since, k.locked_until) = (0, now, now + LOCK_SECS);
        }
    }

    /// For tests that send more unknown ids in a second than a real client may.
    #[cfg(test)]
    pub fn relax(&self) {
        self.flood_per_sec.store(u32::MAX, Relaxed);
    }

    /// A server that has just started: nothing is remembered.
    #[cfg(test)]
    pub fn forget(&self) {
        if let Ok(mut state) = self.state.lock() {
            *state = GuardState::default();
        }
    }
}

fn remember<'a>(
    ids: &'a mut HashMap<String, Known>,
    public_id: &str,
    stored_hash: &str,
    now: i64,
) -> &'a mut Known {
    make_room(
        ids,
        |k| k.seen_until <= now && k.locked_until <= now,
        |k| k.seen_until,
    );
    let k = ids.entry(public_id.to_owned()).or_insert_with(|| Known {
        hash: String::new(),
        seen_until: 0,
        count: 0,
        since: now,
        locked_until: 0,
    });
    // The database's word, as it is now: a token made again, or a hash changed, is followed.
    if k.hash != stored_hash {
        k.hash = stored_hash.to_owned();
    }
    k.seen_until = now + WINDOW_SECS;
    k
}

/// How many refusals are written to the log: a flood must not fill it.
#[derive(Default)]
pub struct LogLimit(Mutex<(i64, u32, u32)>);

const LOG_WINDOW_SECS: i64 = 10;
const LOG_LINES: u32 = 20;

impl LogLimit {
    /// `Some(n)`: write a line now, and say that `n` were left out since the last one.
    pub fn permit(&self, now: i64) -> Option<u32> {
        let Ok(mut state) = self.0.lock() else {
            return None;
        };
        let (start, lines, skipped) = &mut *state;
        if now - *start >= LOG_WINDOW_SECS {
            (*start, *lines) = (now, 0);
        }
        if *lines < LOG_LINES {
            *lines += 1;
            return Some(std::mem::take(skipped));
        }
        *skipped += 1;
        None
    }
}

/// Uses of expired tokens, so that the audit log gets a row for the first and then at most one
/// an hour, with how many came in between.
#[derive(Default)]
pub struct ExpiredUses(Mutex<HashMap<i64, (u32, i64)>>);

const AUDIT_EVERY_SECS: i64 = 3600;

impl ExpiredUses {
    /// Counts one use. `Some(n)`: write a row now, for `n` uses since the last one.
    pub fn count(&self, token: i64, now: i64) -> Option<u32> {
        let Ok(mut map) = self.0.lock() else {
            return None;
        };
        if map.len() >= MAX_KEYS {
            map.retain(|_, (_, last)| now - *last < AUDIT_EVERY_SECS);
        }
        let entry = map.entry(token).or_insert((0, i64::MIN / 2));
        entry.0 += 1;
        if now - entry.1 >= AUDIT_EVERY_SECS {
            let n = entry.0;
            *entry = (0, now);
            return Some(n);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bucket_allows_a_burst_then_refills() {
        let buckets = Buckets::new(60);
        for left in (0..20).rev() {
            let rate = buckets.take(1, 100.0).unwrap();
            assert_eq!((rate.limit, rate.remaining), (60, left));
        }
        assert_eq!(buckets.take(1, 100.0), Err(1));
        // Another token has its own bucket.
        assert!(buckets.take(2, 100.0).is_ok());
        // One a second at 60 a minute.
        assert_eq!(buckets.take(1, 100.4), Err(1));
        assert_eq!(buckets.take(1, 101.0).map(|r| r.remaining), Ok(0));
        // Never more than the burst, however long it rests.
        assert_eq!(buckets.take(1, 9000.0).map(|r| r.remaining), Ok(19));
    }

    #[test]
    fn a_slow_rate_says_how_long_to_wait() {
        let buckets = Buckets::new(6);
        for _ in 0..20 {
            buckets.take(1, 0.0).unwrap();
        }
        assert_eq!(buckets.take(1, 0.0), Err(10));
    }

    const A: &str = "203.0.113.1";

    #[test]
    fn only_unknown_ids_count_against_an_address() {
        let guard = Guard::default();
        guard.relax();
        for _ in 0..SPRAY_BUDGET {
            assert_eq!(guard.check(A, None, "h", 100), Check::Go);
            guard.sprayed(A, 100);
        }
        assert_eq!(guard.check(A, None, "h", 160), Check::Limited(540));
        // Another address is not touched, and the window ends.
        assert_eq!(guard.check("203.0.113.2", None, "h", 160), Check::Go);
        assert_eq!(guard.check(A, None, "h", 700), Check::Go);
        // Wrong secrets for ids that exist, in any number, never count against an address.
        let other = Guard::default();
        for n in 0..200 {
            other.guessed(&format!("{n:012}"), "stored", 100);
        }
        assert_eq!(other.check(A, Some("000000000001"), "h", 101), Check::Go);
    }

    #[test]
    fn wrong_secrets_lock_their_id_and_no_other() {
        let guard = Guard::default();
        for _ in 0..GUESS_BUDGET - 1 {
            guard.guessed("aaaaaaaaaaaa", "stored", 100);
        }
        assert_eq!(guard.check(A, Some("aaaaaaaaaaaa"), "x", 100), Check::Go);
        guard.guessed("aaaaaaaaaaaa", "stored", 100);
        assert_eq!(
            guard.check(A, Some("aaaaaaaaaaaa"), "x", 101),
            Check::Locked
        );
        assert_eq!(
            guard.check(A, Some("aaaaaaaaaaaa"), "y", 159),
            Check::Locked
        );
        assert_eq!(guard.check(A, Some("bbbbbbbbbbbb"), "x", 101), Check::Go);
        // Brief: it ends, and counting starts again.
        assert_eq!(guard.check(A, Some("aaaaaaaaaaaa"), "x", 161), Check::Go);
        // Slow guessing, a few a minute, is not a flood.
        for n in 0..50 {
            guard.guessed("cccccccccccc", "stored", 1000 + n * 20);
        }
        assert_eq!(guard.check(A, Some("cccccccccccc"), "x", 2000), Check::Go);
    }

    #[test]
    fn the_holder_of_the_right_secret_is_never_throttled() {
        let guard = Guard::default();
        for _ in 0..GUESS_BUDGET {
            guard.guessed("aaaaaaaaaaaa", "good", 101);
        }
        for _ in 0..SPRAY_BUDGET {
            guard.sprayed(A, 101);
        }
        // Locked, and the address is over: the right secret passes, a wrong one does not. The
        // token was never used. All that is known of it is what the guessing looked up.
        assert_eq!(guard.check(A, Some("aaaaaaaaaaaa"), "good", 102), Check::Go);
        assert_eq!(
            guard.check(A, Some("aaaaaaaaaaaa"), "bad", 102),
            Check::Locked
        );
        // What is known of one id lifts nothing for another.
        assert!(matches!(
            guard.check(A, Some("bbbbbbbbbbbb"), "good", 102),
            Check::Limited(_)
        ));
        // A server that has just started knows nothing, until a lookup tells it again.
        guard.forget();
        assert_eq!(guard.check(A, Some("aaaaaaaaaaaa"), "bad", 102), Check::Go);
        for _ in 0..GUESS_BUDGET {
            guard.guessed("aaaaaaaaaaaa", "good", 103);
        }
        assert_eq!(
            guard.check(A, Some("aaaaaaaaaaaa"), "bad", 104),
            Check::Locked
        );
        assert_eq!(guard.check(A, Some("aaaaaaaaaaaa"), "good", 104), Check::Go);
        // It is followed when the database says another hash, after a token is made again.
        guard.known("aaaaaaaaaaaa", "newer", 105);
        assert_eq!(
            guard.check(A, Some("aaaaaaaaaaaa"), "good", 106),
            Check::Locked
        );
        assert_eq!(
            guard.check(A, Some("aaaaaaaaaaaa"), "newer", 106),
            Check::Go
        );
    }

    #[test]
    fn unknown_ids_have_a_ceiling_for_the_whole_server() {
        let guard = Guard::default();
        guard.known("aaaaaaaaaaaa", "good", 100);
        // Fifty a second, each from an address of its own, as a rotating /64 would send them.
        for n in 0..FLOOD_PER_SEC {
            let address = format!("2001:db8:{n:x}::1");
            assert_eq!(guard.check(&address, None, "h", 100), Check::Go, "{n}");
            guard.sprayed(&address, 100);
        }
        assert_eq!(
            guard.check("2001:db8:ffff::1", None, "h", 100),
            Check::Limited(1)
        );
        assert_eq!(
            guard.check("203.0.113.8", Some("zzzzzzzzzzzz"), "h", 100),
            Check::Limited(1)
        );
        // The holder of a token the server has looked up is not held back, and the next second is free.
        assert_eq!(
            guard.check("203.0.113.8", Some("aaaaaaaaaaaa"), "good", 100),
            Check::Go
        );
        assert_eq!(guard.check("2001:db8:ffff::1", None, "h", 101), Check::Go);
        // Each address was counted once: none is near its own budget.
        assert_eq!(guard.check("2001:db8:1::1", None, "h", 101), Check::Go);
    }

    #[test]
    fn the_counters_stay_bounded() {
        let guard = Guard::default();
        guard.relax();
        for n in 0..MAX_KEYS * 2 {
            guard.guessed(&format!("{n:012}"), "h", 100);
            guard.sprayed(&format!("10.0.{}.{}", n / 250, n % 250), 100);
        }
        let state = guard.state.lock().unwrap();
        assert!(state.ids.len() <= MAX_KEYS && state.sprays.len() <= MAX_KEYS);
    }

    #[test]
    fn the_log_takes_a_few_lines_and_counts_the_rest() {
        let log = LogLimit::default();
        let written: Vec<_> = (0..100).filter_map(|_| log.permit(1000)).collect();
        assert_eq!(written.len(), LOG_LINES as usize);
        assert_eq!(log.permit(1005), None);
        // The next window says how many were left out.
        assert_eq!(log.permit(1011), Some(81));
        assert_eq!(log.permit(1012), Some(0));
    }

    #[test]
    fn an_expired_token_is_audited_once_an_hour() {
        let uses = ExpiredUses::default();
        assert_eq!(uses.count(1, 1000), Some(1));
        assert_eq!(uses.count(1, 1001), None);
        assert_eq!(uses.count(1, 2000), None);
        assert_eq!(uses.count(1, 4600), Some(3));
        assert_eq!(uses.count(2, 4600), Some(1));
    }
}
