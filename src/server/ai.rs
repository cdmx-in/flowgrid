//! The AI assistant's connection: one OpenAI-compatible endpoint that an admin chooses, the calls
//! to it, and the limits on them. Off until an admin saves it switched on. What the endpoint says
//! when it fails is never shown, logged or kept: it can echo the prompt.

use super::audit::types::{ErrorKind, Outcome, TargetKind};
use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::Caller;
use super::db::ai::{self as store, Settings};
use super::db::{self, Access};
use super::shipper::Tuning;
use super::shipper::client::{Body, Conn, Kind};
use super::shipper::config::{Auth, Secret};
use super::{App, Fail, Inner, now};
use axum::Json;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// What a call may take, and how much of an answer is read.
const TIMEOUT: Duration = Duration::from_secs(55);
const MAX_ANSWER: usize = 256 * 1024;
/// Generous: a model that reasons spends part of this before its first word.
const MAX_COMPLETION_TOKENS: u32 = 16 * 1024;
const MAX_KEY: usize = 1024;
const MAX_MODEL: usize = 200;
const MAX_MODELS: usize = 500;
/// Calls a user may make in `WINDOW`, and calls that may be under way on the server.
const PER_USER: usize = 10;
const WINDOW: Duration = Duration::from_secs(600);
const AT_ONCE: usize = 2;

fn purpose(base_url: &str) -> String {
    format!("ai-key:{base_url}")
}

fn bad(message: &'static str) -> Fail {
    Fail::Status(StatusCode::BAD_REQUEST, message)
}

/// The names the cloud metadata services answer to, besides their addresses.
const METADATA_NAMES: [&str; 3] = ["metadata", "metadata.google.internal", "instance-data"];

/// The address, checked and written one way. As for Jenkins: private addresses are fine; `https`,
/// or `http` where the admin accepted it; never a metadata or link-local address.
pub fn check_url(text: &str, allow_plain_http: bool) -> Result<String, &'static str> {
    if text.len() > 512 {
        return Err("The address is too long");
    }
    let url = reqwest::Url::parse(text.trim()).map_err(|_| "The address is not a URL")?;
    match url.scheme() {
        "https" => {}
        "http" if allow_plain_http => {}
        "http" => return Err("Use https, or accept plain http"),
        _ => return Err("The address must start with https://"),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Put the key in its own field, not in the address");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("The address takes no query or fragment");
    }
    let host = url.host_str().ok_or("The address has no host")?;
    let bare = host.trim_matches(['[', ']']).trim_end_matches('.');
    if METADATA_NAMES.iter().any(|n| bare.eq_ignore_ascii_case(n))
        || bare.parse().is_ok_and(crate::net::never_dialled)
    {
        return Err("That address may not be used");
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// A name is not trusted to stay harmless: what it resolves to is checked too.
struct Guarded;

impl reqwest::dns::Resolve for Guarded {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let found: Vec<_> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|a| !crate::net::never_dialled(a.ip()))
                .collect();
            if found.is_empty() {
                return Err("no address that may be used".into());
            }
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// A failure of the connection, in words of our own.
fn said(kind: Kind) -> &'static str {
    match kind {
        Kind::Refused | Kind::Dns => "Cannot connect to the endpoint",
        Kind::Timeout => "The endpoint did not answer in time",
        Kind::Tls => "The endpoint's certificate is not trusted",
        Kind::Redirect => "The endpoint redirects, which is not followed",
        Kind::TooLarge => "The answer was too large",
        _ => "The request to the endpoint failed",
    }
}

/// A refusal of the endpoint, by its status alone.
fn refused(status: u16) -> &'static str {
    match status {
        401 | 403 => "The endpoint refused the key",
        404 => "Not found: check the address (it often ends in /v1) and the model",
        429 => "The endpoint is rate limiting: try again later",
        400..500 => "The endpoint refused the request",
        _ => "The endpoint reported an error",
    }
}

/// Control characters and terminal escapes out: tabs and line ends stay.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.next() {
                // CSI: parameters, then one final byte.
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                // OSC: up to BEL or ST.
                // One that never ends stops at its line, so that it cannot hide what follows.
                Some(']') => {
                    while let Some(c) = chars.next_if(|c| *c != '\n') {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else if c == '\n' || c == '\t' || !(c.is_control() || is_hidden(c)) {
            out.push(c);
        }
    }
    out
}

/// Characters that reorder or hide text: they could make a quoted line read as another.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// What the model answered.
pub struct Answer {
    pub content: String,
    /// It stopped at the length limit.
    pub cut: bool,
    pub tokens: Option<i64>,
}

pub struct Endpoint {
    conn: Conn,
    pub model: String,
}

impl Endpoint {
    fn new(base_url: &str, key: Option<String>, model: &str) -> Result<Self, &'static str> {
        let auth = key.map_or(Auth::None, |k| Auth::Bearer(Secret(k)));
        let tuning = Tuning {
            request_timeout: TIMEOUT,
            max_response: MAX_ANSWER,
            ..Tuning::default()
        };
        let conn = Conn::custom(base_url, "", &auth, &tuning, |b| {
            b.dns_resolver(Arc::new(Guarded))
        })
        .map_err(|_| "The address or the key cannot be used")?;
        Ok(Endpoint {
            conn,
            model: model.to_owned(),
        })
    }

    /// The models the endpoint lists, by name.
    pub async fn models(&self) -> Result<Vec<String>, &'static str> {
        let reply = self
            .conn
            .call(reqwest::Method::GET, &["models"], &[], None)
            .await
            .map_err(|f| said(f.kind))?;
        if !(200..300).contains(&reply.status) {
            return Err(refused(reply.status));
        }
        let list = reply.json.as_ref().and_then(|j| j["data"].as_array());
        let mut names: Vec<String> = list
            .ok_or("The endpoint did not answer with a list of models")?
            .iter()
            .filter_map(|m| m["id"].as_str())
            .map(plain)
            .filter(|n| !n.is_empty() && n.len() <= MAX_MODEL)
            .take(MAX_MODELS)
            .collect();
        names.sort();
        Ok(names)
    }

    /// One question, no history, no retry. Only the four fields every proxy passes on.
    pub async fn chat(&self, system: &str, user: &str) -> Result<Answer, &'static str> {
        let body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "max_completion_tokens": MAX_COMPLETION_TOKENS,
            "stream": false,
        });
        let reply = self
            .conn
            .call(
                reqwest::Method::POST,
                &["chat", "completions"],
                &[],
                Some(Body::json(&body)),
            )
            .await
            .map_err(|f| said(f.kind))?;
        if !(200..300).contains(&reply.status) {
            return Err(refused(reply.status));
        }
        let json = reply.json.ok_or("The endpoint did not answer with JSON")?;
        let choice = &json["choices"][0];
        let content = plain(choice["message"]["content"].as_str().unwrap_or_default());
        let content = content.trim();
        let cut = choice["finish_reason"] == "length";
        if content.is_empty() {
            return Err(if cut {
                "The model reached its length limit before it answered"
            } else {
                "The model gave an empty answer"
            });
        }
        Ok(Answer {
            content: content.to_owned(),
            cut,
            tokens: json["usage"]["total_tokens"].as_i64(),
        })
    }
}

/// The stored key, opened for the address it was sealed to.
fn open_key(app: &Inner, s: &Settings) -> anyhow::Result<Option<String>> {
    s.sealed_key
        .as_ref()
        .map(|sealed| {
            Ok(String::from_utf8(
                app.key.open(&purpose(&s.base_url), sealed)?,
            )?)
        })
        .transpose()
}

/// The endpoint as saved and switched on. `None`: the assistant is off, and nothing is sent.
pub async fn endpoint(app: &Inner) -> anyhow::Result<Option<Endpoint>> {
    let Some(s) = store::settings(&app.store).await?.filter(|s| s.enabled) else {
        return Ok(None);
    };
    // Checked again: what was saved was checked by an older build, or by hand in the database.
    check_url(&s.base_url, s.allow_plain_http).map_err(anyhow::Error::msg)?;
    Endpoint::new(&s.base_url, open_key(app, &s)?, &s.model)
        .map(Some)
        .map_err(anyhow::Error::msg)
}

/// Whether this project's runs may be asked about: the assistant is on, and the project allows it.
pub async fn offered(app: &Inner, access: &Access, project_id: i64) -> db::Result<bool> {
    let on = store::settings(&app.store)
        .await?
        .is_some_and(|s| s.enabled);
    Ok(on && store::project_allowed(&app.store, access, project_id).await? == Some(true))
}

// ---- Limits ----------------------------------------------------------------------------------

/// Ten calls per user in ten minutes, and two at once on the whole server.
pub struct Limits {
    calls: Mutex<HashMap<i64, VecDeque<Instant>>>,
    running: Arc<Semaphore>,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            calls: Mutex::default(),
            running: Arc::new(Semaphore::new(AT_ONCE)),
        }
    }
}

impl Limits {
    /// Holds one of the server's places until it is dropped. A refused call costs nothing.
    pub fn admit(&self, user: i64) -> Result<OwnedSemaphorePermit, Fail> {
        let busy = |message| Fail::Status(StatusCode::TOO_MANY_REQUESTS, message);
        let place = self
            .running
            .clone()
            .try_acquire_owned()
            .map_err(|_| busy("The assistant is busy: try again in a moment"))?;
        let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        let mine = calls.entry(user).or_default();
        while mine.front().is_some_and(|at| at.elapsed() >= WINDOW) {
            mine.pop_front();
        }
        if mine.len() >= PER_USER {
            return Err(busy("Ten questions in ten minutes: wait a little"));
        }
        mine.push_back(Instant::now());
        Ok(place)
    }
}

// ---- The admin's page ------------------------------------------------------------------------

#[derive(Serialize)]
pub struct View {
    enabled: bool,
    base_url: String,
    allow_plain_http: bool,
    /// Whether a key is stored. The key itself is never sent anywhere but to the endpoint.
    key_set: bool,
    model: String,
    updated_at: Option<i64>,
}

fn view(s: Option<Settings>) -> View {
    match s {
        Some(s) => View {
            enabled: s.enabled,
            base_url: s.base_url,
            allow_plain_http: s.allow_plain_http,
            key_set: s.sealed_key.is_some(),
            model: s.model,
            updated_at: Some(s.updated_at),
        },
        None => View {
            enabled: false,
            base_url: String::new(),
            allow_plain_http: false,
            key_set: false,
            model: String::new(),
            updated_at: None,
        },
    }
}

pub async fn settings(State(app): State<App>) -> Result<Json<View>, Fail> {
    Ok(Json(view(store::settings(&app.store).await?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    #[serde(default)]
    enabled: bool,
    base_url: String,
    #[serde(default)]
    allow_plain_http: bool,
    /// Empty: the stored key stays, if the address does too.
    #[serde(default)]
    key: String,
    #[serde(default)]
    remove_key: bool,
    #[serde(default)]
    model: String,
}

/// The parts of a form that are used as they are sent.
fn checked(form: &Form) -> Result<(String, String), Fail> {
    let url = check_url(&form.base_url, form.allow_plain_http).map_err(bad)?;
    let model = form.model.trim();
    if model.len() > MAX_MODEL || model.chars().any(char::is_control) {
        return Err(bad("The model name is not usable"));
    }
    if form.key.len() > MAX_KEY || !form.key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad("The key is up to 1024 characters, without spaces"));
    }
    Ok((url, model.to_owned()))
}

pub async fn save(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Form>,
) -> Result<Json<View>, Fail> {
    let (base_url, model) = checked(&form)?;
    if form.enabled && model.is_empty() {
        return Err(bad("Choose a model before switching the assistant on"));
    }
    let tx = app.store.begin().await?;
    super::auth::still_admin(&tx, &user).await?;
    let old = store::settings(&tx).await?;
    let stored = old.as_ref().and_then(|o| o.sealed_key.clone());
    let sealed_key = if !form.key.is_empty() {
        Some(app.key.seal(&purpose(&base_url), form.key.as_bytes())?)
    } else if form.remove_key {
        None
    } else if stored.is_some() && old.as_ref().is_some_and(|o| o.base_url != base_url) {
        // A stored key goes only where it was typed for.
        return Err(bad("The address changed: type the key again"));
    } else {
        stored.clone()
    };
    let new = Settings {
        enabled: form.enabled,
        base_url,
        allow_plain_http: form.allow_plain_http,
        sealed_key,
        model,
        updated_at: now(),
    };
    store::save(&tx, &Access::of(&user), &new).await?;
    let was = old.as_ref();
    let mut changes = Changes::default();
    changes.bool("enabled", was.map(|o| o.enabled), Some(new.enabled));
    changes.text(
        "base_url",
        was.map(|o| o.base_url.as_str()),
        Some(&new.base_url),
    );
    changes.bool(
        "allow_plain_http",
        was.map(|o| o.allow_plain_http),
        Some(new.allow_plain_http),
    );
    changes.text("model", was.map(|o| o.model.as_str()), Some(&new.model));
    if new.sealed_key != stored {
        changes.secret("key");
    }
    let entry = Entry::new("ai.settings_changed", Actor::user(&user))
        .target(Subject::new(TargetKind::Integration, None, "AI assistant"))
        .changes(changes);
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    Ok(Json(view(Some(new))))
}

#[derive(Serialize)]
pub struct Tested {
    ok: bool,
    /// Why not, in words of our own.
    error: &'static str,
    models: Vec<String>,
}

/// Asks the endpoint for its models and, if one is named, one short question. Nothing is stored.
/// The stored key is used only for the stored address.
pub async fn test(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Form>,
) -> Result<Json<Tested>, Fail> {
    let (base_url, model) = checked(&form)?;
    let key = if !form.key.is_empty() {
        Some(form.key)
    } else {
        match store::settings(&app.store).await? {
            Some(s) if s.base_url == base_url && !form.remove_key => open_key(&app, &s)?,
            _ => None,
        }
    };
    let _place = app.ai.admit(user.id)?;
    let endpoint = Endpoint::new(&base_url, key, &model).map_err(bad)?;
    let listed = endpoint.models().await;
    let answered = if model.is_empty() {
        None
    } else {
        Some(
            endpoint
                .chat("You are a connection test.", "Reply with the word OK.")
                .await
                .map(drop),
        )
    };
    // With a model named, its answer is the test: not every proxy lists models.
    let outcome = match &answered {
        Some(answer) => *answer,
        None => listed.as_ref().map(drop).map_err(|e| *e),
    };
    let tx = app.store.begin().await?;
    super::auth::still_admin(&tx, &user).await?;
    let mut entry = Entry::new("ai.tested", Actor::user(&user))
        .target(Subject::new(TargetKind::Integration, None, "AI assistant"))
        .note(&base_url);
    if outcome.is_err() {
        entry = entry.outcome(Outcome::Failed, ErrorKind::UpstreamError);
    }
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    Ok(Json(Tested {
        ok: outcome.is_ok(),
        error: outcome.err().unwrap_or(""),
        models: listed.unwrap_or_default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_rule() {
        for good in [
            "https://llm.example.com/v1",
            "https://10.0.0.5/v1/",
            "https://[fd12::1]:4000",
            "https://localhost:4000",
        ] {
            assert!(check_url(good, false).is_ok(), "{good}");
        }
        assert_eq!(
            check_url("http://10.0.0.5:4000/v1/", true).as_deref(),
            Ok("http://10.0.0.5:4000/v1")
        );
        assert!(check_url("http://10.0.0.5:4000/v1", false).is_err());
        // A proxy for models on the same machine or network is the usual set-up.
        for private in [
            "http://10.1.2.3:4000",
            "http://172.16.0.5:4000",
            "http://192.168.1.10:4000",
            "http://[fd00::10]:4000",
            "http://host.docker.internal:4000",
        ] {
            assert!(check_url(private, true).is_ok(), "{private}");
        }
        for bad in [
            "ftp://llm.example.com",
            "llm.example.com",
            "https://user:pass@llm.example.com",
            "https://user@llm.example.com",
            "https://llm.example.com/v1?key=x",
            "https://llm.example.com/v1#x",
            "https://169.254.169.254/latest",
            "https://[fe80::1]/v1",
            "https://[::ffff:169.254.169.254]/v1",
            "https://[fd00:ec2::254]/v1",
            "https://100.100.100.200/v1",
            "https://0.0.0.0/v1",
            "https://255.255.255.255/v1",
            "https://metadata.google.internal/v1",
            "https://Metadata./v1",
        ] {
            assert!(check_url(bad, true).is_err(), "{bad}");
        }
    }

    #[test]
    fn terminal_escapes_and_hidden_characters_are_removed() {
        assert_eq!(
            plain("\u{1b}[31mred\u{1b}[0m \u{1b}]0;title\u{7}ok\r\n\tend\u{0}\u{202e}x"),
            "red ok\n\tendx"
        );
    }

    #[test]
    fn ten_calls_in_ten_minutes_and_two_at_once() {
        let limits = Limits::default();
        let first = limits.admit(1);
        let second = limits.admit(2);
        assert!(first.is_ok() && second.is_ok());
        assert!(limits.admit(3).is_err(), "a third at once");
        drop((first, second));
        for _ in 0..9 {
            assert!(limits.admit(1).is_ok());
        }
        assert!(limits.admit(1).is_err(), "an eleventh");
        assert!(limits.admit(3).is_ok());
    }
}
