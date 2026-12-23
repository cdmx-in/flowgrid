//! Talking to a forge: GitHub and Bitbucket Cloud. What both share is here: one request at a
//! time, a pause when the forge says "rate limited", a cap on answers, and no redirect that
//! leaves the API. What differs is in `github.rs` and `bitbucket.rs`.

pub mod answers;
pub mod bitbucket;
pub mod github;

use anyhow::Context;
use reqwest::{Method, StatusCode, header};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::time::Duration;

/// Largest answer read.
const MAX_BODY: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    /// No request is made until this time.
    RateLimited(i64),
    Status(u16),
    Other(anyhow::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::RateLimited(until) => {
                write!(f, "forge rate limit, waiting {}s", (until - now()).max(0))
            }
            Error::Status(code) => write!(f, "the forge answered {code}"),
            Error::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for Error {}

pub fn other(error: impl Into<anyhow::Error>) -> Error {
    Error::Other(error.into())
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| {
            d.as_millis().cast_signed().try_into().unwrap_or(i64::MAX)
        })
}

/// Another base URL than `official` is for tests: only loopback, so that no setting can send
/// a credential elsewhere.
pub fn check_api(url: &str, official: &str) -> anyhow::Result<String> {
    if url == official {
        return Ok(url.to_owned());
    }
    let parsed = reqwest::Url::parse(url).context("the forge API URL is not a URL")?;
    let loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
    anyhow::ensure!(
        parsed.scheme() == "http" && loopback,
        "another forge API URL is accepted only as http on loopback, for tests"
    );
    Ok(url.trim_end_matches('/').to_owned())
}

/// How long to wait, if this answer says "rate limited".
fn wait_for(
    status: StatusCode,
    headers: &header::HeaderMap,
    body: &[u8],
    strikes: u32,
) -> Option<i64> {
    let number = |name: &str| headers.get(name)?.to_str().ok()?.parse::<i64>().ok();
    let exhausted = number("x-ratelimit-remaining") == Some(0);
    let limited = status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN
            && (exhausted
                || headers.contains_key("retry-after")
                || String::from_utf8_lossy(body)
                    .to_ascii_lowercase()
                    .contains("rate limit")));
    if !limited {
        return None;
    }
    let wait = number("retry-after")
        .or_else(|| exhausted.then(|| number("x-ratelimit-reset").map(|t| t - now()))?)
        // Neither: at least a minute, and longer each time it repeats.
        .unwrap_or_else(|| 60 << strikes.min(6));
    Some(wait.clamp(1, 2 * 3600))
}

pub struct Answer {
    pub body: Arc<Vec<u8>>,
    pub etag: Option<String>,
    /// The `Link` header, which GitHub pages with.
    pub link: Option<String>,
    /// The scopes the token has, where the forge says so.
    pub scopes: Option<String>,
}

/// The connection to one forge's API.
pub struct Http {
    client: reqwest::Client,
    pub api: String,
    /// A header every request carries, such as GitHub's API version.
    version: Option<(&'static str, &'static str)>,
    serial: tokio::sync::Mutex<()>,
    /// Milliseconds since the epoch. Whole seconds would end a wait of one second after
    /// anything between a millisecond and a second.
    blocked_until_ms: AtomicI64,
    /// `x-ratelimit-remaining` of the last answer that had one, or -1.
    remaining: AtomicI64,
    strikes: AtomicU32,
}

impl Http {
    pub fn new(
        api: &str,
        official: &str,
        version: Option<(&'static str, &'static str)>,
    ) -> anyhow::Result<Self> {
        let api = check_api(api, official)?;
        let origin = reqwest::Url::parse(&api)?.origin();
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("flowgrid/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            // A renamed repository redirects. The token never leaves the API's origin.
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() < 3 && attempt.url().origin() == origin {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }));
        if api != official {
            builder = builder.no_proxy();
        }
        Ok(Self {
            client: builder.build()?,
            api,
            version,
            serial: tokio::sync::Mutex::new(()),
            blocked_until_ms: AtomicI64::new(0),
            remaining: AtomicI64::new(-1),
            strikes: AtomicU32::new(0),
        })
    }

    /// The end of the current rate-limit pause, in seconds rounded up, if there is one.
    pub fn blocked_until(&self) -> Option<i64> {
        let until = self.blocked_until_ms.load(Ordering::Relaxed);
        (until > now_ms()).then_some((until + 999) / 1000)
    }

    /// What the last answer said was left of the budget. For the health page and metrics.
    pub fn remaining(&self) -> Option<i64> {
        Some(self.remaining.load(Ordering::Relaxed)).filter(|&n| n >= 0)
    }

    pub async fn send(
        &self,
        method: Method,
        url: &str,
        token: Option<&str>,
        accept: &str,
        body: Option<&Value>,
        etag: Option<&str>,
    ) -> Result<(StatusCode, Answer), Error> {
        let _one_at_a_time = self.serial.lock().await;
        if let Some(until) = self.blocked_until() {
            return Err(Error::RateLimited(until));
        }
        let mut request = self
            .client
            .request(method, url)
            .header(header::ACCEPT, accept);
        if let Some((name, value)) = self.version {
            request = request.header(name, value);
        }
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        if let Some(etag) = etag {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        let mut response = request.send().await.map_err(|e| other(e.without_url()))?;
        let status = response.status();
        let headers = response.headers().clone();
        let text = |name| {
            headers
                .get(name)
                .and_then(|v: &header::HeaderValue| v.to_str().ok())
                .map(str::to_owned)
        };
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| other(e.without_url()))? {
            if data.len() + chunk.len() > MAX_BODY {
                return Err(other(anyhow::anyhow!("the forge's answer is too large")));
            }
            data.extend_from_slice(&chunk);
        }
        let left = headers.get("x-ratelimit-remaining");
        if let Some(left) = left.and_then(|v| v.to_str().ok()?.parse::<i64>().ok()) {
            self.remaining.store(left, Ordering::Relaxed);
        }
        let strikes = self.strikes.load(Ordering::Relaxed);
        if let Some(wait) = wait_for(status, &headers, &data, strikes) {
            let until = now_ms() + wait * 1000;
            self.blocked_until_ms.store(until, Ordering::Relaxed);
            self.strikes.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(wait, api = self.api, "forge rate limit");
            return Err(Error::RateLimited((until + 999) / 1000));
        }
        if !status.is_success() && status != StatusCode::NOT_MODIFIED {
            return Err(Error::Status(status.as_u16()));
        }
        self.strikes.store(0, Ordering::Relaxed);
        Ok((
            status,
            Answer {
                body: Arc::new(data),
                etag: text(header::ETAG.as_str()),
                link: text(header::LINK.as_str()),
                scopes: text("x-oauth-scopes"),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limits_are_told_from_refusals() {
        let none = header::HeaderMap::new();
        let forbidden = StatusCode::FORBIDDEN;
        assert_eq!(
            wait_for(forbidden, &none, b"Resource not accessible", 0),
            None
        );
        assert_eq!(
            wait_for(forbidden, &none, b"secondary rate limit", 0),
            Some(60)
        );
        assert_eq!(
            wait_for(forbidden, &none, b"secondary rate limit", 2),
            Some(240)
        );
        let mut headers = header::HeaderMap::new();
        headers.insert(
            "x-ratelimit-remaining",
            header::HeaderValue::from_static("0"),
        );
        headers.insert("x-ratelimit-reset", header::HeaderValue::from(now() + 100));
        assert!(matches!(
            wait_for(forbidden, &headers, b"", 0),
            Some(98..=100)
        ));
        headers.insert("retry-after", header::HeaderValue::from_static("7"));
        assert_eq!(
            wait_for(StatusCode::TOO_MANY_REQUESTS, &headers, b"", 0),
            Some(7)
        );
        // Bitbucket says only 429, with or without a time.
        assert_eq!(
            wait_for(StatusCode::TOO_MANY_REQUESTS, &none, b"", 0),
            Some(60)
        );
    }
}
