//! What the server and the runner say to each other: JSON over HTTPS, runner calls server.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Bump on any incompatible change. Upgrade the server first: it speaks only this version, so an
/// older runner is refused (426) until it is upgraded. 4: a step's secrets, which a runner of 3
/// would have left out and printed unmasked, and its `artifacts:`. 5: a step's registry login,
/// which a runner of 4 would pull with and not mask, and the ref a cache is for.
pub const VERSION: u32 = 5;
pub const VERSION_HEADER: &str = "flowgrid-protocol";

/// What a runner can do that an older one of the same protocol version cannot, as words
/// separated by commas. An older runner sends none. It still takes every run, and the server
/// says on the run what was left undone.
pub const FEATURES_HEADER: &str = "flowgrid-features";
/// The runner keeps and uploads the files a step names under `artifacts:`.
pub const ARTIFACTS: &str = "artifacts";
/// Most files and directories the archive of one step may hold.
pub const ARTIFACT_ENTRIES: u64 = 10_000;

/// Largest log body in one request, and largest stored log of one step.
pub const LOG_CHUNK: usize = 256 * 1024;
pub const LOG_CAP: u64 = 10 * 1024 * 1024;
/// Largest report of one scanner, sent whole. Semgrep's is mostly its thousand rules, some
/// 2 MiB before the first finding.
pub const REPORT_CAP: usize = 16 * 1024 * 1024;

pub fn supported(version: u32) -> bool {
    version == VERSION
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
    pub project_id: i64,
    pub repo_url: String,
    /// The commit to check out. Empty for the default branch.
    pub commit: String,
    /// Commits to fetch. `0` is the full history.
    pub depth: u32,
    /// Read-only token for this one repository. Empty for a public repository by URL.
    pub clone_token: String,
    /// Directories below the workspace kept between runs.
    pub cache: Vec<String>,
    /// What kind of ref the run builds, and its name. Runs of different refs share no cache.
    #[serde(default)]
    pub cache_scope: String,
    /// Added to every step's environment.
    pub env: Vec<(String, String)>,
    /// The steps after the checkout, which is step 0.
    pub steps: Vec<JobStep>,
    /// Largest archive of one step's kept files, and of the files in it, in bytes.
    #[serde(default)]
    pub artifact_max: u64,
}

#[derive(Serialize, Deserialize)]
pub struct JobStep {
    pub image: String,
    pub script: String,
    pub timeout_secs: Option<u64>,
    /// `""` to end the run when this step fails, `continue` or `ignore` to go on.
    pub on_failure: String,
    /// A step the runner has built in; `image` and `script` are then empty. `""`: a script.
    pub uses: String,
    pub with: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    /// Variables of this step alone, and never written anywhere.
    #[serde(default)]
    pub secrets: Vec<Secret>,
    /// `""`, or why the server will not let this step run: it fails with this as its reason.
    #[serde(default)]
    pub refused: String,
    /// Paths of the workspace to keep when the step ends.
    #[serde(default)]
    pub artifacts: Vec<String>,
    /// What signs the pull of `image`, which is then written out in full. It is never in the
    /// step's environment, arguments or files.
    #[serde(default)]
    pub login: Option<Login>,
}

/// A login to a container registry. No `Debug`, for the password.
#[derive(Serialize, Deserialize)]
pub struct Login {
    /// The host: `docker.io`, `ghcr.io`, `registry.example.com:5000`.
    pub registry: String,
    pub username: String,
    pub password: String,
}

impl Job {
    /// Every value of this job that no log may hold.
    pub fn masked(&self) -> impl Iterator<Item = &str> {
        let secrets = self.steps.iter().flat_map(|step| &step.secrets);
        let logins = self.steps.iter().filter_map(|step| step.login.as_ref());
        secrets
            .map(|secret| secret.value.as_str())
            .chain(logins.map(|login| login.password.as_str()))
            .chain([self.clone_token.as_str()])
    }
}

/// A secret a step is given. No `Debug` here, nor on [`Job`] or [`JobStep`]: a `{:?}` of one
/// would print the value.
#[derive(Serialize, Deserialize)]
pub struct Secret {
    pub name: String,
    pub value: String,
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

/// What the server says to a report. Only a runner of the security pool sends one, so it needed
/// no version of its own.
#[derive(Serialize, Deserialize)]
pub struct ReportReply {
    /// Empty: taken. Else why it cannot be, which fails the step.
    pub refused: String,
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
        assert!(!supported(VERSION - 1));
        assert_eq!(
            labels(&["b, a b".into()]),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(labels(&["<x>".into()]), None);
    }
}
