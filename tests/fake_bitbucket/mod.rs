//! A local stand-in for the parts of the Bitbucket Cloud API flowgrid calls, written from
//! Atlassian's API description. It can share our misreadings of it: nothing here has met the
//! real thing. Shared by the server's tests.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const WORKSPACE: &str = "acme";
/// The admin token: it may do everything the fake knows.
pub const TOKEN: &str = "bbat_workspace_sekrit_0123456789";
/// A token that only reads: anything but a `GET` is refused, as for a read-only scope.
pub const CLONE_TOKEN: &str = "bbat_clone_only_sekrit_9876543210";

/// The UUID of repository `n`, with braces.
pub fn uuid(n: u32) -> String {
    format!("{{aaaaaaaa-0000-0000-0000-{n:012x}}}")
}

#[derive(Clone, Default)]
pub struct Data {
    /// Repository UUID to `workspace/name`.
    pub repos: BTreeMap<String, String>,
    /// Name to commit. Every repository has the same.
    pub branches: BTreeMap<String, String>,
    pub tags: BTreeMap<String, String>,
    /// Number to (commit, head branch, title, fork). The API gives the head's first 12
    /// characters only, as Bitbucket does.
    pub pulls: BTreeMap<u64, (String, String, String, bool)>,
    /// Commit to `.flowgrid.yml`. A commit that is not here does not exist.
    pub files: BTreeMap<String, String>,
    /// Commit, state and key of each build status.
    pub statuses: Vec<(String, String, String)>,
    /// Repository UUID and body of each webhook created, as the fake got it.
    pub hooks: Vec<(String, Value)>,
    /// Repository UUID and hook UUID of each webhook removed.
    pub removed: Vec<(String, String)>,
    /// Answer 403 to creating a hook, as a token without the scope would get.
    pub no_hooks: bool,
    /// What `x-oauth-scopes` says for the admin token, and for the clone token. Empty: no such
    /// header.
    pub scopes: String,
    pub clone_scopes: String,
    /// Address of every webhook that exists now, with its repository and UUID.
    pub live: Vec<(String, String, String)>,
    /// A lookup of a commit by a short hash answers this one, whatever it is.
    pub commit_override: Option<String>,
    /// A list comes in pages of this many.
    pub page_size: Option<usize>,
    /// Method and path of each request, braces unescaped.
    pub requests: Vec<String>,
    /// `retry-after` to answer everything with, as 429.
    pub limited: Option<u64>,
    /// `{newer}..{older}?topic={bool}` to the paths that differ. One that is not here is a 404.
    pub diffs: BTreeMap<String, Vec<String>>,
    /// The commit every pull request is to be merged into. Empty: none is said.
    pub pull_base: String,
    /// The branch it is the head of. Empty: `main`, the default one.
    pub pull_into: String,
}

#[derive(Clone)]
pub struct Fake {
    pub data: Arc<Mutex<Data>>,
    /// The API's base, ending in `/2.0`.
    pub url: String,
}

pub async fn start() -> anyhow::Result<Fake> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let fake = Fake {
        data: Arc::default(),
        url: format!("http://{}/2.0", listener.local_addr()?),
    };
    let app = axum::Router::new()
        .fallback(answer)
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(fake)
}

/// One page of `items`, and where the next is.
fn page(data: &Data, base: &str, uri: &Uri, items: Vec<Value>) -> Value {
    let Some(size) = data.page_size else {
        return json!({"values": items});
    };
    let query = uri.query().unwrap_or_default();
    let number: usize = query
        .split('&')
        .find_map(|q| q.strip_prefix("page="))
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    let total = items.len();
    let values: Vec<_> = items
        .into_iter()
        .skip((number - 1) * size)
        .take(size)
        .collect();
    let mut out = json!({"values": values});
    if number * size < total {
        let rest: Vec<_> = query
            .split('&')
            .filter(|q| !q.starts_with("page="))
            .collect();
        out["next"] = json!(format!(
            "{base}{}?{}&page={}",
            uri.path().trim_start_matches("/2.0"),
            rest.join("&"),
            number + 1
        ));
    }
    out
}

fn refs(map: &BTreeMap<String, String>) -> Vec<Value> {
    map.iter()
        .map(|(name, sha)| json!({"name": name, "target": {"hash": sha}}))
        .collect()
}

async fn answer(
    State(fake): State<Fake>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().replace("%7B", "{").replace("%7D", "}");
    let mut data = fake
        .data
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    data.requests.push(format!("{method} {path}"));
    if !headers.contains_key(header::USER_AGENT) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(wait) = data.limited {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", wait.to_string())],
        )
            .into_response();
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if bearer != Some(TOKEN) && bearer != Some(CLONE_TOKEN) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let reads_only = bearer == Some(CLONE_TOKEN);
    if reads_only && method != Method::GET {
        return StatusCode::FORBIDDEN.into_response();
    }
    let parts: Vec<&str> = path.trim_start_matches("/2.0/").split('/').collect();
    let repo_json = |id: &str, name: &str| json!({"uuid": id, "full_name": name});
    // A commit exists if a ref points to it or it has a file. Short hashes find it too.
    let known = |data: &Data, short: &str| -> Option<String> {
        data.files
            .keys()
            .chain(data.branches.values())
            .chain(data.tags.values())
            .chain(data.pulls.values().map(|p| &p.0))
            .find(|c| c.starts_with(short))
            .cloned()
    };
    let out = match (method.as_str(), parts.as_slice()) {
        ("GET", ["repositories", WORKSPACE]) => {
            let items = data
                .repos
                .iter()
                .map(|(id, name)| repo_json(id, name))
                .collect();
            let scopes = if reads_only {
                data.clone_scopes.clone()
            } else {
                data.scopes.clone()
            };
            let mut response = axum::Json(page(&data, &fake.url, &uri, items)).into_response();
            if !scopes.is_empty() {
                response.headers_mut().insert(
                    "x-oauth-scopes",
                    header::HeaderValue::from_str(&scopes)
                        .unwrap_or(header::HeaderValue::from_static("")),
                );
            }
            return response;
        }
        ("GET", ["repositories", WORKSPACE, id]) => match data.repos.get(*id) {
            Some(name) => {
                let mut repo = repo_json(id, name);
                repo["mainbranch"] = json!({"type": "branch", "name": "main"});
                repo
            }
            None => return StatusCode::NOT_FOUND.into_response(),
        },
        ("GET", ["repositories", WORKSPACE, _, "refs", "branches"]) => {
            page(&data, &fake.url, &uri, refs(&data.branches))
        }
        ("GET", ["repositories", WORKSPACE, _, "refs", "tags"]) => {
            page(&data, &fake.url, &uri, refs(&data.tags))
        }
        ("GET", ["repositories", WORKSPACE, id, "pullrequests"]) => {
            let items = data
                .pulls
                .iter()
                .map(|(number, (sha, branch, title, fork))| {
                    let source = if *fork { uuid(99) } else { (*id).to_owned() };
                    json!({
                        "id": number, "title": title, "author": {"display_name": "contributor"},
                        "source": {
                            "commit": {"hash": &sha[..12]}, "branch": {"name": branch},
                            "repository": {"uuid": source},
                        },
                        "destination": {
                            "repository": {"uuid": id},
                            "branch": {"name": if data.pull_into.is_empty() { "main" } else { &data.pull_into }},
                            "commit": data.pull_base.get(..12).map(|hash| json!({"hash": hash})),
                        },
                    })
                })
                .collect();
            page(&data, &fake.url, &uri, items)
        }
        ("GET", ["repositories", WORKSPACE, _, "diffstat", spec]) => {
            let topic = uri.query().is_some_and(|q| q.contains("topic=true"));
            let Some(paths) = data.diffs.get(&format!("{spec}?topic={topic}")) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let items = paths
                .iter()
                .map(|p| json!({"old": null, "new": {"path": p}}))
                .collect();
            page(&data, &fake.url, &uri, items)
        }
        // Only a whole hash names a file.
        ("GET", ["repositories", WORKSPACE, _, "src", sha, ".flowgrid.yml"]) => {
            return match data.files.get(*sha) {
                Some(file) => file.clone().into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            };
        }
        ("GET", ["repositories", WORKSPACE, _, "commit", short]) => {
            match data.commit_override.clone().or_else(|| known(&data, short)) {
                Some(full) => json!({
                    "hash": full, "message": "a <b>commit</b>\nmore",
                    "author": {"raw": "Ada <ada@example.com>"},
                }),
                None => return StatusCode::NOT_FOUND.into_response(),
            }
        }
        (
            "POST",
            [
                "repositories",
                WORKSPACE,
                _,
                "commit",
                sha,
                "statuses",
                "build",
            ],
        ) => {
            let status: Value = serde_json::from_slice(&body).unwrap_or_default();
            let field = |name: &str| status[name].as_str().unwrap_or_default().to_owned();
            // Bitbucket wants a link back.
            if field("url").is_empty() || field("key").is_empty() {
                return StatusCode::BAD_REQUEST.into_response();
            }
            data.statuses
                .push(((*sha).to_owned(), field("state"), field("key")));
            return (StatusCode::CREATED, axum::Json(json!({}))).into_response();
        }
        ("POST", ["repositories", WORKSPACE, id, "hooks"]) => {
            if data.no_hooks {
                return StatusCode::FORBIDDEN.into_response();
            }
            let hook: Value = serde_json::from_slice(&body).unwrap_or_default();
            let address = hook["url"].as_str().unwrap_or_default().to_owned();
            data.hooks.push(((*id).to_owned(), hook));
            let number = u32::try_from(data.hooks.len()).unwrap_or(0);
            let made = format!("{{bbbbbbbb-0000-0000-0000-{number:012x}}}");
            data.live.push(((*id).to_owned(), made.clone(), address));
            return (StatusCode::CREATED, axum::Json(json!({"uuid": made}))).into_response();
        }
        ("GET", ["repositories", WORKSPACE, id, "hooks"]) => {
            let items = data
                .live
                .iter()
                .filter(|h| h.0 == *id)
                .map(|(_, uuid, url)| json!({"uuid": uuid, "url": url}))
                .collect();
            page(&data, &fake.url, &uri, items)
        }
        ("DELETE", ["repositories", WORKSPACE, id, "hooks", hook]) => {
            data.removed.push(((*id).to_owned(), (*hook).to_owned()));
            data.live.retain(|h| h.1 != *hook);
            return StatusCode::NO_CONTENT.into_response();
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    axum::Json(out).into_response()
}
