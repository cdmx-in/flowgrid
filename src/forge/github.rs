//! The GitHub API: app authentication, short-lived tokens, conditional requests, rate
//! limits. Requests go one at a time (see `Http`).

use super::answers;
use super::{Answer, Http};
pub use super::{Error, now, other};
use aws_lc_rs::{rand, signature};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const API: &str = "https://api.github.com";
const MAX_PAGES: usize = 50;
const PER_PAGE: usize = 100;
/// Installation tokens last an hour.
const TOKEN_SECS: i64 = 50 * 60;

#[derive(Clone)]
struct Cached {
    etag: String,
    body: Arc<Vec<u8>>,
    next: Option<String>,
}

pub struct Client {
    http: Http,
    etags: Mutex<HashMap<String, Cached>>,
    /// Per repository ID, with the time it stops being used.
    tokens: Mutex<HashMap<i64, (String, i64)>>,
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
        Ok(Self {
            http: Http::new(api, API, Some(("x-github-api-version", "2022-11-28")))?,
            etags: Mutex::default(),
            tokens: Mutex::default(),
        })
    }

    /// The end of the current rate-limit pause, if there is one.
    pub fn blocked_until(&self) -> Option<i64> {
        self.http.blocked_until()
    }

    /// What the last answer said was left of the budget. For the health page and metrics.
    pub fn remaining(&self) -> Option<i64> {
        self.http.remaining()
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
        self.http.send(method, url, token, accept, body, etag).await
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
            next: answer
                .link
                .as_deref()
                .and_then(|l| next_page(l, &self.http.api)),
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
        let mut url = Some(format!("{}{path}", self.http.api));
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
        let url = format!("{}{path}", self.http.api);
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

    /// What `head` changed since it left `base`.
    pub async fn compare(
        &self,
        repo: &str,
        base: &str,
        head: &str,
        token: &str,
    ) -> Result<answers::Compared, Error> {
        // The files come whole with the first page; one commit of the other list is enough.
        let path = format!("/repos/{repo}/compare/{base}...{head}?per_page=1");
        let body = self.get(&path, token).await?;
        answers::compare(&body).map_err(|e| other(anyhow::anyhow!(e)))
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

    /// Asks GitHub to call `url` on pushes and pull requests of this repository, signed with
    /// `secret`. The token needs the repository permission "Webhooks". The hook's ID.
    pub async fn create_hook(
        &self,
        repo: &str,
        token: &str,
        url: &str,
        secret: &str,
    ) -> Result<String, Error> {
        let body = json!({
            "name": "web", "active": true, "events": ["push", "pull_request"],
            "config": {"url": url, "content_type": "json", "secret": secret, "insecure_ssl": "0"},
        });
        let path = format!("/repos/{repo}/hooks");
        let accept = "application/vnd.github+json";
        let answer = self
            .call(Method::POST, &path, Some(token), accept, Some(&body))
            .await?;
        answers::hook_id(&answer).map_err(|e| other(anyhow::anyhow!(e)))
    }

    /// The hooks the repository has, as (number, address). The first 100.
    pub async fn hooks(&self, repo: &str, token: &str) -> Result<Vec<(String, String)>, Error> {
        let body = self
            .get(&format!("/repos/{repo}/hooks?per_page=100"), token)
            .await?;
        answers::hooks(&body).map_err(|e| other(anyhow::anyhow!(e)))
    }

    /// A hook that is already gone is as good as removed.
    pub async fn delete_hook(&self, repo: &str, id: &str, token: &str) -> Result<(), Error> {
        let path = format!("/repos/{repo}/hooks/{id}");
        let accept = "application/vnd.github+json";
        match self
            .call(Method::DELETE, &path, Some(token), accept, None)
            .await
        {
            Ok(_) | Err(Error::Status(404)) => Ok(()),
            Err(e) => Err(e),
        }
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
        Ok(self.listed(id, token).await?.full_name)
    }

    /// The name of its default branch, from the same answer. Empty: GitHub did not say.
    pub async fn default_branch(&self, id: i64, token: &str) -> Result<String, Error> {
        Ok(self.listed(id, token).await?.default_branch)
    }

    async fn listed(&self, id: i64, token: &str) -> Result<answers::Repo, Error> {
        let url = format!("{}/installation/repositories?per_page=100", self.http.api);
        let page = self.page(&url, &format!("{url}#{id}"), token).await?;
        answers::repos(&page.body)
            .map_err(|e| other(anyhow::anyhow!(e)))?
            .into_iter()
            .find(|r| r.id == id)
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

    fn check_api(url: &str) -> anyhow::Result<String> {
        crate::forge::check_api(url, API)
    }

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
}
