//! What the server and the runner say to each other: JSON over HTTPS, runner calls server.

use serde::{Deserialize, Serialize};

/// Bump on any incompatible change. The server accepts this version and the previous one,
/// so upgrade the server first.
pub const VERSION: u32 = 1;
pub const VERSION_HEADER: &str = "millgate-protocol";

/// Largest log body in one request, and largest stored log of one step.
pub const LOG_CHUNK: usize = 256 * 1024;
pub const LOG_CAP: u64 = 10 * 1024 * 1024;

pub fn supported(version: u32) -> bool {
    version >= 1 && (version == VERSION || version + 1 == VERSION)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Register {
    pub token: String,
    pub name: String,
    pub labels: Vec<String>,
    pub capacity: u32,
}

#[derive(Serialize, Deserialize)]
pub struct Registered {
    pub id: i64,
    pub credential: String,
}

#[derive(Serialize, Deserialize)]
pub struct Job {
    pub run_id: i64,
    pub repo_url: String,
    pub image: String,
    /// Shell scripts of the steps after the checkout, which is step 0.
    pub steps: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Heartbeat {
    pub runs: Vec<i64>,
}

#[derive(Serialize, Deserialize)]
pub struct HeartbeatReply {
    /// Runs the runner must stop: cancelled, lost or no longer its own.
    pub cancel: Vec<i64>,
    pub lease_secs: u64,
}

#[derive(Serialize, Deserialize)]
pub struct LogReply {
    /// The offset the server wants next.
    pub next: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Success,
    Failure,
    Cancelled,
    TimedOut,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Success => "success",
            State::Failure => "failure",
            State::Cancelled => "cancelled",
            State::TimedOut => "timed_out",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepReport {
    pub state: State,
    pub exit_code: Option<i64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    pub state: State,
    pub error: String,
}

/// Labels are short, lower-case words. Returns them sorted and deduplicated.
pub fn labels(input: &[String]) -> Option<Vec<String>> {
    let mut out: Vec<String> = input
        .iter()
        .flat_map(|s| s.split(|c: char| c == ',' || c.is_whitespace()))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    out.sort();
    out.dedup();
    let ok = |s: &String| {
        s.len() <= 32
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
    };
    (out.len() <= 16 && out.iter().all(ok)).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_window_and_labels() {
        assert!(supported(VERSION));
        assert!(!supported(0));
        assert!(!supported(VERSION + 1));
        assert_eq!(
            labels(&["b, a b".into()]),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(labels(&["<x>".into()]), None);
    }
}
