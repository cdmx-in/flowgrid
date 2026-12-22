//! The GitHub API: app authentication, short-lived tokens, conditional requests, rate
//! limits. Requests go one at a time.

use super::answers;
use anyhow::Context;
use aws_lc_rs::{rand, signature};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::{Method, StatusCode, header};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const API: &str = "https://api.github.com";
/// Largest answer read.
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_PAGES: usize = 50;
const PER_PAGE: usize = 100;
/// Installation tokens last an hour.
const TOKEN_SECS: i64 = 50 * 60;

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
                write!(f, "GitHub rate limit, waiting {}s", (until - now()).max(0))
            }
            Error::Status(code) => write!(f, "GitHub answered {code}"),
            Error::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for Error {}

fn other(error: impl Into<anyhow::Error>) -> Error {
    Error::Other(error.into())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

struct Answer {
    body: Arc<Vec<u8>>,
    etag: Option<String>,
    next: Option<String>,
}

#[derive(Clone)]
struct Cached {
    etag: String,
    body: Arc<Vec<u8>>,
    next: Option<String>,
}

pub struct Client {
    http: reqwest::Client,
    api: String,
    serial: tokio::sync::Mutex<()>,
    blocked_until: AtomicI64,
    strikes: AtomicU32,
    etags: Mutex<HashMap<String, Cached>>,
    /// Per repository ID, with the time it stops being used.
    tokens: Mutex<HashMap<i64, (String, i64)>>,
}

/// Another base URL is for tests: only loopback, so that no setting can send the app's
/// credentials elsewhere.
pub fn check_api(url: &str) -> anyhow::Result<String> {
    if url == API {
        return Ok(url.to_owned());
    }
    let parsed = reqwest::Url::parse(url).context("the GitHub API URL is not a URL")?;
    let loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
    anyhow::ensure!(
        parsed.scheme() == "http" && loopback,
        "another GitHub API URL is accepted only as http on loopback, for tests"
    );
    Ok(url.trim_end_matches('/').to_owned())
}

/// The `rel="next"` URL of a `Link` header, only if it stays on the API.
fn next_page(link: &str, api: &str) -> Option<String> {
    let url = link
        .split(',')
        .find(|part| part.contains("rel=\"next\""))?
        .split_once('<')?
        .1
        .split_once('>')?
        .0;
    url.strip_prefix(api)
        .is_some_and(|rest| rest.starts_with('/'))
        .then(|| url.to_owned())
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

/// The signed token that proves we are the app.
pub fn jwt(client_id: &str, pem: &str) -> anyhow::Result<String> {
    let pkcs1 = pem.contains("BEGIN RSA PRIVATE KEY");
    let encoded: String = pem
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .map(str::trim)
        .collect();
    let der = STANDARD
        .decode(encoded)
        .map_err(|_| anyhow::anyhow!("bad key"))?;
    let key = if pkcs1 {
        signature::RsaKeyPair::from_der(&der)
    } else {
        signature::RsaKeyPair::from_pkcs8(&der)
    }
    .map_err(|_| anyhow::anyhow!("not an RSA private key"))?;
    let time = now();
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    // A minute back for clock drift. At most ten minutes ahead.
    let claims = json!({"iat": time - 60, "exp": time + 540, "iss": client_id});
    let message = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let mut signed = vec![0; key.public_modulus_len()];
    key.sign(
        &signature::RSA_PKCS1_SHA256,
        &rand::SystemRandom::new(),
        message.as_bytes(),
        &mut signed,
    )
    .map_err(|_| anyhow::anyhow!("cannot sign"))?;
    Ok(format!("{message}.{}", URL_SAFE_NO_PAD.encode(signed)))
}

impl Client {
    pub fn new(api: &str) -> anyhow::Result<Self> {
        let api = check_api(api)?;
        let origin = reqwest::Url::parse(&api)?.origin();
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("millgate/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            // A renamed repository redirects. The token never leaves the API's origin.
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() < 3 && attempt.url().origin() == origin {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }));
        if api != API {
            builder = builder.no_proxy();
        }
        Ok(Self {
            http: builder.build()?,
            api,
            serial: tokio::sync::Mutex::new(()),
            blocked_until: AtomicI64::new(0),
            strikes: AtomicU32::new(0),
            etags: Mutex::default(),
            tokens: Mutex::default(),
        })
    }

    /// The end of the current rate-limit pause, if there is one.
    pub fn blocked_until(&self) -> Option<i64> {
        let until = self.blocked_until.load(Ordering::Relaxed);
        (until > now()).then_some(until)
    }

    async fn send(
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
            .http
            .request(method, url)
            .header(header::ACCEPT, accept)
            .header("x-github-api-version", "2022-11-28");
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
        };
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| other(e.without_url()))? {
            if data.len() + chunk.len() > MAX_BODY {
                return Err(other(anyhow::anyhow!("GitHub's answer is too large")));
            }
            data.extend_from_slice(&chunk);
        }
        let strikes = self.strikes.load(Ordering::Relaxed);
        if let Some(wait) = wait_for(status, &headers, &data, strikes) {
            let until = now() + wait;
            self.blocked_until.store(until, Ordering::Relaxed);
            self.strikes.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(wait, "GitHub rate limit");
            return Err(Error::RateLimited(until));
        }
        if !status.is_success() && status != StatusCode::NOT_MODIFIED {
            return Err(Error::Status(status.as_u16()));
        }
        self.strikes.store(0, Ordering::Relaxed);
        Ok((
            status,
            Answer {
                body: Arc::new(data),
                etag: text(header::ETAG).map(str::to_owned),
                next: text(header::LINK).and_then(|l| next_page(l, &self.api)),
            },
        ))
    }

    /// A conditional request: what has not changed costs no rate-limit budget. `key` is the
    /// URL, and the repository where one URL answers differently per token.
    async fn page(&self, url: &str, key: &str, token: &str) -> Result<Cached, Error> {
        let cached = self.etags.lock().ok().and_then(|c| c.get(key).cloned());
        let etag = cached.as_ref().map(|c| c.etag.as_str());
        let accept = "application/vnd.github+json";
        let (status, answer) = self
            .send(Method::GET, url, Some(token), accept, None, etag)
            .await?;
        if status == StatusCode::NOT_MODIFIED {
            return cached.ok_or_else(|| Error::Status(304));
        }
        let fresh = Cached {
            etag: answer.etag.unwrap_or_default(),
            body: answer.body,
            next: answer.next,
        };
        if !fresh.etag.is_empty()
            && let Ok(mut cache) = self.etags.lock()
        {
            cache.insert(key.to_owned(), fresh.clone());
        }
        Ok(fresh)
    }

    /// Every page of a list.
    async fn list<T>(
        &self,
        path: String,
        token: &str,
        parse: fn(&[u8]) -> Result<Vec<T>, String>,
    ) -> Result<Vec<T>, Error> {
        let mut url = Some(format!("{}{path}", self.api));
        let mut all = Vec::new();
        for _ in 0..MAX_PAGES {
            let Some(current) = url else {
                return Ok(all);
            };
            let page = self.page(&current, &current, token).await?;
            let items = parse(&page.body).map_err(|e| other(anyhow::anyhow!(e)))?;
            // A full last page can gain a successor without its own content changing, so it
            // is not asked for conditionally: a `304` would hide the new page.
            if items.len() == PER_PAGE
                && page.next.is_none()
                && let Ok(mut cache) = self.etags.lock()
            {
                cache.remove(&current);
            }
            all.extend(items);
            url = page.next;
        }
        // ponytail: 5,000 refs of one kind. Raise the page cap if a repository has more.
        Err(other(anyhow::anyhow!(
            "more than 5,000 branches, tags or pull requests"
        )))
    }

    pub async fn branches(&self, repo: &str, token: &str) -> Result<Vec<answers::Ref>, Error> {
        let path = format!("/repos/{repo}/branches?per_page=100");
        self.list(path, token, answers::refs).await
    }

    pub async fn tags(&self, repo: &str, token: &str) -> Result<Vec<answers::Ref>, Error> {
        let path = format!("/repos/{repo}/tags?per_page=100");
        self.list(path, token, answers::refs).await
    }

    pub async fn pulls(&self, repo: &str, token: &str) -> Result<Vec<answers::Pull>, Error> {
        let path = format!("/repos/{repo}/pulls?state=open&per_page=100");
        self.list(path, token, answers::pulls).await
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        accept: &str,
        body: Option<&Value>,
    ) -> Result<Arc<Vec<u8>>, Error> {
        let url = format!("{}{path}", self.api);
        let (_, answer) = self.send(method, &url, token, accept, body, None).await?;
        Ok(answer.body)
    }

    async fn get(&self, path: &str, token: &str) -> Result<Arc<Vec<u8>>, Error> {
        let accept = "application/vnd.github+json";
        self.call(Method::GET, path, Some(token), accept, None)
            .await
    }

    /// The file's bytes at that commit, or `None` if there is no such file.
    pub async fn file(
        &self,
        repo: &str,
        path: &str,
        sha: &str,
        token: &str,
    ) -> Result<Option<Arc<Vec<u8>>>, Error> {
        let path = format!("/repos/{repo}/contents/{path}?ref={sha}");
        let accept = "application/vnd.github.raw+json";
        match self
            .call(Method::GET, &path, Some(token), accept, None)
            .await
        {
            Ok(body) => Ok(Some(body)),
            Err(Error::Status(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn commit(
        &self,
        repo: &str,
        sha: &str,
        token: &str,
    ) -> Result<answers::Commit, Error> {
        let body = self
            .get(&format!("/repos/{repo}/git/commits/{sha}"), token)
            .await?;
        answers::commit(&body).map_err(|e| other(anyhow::anyhow!(e)))
    }

    pub async fn status(
        &self,
        repo: &str,
        sha: &str,
        token: &str,
        body: &Value,
    ) -> Result<(), Error> {
        let path = format!("/repos/{repo}/statuses/{sha}");
        let accept = "application/vnd.github+json";
        self.call(Method::POST, &path, Some(token), accept, Some(body))
            .await?;
        Ok(())
    }

    /// Ends the manifest flow: the temporary code for the app's credentials.
    pub async fn convert(&self, code: &str) -> Result<answers::App, Error> {
        let path = format!("/app-manifests/{code}/conversions");
        let accept = "application/vnd.github+json";
        let body = self.call(Method::POST, &path, None, accept, None).await?;
        answers::app(&body).map_err(|e| other(anyhow::anyhow!(e)))
    }

    pub async fn installations(&self, jwt: &str) -> Result<Vec<i64>, Error> {
        let body = self.get("/app/installations?per_page=100", jwt).await?;
        answers::installations(&body).map_err(|e| other(anyhow::anyhow!(e)))
    }

    pub async fn repositories(&self, token: &str) -> Result<Vec<answers::Repo>, Error> {
        // ponytail: the first 100 of an installation. Follow the pages if someone has more.
        let body = self
            .get("/installation/repositories?per_page=100", token)
            .await?;
        answers::repos(&body).map_err(|e| other(anyhow::anyhow!(e)))
    }

    /// What the repository with this ID is called now. Names can be given up and claimed by
    /// someone else, the ID cannot. `token` must be limited to `id`.
    pub async fn name_of(&self, id: i64, token: &str) -> Result<String, Error> {
        let url = format!("{}/installation/repositories?per_page=100", self.api);
        let page = self.page(&url, &format!("{url}#{id}"), token).await?;
        answers::repos(&page.body)
            .map_err(|e| other(anyhow::anyhow!(e)))?
            .into_iter()
            .find(|r| r.id == id)
            .map(|r| r.full_name)
            .ok_or_else(|| {
                other(anyhow::anyhow!(
                    "the app cannot see this repository any more"
                ))
            })
    }

    /// A new installation token, limited to what is asked for.
    pub async fn mint(
        &self,
        jwt: &str,
        installation: i64,
        repo_id: Option<i64>,
        permissions: Value,
    ) -> Result<String, Error> {
        let path = format!("/app/installations/{installation}/access_tokens");
        let mut body = json!({ "permissions": permissions });
        if let Some(id) = repo_id {
            body["repository_ids"] = json!([id]);
        }
        let accept = "application/vnd.github+json";
        let answer = self
            .call(Method::POST, &path, Some(jwt), accept, Some(&body))
            .await?;
        answers::token(&answer).map_err(|e| other(anyhow::anyhow!(e)))
    }

    /// The token the server itself uses for one repository, kept in memory only.
    pub async fn poll_token(
        &self,
        jwt: &str,
        installation: i64,
        repo_id: i64,
    ) -> Result<String, Error> {
        if let Some((token, until)) = self
            .tokens
            .lock()
            .ok()
            .and_then(|t| t.get(&repo_id).cloned())
            && until > now()
        {
            return Ok(token);
        }
        let permissions = json!({"contents": "read", "pull_requests": "read", "statuses": "write"});
        let token = self
            .mint(jwt, installation, Some(repo_id), permissions)
            .await?;
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.insert(repo_id, (token.clone(), now() + TOKEN_SECS));
        }
        Ok(token)
    }

    /// Forgets a token GitHub no longer accepts.
    pub fn forget_token(&self, repo_id: i64) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.remove(&repo_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_replaces_the_api() {
        assert!(check_api(API).is_ok());
        assert!(check_api("http://127.0.0.1:1").is_ok());
        for url in [
            "https://evil.example",
            "http://evil.example",
            "http://127.0.0.1.evil.example",
        ] {
            assert!(check_api(url).is_err(), "{url}");
        }
        assert_eq!(
            next_page("<https://api.github.com/x?page=2>; rel=\"next\"", API).as_deref(),
            Some("https://api.github.com/x?page=2")
        );
        assert_eq!(
            next_page("<https://api.github.com.evil/x>; rel=\"next\"", API),
            None
        );
    }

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
    }
}
