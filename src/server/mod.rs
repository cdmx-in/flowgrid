//! Router, request limits and headers, startup.

mod auth;
mod logs;
mod queue;
mod runner_api;
mod ui;

use anyhow::Context;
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
    /// The URL users open, such as `https://millgate.example.internal`. Used by the origin check
    #[arg(long, env = "MILLGATE_EXTERNAL_URL")]
    external_url: Option<String>,
    /// A run whose runner is silent for this long is `lost`
    #[arg(long, env = "MILLGATE_LEASE_SECS", default_value_t = 60,
          value_parser = clap::value_parser!(u64).range(3..=3600))]
    lease_secs: u64,
}

pub struct Inner {
    db: SqlitePool,
    data_dir: PathBuf,
    lease_secs: u64,
    external_origin: Option<String>,
    /// Hash of the one-time setup token. `None` once an admin exists.
    setup_token: Mutex<Option<String>>,
    /// Argon2 takes memory and time by design, so only a few run at once.
    hashing: Semaphore,
    /// Verified against when the user does not exist.
    decoy_hash: OnceCell<String>,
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
        match self {
            Fail::Status(code, message) => (code, message).into_response(),
            Fail::Internal(error) => {
                tracing::error!(error = format!("{error:#}"), "request failed");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
            }
        }
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

/// Every route, so that the route test cannot miss one. Add routes here and nowhere else.
fn routes() -> Vec<(Method, &'static str, MethodRouter<App>)> {
    let g = |path, router| (Method::GET, path, router);
    let p = |path, router| (Method::POST, path, router);
    vec![
        g("/", get(ui::projects)),
        g("/login", get(ui::login_page)),
        p("/login", post(ui::login)),
        p("/logout", post(ui::logout)),
        g("/setup", get(ui::setup_page)),
        p("/setup", post(ui::setup)),
        p("/projects", post(ui::add_project)),
        g("/projects/{id}", get(ui::project)),
        p("/projects/{id}/run", post(ui::start_run)),
        g("/runs/{id}", get(ui::run)),
        g("/runs/{id}/events", get(ui::events)),
        p("/runs/{id}/cancel", post(ui::cancel)),
        g("/runners", get(ui::runners)),
        p("/runners/token", post(ui::registration_token)),
        p("/runners/{id}/pause", post(ui::pause)),
        p("/runners/{id}/resume", post(ui::resume)),
        p("/runners/{id}/revoke", post(ui::revoke)),
        g("/static/app.css", get(ui::css)),
        g("/static/app.js", get(ui::js)),
        p("/api/v1/runner/register", post(runner_api::register)),
        p("/api/v1/runner/claim", post(runner_api::claim)),
        p("/api/v1/runner/heartbeat", post(runner_api::heartbeat)),
        p(
            "/api/v1/runner/runs/{id}/steps/{idx}/log",
            post(runner_api::log).layer(DefaultBodyLimit::max(crate::protocol::LOG_CHUNK)),
        ),
        p(
            "/api/v1/runner/runs/{id}/steps/{idx}",
            post(runner_api::step),
        ),
        p("/api/v1/runner/runs/{id}/finish", post(runner_api::finish)),
    ]
}

fn router(app: App) -> Router {
    routes()
        .into_iter()
        .fold(Router::new(), |router, (_, path, method)| {
            router.route(path, method)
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
            "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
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
    match (&app.external_origin, get("host")) {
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

pub async fn run(options: Options) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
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
    let app: App = Arc::new(Inner {
        db,
        data_dir: options.data_dir,
        lease_secs: options.lease_secs,
        external_origin: options
            .external_url
            .map(|u| u.trim_end_matches('/').to_owned()),
        setup_token: Mutex::new(setup_token),
        hashing: Semaphore::new(4),
        decoy_hash: OnceCell::new(),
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

    let service = router(app).into_make_service();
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
    use axum::body::Body;
    use tower::ServiceExt;

    /// Routes that work without a session or runner credential. Adding to this list is a
    /// security decision.
    const PUBLIC: &[(&str, &str)] = &[
        ("GET", "/login"),
        ("POST", "/login"),
        ("GET", "/setup"),
        ("POST", "/setup"),
        ("GET", "/static/app.css"),
        ("GET", "/static/app.js"),
        ("POST", "/api/v1/runner/register"),
    ];

    async fn test_app() -> anyhow::Result<(App, PathBuf)> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-data")
            .join(auth::random_token("d")?);
        std::fs::create_dir_all(dir.join("logs"))?;
        let app = Arc::new(Inner {
            db: open_db(&dir).await?,
            data_dir: dir.clone(),
            lease_secs: 60,
            external_origin: Some("https://ci.example".into()),
            setup_token: Mutex::new(Some(auth::hash_token("t"))),
            hashing: Semaphore::new(4),
            decoy_hash: OnceCell::new(),
        });
        Ok((app, dir))
    }

    async fn status(app: &App, request: Request) -> anyhow::Result<StatusCode> {
        Ok(router(app.clone()).oneshot(request).await?.status())
    }

    #[tokio::test]
    async fn every_non_public_route_refuses_anonymous_requests() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        for (method, path, _) in routes() {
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
                .uri("/login")
                .header(name, value)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from("username=a&password=b"))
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
        // The same request from our own origin reaches the login handler.
        let code = status(&app, post("origin", "https://ci.example")?).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
