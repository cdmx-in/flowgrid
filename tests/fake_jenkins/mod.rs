//! A local stand-in for the parts of the Jenkins API MillGate reads: the job listing, each
//! `config.xml`, plugins, nodes, who-am-I. Basic authentication, and faults on demand: errors,
//! slow answers, huge answers, redirects, garbage. Shared by the unit tests, the server tests
//! and the command line test. **Written from Jenkins' documented JSON API and from sample
//! configuration files; it can share their misreadings.**

#![allow(dead_code)]

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const USER: &str = "fake-user";
pub const FOLDER: &str = "com.cloudbees.hudson.plugins.folder.Folder";

#[derive(Clone)]
pub enum Fault {
    Status(u16),
    /// Answers only after this long.
    Delay(Duration),
    /// A body of this many bytes of `x`.
    Huge(usize),
    Redirect(String),
    /// Instead of the body.
    Body(Vec<u8>),
}

#[derive(Clone)]
pub struct Entry {
    pub class: String,
    pub config: String,
}

#[derive(Clone)]
pub struct Data {
    pub user: String,
    pub token: String,
    pub version: String,
    /// Full path (`folder/job`) to what Jenkins would have there.
    pub tree: BTreeMap<String, Entry>,
    pub plugins: Vec<(String, String, bool)>,
    pub nodes: Vec<(String, Vec<String>, u32, bool)>,
    /// `plugins` and `nodes`: answered with 403.
    pub forbid: Vec<&'static str>,
    /// Method and path with query, of each request, as it arrived.
    pub requests: Vec<(String, String)>,
    /// The `Authorization` header of each request.
    pub auth: Vec<String>,
    /// A path containing the text gets the fault.
    pub faults: Vec<(String, Fault)>,
}

#[derive(Clone)]
pub struct Fake {
    pub data: Arc<Mutex<Data>>,
    pub url: String,
}

pub fn class_of(config: &str) -> &'static str {
    let root = config
        .lines()
        .find_map(|l| {
            l.trim_start()
                .strip_prefix('<')
                .filter(|r| !r.starts_with(['?', '!']))
        })
        .unwrap_or("");
    let root = root.split([' ', '>', '/']).next().unwrap_or("");
    match root {
        "project" => "hudson.model.FreeStyleProject",
        "flow-definition" => "org.jenkinsci.plugins.workflow.job.WorkflowJob",
        "matrix-project" => "hudson.matrix.MatrixProject",
        "maven2-moduleset" => "hudson.maven.MavenModuleSet",
        r if r.ends_with("WorkflowMultiBranchProject") => {
            "org.jenkinsci.plugins.workflow.multibranch.WorkflowMultiBranchProject"
        }
        r if r.ends_with(".Folder") => FOLDER,
        _ => "hudson.model.FreeStyleProject",
    }
}

pub async fn start() -> anyhow::Result<Fake> {
    let token = format!("tok{}", std::process::id());
    start_with(USER, &token).await
}

fn fresh(user: &str, token: &str, url: String) -> Fake {
    Fake {
        data: Arc::new(Mutex::new(Data {
            user: user.into(),
            token: token.into(),
            version: "2.452.3".into(),
            tree: BTreeMap::new(),
            plugins: vec![
                ("git".into(), "5.2.0".into(), true),
                ("workflow-job".into(), "1400.v7".into(), true),
                ("cloudbees-folder".into(), "6.9".into(), true),
            ],
            nodes: vec![
                ("built-in".into(), vec![], 2, true),
                (
                    "agent-linux-1".into(),
                    vec!["linux".into(), "docker".into()],
                    4,
                    true,
                ),
                ("agent-mac-1".into(), vec!["macos".into()], 2, false),
            ],
            forbid: Vec::new(),
            requests: Vec::new(),
            auth: Vec::new(),
            faults: Vec::new(),
        })),
        url,
    }
}

pub async fn start_with(user: &str, token: &str) -> anyhow::Result<Fake> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let fake = fresh(user, token, format!("http://{}", listener.local_addr()?));
    let app = axum::Router::new()
        .fallback(answer)
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(fake)
}

/// The same over https, with this certificate.
pub async fn start_tls(
    user: &str,
    token: &str,
    cert_pem: &str,
    key_pem: &str,
) -> anyhow::Result<Fake> {
    let config = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert_pem.as_bytes().to_vec(),
        key_pem.as_bytes().to_vec(),
    )
    .await?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let fake = fresh(user, token, format!("https://{}", listener.local_addr()?));
    let app = axum::Router::new()
        .fallback(answer)
        .with_state(fake.clone());
    tokio::spawn(async move {
        axum_server::from_tcp_rustls(listener, config)?
            .serve(app.into_make_service())
            .await
    });
    Ok(fake)
}

impl Fake {
    pub fn token(&self) -> String {
        self.data
            .lock()
            .map(|d| d.token.clone())
            .unwrap_or_default()
    }

    pub fn add(&self, path: &str, config: &str) {
        if let Ok(mut d) = self.data.lock() {
            d.tree.insert(
                path.to_owned(),
                Entry {
                    class: class_of(config).to_owned(),
                    config: config.to_owned(),
                },
            );
        }
    }

    pub fn fault(&self, path_contains: &str, fault: Fault) {
        if let Ok(mut d) = self.data.lock() {
            d.faults.push((path_contains.to_owned(), fault));
        }
    }

    pub fn methods(&self) -> Vec<String> {
        self.data
            .lock()
            .map(|d| d.requests.iter().map(|(m, _)| m.clone()).collect())
            .unwrap_or_default()
    }

    pub fn paths(&self) -> Vec<String> {
        self.data
            .lock()
            .map(|d| d.requests.iter().map(|(_, p)| p.clone()).collect())
            .unwrap_or_default()
    }

    /// Every sample under `tests/jenkins_golden/`, in folders, as a Jenkins of some size.
    pub fn with_golden_samples(&self) -> usize {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/jenkins_golden");
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| {
                e.ok()?
                    .file_name()
                    .to_str()?
                    .strip_suffix(".xml")
                    .map(str::to_owned)
            })
            .collect();
        names.sort();
        self.add("team-a", "<com.cloudbees.hudson.plugins.folder.Folder><description/></com.cloudbees.hudson.plugins.folder.Folder>");
        self.add(
            "team-a/services",
            "<com.cloudbees.hudson.plugins.folder.Folder plugin=\"cloudbees-folder@6.9\"/>",
        );
        let count = names.len();
        for (i, name) in names.into_iter().enumerate() {
            let xml = std::fs::read_to_string(
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("tests/jenkins_golden/{name}.xml")),
            )
            .unwrap_or_default();
            let path = match i % 3 {
                0 => name.clone(),
                1 => format!("team-a/{name}"),
                _ => format!("team-a/services/{name}"),
            };
            self.add(&path, &xml);
        }
        count
    }
}

fn decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&segment[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn json(value: serde_json::Value) -> Response {
    let mut response = (StatusCode::OK, value.to_string()).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        "application/json;charset=utf-8".parse().expect("static"),
    );
    response
}

async fn answer(
    State(fake): State<Fake>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let path = uri.path().to_owned();
    let (data, fault) = {
        let Ok(mut d) = fake.data.lock() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        d.requests.push((
            method.to_string(),
            uri.path_and_query().map_or(path.clone(), |p| p.to_string()),
        ));
        d.auth.push(
            headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned(),
        );
        let fault = d
            .faults
            .iter()
            .find(|(needle, _)| path.contains(needle.as_str()))
            .map(|(_, f)| f.clone());
        (d.clone(), fault)
    };
    if method != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let expected = format!(
        "Basic {}",
        STANDARD.encode(format!("{}:{}", data.user, data.token))
    );
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some(expected.as_str())
    {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic realm=\"Jenkins\"")],
            "Unauthorized",
        )
            .into_response();
    }
    match fault {
        Some(Fault::Status(code)) => {
            return StatusCode::from_u16(code)
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
                .into_response();
        }
        Some(Fault::Delay(wait)) => tokio::time::sleep(wait).await,
        Some(Fault::Huge(n)) => return Response::new(Body::from(vec![b'x'; n])),
        Some(Fault::Redirect(to)) => {
            return (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
        }
        Some(Fault::Body(bytes)) => return Response::new(Body::from(bytes)),
        None => {}
    }
    let version = [("x-jenkins", data.version.clone())];
    // `/job/a/job/b/...` is the folder or job `a/b`.
    let parts: Vec<String> = path
        .trim_start_matches('/')
        .split('/')
        .map(decode)
        .collect();
    let mut at = Vec::new();
    let mut rest = &parts[..];
    while rest.len() >= 2 && rest[0] == "job" {
        at.push(rest[1].clone());
        rest = &rest[2..];
    }
    let here = at.join("/");
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    let body = match rest.as_slice() {
        ["whoAmI", "api", "json"] => json(
            serde_json::json!({"name": data.user, "authenticated": true, "anonymous": false, "authorities": ["authenticated"]}),
        ),
        ["me", "api", "json"] => {
            json(serde_json::json!({"fullName": "Fake User", "id": data.user}))
        }
        ["pluginManager", "api", "json"] if data.forbid.contains(&"plugins") => {
            StatusCode::FORBIDDEN.into_response()
        }
        ["pluginManager", "api", "json"] => json(
            serde_json::json!({"plugins": data.plugins.iter().map(|(n, v, e)| serde_json::json!({"shortName": n, "version": v, "enabled": e})).collect::<Vec<_>>()}),
        ),
        ["computer", "api", "json"] if data.forbid.contains(&"nodes") => {
            StatusCode::FORBIDDEN.into_response()
        }
        ["computer", "api", "json"] => json(
            serde_json::json!({"computer": data.nodes.iter().map(|(n, labels, ex, on)| {
            let mut all: Vec<_> = labels.iter().map(|l| serde_json::json!({"name": l})).collect();
            all.push(serde_json::json!({"name": n}));
            serde_json::json!({"displayName": n, "offline": !on, "numExecutables": 0, "numExecutors": ex, "assignedLabels": all})
        }).collect::<Vec<_>>()}),
        ),
        ["api", "json"] => {
            if !here.is_empty()
                && !data
                    .tree
                    .get(&here)
                    .is_some_and(|e| e.class.ends_with("Folder"))
            {
                return StatusCode::NOT_FOUND.into_response();
            }
            let depth = if here.is_empty() { 0 } else { at.len() };
            let jobs: Vec<_> = data
                .tree
                .iter()
                .filter(|(p, _)| {
                    let parts: Vec<&str> = p.split('/').collect();
                    parts.len() == depth + 1 && (here.is_empty() || p.starts_with(&format!("{here}/")))
                })
                .map(|(p, e)| serde_json::json!({"_class": e.class, "name": p.rsplit('/').next().unwrap_or("")}))
                .collect();
            json(serde_json::json!({"_class": "hudson.model.Hudson", "jobs": jobs}))
        }
        ["config.xml"] => match data.tree.get(&here) {
            Some(entry) => {
                let mut response = (StatusCode::OK, entry.config.clone()).into_response();
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    "application/xml".parse().expect("static"),
                );
                response
            }
            None => StatusCode::NOT_FOUND.into_response(),
        },
        _ => StatusCode::NOT_FOUND.into_response(),
    };
    let mut body = body;
    for (name, value) in version {
        if let Ok(v) = value.parse() {
            body.headers_mut().insert(name, v);
        }
    }
    body
}
