//! Registration, the claim loop, lease renewal, drain.

pub(crate) mod archive;
mod clone;
mod docker;
mod keep;
mod native;

use crate::net::is_loopback;
use crate::protocol::{self, Heartbeat, HeartbeatReply, Job, Register, Registered};
use anyhow::{Context, bail};
use reqwest::{Certificate, Client, StatusCode};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinSet;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Register this host with a server
    Register(RegisterOptions),
    /// Take and run jobs
    Run(RunOptions),
}

#[derive(clap::Args)]
pub struct RegisterOptions {
    /// Server URL. `https`, except on the loopback address
    #[arg(long)]
    server: String,
    /// Single-use registration token from the Runners page
    #[arg(long, env = "FLOWGRID_TOKEN", hide_env_values = true)]
    token: String,
    /// Shown in the UI. Defaults to the host name
    #[arg(long)]
    name: Option<String>,
    /// Comma-separated labels that runs can ask for
    #[arg(long, value_delimiter = ',')]
    labels: Vec<String>,
    /// Runs at once
    #[arg(long, default_value_t = 1)]
    capacity: u32,
    /// Extra certificate authority for the server, PEM
    #[arg(long)]
    ca_file: Option<PathBuf>,
    #[arg(
        long,
        env = "FLOWGRID_RUNNER_DIR",
        default_value = "/var/lib/flowgrid-runner"
    )]
    data_dir: PathBuf,
}

#[derive(clap::Args)]
pub struct RunOptions {
    #[arg(
        long,
        env = "FLOWGRID_RUNNER_DIR",
        default_value = "/var/lib/flowgrid-runner"
    )]
    data_dir: PathBuf,
    /// Seconds a cancelled step gets between the stop signal and being killed
    #[arg(long, default_value_t = 10)]
    stop_grace: u32,
    /// Longest a single step may take, in seconds
    #[arg(long, default_value_t = 3600)]
    step_timeout: u64,
    /// Memory limit of a step container, in MiB
    #[arg(long, default_value_t = 2048)]
    memory_mb: u32,
    /// CPU limit of a step container
    #[arg(long, default_value_t = 2)]
    cpus: u32,
    /// Let steps use an image this host already has without pulling it. Any pipeline that
    /// can name such an image can then run it
    #[arg(long, env = "FLOWGRID_ALLOW_LOCAL_IMAGES")]
    allow_local_images: bool,
    /// OCI runtime for step and clone containers, as the daemon registers it, such as
    /// `runsc` (gVisor) or `kata-runtime`. The runner does not start without it
    #[arg(long, env = "FLOWGRID_RUNTIME")]
    runtime: Option<String>,
    /// IPv4 range that the network of each run is cut from, a /28 each, such as
    /// `10.250.200.0/24`. For a host whose Docker address pools are used up. It must not
    /// overlap anything the host reaches. Without it, Docker picks the addresses
    #[arg(long, env = "FLOWGRID_RUN_SUBNETS")]
    run_subnets: Option<String>,
}

/// What registration leaves on disk, mode 0600.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: String,
    ca_file: Option<PathBuf>,
    capacity: u32,
    id: i64,
    credential: String,
}

fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("runner.json")
}

pub async fn run(command: Command) -> anyhow::Result<()> {
    match command {
        Command::Register(options) => register(options).await,
        Command::Run(options) => serve(options).await,
    }
}

/// A credential must not cross a network in the clear.
fn check_server(url: &str) -> anyhow::Result<()> {
    let parsed = reqwest::Url::parse(url).context("--server is not a URL")?;
    if parsed.scheme() == "https" || (parsed.scheme() == "http" && is_loopback(&parsed)) {
        Ok(())
    } else {
        bail!("--server must use https (http is accepted only for the loopback address)")
    }
}

/// Honours `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY`, except for a server on loopback:
/// a proxy would receive the tokens, and could not reach it anyway.
fn client(server: &str, ca_file: Option<&Path>) -> anyhow::Result<Client> {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(protocol::VERSION_HEADER, protocol::VERSION.into());
    headers.insert(
        protocol::FEATURES_HEADER,
        reqwest::header::HeaderValue::from_static(protocol::ARTIFACTS),
    );
    let mut builder = Client::builder()
        .default_headers(headers)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30));
    if is_loopback(&reqwest::Url::parse(server)?) {
        builder = builder.no_proxy();
    }
    if let Some(path) = ca_file {
        let pem = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        builder = builder.tls_certs_merge(Certificate::from_pem_bundle(&pem)?);
    }
    Ok(builder.build()?)
}

async fn register(options: RegisterOptions) -> anyhow::Result<()> {
    check_server(&options.server)?;
    let path = config_path(&options.data_dir);
    if path.exists() {
        bail!(
            "{} exists: this directory is already registered",
            path.display()
        );
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&options.data_dir)?;
    // Absolute, because the service starts in another directory.
    let ca_file = options.ca_file.map(std::path::absolute).transpose()?;
    let server = options.server.trim_end_matches('/').to_owned();
    let name = options.name.unwrap_or_else(|| {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map_or_else(|_| "runner".into(), |s| s.trim().to_owned())
    });
    // Created before the token is spent, so that a disk error does not waste it.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    let registered = async {
        let response = client(&server, ca_file.as_deref())?
            .post(format!("{server}/api/v1/runner/register"))
            .json(&Register {
                token: options.token,
                name,
                labels: options.labels,
                capacity: options.capacity,
            })
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            bail!(
                "registration refused ({status}): {}",
                response.text().await?
            );
        }
        anyhow::Ok(response.json::<Registered>().await?)
    }
    .await;
    let registered = match registered {
        Ok(registered) => registered,
        Err(error) => {
            std::fs::remove_file(&path)?;
            return Err(error);
        }
    };
    let config = Config {
        server,
        ca_file,
        capacity: options.capacity,
        id: registered.id,
        credential: registered.credential,
    };
    file.write_all(&serde_json::to_vec_pretty(&config)?)?;
    println!("registered as runner {}: {}", config.id, path.display());
    Ok(())
}

/// Why a request to the server will never succeed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refused {
    /// The run is no longer ours.
    Run,
    /// The runner is revoked or outdated.
    Runner,
}

/// The message of the server's own error body, if the reply has one.
async fn said(response: reqwest::Response) -> Option<String> {
    let body = response.json::<serde_json::Value>().await.ok()?;
    body["error"]["code"].as_str()?;
    body["error"]["message"].as_str().map(str::to_owned)
}

/// Whether the same request may be taken later. What stands in front of the server answers in
/// its name, such as with a proxy's 404 while the server restarts, or its rate limit. So a 401,
/// 404, 409 or 426 counts only with the server's own error body (`ours`).
fn may_pass(status: StatusCode, ours: bool) -> bool {
    match status {
        StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS => true,
        StatusCode::UNAUTHORIZED
        | StatusCode::NOT_FOUND
        | StatusCode::CONFLICT
        | StatusCode::UPGRADE_REQUIRED => !ours,
        status => !status.is_client_error(),
    }
}

pub struct Server {
    client: Client,
    base: String,
    credential: String,
}

impl Server {
    pub fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/api/v1/runner/{path}", self.base))
            .bearer_auth(&self.credential)
    }

    /// One attempt. `Ok(None)` means try again later.
    pub async fn send(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<Option<reqwest::Response>, Refused> {
        match request.send().await {
            Ok(r) if r.status().is_success() => Ok(Some(r)),
            Ok(r) => {
                let status = r.status();
                if may_pass(status, said(r).await.is_some()) {
                    tracing::warn!(%status, "the request did not go through, will retry");
                    return Ok(None);
                }
                match status {
                    StatusCode::UNAUTHORIZED => Err(Refused::Runner),
                    StatusCode::UPGRADE_REQUIRED => {
                        tracing::error!(
                            "the server refuses this protocol version: upgrade the server first, then the runner"
                        );
                        Err(Refused::Runner)
                    }
                    StatusCode::NOT_FOUND | StatusCode::CONFLICT => Err(Refused::Run),
                    status => {
                        tracing::error!(%status, "the server rejects this request");
                        Err(Refused::Run)
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "cannot reach the server, will retry");
                Ok(None)
            }
        }
    }
}

/// Runs in progress, each with the switch that stops it.
type Active = Arc<Mutex<HashMap<i64, watch::Sender<bool>>>>;

fn stop(active: &Active, run: Option<i64>) {
    if let Ok(active) = active.lock() {
        for (id, switch) in active.iter() {
            if run.is_none_or(|r| r == *id) {
                switch.send_replace(true);
            }
        }
    }
}

async fn heartbeat(server: Arc<Server>, active: Active, revoked: watch::Sender<bool>) {
    let mut interval = Duration::from_secs(1);
    loop {
        tokio::time::sleep(interval).await;
        let runs = active
            .lock()
            .map(|a| a.keys().copied().collect())
            .unwrap_or_default();
        let request = server.post("heartbeat").json(&Heartbeat { runs });
        match server.send(request).await {
            Ok(Some(response)) => {
                if let Ok(reply) = response.json::<HeartbeatReply>().await {
                    for id in reply.cancel {
                        stop(&active, Some(id));
                    }
                    // Often enough to renew a lease and to hear a cancel soon.
                    interval = Duration::from_secs((reply.lease_secs / 3).clamp(1, 2));
                }
            }
            // One refused heartbeat says nothing about the runs: the next is sent as usual.
            Ok(None) | Err(Refused::Run) => {}
            Err(Refused::Runner) => {
                stop(&active, None);
                revoked.send_replace(true);
                return;
            }
        }
    }
}

async fn serve(options: RunOptions) -> anyhow::Result<()> {
    let path = config_path(&options.data_dir);
    let config: Config =
        serde_json::from_slice(&std::fs::read(&path).with_context(|| {
            format!("cannot read {}: register this runner first", path.display())
        })?)?;
    check_server(&config.server)?;
    // A second process would remove the first one's containers as leftovers.
    let lock = std::fs::File::open(&path)?;
    lock.try_lock()
        .context("this runner directory is already in use")?;
    let server = Arc::new(Server {
        client: client(&config.server, config.ca_file.as_deref())?,
        base: config.server,
        credential: config.credential,
    });
    let executor = Arc::new(docker::Executor::connect(config.id, &options).await?);
    // Whatever a previous instance of this runner left behind.
    executor.remove_leftovers(None).await?;

    let active: Active = Arc::default();
    let (revoked_tx, mut revoked) = watch::channel(false);
    let heartbeat = tokio::spawn(heartbeat(server.clone(), active.clone(), revoked_tx));

    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let (drain_tx, mut drain) = watch::channel(false);
    let signals = tokio::spawn({
        let active = active.clone();
        async move {
            loop {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = int.recv() => {}
                }
                if drain_tx.send_replace(true) {
                    tracing::warn!("second signal: cancelling runs");
                    stop(&active, None);
                } else {
                    tracing::info!("draining: no new runs, finishing the current ones");
                }
            }
        }
    });

    tracing::info!(runner_id = config.id, "waiting for runs");
    let mut jobs = JoinSet::new();
    while !*drain.borrow() && !*revoked.borrow() {
        while jobs.try_join_next().is_some() {}
        if jobs.len() >= config.capacity as usize {
            tokio::select! {
                _ = jobs.join_next() => {}
                _ = drain.changed() => {}
                _ = revoked.changed() => {}
            }
            continue;
        }
        // Not raced against the drain signal: a claim already answered must not be dropped.
        let job = match server.send(server.post("claim")).await {
            Ok(Some(r)) if r.status() == StatusCode::OK => r.json::<Job>().await.ok(),
            Ok(Some(_)) => None,
            Ok(None) | Err(Refused::Run) => {
                tokio::time::sleep(Duration::from_secs(1)).await;
                None
            }
            Err(Refused::Runner) => break,
        };
        let Some(job) = job else { continue };
        let (switch, cancel) = watch::channel(false);
        let id = job.run_id;
        if let Ok(mut active) = active.lock() {
            active.insert(id, switch);
        }
        let (server, executor, active) = (server.clone(), executor.clone(), active.clone());
        jobs.spawn(async move {
            executor.execute(&server, job, cancel).await;
            if let Ok(mut active) = active.lock() {
                active.remove(&id);
            }
        });
    }
    let refused = !*drain.borrow();
    if refused {
        stop(&active, None);
    }
    while jobs.join_next().await.is_some() {}
    heartbeat.abort();
    signals.abort();
    if refused {
        bail!("the server refused this runner: it was revoked, or its version is unsupported");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Refused, Server, keep};
    use axum::extract::Request;
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Response};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A server that answers `…/<status>/ours` as Flowgrid refuses, and `…/<status>/proxy` as
    /// something in front of it does. `…/<status>/once/…` does so once, then takes the request.
    async fn stand_in() -> anyhow::Result<Server> {
        let answered = Arc::new(AtomicBool::new(false));
        let app = axum::Router::new().fallback(move |request: Request| {
            let answered = answered.clone();
            async move {
                let path = request.uri().path().to_owned();
                if path.contains("/once/") && answered.swap(true, Ordering::SeqCst) {
                    return Response::default();
                }
                let status = path
                    .split('/')
                    .find_map(|part| part.parse().ok())
                    .and_then(|code| StatusCode::from_u16(code).ok())
                    .unwrap_or(StatusCode::OK);
                if path.contains("/ours") {
                    crate::server::error_response(status, "code", "why")
                } else {
                    (status, "404 page not found").into_response()
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(Server {
            client: super::client(&base, None)?,
            base,
            credential: String::new(),
        })
    }

    #[tokio::test]
    async fn a_reply_that_is_not_the_server_s_own_ends_nothing() -> anyhow::Result<()> {
        let server = stand_in().await?;
        let cases = [
            ("401/proxy", None),
            ("404/proxy", None),
            ("409/proxy", None),
            ("426/proxy", None),
            ("408/proxy", None),
            ("408/ours", None),
            ("429/proxy", None),
            ("429/ours", None),
            ("502/proxy", None),
            ("500/ours", None),
            ("401/ours", Some(Refused::Runner)),
            ("426/ours", Some(Refused::Runner)),
            ("404/ours", Some(Refused::Run)),
            ("409/ours", Some(Refused::Run)),
            ("413/proxy", Some(Refused::Run)),
            ("400/ours", Some(Refused::Run)),
        ];
        for (path, refused) in cases {
            let sent = server.send(server.post(path)).await;
            assert_eq!(sent.map(|reply| reply.is_some()).err(), refused, "{path}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn an_upload_follows_the_same_rules() -> anyhow::Result<()> {
        // Any file will do.
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let size = std::fs::metadata(&file)?.len();
        // Turned away once by something in front of the server, then taken.
        for path in ["429/once/proxy", "404/once/proxy"] {
            let server = stand_in().await?;
            let sent = keep::upload(&server, path, &file, size, "0").await?;
            assert!(matches!(sent, keep::Sent::Kept), "{path}");
        }
        let server = stand_in().await?;
        let sent = keep::upload(&server, "404/ours", &file, size, "0").await?;
        assert!(matches!(sent, keep::Sent::Not(why) if why == "why"));
        let sent = keep::upload(&server, "409/ours", &file, size, "0").await?;
        assert!(matches!(sent, keep::Sent::Gone));
        let sent = keep::upload(&server, "507/ours", &file, size, "0").await?;
        assert!(matches!(sent, keep::Sent::Full(_)));
        Ok(())
    }

    #[test]
    fn credentials_never_go_over_plain_http() {
        assert!(super::check_server("https://ci.example").is_ok());
        assert!(super::check_server("http://127.0.0.1:8080").is_ok());
        assert!(super::check_server("http://ci.example").is_err());
        assert!(super::check_server("http://127.0.0.1.evil.example").is_err());
    }
}
