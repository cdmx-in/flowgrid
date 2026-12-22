//! A local stand-in for the parts of the GitHub API millgate calls. Shared by the server's
//! polling tests and the end-to-end test.

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::{self, KeyPair, RsaKeyPair};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const CLIENT_ID: &str = "Iv1.fake";
/// The only repository an installation lists, unless a test asks for a token by ID.
pub const INSTALLATION: i64 = 9;

#[derive(Clone, Default)]
pub struct Data {
    /// Name to commit.
    pub branches: BTreeMap<String, String>,
    pub tags: BTreeMap<String, String>,
    /// Number to (commit, head branch, title, fork).
    pub pulls: BTreeMap<u64, (String, String, String, bool)>,
    /// Commit to `.millgate.yml`.
    pub files: BTreeMap<String, String>,
    /// Repository ID to `owner/name`.
    pub repos: BTreeMap<i64, String>,
    /// Repository 1 takes this name as soon as its branches are listed.
    pub rename_on_list: Option<String>,
    /// Installations that no longer give out tokens.
    pub uninstalled: Vec<i64>,
    /// `retry-after` to answer everything with.
    pub limited: Option<u64>,
    /// Requests answered before the next one is rate limited, for one second.
    pub budget: Option<usize>,
    /// Commit, state and context of each status.
    pub statuses: Vec<(String, String, String)>,
    /// Method and path of each request.
    pub requests: Vec<String>,
    /// Requests that would have counted against the rate limit: all but `304`.
    pub billed: usize,
    /// The body of each token request.
    pub tokens: Vec<Value>,
    /// What a token request answers. Empty lets the end-to-end test clone anonymously.
    pub token: String,
}

#[derive(Clone)]
pub struct Fake {
    pub data: Arc<Mutex<Data>>,
    pub url: String,
    pub pem: String,
    public_key: Vec<u8>,
}

pub async fn start() -> anyhow::Result<Fake> {
    let key = RsaKeyPair::generate(KeySize::Rsa2048)?;
    let der = AsDer::<aws_lc_rs::encoding::Pkcs8V1Der>::as_der(&key)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let fake = Fake {
        data: Arc::default(),
        url: format!("http://{}", listener.local_addr()?),
        pem: format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            STANDARD.encode(der.as_ref())
        ),
        public_key: key.public_key().as_ref().to_vec(),
    };
    let app = axum::Router::new()
        .fallback(answer)
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(fake)
}

impl Fake {
    /// Is this a JWT of the app, signed with its key?
    fn is_app(&self, token: &str) -> bool {
        let Some((message, signed)) = token.rsplit_once('.') else {
            return false;
        };
        let Ok(signed) = URL_SAFE_NO_PAD.decode(signed) else {
            return false;
        };
        let claims = message
            .split_once('.')
            .and_then(|(_, c)| URL_SAFE_NO_PAD.decode(c).ok())
            .and_then(|c| serde_json::from_slice::<Value>(&c).ok());
        let fresh = claims.is_some_and(|c| {
            c["iss"] == CLIENT_ID
                && c["exp"]
                    .as_i64()
                    .zip(c["iat"].as_i64())
                    .is_some_and(|(e, i)| e - i <= 600)
        });
        fresh
            && signature::UnparsedPublicKey::new(
                &signature::RSA_PKCS1_2048_8192_SHA256,
                &self.public_key,
            )
            .verify(message.as_bytes(), &signed)
            .is_ok()
    }
}

async fn answer(
    State(fake): State<Fake>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_owned();
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_owned();
    let app = fake.is_app(&bearer);
    let mut data = fake
        .data
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    data.requests.push(format!("{method} {path}"));
    if !headers.contains_key(header::USER_AGENT) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let spent = data.budget == Some(0);
    data.budget = data.budget.map(|left| left.saturating_sub(1));
    if let Some(wait) = data.limited.or(spent.then_some(1)) {
        return (
            StatusCode::FORBIDDEN,
            [("retry-after", wait.to_string())],
            "You have exceeded a secondary rate limit",
        )
            .into_response();
    }
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let out = match (method.as_str(), parts.as_slice()) {
        ("POST", ["app-manifests", "goodcode", "conversions"]) => json!({
            "id": 7, "slug": "millgate-fake", "client_id": CLIENT_ID, "pem": fake.pem,
            "client_secret": "not-kept", "webhook_secret": null,
        }),
        ("GET", ["app", "installations"]) if app => json!([{"id": INSTALLATION}]),
        ("POST", ["app", "installations", id, "access_tokens"]) if app => {
            if id.parse().is_ok_and(|id| data.uninstalled.contains(&id)) {
                return StatusCode::NOT_FOUND.into_response();
            }
            let asked: Value = serde_json::from_slice(&body).unwrap_or_default();
            data.tokens.push(asked);
            data.billed += 1;
            return (
                StatusCode::CREATED,
                axum::Json(json!({"token": data.token})),
            )
                .into_response();
        }
        // Everything below takes an installation token, never the app's own.
        _ if app || !headers.contains_key(header::AUTHORIZATION) => {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        ("GET", ["installation", "repositories"]) => json!({
            "repositories": data.repos.iter()
                .map(|(id, name)| json!({"id": id, "full_name": name}))
                .collect::<Vec<_>>()
        }),
        ("GET", ["repos", _, _, "branches"]) => {
            if let Some(name) = data.rename_on_list.take() {
                data.repos.insert(1, name);
            }
            refs(&data.branches)
        }
        ("GET", ["repos", _, _, "tags"]) => refs(&data.tags),
        ("GET", ["repos", _, _, "pulls"]) => data
            .pulls
            .iter()
            .map(|(number, (sha, branch, title, fork))| {
                json!({
                    "number": number, "title": title, "user": {"login": "contributor"},
                    "head": {"sha": sha, "ref": branch, "repo": {"id": if *fork { 2 } else { 1 }}},
                    "base": {"repo": {"id": 1}},
                })
            })
            .collect(),
        ("GET", ["repos", _, _, "contents", ".millgate.yml"]) => {
            let sha = uri
                .query()
                .and_then(|q| q.strip_prefix("ref="))
                .unwrap_or_default();
            data.billed += 1;
            return match data.files.get(sha) {
                Some(file) => file.clone().into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            };
        }
        ("GET", ["repos", _, _, "git", "commits", sha]) => {
            json!({"sha": sha, "message": "a <b>commit</b>\nmore", "author": {"name": "Ada"}})
        }
        ("POST", ["repos", _, _, "statuses", sha]) => {
            let status: Value = serde_json::from_slice(&body).unwrap_or_default();
            let field = |name: &str| status[name].as_str().unwrap_or_default().to_owned();
            data.statuses
                .push(((*sha).to_owned(), field("state"), field("context")));
            data.billed += 1;
            return StatusCode::CREATED.into_response();
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let text = out.to_string();
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, text.as_bytes());
    let etag = format!("\"{}\"", URL_SAFE_NO_PAD.encode(digest));
    if headers
        .get(header::IF_NONE_MATCH)
        .is_some_and(|v| v.as_bytes() == etag.as_bytes())
    {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
    }
    data.billed += 1;
    ([(header::ETAG, etag)], text).into_response()
}

fn refs(map: &BTreeMap<String, String>) -> Value {
    map.iter()
        .map(|(name, sha)| json!({"name": name, "commit": {"sha": sha}}))
        .collect()
}
