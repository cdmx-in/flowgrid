//! Router, request limits and headers, startup.

#[cfg(test)]
mod access_tests;
mod ai;
#[cfg(test)]
mod ai_tests;
mod api;
mod artifacts;
#[cfg(test)]
mod artifacts_tests;
pub mod audit;
mod auth;
mod bitbucket_ui;
mod connect;
#[cfg(test)]
mod connect_tests;
mod db;
mod edge;
#[cfg(test)]
mod edge_tests;
mod explain;
#[cfg(test)]
mod fake_openai;
mod findings;
#[cfg(test)]
mod fixtures;
mod gate;
#[cfg(test)]
mod gate_tests;
mod geoip;
mod github_ui;
mod health;
#[cfg(test)]
mod health_tests;
mod home;
#[cfg(test)]
mod hook_tests;
mod hooks;
mod install;
#[cfg(test)]
mod install_tests;
mod jenkins;
#[cfg(test)]
mod jenkins_tests;
mod logs;
mod mcp;
#[cfg(test)]
mod mcp_tests;
mod metrics;
#[cfg(test)]
mod metrics_tests;
mod notify;
mod page;
mod poll;
#[cfg(test)]
mod poll_tests;
mod projects;
#[cfg(test)]
mod projects_tests;
mod queue;
mod registries;
#[cfg(test)]
mod registries_tests;
mod repo;
mod runner_api;
mod runs_list;
#[cfg(test)]
mod runs_list_tests;
pub(crate) mod sarif;
#[cfg(test)]
mod schema_tests;
#[cfg(test)]
mod seam_tests;
#[cfg(test)]
mod security_tests;
mod sessions_list;
mod shipper;
mod sso;
mod sso_admin;
#[cfg(test)]
mod sso_tests;
mod step_secrets;
#[cfg(test)]
mod step_secrets_tests;
mod timing;
mod tokens;
mod triage;
#[cfg(test)]
mod userpages_tests;
mod users;
mod web;

use crate::forge::{bitbucket, github};
use crate::secrets::Key;
use anyhow::Context;
use auth::{Need, Role};
use axum::Json;
use axum::Router;
use axum::body::HttpBody as _;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{OnceCell, Semaphore};

#[derive(clap::Args)]
pub struct Options {
    /// Directory for the database and logs
    #[arg(long, env = "FLOWGRID_DATA_DIR", default_value = "/var/lib/flowgrid")]
    data_dir: PathBuf,
    /// Address to listen on
    #[arg(long, env = "FLOWGRID_LISTEN", default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    /// Certificate chain, PEM. Without it the server speaks plain HTTP, for use behind a proxy
    #[arg(long, env = "FLOWGRID_TLS_CERT", requires = "tls_key")]
    tls_cert: Option<PathBuf>,
    /// Private key of the certificate, PEM
    #[arg(long, env = "FLOWGRID_TLS_KEY", requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    /// Serve plain HTTP on an address other than loopback: only behind a TLS proxy, or
    /// when the port is published on loopback only
    #[arg(long, env = "FLOWGRID_INSECURE_HTTP")]
    insecure_http: bool,
    /// The URL users open, such as `https://flowgrid.example.internal`. Used by the origin check
    /// and put into the runner install script, so it is only `http(s)://host[:port]`
    #[arg(long, env = "FLOWGRID_EXTERNAL_URL")]
    external_url: Option<String>,
    /// A reverse proxy in front of this server, as an address or a network (`10.0.0.0/8`);
    /// repeat it or separate with commas. A request from one of them is attributed to the
    /// right-most `X-Forwarded-For` address that is not a proxy. Without this the header is
    /// never read, and behind a proxy every client is the proxy, so one client's failed
    /// logins lock out everyone
    #[arg(long, env = "FLOWGRID_TRUSTED_PROXY", value_delimiter = ',')]
    trusted_proxy: Vec<edge::Cidr>,
    /// A MaxMind GeoLite2-City database (`.mmdb`) you downloaded: the pages then say where an IP
    /// address is. Read from disk only. Unset or missing: addresses are shown alone
    #[arg(long, env = "FLOWGRID_GEOIP_DB")]
    geoip_db: Option<String>,
    /// Bearer token that `/metrics` asks for, at least 32 characters. Without one `/metrics`
    /// answers 404. Prefer the environment or a file: a flag shows in the process list
    #[arg(long, env = "FLOWGRID_METRICS_TOKEN", hide_env_values = true)]
    metrics_token: Option<String>,
    /// File holding the metrics token
    #[arg(long, env = "FLOWGRID_METRICS_TOKEN_FILE")]
    metrics_token_file: Option<PathBuf>,
    /// Directory with the runner packages that `/install/` serves: `.deb`, `.rpm` and
    /// `flowgrid-linux-<arch>.tar.gz` files. May be empty or missing. Mount more
    /// architectures here
    #[arg(long, env = "FLOWGRID_PACKAGE_DIR", default_value = install::DEFAULT_DIR)]
    package_dir: PathBuf,
    /// A run whose runner is silent for this long is `lost`
    #[arg(long, env = "FLOWGRID_LEASE_SECS", default_value_t = 60,
          value_parser = clap::value_parser!(u64).range(3..=3600))]
    lease_secs: u64,
    /// File with the master key, 64 hex characters. Default: `master.key` in the data
    /// directory, created on first start
    #[arg(long, env = "FLOWGRID_MASTER_KEY_FILE")]
    master_key_file: Option<PathBuf>,
    /// Seconds between two polls of a connected repository. A repository whose webhook has
    /// delivered is polled much less often (15 minutes on GitHub, an hour on Bitbucket), and
    /// Bitbucket ones never faster than its limit of requests allows
    #[arg(long, env = "FLOWGRID_POLL_SECS", default_value_t = 30,
          value_parser = clap::value_parser!(u64).range(1..=3600))]
    poll_secs: u64,
    /// Longest `timeout:` a pipeline file may set, in seconds
    #[arg(long, env = "FLOWGRID_MAX_STEP_TIMEOUT", default_value_t = crate::pipeline::DEFAULT_MAX_TIMEOUT)]
    max_step_timeout: u64,
    /// Requests a minute each API token may send, after a burst of 20
    #[arg(long, env = "FLOWGRID_API_RATE_LIMIT", default_value_t = 60,
          value_parser = clap::value_parser!(u32).range(1..=6000))]
    api_rate_limit: u32,
    /// For tests: another GitHub API. Only `http` on loopback is accepted
    #[arg(long, env = "FLOWGRID_GITHUB_API_URL", default_value = github::API, hide = true)]
    github_api_url: String,
    /// For tests: another Bitbucket API. Only `http` on loopback is accepted
    #[arg(long, env = "FLOWGRID_BITBUCKET_API_URL", default_value = bitbucket::API, hide = true)]
    bitbucket_api_url: String,
    /// Offer password sign-in even if an admin turned it off: the way back in when single
    /// sign-on does not work. Take it away again once you are in
    #[arg(long, env = "FLOWGRID_FORCE_PASSWORD_LOGIN")]
    force_password_login: bool,
    /// The most the files of one step (`artifacts:`) may take, in MiB
    #[arg(long, env = "FLOWGRID_ARTIFACT_MAX_MB", default_value_t = 100,
          value_parser = clap::value_parser!(u32).range(1..=4096))]
    artifact_max_mb: u32,
    /// The most one project's kept files may take, in MiB: past it, its oldest are removed
    #[arg(long, env = "FLOWGRID_ARTIFACT_PROJECT_MB", default_value_t = 2048)]
    artifact_project_mb: u32,
    /// The most all kept files may take together, in MiB
    #[arg(long, env = "FLOWGRID_ARTIFACT_STORE_MB", default_value_t = 5120)]
    artifact_store_mb: u32,
    /// Days kept files stay before they are removed. 0: until someone deletes them
    #[arg(long, env = "FLOWGRID_ARTIFACT_DAYS", default_value_t = 30,
          value_parser = clap::value_parser!(u32).range(0..=3650))]
    artifact_days: u32,
}

pub struct Inner {
    /// The data layer. Everything that reads or writes the database goes through it.
    store: db::Db,
    /// Tests seed and inspect rows with plain SQL, through the same one connection.
    #[cfg(test)]
    db: sqlx::SqlitePool,
    data_dir: PathBuf,
    lease_secs: u64,
    /// Without a trailing slash. Links are built from this, never from a request.
    external_url: Option<String>,
    key: Key,
    github: github::Client,
    bitbucket: bitbucket::Client,
    max_step_timeout: u64,
    /// Runner packages and the install script, for hosts that do not have Flowgrid yet.
    install: install::Install,
    /// Repositories whose last status failed, and when to try them again.
    status_retry: Mutex<std::collections::HashMap<i64, i64>>,
    /// When each repository was polled, and which ones a webhook asked for.
    clock: Mutex<poll::Clock>,
    /// Wakes the poller, after a repository is connected.
    poll_now: tokio::sync::Notify,
    /// The last project polled. The next cycle starts after it.
    poll_cursor: std::sync::atomic::AtomicI64,
    /// The `state` of a manifest flow in progress, and when it stops counting.
    manifest_state: Mutex<Option<(String, i64)>>,
    /// Hash of the one-time setup token. `None` once an admin exists.
    setup_token: Mutex<Option<String>>,
    /// The Jenkins scans that are running, and the flag that stops each.
    jenkins_scans: Mutex<std::collections::HashMap<i64, Arc<std::sync::atomic::AtomicBool>>>,
    /// Argon2 takes memory and time by design, so only a few run at once.
    hashing: Arc<Semaphore>,
    /// Verified against when the user does not exist.
    decoy_hash: OnceCell<String>,
    limiter: auth::Limiter,
    /// The limits and counters of API tokens, in memory.
    tokens: tokens::State,
    /// Counters, the readiness check and the metrics page.
    metrics: metrics::Metrics,
    notify: notify::Notifier,
    sso: sso::State,
    /// `--force-password-login`. See `sso::password_login`.
    force_password_login: bool,
    /// The limits of the kept files, and the uploads in progress.
    artifacts: artifacts::Store,
    shipping: shipper::Shipping,
    /// What is hidden in the log of each run that is running.
    maskers: step_secrets::Maskers,
    /// The questions asked of the AI assistant: how many, and how many at once.
    ai: ai::Limits,
    /// One check or prune of the audit log at a time: a prune moves where the chain starts.
    log_lock: tokio::sync::Mutex<()>,
    /// The reverse proxies whose `X-Forwarded-For` is believed.
    trusted_proxies: Vec<edge::Cidr>,
    /// Where an IP address is, if the operator gave a database.
    geoip: geoip::GeoIp,
    /// How long a request body may take, and how many requests and streams are served at once.
    limits: edge::Limits,
    /// Tell browsers to use https only (`Strict-Transport-Security`): this server serves TLS
    /// itself, or the URL people open is `https://`.
    hsts: bool,
}

/// How long a client has to send the head of a request, and a new connection its first one. A
/// client that is slower holds a socket and a task for nothing. The body has its own deadline
/// (`edge::Limits`), and a log stream is a response, which this does not touch.
const HEADERS: Duration = Duration::from_secs(30);

/// Password hashes computed at once.
const HASHING_PERMITS: usize = 4;

impl Inner {
    fn status_paused(&self, project: i64) -> bool {
        self.status_retry
            .lock()
            .is_ok_and(|m| m.get(&project).is_some_and(|&until| until > now()))
    }

    fn pause_status(&self, project: i64) {
        if let Ok(mut m) = self.status_retry.lock() {
            m.insert(project, now() + 30);
        }
    }
}

pub type App = Arc<Inner>;

/// An error that reaches the client. Internal details go to the log only.
pub enum Fail {
    Status(StatusCode, &'static str),
    /// With a code of its own, for clients that act on it: status, code, message.
    Coded(StatusCode, &'static str, &'static str),
    /// A 429 with `Retry-After`.
    Limited(tokens::Limited),
    Internal(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Fail {
    fn from(error: E) -> Self {
        Fail::Internal(error.into())
    }
}

/// The one error shape: `{"error": {"code": "...", "message": "..."}}`.
pub fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    let body = serde_json::json!({ "error": { "code": code, "message": message } });
    (status, Json(body)).into_response()
}

/// The code of an error that has none of its own.
fn code_of(status: StatusCode) -> &'static str {
    match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::UNAUTHORIZED => "unauthorized",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::CONFLICT => "conflict",
        StatusCode::REQUEST_TIMEOUT => "request_timeout",
        StatusCode::PAYLOAD_TOO_LARGE => "payload_too_large",
        StatusCode::UNPROCESSABLE_ENTITY => "unprocessable",
        StatusCode::UPGRADE_REQUIRED => "upgrade_required",
        StatusCode::TOO_MANY_REQUESTS => "rate_limited",
        _ => "error",
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        match self {
            Fail::Status(status, message) => error_response(status, code_of(status), message),
            Fail::Coded(status, code, message) => error_response(status, code, message),
            Fail::Limited(limited) => limited.into_response(),
            Fail::Internal(cause) => {
                tracing::error!(
                    error = format!("{cause:#}"),
                    request_id = audit::current().id,
                    "request failed"
                );
                error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "internal error",
                )
            }
        }
    }
}

pub fn now() -> i64 {
    #[cfg(test)]
    if let Some(pinned) = TEST_CLOCK.with(std::cell::Cell::get) {
        return pinned;
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

#[cfg(test)]
thread_local! {
    /// A test's own clock, for the tests that count windows of ten minutes. A test runs on one
    /// thread, so it is its own and no other test sees it.
    static TEST_CLOCK: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// Pins the clock of this test: `None` lets it run again.
#[cfg(test)]
pub fn pin_clock(at: Option<i64>) {
    TEST_CLOCK.with(|c| c.set(at));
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
        g("/health", Public, get(web::shell)),
        g("/projects/{id}/activity", Public, get(web::shell)),
        g("/projects/{id}/activity/{event}", Public, get(web::shell)),
        g("/github", Public, get(web::shell)),
        g("/github/handoff", Public, get(web::github_shell)),
        // The user portal and the admin portal (`/mgmt`). The page holds no data and the API is
        // the gate, so these are Public like the rest; the script sends the wrong role away.
        g("/projects", Public, get(web::shell)),
        g("/jobs", Public, get(web::shell)),
        g("/account", Public, get(web::shell)),
        g("/account/{*page}", Public, get(web::shell)),
        g("/help", Public, get(web::shell)),
        g("/help/{*page}", Public, get(web::shell)),
        g("/mgmt", Public, get(web::shell)),
        g("/mgmt/integrations/github", Public, get(web::shell)),
        g("/mgmt/{*page}", Public, get(web::shell)),
        g("/assets/{file}", Public, get(web::asset)),
        g("/install/manifest.json", Public, get(install::manifest)),
        g("/install/SHA256SUMS", Public, get(install::sums)),
        g("/install/packages/{file}", Public, get(install::package)),
        g("/install/runner.sh", Public, get(install::script)),
        // For a load balancer or a container: no session, no database for `healthz`.
        g("/healthz", Public, get(health::healthz)),
        g("/readyz", Public, get(health::readyz)),
        // Its own gate: the metrics token, an admin's session, and 404 while off.
        g("/metrics", Need::Metrics, get(metrics::scrape)),
        g("/github/created", Admin, get(github_ui::created)),
        g("/api/v1/session", Public, get(api::session)),
        p("/api/v1/login", Public, post(api::login)),
        p("/api/v1/logout", User, post(api::logout)),
        p("/api/v1/setup", Public, post(api::setup)),
        // Single sign-on. The browser takes these two before it has a session.
        g("/api/auth/oidc/{id}/start", Public, get(sso::start)),
        g("/api/auth/oidc/{id}/callback", Public, get(sso::callback)),
        g("/api/v1/sso/providers", Admin, get(sso_admin::list)),
        p("/api/v1/sso/providers", Admin, post(sso_admin::add)),
        p("/api/v1/sso/providers/{id}", Admin, post(sso_admin::change)),
        p(
            "/api/v1/sso/providers/{id}/delete",
            Admin,
            post(sso_admin::delete),
        ),
        p(
            "/api/v1/sso/providers/{id}/check",
            Admin,
            post(sso_admin::check),
        ),
        g("/api/v1/sso/identities", Admin, get(sso_admin::identities)),
        p(
            "/api/v1/sso/identities/{id}/unlink",
            Admin,
            post(sso_admin::unlink),
        ),
        g("/api/v1/settings/signin", Admin, get(sso_admin::signin)),
        p(
            "/api/v1/settings/signin",
            Admin,
            post(sso_admin::set_signin),
        ),
        p("/api/v1/password", User, post(users::password)),
        g("/api/v1/home", User, get(home::get)),
        g("/api/v1/account/sessions", User, get(sessions_list::list)),
        g(
            "/api/v1/account/sign-ins",
            User,
            get(sessions_list::sign_ins),
        ),
        p(
            "/api/v1/account/sessions/revoke_others",
            User,
            post(sessions_list::revoke_others),
        ),
        p(
            "/api/v1/account/sessions/{id}/revoke",
            User,
            post(sessions_list::revoke),
        ),
        g("/api/v1/users", Admin, get(users::list)),
        p("/api/v1/users", Admin, post(users::add)),
        p("/api/v1/users/{id}", Admin, post(users::change)),
        p("/api/v1/users/{id}/access", Admin, post(users::set_access)),
        g("/api/v1/users/{id}/avatar", User, get(users::avatar)),
        g(
            "/api/v1/users/{id}/sessions",
            Admin,
            get(sessions_list::list_of),
        ),
        p(
            "/api/v1/users/{id}/sessions/revoke_all",
            Admin,
            post(sessions_list::revoke_all_of),
        ),
        p(
            "/api/v1/users/{id}/sessions/{session}/revoke",
            Admin,
            post(sessions_list::revoke_of),
        ),
        g("/api/v1/audit", Admin, get(audit::api::list)),
        g("/api/v1/audit/integrity", Admin, get(audit::api::integrity)),
        g("/api/v1/audit/facets", Admin, get(audit::api::facets)),
        p("/api/v1/audit/verify", Admin, post(audit::api::verify)),
        p("/api/v1/audit/export", Admin, post(audit::api::export)),
        g("/api/v1/audit/{id}", Admin, get(audit::api::entry)),
        g("/api/v1/events", Admin, get(audit::api::events)),
        g("/api/v1/events/{id}", Admin, get(audit::api::event)),
        g(
            "/api/v1/projects/{id}/events",
            project(Viewer),
            get(audit::api::project_events),
        ),
        g(
            "/api/v1/projects/{id}/events/{event}",
            project(Viewer),
            get(audit::api::project_event),
        ),
        g("/api/v1/settings/logs", Admin, get(audit::api::integrity)),
        p(
            "/api/v1/settings/logs",
            Admin,
            post(audit::api::set_settings),
        ),
        g("/api/v1/me", User, get(tokens::me)),
        g("/api/v1/openapi.json", Public, get(tokens::openapi::serve)),
        g("/api/v1/tokens", User, get(tokens::list)),
        p("/api/v1/tokens", User, post(tokens::create)),
        p("/api/v1/tokens/{id}/revoke", User, post(tokens::revoke)),
        p("/api/v1/tokens/revoke-all", User, post(tokens::revoke_all)),
        g("/api/v1/admin/tokens", Admin, get(tokens::admin_list)),
        p(
            "/api/v1/admin/tokens/{id}/revoke",
            Admin,
            post(tokens::admin_revoke),
        ),
        p(
            "/api/v1/admin/api-settings",
            Admin,
            post(tokens::set_settings),
        ),
        g("/api/v1/health/stats", Admin, get(health::stats)),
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
        g(
            "/api/v1/projects/{id}/secrets",
            project(Maintainer),
            get(step_secrets::list),
        ),
        p(
            "/api/v1/projects/{id}/secrets",
            project(Maintainer),
            post(step_secrets::set),
        ),
        p(
            "/api/v1/projects/{id}/secrets/{name}/delete",
            project(Maintainer),
            post(step_secrets::delete),
        ),
        g("/api/v1/registries", Admin, get(registries::list)),
        p("/api/v1/registries", Admin, post(registries::add)),
        p("/api/v1/registries/{id}", Admin, post(registries::replace)),
        p(
            "/api/v1/registries/{id}/delete",
            Admin,
            post(registries::delete),
        ),
        p(
            "/api/v1/registries/{id}/grants",
            Admin,
            post(registries::grant),
        ),
        p(
            "/api/v1/registries/{id}/grants/{project}/delete",
            Admin,
            post(registries::revoke),
        ),
        g(
            "/api/v1/projects/{id}/registries",
            project(Maintainer),
            get(registries::of_project),
        ),
        g("/api/v1/projects/{id}", project(Viewer), get(api::project)),
        g(
            "/api/v1/projects/{id}/runs",
            project(Viewer),
            get(api::runs),
        ),
        p(
            "/api/v1/projects/{id}/runs",
            project(Operator),
            post(api::start_run),
        ),
        // Session only, as every route that is not a runner's. Needs a "read" declaration
        // when user-level API tokens declare theirs per route.
        g("/api/v1/runs", User, get(runs_list::list)),
        g("/api/v1/runs/{id}", run(Viewer), get(api::run)),
        g("/api/v1/runs/{id}/events", run(Viewer), get(api::events)),
        g(
            "/api/v1/runs/{id}/steps/{idx}/log",
            run(Viewer),
            get(api::step_log),
        ),
        p("/api/v1/runs/{id}/cancel", run(Operator), post(api::cancel)),
        p(
            "/api/v1/runs/{id}/rerun",
            run(Operator),
            post(findings::rerun),
        ),
        g(
            "/api/v1/runs/{id}/findings",
            run(Viewer),
            get(findings::of_run),
        ),
        g(
            "/api/v1/projects/{id}/findings",
            project(Viewer),
            get(findings::of_project),
        ),
        p(
            "/api/v1/projects/{id}/findings/{finding}/exception",
            project(Maintainer),
            post(findings::except),
        ),
        p(
            "/api/v1/projects/{id}/findings/{finding}/exception/remove",
            project(Maintainer),
            post(findings::unexcept),
        ),
        p(
            "/api/v1/projects/{id}/findings/{finding}/rating",
            project(Maintainer),
            post(findings::rate),
        ),
        g("/api/v1/runs/{id}/timing", run(Viewer), get(timing::get)),
        g(
            "/api/v1/runs/{id}/steps/{idx}/artifact",
            run(Viewer),
            get(artifacts::download),
        ),
        p(
            "/api/v1/runs/{id}/steps/{idx}/artifact/delete",
            run(Maintainer),
            post(artifacts::delete),
        ),
        g("/api/v1/ai/settings", Admin, get(ai::settings)),
        p("/api/v1/ai/settings", Admin, post(ai::save)),
        p("/api/v1/ai/test", Admin, post(ai::test)),
        // Outside /api/v1: it is its own protocol.
        p("/mcp", Need::Mcp, post(mcp::handle)),
        p(
            "/api/v1/runs/{id}/explain",
            run(Operator),
            post(explain::explain),
        ),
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
        g(
            "/api/v1/jenkins/connections",
            Admin,
            get(jenkins::connections),
        ),
        // A pasted CA certificate can be longer than the usual 64 KiB body.
        p(
            "/api/v1/jenkins/connections",
            Admin,
            post(jenkins::save).layer(DefaultBodyLimit::max(256 * 1024)),
        ),
        p(
            "/api/v1/jenkins/test",
            Admin,
            post(jenkins::test).layer(DefaultBodyLimit::max(256 * 1024)),
        ),
        p(
            "/api/v1/jenkins/connections/{id}/remove",
            Admin,
            post(jenkins::remove),
        ),
        p(
            "/api/v1/jenkins/connections/{id}/scan/cancel",
            Admin,
            post(jenkins::cancel_scan),
        ),
        p(
            "/api/v1/jenkins/connections/{id}/scan",
            Admin,
            post(jenkins::start_scan),
        ),
        g(
            "/api/v1/jenkins/connections/{id}/scan",
            Admin,
            get(jenkins::scan_state),
        ),
        g(
            "/api/v1/jenkins/connections/{id}/jobs",
            Admin,
            get(jenkins::jobs),
        ),
        p(
            "/api/v1/jenkins/connections/{id}/import",
            Admin,
            post(jenkins::import).layer(DefaultBodyLimit::max(256 * 1024)),
        ),
        g(
            "/api/v1/jenkins/connections/{id}/report",
            Admin,
            get(jenkins::report),
        ),
        g("/api/v1/jenkins/jobs/{id}", Admin, get(jenkins::job)),
        p(
            "/api/v1/jenkins/jobs/{id}/draft",
            Admin,
            post(jenkins::save_draft),
        ),
        g("/api/v1/github", Admin, get(github_ui::show)),
        p("/api/v1/github/connect", Admin, post(github_ui::connect)),
        p(
            "/api/v1/github/projects",
            Admin,
            post(github_ui::add_project),
        ),
        g("/api/v1/channels", Admin, get(notify::routes::list)),
        p("/api/v1/channels", Admin, post(notify::routes::add)),
        p("/api/v1/channels/{id}", Admin, post(notify::routes::change)),
        p(
            "/api/v1/channels/{id}/delete",
            Admin,
            post(notify::routes::remove),
        ),
        p(
            "/api/v1/channels/{id}/test",
            Admin,
            post(notify::routes::test),
        ),
        g(
            "/api/v1/projects/{id}/notifications",
            project(Maintainer),
            get(notify::routes::project_get),
        ),
        p(
            "/api/v1/projects/{id}/notifications",
            project(Maintainer),
            post(notify::routes::project_set),
        ),
        g("/api/v1/bitbucket", Admin, get(bitbucket_ui::show)),
        p(
            "/api/v1/bitbucket/connect",
            Admin,
            post(bitbucket_ui::connect),
        ),
        p(
            "/api/v1/bitbucket/projects",
            Admin,
            post(bitbucket_ui::add_project),
        ),
        p(
            "/api/v1/bitbucket/clone-token",
            Admin,
            post(bitbucket_ui::clone_token),
        ),
        p(
            "/api/v1/bitbucket/clone-fallback",
            Admin,
            post(bitbucket_ui::clone_fallback),
        ),
        p(
            "/api/v1/projects/{id}/connect",
            Admin,
            post(connect::connect),
        ),
        p(
            "/api/v1/projects/{id}/disconnect",
            Admin,
            post(hooks::disconnect),
        ),
        // Public, and proven by the signature instead: see `hooks::receive`.
        p(
            "/api/v1/hooks/{key}",
            Public,
            post(hooks::receive).layer(DefaultBodyLimit::max(hooks::MAX_BODY)),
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
            "/api/v1/runner/runs/{id}/steps/{idx}/report",
            Runner,
            post(runner_api::report).layer(DefaultBodyLimit::max(crate::protocol::REPORT_CAP)),
        ),
        p(
            "/api/v1/runner/runs/{id}/steps/{idx}",
            Runner,
            post(runner_api::step),
        ),
        p(
            "/api/v1/runner/runs/{id}/steps/{idx}/artifact",
            Runner,
            post(artifacts::upload),
        ),
        p(
            "/api/v1/runner/runs/{id}/finish",
            Runner,
            post(runner_api::finish),
        ),
    ]
    .into_iter()
    .chain(shipper::routes())
    .collect()
}

fn router(app: App) -> Router {
    routes()
        .into_iter()
        .fold(Router::new(), |router, (verb, path, need, method)| {
            // What an API token may do here: closed unless tokens::declared says otherwise.
            let usage = tokens::declared(&verb, path);
            let gate = middleware::from_fn_with_state((app.clone(), need, usage), auth::authorize);
            router.route(path, method.layer(gate))
        })
        .fallback(web::missing)
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// CSRF check on the way in, security headers on the way out, and the request id and origin
/// that every entry of the audit and event logs written under it carries. It is also where a
/// request meets the limits: a deadline for its body, and room for it among the others.
async fn guard(State(app): State<App>, mut request: Request, next: Next) -> Response {
    use tracing::Instrument;
    let safe = matches!(*request.method(), Method::GET | Method::HEAD);
    // The runner API takes a bearer credential and no cookie, and a webhook a signature, so
    // there is nothing to forge: the forge's servers send no `Origin` of ours.
    let path = request.uri().path().to_owned();
    let outside = path.starts_with("/api/v1/runner/") || path.starts_with("/api/v1/hooks/");
    // So does a request with an API token: a browser never adds `Authorization: Bearer fgt_…`
    // by itself, and a page of another site cannot add it. The gate never reads the session
    // cookie of such a request, so the two kinds cannot be mixed up.
    let token = tokens::bearer(request.headers()).is_some();
    // Who the client is, once, for everything below: the limiter, the audit log, the single
    // sign-on cap. Behind a trusted proxy that is the address it forwarded, not its own; the
    // peer's port stays, as nothing reads the port of a client.
    if let Some(peer) = request
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|c| c.0)
    {
        let client = edge::client_address(peer.ip(), &app.trusted_proxies, request.headers());
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(SocketAddr::new(
                client,
                peer.port(),
            )));
    }
    let info = audit::Req {
        id: audit::new_request_id(),
        address: request
            .extensions()
            .get::<axum::extract::ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip().to_string()),
        user_agent: request
            .headers()
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
    };
    let id = info.id.clone();
    let span = tracing::info_span!("request", request_id = %id);
    let work = async {
        // Liveness and readiness touch nothing and must answer when the rest is busy.
        let probe = path == "/healthz" || path == "/readyz";
        let Ok(_room) = app.limits.in_flight.clone().try_acquire_owned() else {
            if !probe {
                return busy();
            }
            return next.run(request).instrument(span).await;
        };
        // The body arrives at the client's pace, whatever the method. All of it, on every
        // route, has a deadline, a longer one for a runner's upload of files.
        if !request.body().is_end_stream() {
            let upload = path.starts_with("/api/v1/runner/runs/") && path.ends_with("/artifact");
            let within = if upload {
                app.limits.upload
            } else {
                app.limits.body
            };
            // The runner API knows its caller before it reads a byte. Every other route reads
            // the body first (`auth::authorize`), from whoever sends it.
            let runner = path.starts_with("/api/v1/runner/") && path != "/api/v1/runner/register";
            let hold = if runner || probe {
                None
            } else {
                match app.limits.arriving.clone().try_acquire_owned() {
                    Ok(hold) => Some(hold),
                    Err(_) => return busy(),
                }
            };
            request = request.map(|body| edge::bounded(body, within, hold));
        }
        // `/mcp` takes a token and never a cookie, so there is nothing to forge: what it refuses
        // is a browser page of another origin, whatever it holds, as its protocol asks.
        let headers = request.headers();
        let allowed = if path == "/mcp" {
            let browser =
                headers.contains_key(header::ORIGIN) || headers.contains_key("sec-fetch-site");
            !browser || same_origin(&app, headers)
        } else {
            safe || outside || token || same_origin(&app, headers)
        };
        if allowed {
            next.run(request).instrument(span).await
        } else {
            error_response(
                StatusCode::FORBIDDEN,
                "cross_origin",
                "cross-origin request refused",
            )
        }
    };
    let mut response = audit::scoped(info, work).await;
    app.metrics.answered(&path, response.status());
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&id) {
        headers.insert("x-request-id", value);
    }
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
    if app.hsts {
        // A year, for this host only: a subdomain may still be plain http.
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    response
}

/// Over the number of requests served at once: answered at once, not queued, so that a flood
/// costs the server nothing but this.
fn busy() -> Response {
    let mut response = error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "overloaded",
        "The server is busy. Try again in a moment.",
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

fn same_origin(app: &Inner, headers: &HeaderMap) -> bool {
    let get = |name| headers.get(name).and_then(|v| v.to_str().ok());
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

/// Browsers are told to use https only when it is what this instance is reached by: it serves TLS
/// itself, or the URL people open is `https://` (a proxy terminates it). A plain-http trial on
/// loopback must not pin the browser to https for a year.
fn wants_hsts(tls: bool, external_url: Option<&str>) -> bool {
    tls || external_url.is_some_and(|u| u.starts_with("https://"))
}

/// Passwords and runner credentials cross a plain connection in the clear.
fn check_transport(listen: SocketAddr, tls: bool, insecure_http: bool) -> anyhow::Result<()> {
    if !tls && !listen.ip().is_loopback() {
        anyhow::ensure!(
            insecure_http,
            "refusing to serve plain HTTP on {listen}: set --tls-cert and --tls-key, listen on \
             loopback, or, behind a TLS proxy, set --insecure-http (FLOWGRID_INSECURE_HTTP=true)"
        );
        tracing::warn!(%listen, "serving plain HTTP beyond loopback, as configured");
    }
    Ok(())
}

/// A step allowed more than its project may keep would have every large archive refused.
fn check_artifact_limits(max_mb: u32, project_mb: u32) -> anyhow::Result<()> {
    anyhow::ensure!(
        max_mb <= project_mb,
        "--artifact-max-mb ({max_mb}) is more than --artifact-project-mb ({project_mb}), all \
         that one project may keep: lower the first or raise the second"
    );
    Ok(())
}

pub async fn run(options: Options) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    // Before anything is created, and without the value in the error.
    let token = metrics::load_token(options.metrics_token, options.metrics_token_file.as_deref())?;
    let metrics = metrics::Metrics::new(token.as_deref())?;
    // It ends up in a shell script, so a value with anything unusual in it stops the start.
    let external_url = options
        .external_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(install::validate_external_url)
        .transpose()?;
    check_transport(
        options.listen,
        options.tls_cert.is_some(),
        options.insecure_http,
    )?;
    check_artifact_limits(options.artifact_max_mb, options.artifact_project_mb)?;
    let hsts = wants_hsts(options.tls_cert.is_some(), external_url.as_deref());
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(options.data_dir.join("logs"))
        .with_context(|| format!("cannot create {}", options.data_dir.display()))?;
    // Before the database is opened: a missing key must not be made up for a database that has one.
    Key::check_not_lost(&options.data_dir, options.master_key_file.as_deref())?;
    let store = db::Db::open(&options.data_dir).await?;
    jenkins::fail_interrupted(&store).await?;

    let setup_token = if auth::has_users(&store).await? {
        None
    } else {
        let token = auth::random_token("fgsetup")?;
        tracing::info!(setup_token = %token, "no admin yet: open /setup and enter this one-time token");
        Some(auth::hash_token(&token))
    };
    let key = Key::load(&options.data_dir, options.master_key_file.as_deref())?;
    let github = github::Client::new(&options.github_api_url)?;
    let bitbucket = bitbucket::Client::new(&options.bitbucket_api_url)?;
    let app: App = Arc::new(Inner {
        #[cfg(test)]
        db: store.pool().clone(),
        store,
        key,
        github,
        bitbucket,
        clock: Mutex::default(),
        max_step_timeout: options.max_step_timeout,
        install: install::Install::new(options.package_dir),
        poll_now: tokio::sync::Notify::new(),
        poll_cursor: Default::default(),
        manifest_state: Mutex::new(None),
        status_retry: Mutex::default(),
        data_dir: options.data_dir,
        lease_secs: options.lease_secs,
        external_url,
        setup_token: Mutex::new(setup_token),
        hashing: Arc::new(Semaphore::new(HASHING_PERMITS)),
        decoy_hash: OnceCell::new(),
        limiter: Default::default(),
        tokens: tokens::State::new(options.api_rate_limit),
        metrics,
        notify: notify::Notifier::new()?,
        sso: sso::State::new()?,
        force_password_login: options.force_password_login,
        artifacts: artifacts::Store::new(
            options.artifact_max_mb,
            options.artifact_project_mb,
            options.artifact_store_mb,
            options.artifact_days,
        ),
        jenkins_scans: Mutex::default(),
        shipping: Default::default(),
        maskers: Default::default(),
        ai: Default::default(),
        log_lock: tokio::sync::Mutex::new(()),
        trusted_proxies: options.trusted_proxy,
        geoip: geoip::GeoIp::open(options.geoip_db.as_deref()),
        limits: edge::Limits::default(),
        hsts,
    });
    app.metrics.measure(&app);

    // Time the server was down does not count against a lease.
    queue::renew_all(&app).await?;
    let reaper = app.clone();
    tokio::spawn(async move {
        let mut tick = 0u64;
        loop {
            tick += 1;
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Err(error) = queue::expire(&reaper).await {
                tracing::error!(error = format!("{error:#}"), "lease expiry failed");
            }
            if tick.is_multiple_of(10)
                && let Err(error) = queue::note_waiting(&reaper).await
            {
                tracing::warn!(error = format!("{error:#}"), "waiting reasons not kept");
            }
        }
    });

    poll::start(app.clone(), Duration::from_secs(options.poll_secs));
    notify::start(app.clone());
    shipper::start(app.clone());
    artifacts::start(app.clone());
    audit::events::start(app.clone());
    audit::events::emit(
        &app,
        audit::events::Event::new("system.started")
            .target(audit::Subject::new(
                audit::types::TargetKind::System,
                None,
                "Flowgrid",
            ))
            .value(env!("CARGO_PKG_VERSION")),
    )
    .await;

    let service = router(app).into_make_service_with_connect_info::<SocketAddr>();
    let listen = options.listen;
    let serve = async move {
        match (options.tls_cert, options.tls_key) {
            (Some(cert), Some(key)) => {
                let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key)
                    .await
                    .context("cannot load the TLS certificate or key")?;
                tracing::info!(%listen, "serving https");
                let mut server = axum_server::bind_rustls(listen, tls);
                server.http_builder().http1().header_read_timeout(HEADERS);
                server.first_request_timeout(HEADERS).serve(service).await?;
            }
            _ => {
                tracing::info!(%listen, "serving http");
                let mut server = axum_server::bind(listen);
                server.http_builder().http1().header_read_timeout(HEADERS);
                server.first_request_timeout(HEADERS).serve(service).await?;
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
        ("GET", "/health"),
        ("GET", "/projects/{id}/activity"),
        ("GET", "/projects/{id}/activity/{event}"),
        ("GET", "/github"),
        ("GET", "/github/handoff"),
        // The user portal and the admin portal: the page holds no data, the API is the gate.
        ("GET", "/projects"),
        ("GET", "/jobs"),
        ("GET", "/account"),
        ("GET", "/account/{*page}"),
        ("GET", "/help"),
        ("GET", "/help/{*page}"),
        ("GET", "/mgmt"),
        ("GET", "/mgmt/integrations/github"),
        ("GET", "/mgmt/{*page}"),
        ("GET", "/assets/{file}"),
        // The API's own description. It holds no secret and no data of this instance.
        ("GET", "/api/v1/openapi.json"),
        // Liveness and readiness: a fixed word, or the name of the check that fails.
        ("GET", "/healthz"),
        ("GET", "/readyz"),
        // Authenticated by the signature of the forge, which only the project's own hook has.
        ("POST", "/api/v1/hooks/{key}"),
        // Single sign-on: the person has no session yet. What makes these safe is in sso.rs.
        ("GET", "/api/auth/oidc/{id}/start"),
        ("GET", "/api/auth/oidc/{id}/callback"),
        // Packages, checksums and the install script: files, not data, and no secret in them.
        ("GET", "/install/manifest.json"),
        ("GET", "/install/SHA256SUMS"),
        ("GET", "/install/packages/{file}"),
        ("GET", "/install/runner.sh"),
        // Says only whether this request is logged in and whether an admin exists.
        ("GET", "/api/v1/session"),
        ("POST", "/api/v1/login"),
        ("POST", "/api/v1/setup"),
        ("POST", "/api/v1/runner/register"),
    ];

    /// Every log line of every test of this binary, kept in memory.
    #[derive(Clone, Default)]
    pub struct Logs(pub Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Logs {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
        type Writer = Logs;

        fn make_writer(&'a self) -> Logs {
            self.clone()
        }
    }

    /// One subscriber for the process, for the tests that look for secrets in the log: a scoped
    /// one would miss the events of callsites that another thread registered first.
    pub fn captured_logs() -> Logs {
        static LOGS: std::sync::OnceLock<Logs> = std::sync::OnceLock::new();
        LOGS.get_or_init(|| {
            let logs = Logs::default();
            let _ = tracing::subscriber::set_global_default(
                tracing_subscriber::fmt()
                    .json()
                    .with_max_level(tracing::Level::TRACE)
                    .with_writer(logs.clone())
                    .finish(),
            );
            logs
        })
        .clone()
    }

    pub async fn test_app() -> anyhow::Result<(App, PathBuf)> {
        test_app_at(github::API).await
    }

    pub async fn test_app_at(api: &str) -> anyhow::Result<(App, PathBuf)> {
        test_app_with(api, bitbucket::API).await
    }

    pub async fn test_app_with(api: &str, bitbucket_api: &str) -> anyhow::Result<(App, PathBuf)> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-data")
            .join(auth::random_token("d")?);
        std::fs::create_dir_all(dir.join("logs"))?;
        Ok((test_app_in_with(&dir, api, bitbucket_api).await?, dir))
    }

    /// The server over the data in `dir`: a second one is a restart.
    pub async fn test_app_in(dir: &std::path::Path, api: &str) -> anyhow::Result<App> {
        test_app_in_with(dir, api, bitbucket::API).await
    }

    pub async fn test_app_in_with(
        dir: &std::path::Path,
        api: &str,
        bitbucket_api: &str,
    ) -> anyhow::Result<App> {
        let store = db::Db::open(dir).await?;
        Ok(Arc::new(Inner {
            db: store.pool().clone(),
            store,
            data_dir: dir.to_path_buf(),
            lease_secs: 60,
            external_url: Some("https://ci.example".into()),
            key: Key::load(dir, None)?,
            github: github::Client::new(api)?,
            bitbucket: bitbucket::Client::new(bitbucket_api)?,
            clock: Mutex::default(),
            max_step_timeout: 3600,
            // A listing that is never old, so that a test sees the files it has just put there.
            install: install::Install::tuned(
                dir.join("packages"),
                Duration::ZERO,
                Duration::from_secs(600),
            ),
            poll_now: tokio::sync::Notify::new(),
            poll_cursor: Default::default(),
            manifest_state: Mutex::new(None),
            status_retry: Mutex::default(),
            setup_token: Mutex::new(Some(auth::hash_token("t"))),
            hashing: Arc::new(Semaphore::new(HASHING_PERMITS)),
            decoy_hash: OnceCell::new(),
            limiter: Default::default(),
            tokens: Default::default(),
            metrics: metrics::Metrics::new(None)?,
            notify: notify::Notifier::new()?,
            sso: sso::State::new()?,
            force_password_login: false,
            artifacts: Default::default(),
            jenkins_scans: Mutex::default(),
            shipping: Default::default(),
            maskers: Default::default(),
            ai: Default::default(),
            log_lock: tokio::sync::Mutex::new(()),
            trusted_proxies: Vec::new(),
            geoip: Default::default(),
            limits: edge::Limits::default(),
            hsts: false,
        }))
    }

    async fn status(app: &App, request: Request) -> anyhow::Result<StatusCode> {
        Ok(router(app.clone()).oneshot(request).await?.status())
    }

    #[tokio::test]
    async fn every_non_public_route_refuses_anonymous_requests() -> anyhow::Result<()> {
        let (mut app, dir) = test_app().await?;
        // `/metrics` is 404 while it is off, which is a refusal of its own kind.
        Arc::get_mut(&mut app).context("shared")?.metrics =
            metrics::Metrics::new(Some(&"t".repeat(32)))?;
        for (method, path, _, _) in routes() {
            if PUBLIC.contains(&(method.as_str(), path)) {
                continue;
            }
            let uri = path
                .replace("{id}", "1")
                .replace("{idx}", "1")
                .replace("{event}", "1")
                + "?offset=0";
            // With the right origin, so that a 403 here is not the CSRF check hiding a gap.
            for credential in ["", "Bearer fgr_wrong"] {
                let request = Request::builder()
                    .method(method.clone())
                    .uri(&uri)
                    .header("origin", "https://ci.example")
                    .header("authorization", credential)
                    .header("cookie", "flowgrid_session=wrong")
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
                .body(Body::from(r#"{"email":"a","password":"b"}"#))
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
            // The runner API and the webhook route are outside this check, and have their own.
            if method == Method::GET
                || path.starts_with("/api/v1/runner/")
                || path.starts_with("/api/v1/hooks/")
            {
                continue;
            }
            let request = Request::builder()
                .method(method)
                .uri(path.replace("{id}", "1").replace("{event}", "1"))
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

    #[tokio::test]
    async fn an_unknown_address_gets_the_app_or_the_apis_error() -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        for (uri, kind) in [
            ("/no/such/page", "text/html"),
            ("/api/v1/nothing", "application/json"),
        ] {
            let response = router(app.clone()).oneshot(page(uri, "")?).await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
            let sent = response.headers()[header::CONTENT_TYPE].to_str()?;
            assert!(sent.starts_with(kind), "{uri}: {sent}");
        }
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

    #[test]
    fn a_step_may_not_keep_more_than_its_project_may() {
        assert!(check_artifact_limits(100, 2048).is_ok());
        assert!(check_artifact_limits(2048, 2048).is_ok());
        assert!(check_artifact_limits(2049, 2048).is_err());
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
        const USER: &str = r#"{"email":"admin@example.com","password":"correct horse battery"}"#;
        const SETUP: &str =
            r#"{"token":"t","email":"admin@example.com","password":"correct horse battery"}"#;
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
        fixtures::project_with_id(&app.db, 1, "p", "https://h/r", "", "").await?;
        sqlx::query(
            "INSERT INTO runs (id, project_id, state, created_at) VALUES (1, 1, 'queued', 0)",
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
