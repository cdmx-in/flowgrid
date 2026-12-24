//! Notifications: a run that ends is reported to Google Chat, to email and to WhatsApp.
//!
//! The run's own transaction writes the outbox rows, so a finish is never lost and a repeated
//! finish adds nothing. A worker sends them later, one task per channel, with bounded retries.
//! A channel that fails or hangs holds up nothing but itself, and never the run.
//!
//! Nothing here reaches a message but a short snapshot of the run: no log text, no environment,
//! no error text from a runner. The address, password or token of a channel is sealed in the
//! database and is never returned, logged or put in an error.

pub mod chat;
pub mod mail;
pub mod routes;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_real;
pub mod whatsapp;

use super::db::{self, Access};
use super::{App, Inner, now};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

/// Most channels, and most recipients of one mail channel.
pub const MAX_CHANNELS: i64 = 50;
/// Unsent messages one channel may hold. A dead webhook fills its own 200 and nobody else's.
pub(crate) const MAX_PENDING: i64 = 200;
pub const MAX_RECIPIENTS: usize = 10;
/// Tries per message, the first included. The waits grow by four times from `backoff_secs`.
const MAX_ATTEMPTS: i64 = 5;
/// Sent and failed rows are kept this long, then dropped.
const KEEP_SECS: i64 = 30 * 24 * 3600;

/// A value that must not reach a log, an error or an API answer.
#[derive(Clone, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// How a run ended. The five final states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Failure,
    Cancelled,
    TimedOut,
    Lost,
}

impl Outcome {
    pub fn parse(state: &str) -> Option<Self> {
        Some(match state {
            "success" => Self::Success,
            "failure" => Self::Failure,
            "cancelled" => Self::Cancelled,
            "timed_out" => Self::TimedOut,
            "lost" => Self::Lost,
            _ => return None,
        })
    }

    #[cfg(test)]
    pub const ALL: [Outcome; 5] = [
        Self::Success,
        Self::Failure,
        Self::Cancelled,
        Self::TimedOut,
        Self::Lost,
    ];

    #[cfg(test)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Lost => "lost",
        }
    }

    /// What went wrong, as opposed to what was asked for: a cancel is neither.
    pub fn bad(self) -> bool {
        matches!(self, Self::Failure | Self::TimedOut | Self::Lost)
    }

    /// For a sentence: "Run 12 failed".
    pub fn verb(self) -> &'static str {
        match self {
            Self::Success => "succeeded",
            Self::Failure => "failed",
            Self::Cancelled => "was cancelled",
            Self::TimedOut => "timed out",
            Self::Lost => "was lost",
        }
    }

    /// For a badge: one word or two, sentence case.
    pub fn word(self) -> &'static str {
        match self {
            Self::Success => "Succeeded",
            Self::Failure => "Failed",
            Self::Cancelled => "Cancelled",
            Self::TimedOut => "Timed out",
            Self::Lost => "Lost",
        }
    }

    /// A shape next to the word, so that colour is never the only sign.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Success => "\u{2713}",
            Self::Failure => "\u{2717}",
            Self::Cancelled => "\u{25A0}",
            Self::TimedOut => "\u{23F1}",
            Self::Lost => "\u{26A0}",
        }
    }
}

/// Which finishes a project wants on a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    All,
    Failures,
    /// Failures, and the first success after one.
    Recovery,
}

impl Rule {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "all" => Some(Self::All),
            "failures" => Some(Self::Failures),
            "recovery" => Some(Self::Recovery),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Failures => "failures",
            Self::Recovery => "recovery",
        }
    }

    /// `previous` is how the run before this one, of the same thing, ended.
    pub fn wants(self, outcome: Outcome, previous: Option<Outcome>) -> bool {
        match self {
            Self::All => true,
            Self::Failures => outcome.bad(),
            Self::Recovery => {
                outcome.bad() || (outcome == Outcome::Success && previous.is_some_and(Outcome::bad))
            }
        }
    }
}

/// What a message says. Short, single-line text only: every field is cleaned and cut when the
/// snapshot is made, because project names, refs, commit subjects and step names come from
/// repositories.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Event {
    /// A test message, not a run.
    #[serde(default)]
    pub sample: bool,
    pub run_id: i64,
    pub number: i64,
    pub outcome: Outcome,
    /// The first success after a failure.
    #[serde(default)]
    pub recovered: bool,
    pub project: String,
    /// `branch`, `tag`, `pr` or `manual`.
    pub kind: String,
    /// The branch, tag or pull request number.
    pub reference: String,
    /// The branch of a pull request.
    pub branch: String,
    pub sha: String,
    pub subject: String,
    pub duration_secs: Option<i64>,
    pub runner: String,
    pub step: String,
    pub step_exit: Option<i64>,
}

impl Event {
    /// A sample for the test button: every field a real one can have.
    pub fn sample(outcome: Outcome) -> Self {
        let failed = !matches!(outcome, Outcome::Success);
        Self {
            sample: true,
            run_id: 0,
            number: 42,
            outcome,
            recovered: false,
            project: "Sample project".into(),
            kind: "branch".into(),
            reference: "main".into(),
            branch: "main".into(),
            sha: "3f9c2ab".into(),
            subject: "Sample commit: update the build".into(),
            duration_secs: (outcome != Outcome::Lost).then_some(192),
            runner: "runner-1".into(),
            step: if failed {
                "Run the tests".into()
            } else {
                String::new()
            },
            step_exit: matches!(outcome, Outcome::Failure).then_some(1),
        }
    }

    /// "Branch", "main".
    pub fn place(&self) -> (&'static str, String) {
        match self.kind.as_str() {
            "tag" => ("Tag", self.reference.clone()),
            "pr" if self.branch.is_empty() => ("Pull request", format!("#{}", self.reference)),
            "pr" => (
                "Pull request",
                format!("#{} from {}", self.reference, self.branch),
            ),
            "branch" => ("Branch", self.reference.clone()),
            _ => ("Started", "by hand".into()),
        }
    }

    /// "3m 12s".
    pub fn duration(&self) -> Option<String> {
        let s = self.duration_secs.filter(|s| *s >= 0)?;
        Some(match s {
            0..=59 => format!("{s}s"),
            60..=3599 => format!("{}m {}s", s / 60, s % 60),
            _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
        })
    }

    /// The step the run stopped at, for the label before it.
    pub fn step_label(&self) -> &'static str {
        if self.outcome.bad() && self.outcome != Outcome::Lost {
            "Failed step"
        } else {
            "Stopped during"
        }
    }
}

/// The link of the "Open run" button, from the configured external URL and never from a
/// request. `None` if it is not set or is not a web address.
pub fn link(app: &Inner, event: &Event) -> Option<String> {
    let base = app.external_url.as_deref()?;
    let url = reqwest::Url::parse(base).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return None;
    }
    let base = base.trim_end_matches('/');
    Some(if event.sample {
        format!("{base}/settings/integrations")
    } else {
        format!("{base}/runs/{}", event.run_id)
    })
}

/// One line, no control or direction-changing characters, at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut space = true;
    let mut count = 0;
    for c in text.chars() {
        let hidden = matches!(c, '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{FEFF}')
            || ('\u{202A}'..='\u{202E}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c);
        if hidden || (c.is_control() && !c.is_whitespace()) {
            continue;
        }
        if c.is_whitespace() {
            if !space {
                out.push(' ');
            }
            space = true;
            continue;
        }
        space = false;
        if count == max {
            out.truncate(out.trim_end().len());
            out.push('\u{2026}');
            return out;
        }
        out.push(c);
        count += 1;
    }
    out.trim_end().to_owned()
}

/// Why a send failed, in words that are safe to show: a fixed phrase and a status code, never
/// what the other side answered and never an address.
#[derive(Debug, PartialEq)]
pub struct Failure {
    /// A timeout, a rate limit or a server error may pass. A refusal will not.
    pub retry: bool,
    pub why: String,
}

impl Failure {
    pub fn retry(why: impl Into<String>) -> Self {
        Self {
            retry: true,
            why: why.into(),
        }
    }

    pub fn refused(why: impl Into<String>) -> Self {
        Self {
            retry: false,
            why: why.into(),
        }
    }
}

/// What the server sends with, and the settings tests change.
pub struct Notifier {
    http: Mutex<reqwest::Client>,
    /// Tests only: where the "https://chat.googleapis.com" requests really go.
    chat_origin: Mutex<Option<String>>,
    /// Tests only: where the "https://graph.facebook.com" requests really go.
    graph_origin: Mutex<Option<String>>,
    /// Wakes the worker when a run ends.
    wake: tokio::sync::Notify,
    /// Channels with a task running.
    busy: Mutex<HashSet<i64>>,
    tuning: Mutex<Tuning>,
}

#[derive(Clone, Copy)]
pub struct Tuning {
    /// The wait after the first failure. Each further one waits four times as long.
    pub backoff_secs: i64,
    /// For one request to Chat, and for one SMTP command.
    pub timeout: Duration,
    /// Chat allows one message a second to a space.
    pub chat_gap: Duration,
}

impl Notifier {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            http: Mutex::new(client(false)?),
            chat_origin: Mutex::new(None),
            graph_origin: Mutex::new(None),
            wake: tokio::sync::Notify::new(),
            busy: Mutex::default(),
            tuning: Mutex::new(Tuning {
                backoff_secs: 30,
                timeout: Duration::from_secs(15),
                chat_gap: Duration::from_millis(1100),
            }),
        })
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub fn tuning(&self) -> Tuning {
        self.tuning.lock().map_or_else(|e| *e.into_inner(), |t| *t)
    }

    fn client(&self) -> reqwest::Client {
        self.http
            .lock()
            .map_or_else(|e| e.into_inner().clone(), |c| c.clone())
    }

    fn chat_origin(&self) -> Option<String> {
        self.chat_origin.lock().ok()?.clone()
    }

    fn graph_origin(&self) -> Option<String> {
        self.graph_origin.lock().ok()?.clone()
    }

    #[cfg(test)]
    pub fn point_chat_at(&self, origin: &str) -> anyhow::Result<()> {
        *self.http.lock().map_err(|_| anyhow::anyhow!("lock"))? = client(true)?;
        *self
            .chat_origin
            .lock()
            .map_err(|_| anyhow::anyhow!("lock"))? = Some(origin.to_owned());
        Ok(())
    }

    #[cfg(test)]
    pub fn point_whatsapp_at(&self, origin: &str) -> anyhow::Result<()> {
        *self.http.lock().map_err(|_| anyhow::anyhow!("lock"))? = client(true)?;
        *self
            .graph_origin
            .lock()
            .map_err(|_| anyhow::anyhow!("lock"))? = Some(origin.to_owned());
        Ok(())
    }

    #[cfg(test)]
    pub fn tune(&self, tuning: Tuning) {
        if let Ok(mut t) = self.tuning.lock() {
            *t = tuning;
        }
    }
}

/// No redirect is followed: the webhook URL is the whole of where this may go. Proxies come
/// from the environment, as for every other outbound call.
fn client(no_proxy: bool) -> anyhow::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("flowgrid/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if no_proxy {
        builder = builder.no_proxy();
    }
    Ok(builder.build()?)
}

/// Where a channel sends to. Everything but the secret.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Config {
    Chat {
        /// The end of the webhook's token, so that an admin can tell two apart.
        hint: String,
    },
    Email {
        host: String,
        port: u16,
        tls: Tls,
        username: String,
        from: String,
        #[serde(default)]
        reply_to: String,
        to: Vec<String>,
        /// A private certificate authority to trust for this server, PEM. Public, not a secret.
        #[serde(default)]
        ca_pem: String,
    },
    Whatsapp {
        /// The sending number's ID in Meta's Cloud API: digits.
        phone_number_id: String,
        /// The approved template to send, and the language it was registered in.
        template: String,
        language: String,
        /// Phone numbers in international form, `+` and digits. Personal data.
        to: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    /// Connect in the clear, then upgrade. A server that cannot is refused.
    Starttls,
    /// TLS from the first byte.
    #[serde(rename = "tls")]
    Implicit,
    /// Only for a relay on this host.
    None,
}

impl Tls {
    pub fn as_str(self) -> &'static str {
        match self {
            Tls::Starttls => "starttls",
            Tls::Implicit => "tls",
            Tls::None => "none",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "starttls" => Tls::Starttls,
            "tls" => Tls::Implicit,
            "none" => Tls::None,
            _ => return None,
        })
    }
}

/// What a secret is sealed for: the channel, and where it will be sent. A row edited in the
/// database to point elsewhere cannot open the secret that was sealed for the old target, and an
/// ID that was used once is never given out again (AUTOINCREMENT).
pub fn secret_purpose(channel: i64, config: &Config) -> String {
    format!(
        "notify-channel:{channel}:{}",
        crate::server::auth::hash_token(&target(config))
    )
}

/// Where a channel sends, as one string: what a change of must come with the password again.
pub fn target(config: &Config) -> String {
    match config {
        Config::Chat { .. } => "chat".to_owned(),
        Config::Email {
            host,
            port,
            tls,
            username,
            ca_pem,
            ..
        } => format!(
            "email\n{host}\n{port}\n{}\n{username}\n{ca_pem}",
            tls.as_str()
        ),
        // The host is fixed: the token goes only to Meta, for this sending number.
        Config::Whatsapp {
            phone_number_id, ..
        } => format!("whatsapp\n{phone_number_id}"),
    }
}

pub const UNOPENABLE: &str = "the stored secret cannot be opened: it was sealed under another master key, or for other settings than these";

/// The channel's secret, if it opens for this channel and these settings.
pub fn open_secret(app: &Inner, channel: i64, config: &Config, sealed: &[u8]) -> Option<Secret> {
    app.key
        .open(&secret_purpose(channel, config), sealed)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(Secret::new)
}

/// A sample of every kind of message, for the test button.
pub async fn send_test(
    app: &App,
    config: &Config,
    secret: &Secret,
    channel: i64,
    outcome: Outcome,
) -> Result<(), Failure> {
    let event = Event::sample(outcome);
    send(app, config, secret, channel, &event, None).await
}

/// The outbox row a message is for, and who may write to it: what lets a retry skip the
/// recipients the message already reached.
type Ledger<'a> = Option<(i64, &'a Access)>;

async fn send(
    app: &App,
    config: &Config,
    secret: &Secret,
    channel: i64,
    event: &Event,
    ledger: Ledger<'_>,
) -> Result<(), Failure> {
    let link = link(app, event);
    match config {
        Config::Chat { .. } => {
            let payload = chat::payload(event, link.as_deref());
            chat::post(app, secret.expose(), &payload).await
        }
        Config::Email { .. } => mail::send(app, config, secret, channel, event, link).await,
        Config::Whatsapp { .. } => {
            whatsapp::send(app, config, secret, event, link.as_deref(), ledger).await
        }
    }
}

/// Starts the worker that sends what is in the outbox.
pub fn start(app: App) {
    tokio::spawn(async move {
        loop {
            if let Err(error) = dispatch(&app).await {
                tracing::error!(error = format!("{error:#}"), "notification worker failed");
            }
            let wait = tokio::time::sleep(Duration::from_secs(2));
            tokio::select! {
                () = app.notify.wake.notified() => {}
                () = wait => {}
            }
        }
    });
}

struct Busy(App, i64);

impl Drop for Busy {
    fn drop(&mut self) {
        if let Ok(mut busy) = self.0.notify.busy.lock() {
            busy.remove(&self.1);
        }
    }
}

/// One task for each channel with something due. A channel that is slow or down holds up its
/// own messages only. Returns the tasks, for tests.
pub async fn dispatch(app: &App) -> anyhow::Result<Vec<tokio::task::JoinHandle<()>>> {
    let time = now();
    let access = Access::system();
    db::notify::prune_outbox(&app.store, &access, time - KEEP_SECS).await?;
    let due = db::notify::due_channels(&app.store, &access, time).await?;
    let mut tasks = Vec::new();
    for channel_id in due {
        let first = app
            .notify
            .busy
            .lock()
            .is_ok_and(|mut busy| busy.insert(channel_id));
        if !first {
            continue;
        }
        let guard = Busy(app.clone(), channel_id);
        tasks.push(tokio::spawn(async move {
            if let Err(error) = drain(&guard.0, guard.1).await {
                tracing::error!(error = format!("{error:#}"), "notification delivery failed");
            }
        }));
    }
    Ok(tasks)
}

/// Sends what is due on one channel, oldest first. Each statement is its own: the connection is
/// free while a message is on its way.
async fn drain(app: &App, channel_id: i64) -> anyhow::Result<()> {
    let access = Access::system();
    loop {
        let time = now();
        let Some(row) = db::notify::next_due(&app.store, &access, channel_id, time).await? else {
            return Ok(());
        };
        let channel = db::notify::channel(&app.store, &access, channel_id).await?;
        let tuning = app.notify.tuning();
        let mut chat = false;
        let result = match channel {
            None => Err(Failure::refused("the channel was removed")),
            Some(c) if !c.enabled => Err(Failure::refused("the channel was disabled")),
            Some(c) => {
                let config = db::notify::load_config(&app.store, &access, channel_id)
                    .await
                    .ok()
                    .flatten();
                let event: Result<Event, _> = serde_json::from_str(&row.event);
                chat = matches!(config, Some(Config::Chat { .. }));
                match (config, event) {
                    (None, _) => Err(Failure::refused("the channel's settings cannot be read")),
                    (_, Err(_)) => Err(Failure::refused("the queued message cannot be read")),
                    (Some(config), Ok(event)) => {
                        match open_secret(app, channel_id, &config, &c.secret) {
                            Some(secret) => {
                                let ledger = Some((row.id, &access));
                                send(app, &config, &secret, channel_id, &event, ledger).await
                            }
                            None => Err(Failure::refused(UNOPENABLE)),
                        }
                    }
                }
            }
        };
        record(app, row.id, row.attempts, result, tuning).await?;
        if chat {
            tokio::time::sleep(tuning.chat_gap).await;
        }
    }
}

async fn record(
    app: &App,
    id: i64,
    attempts: i64,
    result: Result<(), Failure>,
    tuning: Tuning,
) -> anyhow::Result<()> {
    let tries = attempts + 1;
    let why;
    let attempt = match result {
        Ok(()) => db::notify::Attempt::Sent { tries },
        Err(failure) if failure.retry && tries < MAX_ATTEMPTS => {
            let wait = tuning.backoff_secs * 4i64.pow(u32::try_from(tries - 1).unwrap_or(0));
            why = failure.why;
            db::notify::Attempt::Retry {
                tries,
                next: now() + wait.min(3600),
                why: &why,
            }
        }
        Err(failure) => {
            why = if failure.retry {
                format!("gave up after {tries} tries: {}", failure.why)
            } else {
                failure.why
            };
            db::notify::Attempt::Failed { tries, why: &why }
        }
    };
    db::notify::record_attempt(&app.store, &Access::system(), id, attempt).await?;
    Ok(())
}
