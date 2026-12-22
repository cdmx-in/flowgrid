//! Router, request limits and headers, startup.

#[cfg(test)]
mod access_tests;
mod api;
mod audit;
mod auth;
mod github_ui;
mod logs;
mod poll;
#[cfg(test)]
mod poll_tests;
mod projects;
#[cfg(test)]
mod projects_tests;
mod queue;
mod runner_api;
#[cfg(test)]
mod security_tests;
mod users;
mod web;

use crate::forge::github;
use crate::secrets::Key;
use anyhow::Context;
use auth::{Need, Role};
use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{OnceCell, Semaphore};

#[derive(clap::Args)]
pub struct Options {
    /// Directory for the database and logs
    #[arg(long, env = "MILLGATE_DATA_DIR", default_value = "/var/lib/millgate")]
    data_dir: PathBuf,
    /// Address to listen on
    #[arg(long, env = "MILLGATE_LISTEN", default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    /// Certificate chain, PEM. Without it the server speaks plain HTTP, for use behind a proxy
    #[arg(long, env = "MILLGATE_TLS_CERT", requires = "tls_key")]
    tls_cert: Option<PathBuf>,
    /// Private key of the certificate, PEM
    #[arg(long, env = "MILLGATE_TLS_KEY", requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    /// Serve plain HTTP on an address other than loopback: only behind a TLS proxy, or
    /// when the port is published on loopback only
    #[arg(long, env = "MILLGATE_INSECURE_HTTP")]
    insecure_http: bool,
    /// The URL users open, such as `https://millgate.example.internal`. Used by the origin check
    #[arg(long, env = "MILLGATE_EXTERNAL_URL")]
    external_url: Option<String>,
    /// A run whose runner is silent for this long is `lost`
    #[arg(long, env = "MILLGATE_LEASE_SECS", default_value_t = 60,
          value_parser = clap::value_parser!(u64).range(3..=3600))]
    lease_secs: u64,
    /// File with the master key, 64 hex characters. Default: `master.key` in the data
    /// directory, created on first start
    #[arg(long, env = "MILLGATE_MASTER_KEY_FILE")]
    master_key_file: Option<PathBuf>,
    /// Seconds between two polls of the connected repositories
    #[arg(long, env = "MILLGATE_POLL_SECS", default_value_t = 30,
          value_parser = clap::value_parser!(u64).range(1..=3600))]
    poll_secs: u64,
    /// Longest `timeout:` a pipeline file may set, in seconds
    #[arg(long, env = "MILLGATE_MAX_STEP_TIMEOUT", default_value_t = crate::pipeline::DEFAULT_MAX_TIMEOUT)]
    max_step_timeout: u64,
    /// For tests: another GitHub API. Only `http` on loopback is accepted
    #[arg(long, env = "MILLGATE_GITHUB_API_URL", default_value = github::API, hide = true)]
    github_api_url: String,
}

pub struct Inner {
    db: SqlitePool,
    data_dir: PathBuf,
    lease_secs: u64,
    /// Without a trailing slash. Links are built from this, never from a request.
    external_url: Option<String>,
    key: Key,
    github: github::Client,
    max_step_timeout: u64,
    /// Repositories whose last status failed, and when to try them again.
    status_retry: Mutex<std::collections::HashMap<i64, i64>>,
    /// Wakes the poller, after a repository is connected.
    poll_now: tokio::sync::Notify,
    /// The last project polled. The next cycle starts after it.
    poll_cursor: std::sync::atomic::AtomicI64,
    /// The `state` of a manifest flow in progress, and when it stops counting.
    manifest_state: Mutex<Option<(String, i64)>>,
    /// Hash of the one-time setup token. `None` once an admin exists.
    setup_token: Mutex<Option<String>>,
    /// Argon2 takes memory and time by design, so only a few run at once.
    hashing: Arc<Semaphore>,
    /// Verified against when the user does not exist.
    decoy_hash: OnceCell<String>,
    limiter: auth::Limiter,
}

impl Inner {
    fn status_paused(&self, repo: i64) -> bool {
        self.status_retry
            .lock()
            .is_ok_and(|m| m.get(&repo).is_some_and(|&until| until > now()))
    }

    fn pause_status(&self, repo: i64) {
        if let Ok(mut m) = self.status_retry.lock() {
            m.insert(repo, now() + 30);
        }
    }
}

pub type App = Arc<Inner>;

/// An error that reaches the client. Internal details go to the log only.
pub enum Fail {
    Status(StatusCode, &'static str),
    Internal(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Fail {
    fn from(error: E) -> Self {
        Fail::Internal(error.into())
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        // One error shape: `{"error": "..."}`.
        let error = |code: StatusCode, message| {
            (code, Json(serde_json::json!({ "error": message }))).into_response()
        };
        match self {
            Fail::Status(code, message) => error(code, message),
            Fail::Internal(cause) => {
                tracing::error!(error = format!("{cause:#}"), "request failed");
                error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
            }
        }
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

type Route = (Method, &'static str, Need, MethodRouter<App>);

/// Every route and what it asks of its caller. Add routes here and nowhere else: the gate
/// in `router` is the only thing that lets a request reach a handler.
fn routes() -> Vec<Route> {
    use Need::{Admin, Public, Runner, User};
    use Role::{Maintainer, Operator, Viewer};
    let g = |path, need, router| (Method::GET, path, need, router);
    let p = |path, need, router| (Method::POST, path, need, router);
    let project = Need::Project;
    let run = Need::Run;
    vec![
        g("/", Public, get(web::shell)),
        g("/login", Public, get(web::shell)),
        g("/setup", Public, get(web::shell)),
        g("/projects/new", Public, get(web::shell)),
        g("/projects/{id}", Public, get(web::shell)),
        g("/projects/{id}/edit", Public, get(web::shell)),
        g("/runs/{id}", Public, get(web::shell)),
        g("/runners", Public, get(web::shell)),
        g("/settings", Public, get(web::shell)),
        g("/settings/users", Public, get(web::shell)),
        g("/settings/audit", Public, get(web::shell)),
        g("/github", Public, get(web::github_shell)),
        g("/assets/{file}", Public, get(web::asset)),
        g("/github/created", Admin, get(github_ui::created)),
        g("/api/v1/session", Public, get(api::session)),
        p("/api/v1/login", Public, post(api::login)),
        p("/api/v1/logout", User, post(api::logout)),
        p("/api/v1/setup", Public, post(api::setup)),
        p("/api/v1/password", User, post(users::password)),
        g("/api/v1/users", Admin, get(users::list)),
        p("/api/v1/users", Admin, post(users::add)),
        p("/api/v1/users/{id}", Admin, post(users::change)),
        p("/api/v1/users/{id}/access", Admin, post(users::set_access)),
        g("/api/v1/audit", Admin, get(users::audit_log)),
        g("/api/v1/projects", User, get(api::projects)),
        p("/api/v1/projects", Admin, post(projects::add)),
        p(
            "/api/v1/projects/{id}/settings",
            Admin,
            post(projects::settings),
        ),
        p("/api/v1/pipeline/validate", Admin, post(projects::validate)),
        p(
            "/api/v1/projects/{id}/pipeline",
            project(Maintainer),
            post(projects::save),
        ),
        p(
            "/api/v1/projects/{id}/pipeline/validate",
            project(Maintainer),
            post(projects::validate),
        ),
        g("/api/v1/projects/{id}", project(Viewer), get(api::project)),
        p(
            "/api/v1/projects/{id}/runs",
            project(Operator),
            post(api::start_run),
        ),
        g("/api/v1/runs/{id}", run(Viewer), get(api::run)),
        g("/api/v1/runs/{id}/events", run(Viewer), get(api::events)),
        p("/api/v1/runs/{id}/cancel", run(Operator), post(api::cancel)),
        g("/api/v1/runners", Admin, get(api::runners)),
        p(
            "/api/v1/runners/token",
            Admin,
            post(api::registration_token),
        ),
        p("/api/v1/runners/{id}/pause", Admin, post(api::pause)),
        p("/api/v1/runners/{id}/resume", Admin, post(api::resume)),
        p("/api/v1/runners/{id}/revoke", Admin, post(api::revoke)),
        p(
            "/api/v1/runners/{id}/projects",
            Admin,
            post(api::runner_scope),
        ),
        g("/api/v1/github", Admin, get(github_ui::show)),
        p("/api/v1/github/connect", Admin, post(github_ui::connect)),
        p(
            "/api/v1/github/projects",
            Admin,
            post(github_ui::add_project),
        ),
        p(
            "/api/v1/runner/register",
            Public,
            post(runner_api::register),
        ),
        p("/api/v1/runner/claim", Runner, post(runner_api::claim)),
        p(
            "/api/v1/runner/heartbeat",
            Runner,
            post(runner_api::heartbeat),
        ),
        p(
            "/api/v1/runner/runs/{id}/steps/{idx}/log",
            Runner,
            post(runner_api::log).layer(DefaultBodyLimit::max(crate::protocol::LOG_CHUNK)),
        ),
        p(
            "/api/v1/runner/runs/{id}/steps/{idx}",
            Runner,
            post(runner_api::step),
        ),
        p(
            "/api/v1/runner/runs/{id}/finish",
            Runner,
            post(runner_api::finish),
        ),
    ]
}

fn router(app: App) -> Router {
    routes()
        .into_iter()
        .fold(Router::new(), |router, (_, path, need, method)| {
            let gate = middleware::from_fn_with_state((app.clone(), need), auth::authorize);
            router.route(path, method.layer(gate))
        })
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// CSRF check on the way in, security headers on the way out.
async fn guard(State(app): State<App>, request: Request, next: Next) -> Response {
    let safe = matches!(*request.method(), Method::GET | Method::HEAD);
    // The runner API takes a bearer credential and no cookie, so there is nothing to forge.
    let runner = request.uri().path().starts_with("/api/v1/runner/");
    let mut response = if safe || runner || same_origin(&app, &request) {
        next.run(request).await
    } else {
        (StatusCode::FORBIDDEN, "cross-origin request refused").into_response()
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; \
             form-action 'self'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        // A handler may set its own policy, as the page that posts to GitHub does.
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

fn same_origin(app: &Inner, request: &Request) -> bool {
    let get = |name| request.headers().get(name).and_then(|v| v.to_str().ok());
    if let Some(site) = get("sec-fetch-site") {
        return site == "same-origin";
    }
    let Some(origin) = get("origin") else {
        return false;
    };
    match (&app.external_url, get("host")) {
        (Some(expected), _) => origin == expected,
        (None, Some(host)) => origin.split_once("://").is_some_and(|(_, o)| o == host),
        (None, None) => false,
    }
}

async fn open_db(data_dir: &std::path::Path) -> anyhow::Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(data_dir.join("millgate.db"))
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    // ponytail: one connection serialises every query. Add a read pool if list pages get slow.
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::migrate!().run(&db).await?;
    Ok(db)
}

/// Passwords and runner credentials cross a plain connection in the clear.
fn check_transport(listen: SocketAddr, tls: bool, insecure_http: bool) -> anyhow::Result<()> {
    if !tls && !listen.ip().is_loopback() {
        anyhow::ensure!(
            insecure_http,
            "refusing to serve plain HTTP on {listen}: set --tls-cert and --tls-key, listen on \
             loopback, or, behind a TLS proxy, set --insecure-http (MILLGATE_INSECURE_HTTP=true)"
        );
        tracing::warn!(%listen, "serving plain HTTP beyond loopback, as configured");
    }
    Ok(())
}

pub async fn run(options: Options) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    check_transport(
        options.listen,
        options.tls_cert.is_some(),
        options.insecure_http,
    )?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(options.data_dir.join("logs"))
        .with_context(|| format!("cannot create {}", options.data_dir.display()))?;
    let db = open_db(&options.data_dir).await?;

    let setup_token = if auth::has_users(&db).await? {
        None
    } else {
        let token = auth::random_token("mgsetup")?;
        tracing::info!(setup_token = %token, "no admin yet: open /setup and enter this one-time token");
        Some(auth::hash_token(&token))
    };
    let key = Key::load(&options.data_dir, options.master_key_file.as_deref())?;
    let github = github::Client::new(&options.github_api_url)?;
    let app: App = Arc::new(Inner {
        db,
        key,
        github,
        max_step_timeout: options.max_step_timeout,
        poll_now: tokio::sync::Notify::new(),
        poll_cursor: Default::default(),
        manifest_state: Mutex::new(None),
        status_retry: Mutex::default(),
        data_dir: options.data_dir,
        lease_secs: options.lease_secs,
        external_url: options
            .external_url
            .map(|u| u.trim_end_matches('/').to_owned()),
        setup_token: Mutex::new(setup_token),
        hashing: Arc::new(Semaphore::new(4)),
        decoy_hash: OnceCell::new(),
        limiter: Default::default(),
    });

    // Time the server was down does not count against a lease.
    queue::renew_all(&app).await?;
    let reaper = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Err(error) = queue::expire(&reaper).await {
                tracing::error!(error = format!("{error:#}"), "lease expiry failed");
            }
        }
    });

    poll::start(app.clone(), Duration::from_secs(options.poll_secs));

    let service = router(app).into_make_service_with_connect_info::<SocketAddr>();
    let listen = options.listen;
    let serve = async move {
        match (options.tls_cert, options.tls_key) {
            (Some(cert), Some(key)) => {
                let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key)
                    .await
                    .context("cannot load the TLS certificate or key")?;
                tracing::info!(%listen, "serving https");
                axum_server::bind_rustls(listen, tls).serve(service).await?;
            }
            _ => {
                tracing::info!(%listen, "serving http");
                axum_server::bind(listen).serve(service).await?;
            }
        }
        anyhow::Ok(())
    };
    // No graceful drain: SQLite is crash safe and runners retry.
    tokio::select! {
        result = serve => result,
        result = shutdown_signal() => result,
    }
}

async fn shutdown_signal() -> anyhow::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use axum::body::Body;
    use tower::ServiceExt;

    /// Routes that work without a session or runner credential. Adding to this list is a
    /// security decision.
    const PUBLIC: &[(&str, &str)] = &[
        // The UI: static files without data.
        ("GET", "/"),
        ("GET", "/login"),
        ("GET", "/setup"),
        ("GET", "/projects/new"),
        ("GET", "/projects/{id}"),
        ("GET", "/projects/{id}/edit"),
        ("GET", "/runs/{id}"),
        ("GET", "/runners"),
        ("GET", "/settings"),
        ("GET", "/settings/users"),
        ("GET", "/settings/audit"),
        ("GET", "/github"),
        ("GET", "/assets/{file}"),
        // Says only whether this request is logged in and whether an admin exists.
        ("GET", "/api/v1/session"),
        ("POST", "/api/v1/login"),
        ("POST", "/api/v1/setup"),
        ("POST", "/api/v1/runner/register"),
    ];

    pub async fn test_app() -> anyhow::Result<(App, PathBuf)> {
        test_app_at(github::API).await
    }

    pub async fn test_app_at(api: &str) -> anyhow::Result<(App, PathBuf)> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-data")
            .join(auth::random_token("d")?);
        std::fs::create_dir_all(dir.join("logs"))?;
        let app = Arc::new(Inner {
            db: open_db(&dir).await?,
            data_dir: dir.clone(),
            lease_secs: 60,
            external_url: Some("https://ci.example".into()),
            key: Key::load(&dir, None)?,
            github: github::Client::new(api)?,
            max_step_timeout: 3600,
            poll_now: tokio::sync::Notify::new(),
            poll_cursor: Default::default(),
            manifest_state: Mutex::new(None),
            status_retry: Mutex::default(),
            setup_token: Mutex::new(Some(auth::hash_token("t"))),
            hashing: Arc::new(Semaphore::new(4)),
            decoy_hash: OnceCell::new(),
            limiter: Default::default(),
        });
        Ok((app, dir))
    }

    async fn status(app: &App, request: Request) -> anyhow::Result<StatusCode> {
        Ok(router(app.clone()).oneshot(request).await?.status())
    }

    #[tokio::test]
    async fn every_non_public_route_refuses_anonymous_requests() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        for (method, path, _, _) in routes() {
            if PUBLIC.contains(&(method.as_str(), path)) {
                continue;
            }
            let uri = path.replace("{id}", "1").replace("{idx}", "1") + "?offset=0";
            // With the right origin, so that a 403 here is not the CSRF check hiding a gap.
            for credential in ["", "Bearer mgr_wrong"] {
                let request = Request::builder()
                    .method(method.clone())
                    .uri(&uri)
                    .header("origin", "https://ci.example")
                    .header("authorization", credential)
                    .header("cookie", "millgate_session=wrong")
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))?;
                let code = status(&app, request).await?;
                assert!(
                    code == StatusCode::UNAUTHORIZED || code == StatusCode::FORBIDDEN,
                    "{method} {path} answered {code}"
                );
            }
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn cross_origin_posts_are_refused() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let post = |name: &str, value: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/v1/login")
                .header(name, value)
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"a","password":"b"}"#))
        };
        for (name, value) in [
            ("origin", "https://evil.example"),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-site", "same-site"),
            ("x-nothing", "no origin at all"),
        ] {
            assert_eq!(
                status(&app, post(name, value)?).await?,
                StatusCode::FORBIDDEN
            );
        }
        // Every other state change too, the ones without a body included.
        for (method, path, _, _) in routes() {
            if method == Method::GET || path.starts_with("/api/v1/runner/") {
                continue;
            }
            let request = Request::builder()
                .method(method)
                .uri(path.replace("{id}", "1"))
                .header("sec-fetch-site", "cross-site")
                .body(Body::empty())?;
            assert_eq!(
                status(&app, request).await?,
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        // The same request from our own origin reaches the login handler.
        let code = status(&app, post("origin", "https://ci.example")?).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn plain_http_stays_on_loopback_unless_asked_for() -> anyhow::Result<()> {
        let local: SocketAddr = "127.0.0.1:8080".parse()?;
        let open: SocketAddr = "0.0.0.0:8080".parse()?;
        assert!(check_transport(local, false, false).is_ok());
        assert!(check_transport("[::1]:8080".parse()?, false, false).is_ok());
        assert!(check_transport(open, false, false).is_err());
        assert!(check_transport(open, true, false).is_ok());
        assert!(check_transport(open, false, true).is_ok());
        Ok(())
    }

    pub fn form(
        uri: &str,
        cookie: &str,
        body: impl Into<Body>,
    ) -> Result<Request, axum::http::Error> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header("origin", "https://ci.example")
            .header("cookie", cookie)
            .header("content-type", "application/json")
            .body(body.into())
    }

    /// Creates the admin and returns a function's worth of login: the new session cookie.
    pub async fn log_in(app: &App, old_cookie: &str) -> anyhow::Result<String> {
        const USER: &str = r#"{"username":"admin","password":"correct horse battery"}"#;
        const SETUP: &str =
            r#"{"token":"t","username":"admin","password":"correct horse battery"}"#;
        router(app.clone())
            .oneshot(form("/api/v1/setup", "", SETUP)?)
            .await?;
        let response = router(app.clone())
            .oneshot(form("/api/v1/login", old_cookie, USER)?)
            .await?;
        let set = response.headers().get("set-cookie");
        let set = set.context("no cookie")?.to_str()?;
        Ok(set.split(';').next().unwrap_or_default().to_owned())
    }

    pub fn page(uri: &str, cookie: &str) -> Result<Request, axum::http::Error> {
        Request::builder()
            .uri(uri)
            .header("cookie", cookie)
            .body(Body::empty())
    }

    #[tokio::test]
    async fn logging_in_again_ends_the_previous_session() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let first = log_in(&app, "").await?;
        assert_eq!(
            status(&app, page("/api/v1/projects", &first)?).await?,
            StatusCode::OK
        );
        let second = log_in(&app, &first).await?;
        assert_eq!(
            status(&app, page("/api/v1/projects", &second)?).await?,
            StatusCode::OK
        );
        let code = status(&app, page("/api/v1/projects", &first)?).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn a_log_stream_ends_with_the_session() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let cookie = log_in(&app, "").await?;
        sqlx::raw_sql(
            "INSERT INTO projects (id, name, repo_url, labels)
               VALUES (1, 'p', 'https://h/r', '');
             INSERT INTO runs (id, project_id, state, created_at) VALUES (1, 1, 'queued', 0);",
        )
        .execute(&app.db)
        .await?;
        let uri = "/api/v1/runs/1/events?signature=queued0&offsets=0,0,0";
        let response = router(app.clone()).oneshot(page(uri, &cookie)?).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024);
        let mut body = std::pin::pin!(body);
        // Open for as long as the session is.
        let early = tokio::time::timeout(Duration::from_secs(1), &mut body).await;
        assert!(early.is_err(), "the stream ended on its own");
        router(app.clone())
            .oneshot(form("/api/v1/logout", &cookie, "")?)
            .await?;
        tokio::time::timeout(Duration::from_secs(5), body).await??;
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn a_dropped_request_keeps_its_hashing_permit() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let request = tokio::spawn({
            let app = app.clone();
            async move { auth::hash_password(&app, "x".repeat(64)).await.map(drop) }
        });
        while app.hashing.available_permits() == 4 {
            tokio::task::yield_now().await;
        }
        // The client goes away. Argon2 is still running on its thread.
        request.abort();
        let _ = request.await;
        assert_eq!(app.hashing.available_permits(), 3);
        let _all =
            tokio::time::timeout(Duration::from_secs(30), app.hashing.acquire_many(4)).await??;
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
