//! A small OpenSearch for the tests, written from the OpenSearch documentation (the bulk,
//! index template, ISM, security account and search APIs). Like any fake it can share our
//! misreadings: the real container run in the report is what checks it.
//!
//! It keeps documents per index keyed by `_id`, so that a second `create` of an `_id` is a 409
//! and nothing is ever stored twice. It can ask for basic or API-key sign-in, deny single
//! operations with a 403, and be told to misbehave: wrong status, delay, HTML, bad JSON,
//! a redirect, a giant answer, an answer lost after the work was done, and per-item refusals.

use axum::body::Body;
use axum::extract::{Request, State as AxState};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Says whether a document is refused: the status and error type of its item.
pub type Reject = Arc<dyn Fn(&Value) -> Option<(u16, &'static str)> + Send + Sync>;

#[derive(Clone)]
pub enum Effect {
    /// Answers with this status and an OpenSearch-shaped error, doing nothing.
    Status(u16),
    /// Waits, then answers as usual.
    Delay(Duration),
    Html,
    BadJson,
    Redirect,
    /// A 200 with this many bytes.
    Giant(usize),
    /// Does the work, then answers with this status: the answer was lost.
    ApplyThenStatus(u16),
    /// Does the work, then waits before answering.
    ApplyThenDelay(Duration),
}

struct Injection {
    prefix: String,
    times: usize,
    effect: Effect,
}

pub struct Req {
    pub method: String,
    pub path: String,
    pub query: String,
    pub at: Instant,
    /// After decoding `Content-Encoding: gzip`.
    pub body: Vec<u8>,
    pub authorization: Option<String>,
    pub content_encoding: Option<String>,
}

pub struct State {
    pub version: String,
    pub distribution: String,
    pub cluster_name: String,
    pub basic: Option<(String, String)>,
    pub api_key: Option<String>,
    pub ism: bool,
    pub security_plugin: bool,
    /// Operations answered with a 403: bulk, template_get, template_put, ism, health, search,
    /// delete, create_index.
    pub deny: BTreeSet<String>,
    pub indices: BTreeMap<String, BTreeMap<String, Value>>,
    pub templates: BTreeMap<String, Value>,
    pub policies: BTreeMap<String, (i64, Value)>,
    injections: Vec<Injection>,
    pub requests: Vec<Req>,
    pub reject: Option<Reject>,
    /// Refuses these `_id`s once, with this status and type.
    pub fail_once: BTreeMap<String, (u16, &'static str)>,
    /// Error reasons quote the request body and the Authorization header.
    pub echo_in_errors: bool,
    /// Bulk bodies larger than this are answered with a 413.
    pub max_body: Option<usize>,
    /// A second account, the writer: it may sign in, but search and delete are refused to it.
    pub restricted: Option<(String, String)>,
    seq: i64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: "2.19.1".into(),
            distribution: "opensearch".into(),
            cluster_name: "fake-cluster".into(),
            basic: None,
            api_key: None,
            ism: true,
            security_plugin: true,
            deny: BTreeSet::new(),
            indices: BTreeMap::new(),
            templates: BTreeMap::new(),
            policies: BTreeMap::new(),
            injections: Vec::new(),
            requests: Vec::new(),
            reject: None,
            fail_once: BTreeMap::new(),
            echo_in_errors: false,
            max_body: None,
            restricted: None,
            seq: 0,
        }
    }
}

pub struct Fake {
    pub url: String,
    pub addr: std::net::SocketAddr,
    pub state: Arc<Mutex<State>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A private CA and a server certificate for 127.0.0.1 signed by it, in PEM.
pub struct TestCa {
    pub ca: String,
    pub cert: String,
    pub key: String,
}

impl TestCa {
    pub fn new(names: &[&str]) -> anyhow::Result<Self> {
        let ca_key = rcgen::KeyPair::generate()?;
        let mut params = rcgen::CertificateParams::new(Vec::new())?;
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "flowgrid shipper test CA");
        let ca = params.self_signed(&ca_key)?;
        let issuer = rcgen::Issuer::new(params, ca_key);
        let key = rcgen::KeyPair::generate()?;
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        let cert = rcgen::CertificateParams::new(names)?.signed_by(&key, &issuer)?;
        Ok(Self {
            ca: ca.pem(),
            cert: cert.pem(),
            key: key.serialize_pem(),
        })
    }
}

fn locked(m: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Fake {
    pub async fn start() -> Self {
        Self::start_on("127.0.0.1:0".parse().unwrap(), None).await
    }

    pub async fn start_tls(tls: &TestCa) -> Self {
        let pair = (tls.cert.clone(), tls.key.clone());
        Self::start_on("127.0.0.1:0".parse().unwrap(), Some(pair)).await
    }

    pub async fn start_on(addr: std::net::SocketAddr, tls: Option<(String, String)>) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let app = axum::Router::new()
            .fallback(handle)
            .with_state(state.clone());
        let listener = std::net::TcpListener::bind(addr).unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let service = app.into_make_service();
        let (scheme, task) = match tls {
            Some((cert, key)) => {
                let config = axum_server::tls_rustls::RustlsConfig::from_pem(
                    cert.into_bytes(),
                    key.into_bytes(),
                )
                .await
                .unwrap();
                let server = axum_server::from_tcp_rustls(listener, config).unwrap();
                (
                    "https",
                    tokio::spawn(async move {
                        let _ = server.serve(service).await;
                    }),
                )
            }
            None => {
                let server = axum_server::from_tcp(listener).unwrap();
                (
                    "http",
                    tokio::spawn(async move {
                        let _ = server.serve(service).await;
                    }),
                )
            }
        };
        Self {
            url: format!("{scheme}://{addr}"),
            addr,
            state,
            task,
        }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut locked(&self.state))
    }

    /// The next `times` requests whose path starts with `prefix` get `effect`.
    pub fn inject(&self, prefix: &str, times: usize, effect: Effect) {
        self.with(|s| {
            s.injections.push(Injection {
                prefix: prefix.to_owned(),
                times,
                effect,
            });
        });
    }

    pub fn clear_injections(&self) {
        self.with(|s| s.injections.clear());
    }

    pub fn doc_count(&self) -> usize {
        self.with(|s| s.indices.values().map(BTreeMap::len).sum())
    }

    /// Every stored document: index, id, source.
    pub fn docs(&self) -> Vec<(String, String, Value)> {
        self.with(|s| {
            s.indices
                .iter()
                .flat_map(|(i, d)| {
                    d.iter()
                        .map(move |(id, v)| (i.clone(), id.clone(), v.clone()))
                })
                .collect()
        })
    }

    pub fn requests(&self, method: &str, prefix: &str) -> Vec<Req> {
        self.with(|s| {
            s.requests
                .iter()
                .filter(|r| r.method == method && r.path.starts_with(prefix))
                .map(|r| Req {
                    method: r.method.clone(),
                    path: r.path.clone(),
                    query: r.query.clone(),
                    at: r.at,
                    body: r.body.clone(),
                    authorization: r.authorization.clone(),
                    content_encoding: r.content_encoding.clone(),
                })
                .collect()
        })
    }

    pub fn all_requests(&self) -> usize {
        self.with(|s| s.requests.len())
    }
}

fn respond(code: u16, body: &Value) -> Response {
    (
        StatusCode::from_u16(code).unwrap(),
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn error(code: u16, kind: &str, reason: &str) -> Response {
    respond(
        code,
        &json!({"error": {"root_cause": [{"type": kind, "reason": reason}], "type": kind, "reason": reason}, "status": code}),
    )
}

fn denied(op: &str) -> Response {
    error(
        403,
        "security_exception",
        &format!(
            "no permissions for [{op}] and User [name=writer, backend_roles=[], requestedTenant=null]"
        ),
    )
}

fn unquote(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = segment.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn handle(AxState(state): AxState<Arc<Mutex<State>>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let raw = axum::body::to_bytes(body, 256 << 20)
        .await
        .unwrap_or_default();
    let header_of = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let encoding = header_of("content-encoding");
    let body = if encoding.as_deref() == Some("gzip") {
        let mut out = Vec::new();
        let _ = flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut out);
        out
    } else {
        raw.to_vec()
    };
    let path = parts.uri.path().to_owned();
    let query = parts.uri.query().unwrap_or_default().to_owned();
    let auth = header_of("authorization");
    let effect = {
        let mut s = locked(&state);
        s.requests.push(Req {
            method: parts.method.to_string(),
            path: path.clone(),
            query: query.clone(),
            at: Instant::now(),
            body: body.clone(),
            authorization: auth.clone(),
            content_encoding: encoding,
        });
        let hit = s
            .injections
            .iter_mut()
            .find(|i| i.times > 0 && path.starts_with(&i.prefix));
        hit.map(|i| {
            i.times -= 1;
            i.effect.clone()
        })
    };
    let echo = {
        let s = locked(&state);
        s.echo_in_errors.then(|| {
            format!(
                "request body: {} authorization: {}",
                String::from_utf8_lossy(&body),
                auth.clone().unwrap_or_default()
            )
        })
    };
    let fail = |code: u16| match &echo {
        Some(text) => error(code, "echo_exception", text),
        None if code == 401 => (StatusCode::UNAUTHORIZED, "Unauthorized").into_response(),
        None => error(code, "injected_exception", "injected failure"),
    };
    match &effect {
        Some(Effect::Status(code)) => return fail(*code),
        Some(Effect::Delay(wait)) => tokio::time::sleep(*wait).await,
        Some(Effect::Html) => {
            return (
                [(header::CONTENT_TYPE, "text/html")],
                "<html><body>Sign in</body></html>",
            )
                .into_response();
        }
        Some(Effect::BadJson) => {
            return ([(header::CONTENT_TYPE, "application/json")], "{\"nope").into_response();
        }
        Some(Effect::Redirect) => {
            return (StatusCode::FOUND, [(header::LOCATION, "/elsewhere")]).into_response();
        }
        Some(Effect::Giant(size)) => {
            return (
                [(header::CONTENT_TYPE, "application/json")],
                Body::from(vec![b' '; *size]),
            )
                .into_response();
        }
        _ => {}
    }
    let response = {
        let mut s = locked(&state);
        let segments: Vec<String> = path
            .trim_matches('/')
            .split('/')
            .filter(|p| !p.is_empty())
            .map(unquote)
            .collect();
        let query: BTreeMap<String, String> = query
            .split('&')
            .filter_map(|p| p.split_once('=').or(Some((p, ""))))
            .filter(|(k, _)| !k.is_empty())
            .map(|(k, v)| (unquote(k), unquote(v)))
            .collect();
        route(
            &mut s,
            parts.method.as_str(),
            &segments,
            &query,
            &body,
            auth.as_deref(),
        )
    };
    match effect {
        Some(Effect::ApplyThenStatus(code)) => fail(code),
        Some(Effect::ApplyThenDelay(wait)) => {
            tokio::time::sleep(wait).await;
            response
        }
        _ => response,
    }
}

fn basic_header(user: &str, pass: &str) -> String {
    use base64::Engine;
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"))
    )
}

fn is_writer(s: &State, auth: Option<&str>) -> bool {
    s.restricted
        .as_ref()
        .is_some_and(|(user, pass)| auth == Some(basic_header(user, pass).as_str()))
}

fn signed_in(s: &State, auth: Option<&str>) -> bool {
    if is_writer(s, auth) {
        return true;
    }
    if let Some((user, pass)) = &s.basic {
        return auth == Some(basic_header(user, pass).as_str());
    }
    match &s.api_key {
        Some(key) => auth == Some(format!("ApiKey {key}").as_str()),
        None => true,
    }
}

fn route(
    s: &mut State,
    method: &str,
    path: &[String],
    query: &BTreeMap<String, String>,
    body: &[u8],
    auth: Option<&str>,
) -> Response {
    if !signed_in(s, auth) {
        return (
            StatusCode::UNAUTHORIZED,
            [(
                header::WWW_AUTHENTICATE,
                "Basic realm=\"OpenSearch Security\"",
            )],
            "Unauthorized",
        )
            .into_response();
    }
    let segs: Vec<&str> = path.iter().map(String::as_str).collect();
    let writer = is_writer(s, auth);
    let deny = |s: &State, op: &str, perm: &str| {
        (s.deny.contains(op) || (writer && matches!(op, "search" | "delete"))).then(|| denied(perm))
    };
    match (method, segs.as_slice()) {
        ("GET" | "HEAD", []) if s.deny.contains("root") => denied("cluster:monitor/main"),
        ("GET" | "HEAD", []) => respond(200, &json!({
            "name": "node-1", "cluster_name": s.cluster_name, "cluster_uuid": "abc",
            "version": {"distribution": s.distribution, "number": s.version, "build_type": "tar"},
            "tagline": "The OpenSearch Project: https://opensearch.org/",
        })),
        ("GET", ["_cluster", "health"]) => deny(s, "health", "cluster:monitor/health")
            .unwrap_or_else(|| respond(200, &json!({"cluster_name": s.cluster_name, "status": "yellow", "number_of_nodes": 1}))),
        ("GET", ["_plugins", "_security", "api", "account"]) if s.security_plugin => respond(200, &json!({"user_name": "writer", "roles": ["flowgrid_writer"], "backend_roles": []})),
        ("GET", ["_plugins", "_security", "api", "account"]) => error(400, "illegal_argument_exception", "no handler found for uri [/_plugins/_security/api/account] and method [GET]"),
        ("GET", ["_cat", "indices", pattern]) => {
            if let Some(d) = deny(s, "cat", "indices:monitor/settings/get") {
                return d;
            }
            let found: Vec<Value> = s
                .indices
                .keys()
                .filter(|name| match pattern.strip_suffix('*') {
                    Some(prefix) => name.starts_with(prefix),
                    None => name == pattern,
                })
                .map(|name| json!({"index": name}))
                .collect();
            respond(200, &Value::Array(found))
        }
        ("GET", ["_index_template", name]) => {
            if let Some(d) = deny(s, "template_get", "indices:admin/index_template/get") {
                return d;
            }
            match s.templates.get(*name) {
                Some(t) => respond(200, &json!({"index_templates": [{"name": name, "index_template": t}]})),
                None => error(404, "resource_not_found_exception", &format!("index template matching [{name}] not found")),
            }
        }
        ("PUT", ["_index_template", name]) => {
            if let Some(d) = deny(s, "template_put", "indices:admin/index_template/put") {
                return d;
            }
            let Ok(mut template) = serde_json::from_slice::<Value>(body) else {
                return error(400, "parse_exception", "bad json");
            };
            if template.get("index_patterns").is_none() {
                return error(400, "action_request_validation_exception", "index_patterns is required");
            }
            template["composed_of"] = json!([]);
            s.templates.insert((*name).to_owned(), template);
            respond(200, &json!({"acknowledged": true}))
        }
        (_, ["_plugins", "_ism", ..]) if !s.ism => error(400, "illegal_argument_exception", "no handler found for uri [/_plugins/_ism/policies] and method [GET]"),
        ("GET", ["_plugins", "_ism", "policies", id]) => {
            if let Some(d) = deny(s, "ism", "cluster:admin/opendistro/ism/policy/get") {
                return d;
            }
            match s.policies.get(*id) {
                Some((seq, policy)) => respond(200, &json!({"_id": id, "_version": 1, "_seq_no": seq, "_primary_term": 1, "policy": policy})),
                None => error(404, "status_exception", "Policy not found"),
            }
        }
        ("PUT", ["_plugins", "_ism", "policies", id]) => {
            if let Some(d) = deny(s, "ism", "cluster:admin/opendistro/ism/policy/write") {
                return d;
            }
            let Some(mut policy) = serde_json::from_slice::<Value>(body).ok().and_then(|v| v.get("policy").cloned()) else {
                return error(400, "parse_exception", "no policy");
            };
            let current = s.policies.get(*id).map(|(seq, _)| *seq);
            let given: Option<i64> = query.get("if_seq_no").and_then(|v| v.parse().ok());
            if current.is_some() && (given.is_none() || given != current) {
                return error(409, "version_conflict_engine_exception", "version conflict");
            }
            if current.is_none() && given.is_some() {
                return error(409, "version_conflict_engine_exception", "no such policy");
            }
            s.seq += 1;
            policy["policy_id"] = json!(id);
            let seq = s.seq;
            s.policies.insert((*id).to_owned(), (seq, policy.clone()));
            respond(201, &json!({"_id": id, "_version": 1, "_seq_no": seq, "_primary_term": 1, "policy": {"policy": policy}}))
        }
        ("POST" | "PUT", ["_bulk"]) => bulk(s, query, body),
        ("PUT", [index]) => {
            if let Some(d) = deny(s, "create_index", "indices:admin/create") {
                return d;
            }
            if s.indices.contains_key(*index) {
                return error(400, "resource_already_exists_exception", &format!("index [{index}/uuid] already exists"));
            }
            s.indices.insert((*index).to_owned(), BTreeMap::new());
            respond(200, &json!({"acknowledged": true, "shards_acknowledged": true, "index": index}))
        }
        ("HEAD", [index]) => if s.indices.contains_key(*index) { StatusCode::OK.into_response() } else { StatusCode::NOT_FOUND.into_response() },
        ("POST" | "GET", [index, "_search"]) => {
            if let Some(d) = deny(s, "search", "indices:data/read/search") {
                return d;
            }
            let wanted: Vec<String> = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|v| v.pointer("/query/ids/values").cloned())
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let matches = |name: &str| match index.strip_suffix('*') {
                Some(prefix) => name.starts_with(prefix),
                None => name == *index,
            };
            let hits: Vec<Value> = s
                .indices
                .iter()
                .filter(|(name, _)| matches(name))
                .flat_map(|(name, docs)| wanted.iter().filter(|id| docs.contains_key(*id)).map(move |id| json!({"_index": name, "_id": id})))
                .collect();
            respond(200, &json!({"hits": {"hits": hits}}))
        }
        ("DELETE", [index, "_doc", id]) => {
            if let Some(d) = deny(s, "delete", "indices:data/write/delete") {
                return d;
            }
            let removed = s.indices.get_mut(*index).and_then(|d| d.remove(*id)).is_some();
            respond(if removed { 200 } else { 404 }, &json!({"result": if removed { "deleted" } else { "not_found" }}))
        }
        _ => error(400, "illegal_argument_exception", &format!("no handler found for uri [/{}] and method [{method}]", path.join("/"))),
    }
}

fn bulk(s: &mut State, _query: &BTreeMap<String, String>, body: &[u8]) -> Response {
    if s.deny.contains("bulk") {
        return denied("indices:data/write/bulk");
    }
    if s.max_body.is_some_and(|max| body.len() > max) {
        return error(
            413,
            "content_too_long_exception",
            "the request is too large",
        );
    }
    let text = String::from_utf8_lossy(body).into_owned();
    if !text.ends_with('\n') {
        return error(
            400,
            "illegal_argument_exception",
            "The bulk request must be terminated by a newline [\\n]",
        );
    }
    let mut lines = text.lines();
    let mut items = Vec::new();
    let mut errors = false;
    while let Some(action) = lines.next() {
        let Ok(action) = serde_json::from_str::<Value>(action) else {
            return error(400, "illegal_argument_exception", "malformed action line");
        };
        let Some((op, meta)) = action.as_object().and_then(|o| o.iter().next()) else {
            return error(400, "illegal_argument_exception", "malformed action line");
        };
        let doc: Value = lines
            .next()
            .and_then(|l| serde_json::from_str(l).ok())
            .unwrap_or_default();
        let (index, id) = (
            meta["_index"].as_str().unwrap_or_default().to_owned(),
            meta["_id"].as_str().unwrap_or_default().to_owned(),
        );
        let refused = s
            .fail_once
            .remove(&id)
            .or_else(|| s.reject.as_ref().and_then(|r| r(&doc)));
        let (status, kind) = if let Some((code, kind)) = refused {
            (code, Some(kind))
        } else if s.indices.get(&index).is_some_and(|d| d.contains_key(&id)) {
            (409, Some("version_conflict_engine_exception"))
        } else {
            s.indices
                .entry(index.clone())
                .or_default()
                .insert(id.clone(), doc);
            (201, None)
        };
        // A document that is already there is an error to the cluster, and is not to us.
        errors |= status >= 400;
        let mut item = json!({"_index": index, "_id": id, "status": status});
        if let Some(kind) = kind {
            item["error"] = json!({"type": kind, "reason": "the reason may quote the document"});
        }
        items.push(json!({ op.as_str(): item }));
    }
    respond(200, &json!({"took": 1, "errors": errors, "items": items}))
}
