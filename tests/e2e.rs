//! The server and runner binaries against the real container runtime.
//!
//! Needs Docker and outbound access (it clones a small public repository). Every container,
//! network and volume it causes is named `flowgrid-…`, and it removes only its own.

mod fake_github;

use anyhow::{Context, bail, ensure};
use base64::prelude::*;
use reqwest::{Certificate, Client, StatusCode, redirect};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Semaphore, SemaphorePermit};

const BIN: &str = env!("CARGO_BIN_EXE_flowgrid");
const REPO: &str = "https://github.com/octocat/Hello-World";
const ALPINE: &str =
    "alpine@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f";
/// v1.29.4-alpine of the maintained fork, github.com/osscontainertools/kaniko.
const KANIKO: &str =
    "martizih/kaniko@sha256:d6eb259037d7759bb0474637b5803617f3484dc417926862d5c28c89c980bf9c";
const PASSWORD: &str = "correct horse battery";

/// Each run takes a network, and the daemon's address pool is not large.
static SLOTS: Semaphore = Semaphore::const_new(3);

struct Process {
    child: Child,
    output: Arc<Mutex<String>>,
}

impl Process {
    fn start(args: &[&str], env: &[(&str, &str)]) -> anyhow::Result<Self> {
        let mut command = Command::new(BIN);
        command
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command.spawn()?;
        let output = Arc::new(Mutex::new(String::new()));
        let out: Box<dyn std::io::Read + Send> = Box::new(child.stdout.take().context("stdout")?);
        let err: Box<dyn std::io::Read + Send> = Box::new(child.stderr.take().context("stderr")?);
        for pipe in [out, err] {
            let output = output.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    if let Ok(mut all) = output.lock() {
                        all.push_str(&line);
                        all.push('\n');
                    }
                }
            });
        }
        Ok(Self { child, output })
    }

    fn output(&self) -> String {
        self.output.lock().map(|o| o.clone()).unwrap_or_default()
    }

    fn signal(&self, signal: &str) -> anyhow::Result<()> {
        let status = Command::new("kill")
            .args([signal, &self.child.id().to_string()])
            .status()?;
        ensure!(status.success(), "kill failed");
        Ok(())
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

fn docker(args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("docker").args(args).output()?;
    ensure!(
        out.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// Containers, networks and volumes carrying this runner's label.
fn resources(owner: &str) -> anyhow::Result<Vec<(&'static str, String)>> {
    let filter = format!("label=flowgrid.runner={owner}");
    let mut found = Vec::new();
    for (kind, args) in [
        ("container", ["ps", "-aq"]),
        ("network", ["network", "ls"]),
        ("volume", ["volume", "ls"]),
    ] {
        let mut args = args.to_vec();
        args.extend(["--filter", &filter]);
        if kind != "container" {
            args.push("-q");
        }
        for id in docker(&args)?.lines() {
            found.push((kind, id.to_owned()));
        }
    }
    Ok(found)
}

/// The label value the runner derives from its ID and data directory.
fn owner_of(dir: &Path) -> anyhow::Result<String> {
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("runner.json"))?)?;
    let digest = aws_lc_rs::digest::digest(
        &aws_lc_rs::digest::SHA256,
        std::fs::canonicalize(dir)?.as_os_str().as_encoded_bytes(),
    );
    let suffix: String = digest.as_ref()[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(format!("{}-{suffix}", config["id"]))
}

struct Harness {
    dir: PathBuf,
    url: String,
    port: u16,
    server: Process,
    server_args: Vec<String>,
    http: Client,
    cookie: String,
    owners: Vec<String>,
    /// Images the test built.
    images: Vec<String>,
    _slot: SemaphorePermit<'static>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        // Only what this test's own runners created.
        for owner in &self.owners {
            let caches = docker(&[
                "volume",
                "ls",
                "-q",
                "--filter",
                &format!("label=flowgrid.cache={owner}"),
            ]);
            let found = resources(owner).unwrap_or_default();
            let caches = caches
                .unwrap_or_default()
                .lines()
                .map(|v| ("volume", v.to_owned()))
                .collect::<Vec<_>>();
            for (kind, id) in found.into_iter().chain(caches) {
                let _ = match kind {
                    "container" => docker(&["rm", "-fv", &id]),
                    kind => docker(&[kind, "rm", &id]),
                };
            }
        }
        for image in &self.images {
            let _ = docker(&["rmi", image]);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn free_port() -> anyhow::Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port())
}

async fn until<T>(
    what: &str,
    seconds: u64,
    mut check: impl AsyncFnMut() -> anyhow::Result<Option<T>>,
) -> anyhow::Result<T> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(value) = check().await? {
            return Ok(value);
        }
        if Instant::now() > deadline {
            bail!("timed out waiting for {what}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The text between `before` and the next `after`.
fn between<'a>(text: &'a str, before: &str, after: &str) -> Option<&'a str> {
    text.split_once(before)?.1.split_once(after).map(|x| x.0)
}

impl Harness {
    async fn start() -> anyhow::Result<Self> {
        Self::start_with("127.0.0.1", &[], None).await
    }

    /// `tls` is the CA, certificate and key in PEM.
    async fn start_with(
        host: &str,
        extra: &[&str],
        tls: Option<(String, String, String)>,
    ) -> anyhow::Result<Self> {
        let slot = SLOTS.acquire().await?;
        let port = free_port()?;
        let dir = std::env::temp_dir().join(format!("flowgrid-e2e-{}-{port}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let mut args: Vec<String> = [
            "server",
            "--data-dir",
            &dir.join("server").display().to_string(),
            "--listen",
            &format!("{host}:{port}"),
            "--lease-secs",
            "6",
        ]
        .map(String::from)
        .to_vec();
        args.extend(extra.iter().map(|s| (*s).to_owned()));
        let mut client = Client::builder()
            .redirect(redirect::Policy::none())
            .no_proxy();
        let scheme = if let Some((ca, cert, key)) = tls {
            for (name, pem) in [("ca.pem", &ca), ("cert.pem", &cert), ("key.pem", &key)] {
                std::fs::write(dir.join(name), pem)?;
            }
            for (flag, name) in [("--tls-cert", "cert.pem"), ("--tls-key", "key.pem")] {
                args.extend([flag.to_owned(), dir.join(name).display().to_string()]);
            }
            client = client.tls_certs_only([Certificate::from_pem(ca.as_bytes())?]);
            "https"
        } else {
            "http"
        };
        let url = format!("{scheme}://{host}:{port}");
        for arg in &mut args {
            *arg = arg.replace("{url}", &url);
        }
        let server = Process::start(&args.iter().map(String::as_str).collect::<Vec<_>>(), &[])?;
        let mut harness = Self {
            dir,
            url,
            port,
            server,
            server_args: args,
            http: client.build()?,
            cookie: String::new(),
            owners: Vec::new(),
            images: Vec::new(),
            _slot: slot,
        };
        harness.wait_for_server().await?;

        let token = until("the setup token", 10, async || {
            Ok(between(&harness.server.output(), "\"setup_token\":\"", "\"").map(str::to_owned))
        })
        .await?;
        let mut account =
            json!({"token": "nope", "email": "admin@example.com", "password": PASSWORD});
        ensure!(harness.post("/api/v1/setup", &account).await?.0 == StatusCode::FORBIDDEN);
        account["token"] = token.into();
        ensure!(harness.post("/api/v1/setup", &account).await?.0 == StatusCode::NO_CONTENT);
        // The token works once.
        ensure!(harness.post("/api/v1/setup", &account).await?.0 == StatusCode::FORBIDDEN);

        let response = harness
            .http
            .post(format!("{}/api/v1/login", harness.url))
            .header("origin", &harness.url)
            .json(&json!({"email": "admin@example.com", "password": PASSWORD}))
            .send()
            .await?;
        ensure!(response.status() == StatusCode::NO_CONTENT, "login failed");
        let set = response.headers()["set-cookie"].to_str()?;
        for flag in ["HttpOnly", "Secure", "SameSite=Lax"] {
            ensure!(set.contains(flag), "cookie without {flag}");
        }
        harness.cookie = set.split(';').next().context("cookie")?.to_owned();
        Ok(harness)
    }

    async fn wait_for_server(&self) -> anyhow::Result<()> {
        until("the server", 20, async || {
            Ok(self
                .http
                .get(format!("{}/api/v1/session", self.url))
                .send()
                .await
                .ok()
                .map(drop))
        })
        .await
    }

    async fn restart_server(&mut self) -> anyhow::Result<()> {
        self.server.kill();
        tokio::time::sleep(Duration::from_secs(8)).await;
        let args: Vec<&str> = self.server_args.iter().map(String::as_str).collect();
        self.server = Process::start(&args, &[])?;
        self.wait_for_server().await
    }

    async fn get(&self, path: &str) -> anyhow::Result<String> {
        let response = self
            .http
            .get(format!("{}{path}", self.url))
            .header("cookie", &self.cookie)
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "GET {path}: {}",
            response.status()
        );
        Ok(response.text().await?)
    }

    async fn json(&self, path: &str) -> anyhow::Result<Value> {
        Ok(serde_json::from_str(&self.get(path).await?)?)
    }

    /// Returns the status and the body.
    async fn post(&self, path: &str, body: &Value) -> anyhow::Result<(StatusCode, Value)> {
        let response = self
            .http
            .post(format!("{}{path}", self.url))
            .header("origin", &self.url)
            .header("cookie", &self.cookie)
            .json(body)
            .send()
            .await?;
        let status = response.status();
        let text = response.text().await?;
        Ok((status, serde_json::from_str(&text).unwrap_or(text.into())))
    }

    async fn registration_token(&self) -> anyhow::Result<String> {
        let (_, answer) = self.post("/api/v1/runners/token", &json!({})).await?;
        Ok(answer["token"].as_str().context("no token")?.to_owned())
    }

    fn runner_dir(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    async fn register(&mut self, name: &str, extra: &[&str]) -> anyhow::Result<()> {
        let token = self.registration_token().await?;
        let dir = self.runner_dir(name).display().to_string();
        let out = Command::new(BIN)
            .args([
                "runner", "register", "--server", &self.url, "--token", &token,
            ])
            .args(["--name", name, "--data-dir", &dir])
            .args(extra)
            .output()?;
        ensure!(
            out.status.success(),
            "register: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        self.owners.push(owner_of(&self.runner_dir(name))?);
        Ok(())
    }

    /// May use images this host has, as tests that build their own need to.
    fn start_runner(&self, name: &str) -> anyhow::Result<Process> {
        self.start_runner_with(name, &["--allow-local-images"])
    }

    fn start_runner_with(&self, name: &str, extra: &[&str]) -> anyhow::Result<Process> {
        let dir = self.runner_dir(name).display().to_string();
        let args = ["runner", "run", "--data-dir", &dir, "--stop-grace", "2"];
        Process::start(&[&args[..], extra].concat(), &[])
    }

    /// Returns the project's API path.
    async fn project(
        &self,
        image: &str,
        step1: &str,
        step2: &str,
        labels: &str,
    ) -> anyhow::Result<String> {
        let form = json!({
            "name": "p",
            "repo_url": REPO,
            "pipeline": two_steps(image, step1, step2),
            "labels": labels,
        });
        let (status, answer) = self.post("/api/v1/projects", &form).await?;
        ensure!(status == StatusCode::OK, "add project: {status} {answer}");
        Ok(format!("/api/v1/projects/{}", answer["id"]))
    }

    /// Starts a run and returns its API path.
    async fn run(&self, project: &str) -> anyhow::Result<String> {
        let (status, answer) = self.post(&format!("{project}/runs"), &json!({})).await?;
        ensure!(status == StatusCode::OK, "run: {status} {answer}");
        Ok(format!("/api/v1/runs/{}", answer["id"]))
    }

    async fn state(&self, run: &str) -> anyhow::Result<String> {
        let run = self.json(run).await?;
        Ok(run["state"].as_str().context("no state")?.to_owned())
    }

    /// Waits for the run to reach `state` and returns it.
    async fn wait_state(&self, run: &str, state: &str, seconds: u64) -> anyhow::Result<Value> {
        let result = until(&format!("{run} to be {state}"), seconds, async || {
            let now = self.state(run).await?;
            if now == state {
                return Ok(Some(()));
            }
            ensure!(
                now == "queued" || now == "running",
                "{run} ended as {now}, not {state}:\n{}",
                self.get(run).await?
            );
            Ok(None)
        })
        .await;
        match result {
            Ok(()) => self.json(run).await,
            Err(error) => Err(error.context(self.get(run).await?)),
        }
    }

    async fn wait_log(&self, run: &str, text: &str) -> anyhow::Result<()> {
        until(&format!("{text} in {run}"), 120, async || {
            Ok(logs(&self.json(run).await?).contains(text).then_some(()))
        })
        .await
    }

    async fn note(&self, run: &str) -> anyhow::Result<String> {
        let run = self.json(run).await?;
        Ok(run["note"].as_str().context("no note")?.to_owned())
    }

    async fn runner_status(&self) -> anyhow::Result<String> {
        let runners = self.json("/api/v1/runners").await?;
        Ok(runners[0]["status"].as_str().unwrap_or_default().to_owned())
    }
}

/// All log text of a run.
fn logs(run: &Value) -> String {
    let steps = run["steps"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    steps.iter().filter_map(|s| s["log"].as_str()).collect()
}

/// `name: state (exit code)` of every step.
fn steps(run: &Value) -> Vec<String> {
    let steps = run["steps"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    steps
        .iter()
        .map(|s| {
            let (name, state) = (&s["name"], &s["state"]);
            let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
            match s["exit_code"].as_i64() {
                Some(code) => format!("{}: {} (exit {code})", text(name), text(state)),
                None => format!("{}: {}", text(name), text(state)),
            }
        })
        .collect()
}

#[tokio::test]
async fn pipeline_passes_fails_streams_and_is_hardened() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    // A step image that runs as an ordinary user.
    let image = format!("flowgrid-e2e-nonroot:{}", std::process::id());
    let context = h.dir.join("image");
    std::fs::create_dir_all(&context)?;
    std::fs::write(
        context.join("Dockerfile"),
        format!("FROM {ALPINE}\nUSER 1000:1000\n"),
    )?;
    docker(&["build", "-q", "-t", &image, &context.display().to_string()])?;

    h.images.push(image.clone());

    let passing = h
        .project(
            &image,
            "id -u\necho '<script>alert(1)</script>'\ntest -f README\necho new > made\necho more >> README\nsleep 6\necho step-one-done",
            "cat made\necho again >> made\n",
            "",
        )
        .await?;
    let failing = h.project(ALPINE, "exit 3", "echo must-not-run", "").await?;
    let missing = h
        .project("flowgrid-e2e-no-such-image:none", "true", "true", "")
        .await?;

    let run = h.run(&passing).await?;
    ensure!(h.note(&run).await?.contains("no runner is registered"));
    h.register("r", &[]).await?;
    ensure!(h.note(&run).await?.contains("no runner is online"));
    let _runner = h.start_runner("r")?;

    h.wait_log(&run, "<script>alert(1)</script>").await?;
    let page = h.json(&run).await?;
    ensure!(page["state"] == "running");
    // Live: the open stream delivers output while the step runs, then says to reload.
    let signature = page["signature"].as_str().context("no signature")?;
    let events = format!("{}{run}/events?signature={signature}&offsets=0,0,0", h.url);
    let stream = h
        .http
        .get(events)
        .header("cookie", &h.cookie)
        .timeout(Duration::from_secs(60))
        .send()
        .await?;
    let stream = tokio::spawn(stream.text());

    // Hardening, read back from the daemon for the step that is running now.
    let owner = h.owners[0].clone();
    let container = docker(&[
        "ps",
        "-q",
        "--filter",
        &format!("label=flowgrid.runner={owner}"),
    ])?;
    ensure!(!container.is_empty(), "no step container");
    let inspect: serde_json::Value = serde_json::from_str(&docker(&["inspect", &container])?)?;
    let host = &inspect[0]["HostConfig"];
    ensure!(host["Privileged"] == false);
    ensure!(
        host["CapDrop"] == serde_json::json!(["ALL"]),
        "{}",
        host["CapDrop"]
    );
    ensure!(host["CapAdd"].is_null());
    ensure!(host["SecurityOpt"] == serde_json::json!(["no-new-privileges"]));
    ensure!(
        host["Binds"].is_null(),
        "host path bound: {}",
        host["Binds"]
    );
    ensure!(host["LogConfig"]["Config"]["max-size"] == "16m");
    ensure!(host["PidsLimit"].as_i64().is_some_and(|n| n > 0));
    ensure!(host["Memory"].as_i64().is_some_and(|n| n > 0));
    ensure!(host["NanoCpus"].as_i64().is_some_and(|n| n > 0));
    ensure!(host["PidMode"] == "" && host["UsernsMode"] == "");
    ensure!(
        host["NetworkMode"]
            .as_str()
            .is_some_and(|n| n.starts_with("flowgrid-"))
    );
    for mount in inspect[0]["Mounts"].as_array().context("mounts")? {
        ensure!(mount["Type"] == "volume", "not a volume: {mount}");
        ensure!(mount["Destination"] == "/workspace", "{mount}");
    }
    ensure!(!inspect.to_string().contains("docker.sock"));

    let events = stream.await??;
    ensure!(events.contains("event: log") && events.contains("<script>alert(1)</script>"));
    ensure!(
        events.contains("event: reload"),
        "the page is told when the state changes"
    );

    let page = h.wait_state(&run, "success", 90).await?;
    let log = logs(&page);
    ensure!(log.contains("1000") && log.contains("step-one-done"));
    ensure!(steps(&page).contains(&"step 2: success (exit 0)".to_owned()));
    // Asked for what follows a point, the log before it is not sent again.
    let offsets = page["offsets"].as_str().context("offsets")?;
    ensure!(logs(&h.json(&format!("{run}?offsets={offsets}")).await?).is_empty());
    ensure!(
        resources(&owner)?.is_empty(),
        "left behind: {:?}",
        resources(&owner)?
    );

    let run = h.run(&failing).await?;
    let page = h.wait_state(&run, "failure", 90).await?;
    ensure!(steps(&page).contains(&"step 1: failure (exit 3)".to_owned()));
    ensure!(steps(&page).contains(&"step 2: skipped".to_owned()));
    ensure!(!logs(&page).contains("must-not-run\n"));

    // Output beyond the cap is cut and marked, and the run is not held up.
    let noisy = h
        .project(
            ALPINE,
            "head -c 11000000 /dev/zero | tr '\\0' a",
            "true",
            "",
        )
        .await?;
    let run = h.run(&noisy).await?;
    let page = h.wait_state(&run, "success", 90).await?;
    ensure!(logs(&page).contains("[log truncated]"));
    ensure!(logs(&page).len() < 11_000_000, "{}", logs(&page).len());

    let run = h.run(&missing).await?;
    let page = h.wait_state(&run, "failure", 90).await?;
    ensure!(
        logs(&page).contains("cannot pull"),
        "the reason is in the log:\n{page}"
    );
    ensure!(resources(&owner)?.is_empty());

    Ok(())
}

#[tokio::test]
async fn labels_capacity_pause_cancel_and_revoke() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    // Ignores the stop signal, so only a kill ends it.
    let stubborn = h
        .project(
            ALPINE,
            "trap '' TERM INT\necho started\nsleep 300",
            "true",
            "linux,x",
        )
        .await?;
    let quick = h.project(ALPINE, "true", "true", "linux").await?;

    h.register("plain", &["--labels", "linux"]).await?;
    h.register("special", &["--labels", "linux,x", "--capacity", "1"])
        .await?;
    let _plain = h.start_runner("plain")?;

    let first = h.run(&stubborn).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    ensure!(
        h.state(&first).await? == "queued",
        "a runner without the label took it"
    );
    ensure!(
        h.note(&first)
            .await?
            .contains("no online runner has every label: linux, x")
    );

    let mut special = h.start_runner("special")?;
    h.wait_log(&first, "started\n").await?;
    // The other runner is paused, so the second run can only go to the full one.
    h.post("/api/v1/runners/1/pause", &json!({})).await?;
    let second = h.run(&stubborn).await?;
    let third = h.run(&quick).await?;
    tokio::time::sleep(Duration::from_secs(4)).await;
    ensure!(
        h.state(&second).await? == "queued",
        "capacity 1 was exceeded"
    );
    ensure!(
        h.note(&second)
            .await?
            .contains("every matching runner is busy")
    );
    ensure!(
        h.state(&third).await? == "queued",
        "a paused runner took a run"
    );

    h.post("/api/v1/runners/1/resume", &json!({})).await?;
    h.wait_state(&third, "success", 90).await?;

    let asked = Instant::now();
    h.post(&format!("{first}/cancel"), &json!({})).await?;
    h.wait_state(&first, "cancelled", 30).await?;
    ensure!(
        asked.elapsed() < Duration::from_secs(20),
        "took {:?}",
        asked.elapsed()
    );

    // Cancelling a queued run needs no runner.
    h.wait_log(&second, "started\n").await?;
    let waiting = h.run(&stubborn).await?;
    h.post(&format!("{waiting}/cancel"), &json!({})).await?;
    ensure!(h.state(&waiting).await? == "cancelled");

    // Revoke while busy: the run is lost at once, the credential is dead, nothing remains.
    h.post("/api/v1/runners/2/revoke", &json!({})).await?;
    ensure!(h.state(&second).await? == "lost");
    let status = until("the revoked runner to exit", 30, async || {
        Ok(special.child.try_wait()?)
    })
    .await?;
    ensure!(!status.success(), "{}", special.output());
    ensure!(resources(&h.owners[1])?.is_empty());
    let mut again = h.start_runner("special")?;
    let status = until("the second start to fail", 30, async || {
        Ok(again.child.try_wait()?)
    })
    .await?;
    ensure!(!status.success());
    Ok(())
}

#[tokio::test]
async fn an_edited_pipeline_of_three_steps_runs_as_edited() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    // A second image: the same one under another name, marked so that a step can tell.
    let second = format!("flowgrid-e2e-second:{}", std::process::id());
    let context = h.dir.join("image");
    std::fs::create_dir_all(&context)?;
    std::fs::write(
        context.join("Dockerfile"),
        format!("FROM {ALPINE}\nENV SECOND=yes\n"),
    )?;
    docker(&["build", "-q", "-t", &second, &context.display().to_string()])?;
    h.images.push(second.clone());

    let step = |name: &str, image: &str, run: &str| {
        json!({"name": name, "image": image, "run": run}).to_string()
    };
    let source = |last: &str| {
        format!(
            "steps:\n  - {}\n  - {}\n  - {}\n",
            step("fetch", ALPINE, "echo kept > made"),
            step("build", &second, "cat made; echo second=$SECOND"),
            step("report", ALPINE, last),
        )
    };
    let form = json!({"name": "p", "repo_url": REPO, "pipeline": source("echo before-edit")});
    let (status, answer) = h.post("/api/v1/projects", &form).await?;
    ensure!(status == StatusCode::OK, "add project: {status} {answer}");
    let project = format!("/api/v1/projects/{}", answer["id"]);
    h.register("r", &[]).await?;
    let _runner = h.start_runner("r")?;

    let first = h.run(&project).await?;
    let done = h.wait_state(&first, "success", 120).await?;
    let text = done.to_string();
    ensure!(
        text.contains("kept") && text.contains("second=yes") && text.contains("before-edit"),
        "{text}"
    );

    let base = h.json(&project).await?["pipeline_sha256"].clone();
    let edit = json!({"source": source("echo after-edit"), "base": base});
    let (status, answer) = h.post(&format!("{project}/pipeline"), &edit).await?;
    ensure!(status == StatusCode::OK, "save: {status} {answer}");
    let next = h.run(&project).await?;
    let done = h.wait_state(&next, "success", 120).await?;
    ensure!(done.to_string().contains("after-edit"), "{done}");
    Ok(())
}

#[tokio::test]
async fn killed_runner_loses_the_run_and_cleans_up_on_restart() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    let slow = h
        .project(ALPINE, "echo started\nsleep 300", "true", "")
        .await?;
    h.register("r", &[]).await?;
    let mut runner = h.start_runner("r")?;
    let run = h.run(&slow).await?;
    h.wait_log(&run, "started\n").await?;
    runner.kill();
    ensure!(!resources(&h.owners[0])?.is_empty());
    let page = h.wait_state(&run, "lost", 20).await?;
    ensure!(
        page["note"]
            .as_str()
            .is_some_and(|n| n.contains("the runner stopped responding"))
    );

    let _runner = h.start_runner("r")?;
    let owner = h.owners[0].clone();
    until("leftovers to be removed", 30, async || {
        Ok(resources(&owner)?.is_empty().then_some(()))
    })
    .await
}

#[tokio::test]
async fn server_restart_keeps_the_log_and_stop_drains_the_runner() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    let counting = h
        .project(
            ALPINE,
            "for i in $(seq 1 20); do echo line-$i; sleep 1; done",
            "echo second-step",
            "",
        )
        .await?;
    h.register("r", &[]).await?;
    let mut runner = h.start_runner("r")?;

    let run = h.run(&counting).await?;
    h.wait_log(&run, "line-2\n").await?;
    // Down for longer than the lease: that time does not count against the runner.
    h.restart_server().await?;
    let page = h.wait_state(&run, "success", 90).await?;
    let expected: String = (1..=20).map(|i| format!("line-{i}\n")).collect();
    let log = logs(&page);
    ensure!(log.contains(&expected), "log is not complete:\n{page}");
    ensure!(log.contains("second-step"));

    let run = h.run(&counting).await?;
    h.wait_log(&run, "line-2\n").await?;
    runner.signal("-TERM")?;
    let next = h.run(&counting).await?;
    h.wait_state(&run, "success", 90).await?;
    let status = until("the drained runner to exit", 30, async || {
        Ok(runner.child.try_wait()?)
    })
    .await?;
    ensure!(status.success(), "{}", runner.output());
    ensure!(
        h.state(&next).await? == "queued",
        "a draining runner took new work"
    );
    ensure!(resources(&h.owners[0])?.is_empty());
    Ok(())
}

/// Just enough of an HTTP proxy for `CONNECT`. Records what it was asked for.
async fn proxy() -> anyhow::Result<(String, Arc<Mutex<Vec<String>>>)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") && head.len() < 8192 {
                    head.push(client.read_u8().await?);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let mut words = head.split(' ');
                let (method, target) = (words.next(), words.next().unwrap_or_default());
                if let Ok(mut log) = log.lock() {
                    log.push(target.to_owned());
                }
                if method != Some("CONNECT") {
                    return anyhow::Ok(());
                }
                let mut server = tokio::net::TcpStream::connect(target).await?;
                client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
                tokio::io::copy_bidirectional(&mut client, &mut server).await?;
                Ok(())
            });
        }
    });
    Ok((url, seen))
}

#[tokio::test]
async fn runner_works_with_a_private_ca_and_through_a_proxy() -> anyhow::Result<()> {
    let ca_key = rcgen::KeyPair::generate()?;
    let mut params = rcgen::CertificateParams::new(Vec::new())?;
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "flowgrid test CA");
    let ca = params.self_signed(&ca_key)?;
    let issuer = rcgen::Issuer::new(params, ca_key);
    let key = rcgen::KeyPair::generate()?;
    // An address of this host that is not loopback, which no proxy setting applies to.
    let host = docker(&[
        "network",
        "inspect",
        "bridge",
        "-f",
        "{{(index .IPAM.Config 0).Gateway}}",
    ])?;
    let cert = rcgen::CertificateParams::new(vec![host.clone()])?.signed_by(&key, &issuer)?;
    let tls = (ca.pem(), cert.pem(), key.serialize_pem());
    let h = Harness::start_with(&host, &[], Some(tls)).await?;
    let (proxy, seen) = proxy().await?;
    let env = [("HTTPS_PROXY", proxy.as_str()), ("NO_PROXY", "")];
    let dir = h.runner_dir("r").display().to_string();
    let ca_file = h.dir.join("ca.pem").display().to_string();

    let register = async |ca: &[&str]| -> anyhow::Result<std::process::Output> {
        let token = h.registration_token().await?;
        let mut command = Command::new(BIN);
        command
            .args(["runner", "register", "--server", &h.url, "--token", &token])
            .args(["--data-dir", &dir])
            .args(ca)
            .envs(env);
        Ok(tokio::task::spawn_blocking(move || command.output()).await??)
    };
    ensure!(
        !register(&[]).await?.status.success(),
        "an unknown CA was accepted"
    );
    let out = register(&["--ca-file", &ca_file]).await?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(h.dir.join("r/runner.json"))?.permissions(),
    );
    ensure!(mode & 0o777 == 0o600, "credential file mode {mode:o}");

    let _runner = Process::start(&["runner", "run", "--data-dir", &dir], &env)?;
    until("the runner to be online", 30, async || {
        Ok((h.runner_status().await? == "online").then_some(()))
    })
    .await?;
    // One process per runner directory.
    let mut twin = Process::start(&["runner", "run", "--data-dir", &dir], &env)?;
    let status = until("the twin to exit", 30, async || {
        Ok(twin.child.try_wait()?)
    })
    .await?;
    ensure!(!status.success(), "two processes on one runner directory");
    let asked = seen.lock().map(|s| s.clone()).unwrap_or_default();
    ensure!(
        asked.iter().any(|t| *t == format!("{host}:{}", h.port)),
        "the runner did not use the proxy: {asked:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_loopback_server_is_never_reached_through_a_proxy() -> anyhow::Result<()> {
    let h = Harness::start().await?;
    let (proxy, seen) = proxy().await?;
    let token = h.registration_token().await?;
    let mut command = Command::new(BIN);
    command
        .args(["runner", "register", "--server", &h.url, "--token", &token])
        .args(["--data-dir", &h.runner_dir("r").display().to_string()])
        .envs([("HTTP_PROXY", &proxy), ("http_proxy", &proxy)]);
    let out = tokio::task::spawn_blocking(move || command.output()).await??;
    let asked = seen.lock().map(|s| s.clone()).unwrap_or_default();
    ensure!(asked.is_empty(), "the proxy was sent {asked:?}");
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

#[tokio::test]
async fn unsupported_protocol_is_refused_and_shown() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    h.register("r", &[]).await?;
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(h.dir.join("r/runner.json"))?)?;
    let response = h
        .http
        .post(format!("{}/api/v1/runner/claim", h.url))
        .bearer_auth(config["credential"].as_str().context("credential")?)
        .header("flowgrid-protocol", "99")
        .send()
        .await?;
    ensure!(response.status() == StatusCode::UPGRADE_REQUIRED);
    ensure!(response.text().await?.contains("upgrade the server first"));
    ensure!(h.runner_status().await? == "outdated");

    // A registration token works once, and the database holds no usable secret.
    let token = h.registration_token().await?;
    let register = |dir: &str| {
        Command::new(BIN)
            .args(["runner", "register", "--server", &h.url, "--token", &token])
            .args(["--data-dir", &h.dir.join(dir).display().to_string()])
            .output()
    };
    ensure!(register("one")?.status.success());
    ensure!(!register("two")?.status.success(), "the token worked twice");
    ensure!(!h.dir.join("two/runner.json").exists());
    let mut stored = std::fs::read(h.dir.join("server/flowgrid.db"))?;
    stored.extend(std::fs::read(h.dir.join("server/flowgrid.db-wal")).unwrap_or_default());
    let stored = String::from_utf8_lossy(&stored);
    for secret in [
        token.as_str(),
        config["credential"].as_str().context("credential")?,
        h.cookie.split_once('=').context("cookie")?.1,
        PASSWORD,
    ] {
        ensure!(!stored.contains(secret), "a secret is stored in clear");
    }
    ensure!(stored.contains("$argon2id$"));
    Ok(())
}

const MASTER: &str = "7fd1a60b01f91b314f59955a4e4d4e80d8edf11d";
const TEST_BRANCH: &str = "b3cbd5bbd7e81436d2eee04537ea2b4c0cad4cdf";
const PATCH: &str = "b1b3f9723831141a31a1a7252a213e216ea76e56";

/// The newest run of the project, once there are `count` runs.
async fn newest(h: &Harness, project: &str, count: usize) -> anyhow::Result<String> {
    until(&format!("run {count} of {project}"), 30, async || {
        let answer = h.json(project).await?;
        let runs = answer["runs"].as_array().context("runs")?;
        ensure!(runs.len() <= count, "more runs than changes:\n{answer}");
        Ok((runs.len() == count).then(|| format!("/api/v1/runs/{}", runs[0]["id"])))
    })
    .await
}

/// GitHub is a local fake. The clones are real, anonymous ones of a public repository,
/// at the commits the fake reports.
#[tokio::test]
async fn github_project_from_connect_to_commit_status() -> anyhow::Result<()> {
    let fake = fake_github::start().await?;
    let set = |change: &dyn Fn(&mut fake_github::Data)| {
        change(&mut fake.data.lock().unwrap());
    };
    set(&|d| {
        d.repos.insert(1, "octocat/Hello-World".into());
        d.branches.insert("master".into(), MASTER.into());
    });
    let extra = [
        "--github-api-url",
        &fake.url,
        "--external-url",
        "{url}",
        "--poll-secs",
        "1",
    ];
    let mut h = Harness::start_with("127.0.0.1", &extra, None).await?;
    let image = format!("flowgrid-e2e-git:{}", std::process::id());
    let context = h.dir.join("image");
    std::fs::create_dir_all(&context)?;
    // git in a step image that runs as an ordinary user.
    std::fs::write(
        context.join("Dockerfile"),
        "FROM alpine/git@sha256:9715cfe170c5ace9f686bf65e325bca30296b8ad7ba20a910e4db2df17a224d5\nUSER 1000:1000\n",
    )?;
    docker(&["build", "-q", "-t", &image, &context.display().to_string()])?;
    h.images.push(image.clone());

    let (_, answer) = h
        .post("/api/v1/github/connect", &json!({"organization": ""}))
        .await?;
    let action = answer["action"].as_str().context("action")?;
    let state = action.split_once("?state=").context("state")?.1;
    let back = h
        .http
        .get(format!(
            "{}/github/created?code=goodcode&state={state}",
            h.url
        ))
        .header("cookie", &h.cookie)
        .send()
        .await?;
    ensure!(back.status() == StatusCode::SEE_OTHER, "{}", back.status());
    let form = json!({"installation": 9, "repo": 1, "labels": ""});
    let (status, answer) = h.post("/api/v1/github/projects", &form).await?;
    ensure!(status == StatusCode::OK, "{status} {answer}");
    let project = format!("/api/v1/projects/{}", answer["id"]);

    let pipeline = format!(
        "cache: [.deps]\nsteps:\n  - name: vars\n    image: {image}\n    run: |\n      env | grep -E '^(CI|FLOWGRID_)' | sort\n      echo head=$(git rev-parse HEAD) commits=$(git rev-list --count HEAD)\n  - name: deps\n    image: {image}\n    run: |\n      if [ -f .deps/done ]; then echo cache-hit; else echo cache-miss; sleep 5; touch .deps/done; fi\n"
    );
    let full = format!(
        "clone: {{ depth: 0 }}\nsteps:\n  - name: full\n    image: {image}\n    run: |\n      env | grep ^FLOWGRID_ | sort\n      echo commits=$(git rev-list --count HEAD)\n  - name: slow\n    image: {image}\n    timeout: 2s\n    run: sleep 60\n"
    );
    set(&|d| {
        for sha in [MASTER, TEST_BRANCH] {
            d.files.insert(sha.into(), pipeline.clone());
        }
        d.files.insert(PATCH.into(), full.clone());
    });
    h.register("r", &[]).await?;
    let _runner = h.start_runner("r")?;
    until("the first poll", 20, async || {
        Ok((h.json(&project).await?["baselined"] == true).then_some(()))
    })
    .await?;
    ensure!(
        h.json(&project).await?["runs"] == json!([]),
        "the existing branch ran"
    );

    let pushed = Instant::now();
    set(&|d| {
        d.branches.insert("feature".into(), TEST_BRANCH.into());
    });
    let run = newest(&h, &project, 1).await?;
    println!("push to run: {:?} at --poll-secs 1", pushed.elapsed());
    let started = Instant::now();
    let page = h.wait_state(&run, "success", 90).await?;
    let first = started.elapsed();
    // Links are built from the external URL, and point at the page, not at the API.
    let link = run.replace("/api/v1", "");
    let log = logs(&page);
    for expected in [
        "CI=true\nFLOWGRID_BRANCH=feature\n".to_owned(),
        format!("FLOWGRID_COMMIT={TEST_BRANCH}\n"),
        "FLOWGRID_RUN_NUMBER=1\n".to_owned(),
        format!("FLOWGRID_RUN_URL={}{link}\n", h.url),
        // Shallow by default.
        format!("head={TEST_BRANCH} commits=1\n"),
        "cache-miss".to_owned(),
    ] {
        ensure!(log.contains(&expected), "no {expected:?} in\n{page}");
    }
    ensure!(page["trigger"] == "push to branch feature" && page["author"] == "Ada");
    ensure!(!log.contains("FLOWGRID_PR_NUMBER") && !log.contains("FLOWGRID_TAG"));

    // A tag, and a pull request. A tag is another ref: it starts without the branch's cache.
    set(&|d| {
        d.tags.insert("v1".into(), MASTER.into());
    });
    let run = newest(&h, &project, 2).await?;
    let page = h.wait_state(&run, "success", 90).await?;
    ensure!(
        logs(&page).contains("FLOWGRID_TAG=v1\n") && logs(&page).contains("cache-miss"),
        "{page}"
    );

    set(&|d| {
        d.pulls.insert(
            4,
            (PATCH.into(), "octocat-patch-1".into(), "a PR".into(), false),
        );
    });
    let run = newest(&h, &project, 3).await?;
    let page = h.wait_state(&run, "timed_out", 90).await?;
    let log = logs(&page);
    ensure!(log.contains("commits=4"), "full history:\n{page}");
    for expected in [
        "FLOWGRID_BRANCH=octocat-patch-1\n",
        "FLOWGRID_PR_NUMBER=4\n",
    ] {
        ensure!(log.contains(expected), "no {expected:?} in\n{page}");
    }
    ensure!(page["trigger"] == "pull request #4");
    ensure!(steps(&page)[2].starts_with("slow: timed_out"), "{page}");

    let expected = [
        (TEST_BRANCH, "pending", "flowgrid/branch"),
        (TEST_BRANCH, "success", "flowgrid/branch"),
        (MASTER, "pending", "flowgrid/tag"),
        (MASTER, "success", "flowgrid/tag"),
        (PATCH, "pending", "flowgrid/pr"),
        (PATCH, "failure", "flowgrid/pr"),
    ]
    .map(|(a, b, c)| (a.to_owned(), b.to_owned(), c.to_owned()));
    until("the commit statuses", 20, async || {
        let got = fake
            .data
            .lock()
            .map(|d| d.statuses.clone())
            .unwrap_or_default();
        Ok((got == expected).then_some(()))
    })
    .await?;

    // The branch again: its own cache is there, whatever the tag wrote to its own.
    set(&|d| {
        d.branches.insert("feature".into(), MASTER.into());
    });
    let run = newest(&h, &project, 4).await?;
    let started = Instant::now();
    let page = h.wait_state(&run, "success", 90).await?;
    println!(
        "run with empty cache {first:?}, with restored cache {:?}",
        started.elapsed()
    );
    ensure!(logs(&page).contains("cache-hit"), "{page}");
    Ok(())
}

/// Runs `script` once, with `cache` and `artifacts:` as written, and returns the path of the
/// run and the run as it succeeded.
async fn ran(
    h: &mut Harness,
    cache: &str,
    script: &str,
    artifacts: &str,
) -> anyhow::Result<(String, Value)> {
    let pipeline = format!(
        "cache: {cache}\nsteps:\n  - {{name: build, image: {}, run: {}, artifacts: {artifacts}}}\n",
        json!(ALPINE),
        json!(script)
    );
    let form = json!({"name": "p", "repo_url": REPO, "pipeline": pipeline, "labels": ""});
    let (status, answer) = h.post("/api/v1/projects", &form).await?;
    ensure!(status == StatusCode::OK, "add project: {status} {answer}");
    let run = h.run(&format!("/api/v1/projects/{}", answer["id"])).await?;
    let done = h.wait_state(&run, "success", 90).await?;
    Ok((run, done))
}

/// The same, with the names in the archive of its step, which the download's digest is checked
/// against.
async fn kept(
    h: &mut Harness,
    cache: &str,
    script: &str,
    artifacts: &str,
) -> anyhow::Result<(Value, Vec<String>)> {
    let (run, done) = ran(h, cache, script, artifacts).await?;
    let response = h
        .http
        .get(format!("{}{run}/steps/1/artifact", h.url))
        .header("cookie", &h.cookie)
        .send()
        .await?;
    ensure!(response.status() == StatusCode::OK, "{}", logs(&done));
    let bytes = response.bytes().await?;
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &bytes);
    let digest: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(done["steps"][1]["artifact"]["sha256"] == digest, "{done}");
    let mut names = Vec::new();
    for entry in tar::Archive::new(flate2::read::GzDecoder::new(&bytes[..])).entries()? {
        names.push(entry?.path()?.display().to_string());
    }
    Ok((done, names))
}

#[tokio::test]
async fn a_step_s_files_are_kept_and_downloaded() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    h.register("r", &[]).await?;
    let _runner = h.start_runner("r")?;

    // A long name and a second name of one file, as the runner's `tar` writes them; links out
    // of the workspace; a file of no mode, which the packing container may not read; a cache.
    let long = "d".repeat(120);
    let script = format!(
        "mkdir -p dist/{long} && echo built > dist/app && ln -s /etc/passwd dist/leak && \
         ln -s /etc out && echo x > dist/{long}/f && ln dist/{long}/f dist/{long}/g && \
         echo s > dist/closed && chmod 000 dist/closed && echo pkg > deps/pkg"
    );
    let (done, names) = kept(&mut h, "[deps]", &script, "[dist, out, deps]").await?;
    let expected = [
        "./deps/pkg".to_owned(),
        "./dist/app".to_owned(),
        format!("./dist/{long}/f"),
        format!("./dist/{long}/g"),
    ];
    ensure!(names == expected, "{names:?}");
    for said in ["not kept", "./dist/closed: cannot be read"] {
        ensure!(logs(&done).contains(said), "{}", logs(&done));
    }

    // The path of the cache becomes /bin: mounted there, it would take the place of the
    // packing container's shell.
    let script = "mv sub old && ln -s / sub && mkdir dist && echo built > dist/app";
    let (done, names) = kept(&mut h, "[sub/bin]", script, "[dist]").await?;
    ensure!(names == ["./dist/app"], "{names:?}");
    ensure!(
        logs(&done).contains("not a plain directory"),
        "{}",
        logs(&done)
    );
    Ok(())
}

#[tokio::test]
async fn a_full_store_leaves_the_step_passed_and_says_so() -> anyhow::Result<()> {
    let mut h = Harness::start_with("127.0.0.1", &["--artifact-store-mb", "0"], None).await?;
    h.register("r", &[]).await?;
    let _runner = h.start_runner("r")?;
    let (_, done) = ran(&mut h, "[]", "echo built > app", "[app]").await?;
    ensure!(done["steps"][1]["artifact"].is_null(), "{done}");
    ensure!(logs(&done).contains("no room"), "{}", logs(&done));
    let note = done["note"].as_str().unwrap_or_default();
    ensure!(note.contains("were not"), "{done}");
    Ok(())
}

#[test]
fn lint_reports_what_a_run_would() -> anyhow::Result<()> {
    let file = std::env::temp_dir().join(format!("flowgrid-lint-{}.yml", std::process::id()));
    std::fs::write(
        &file,
        "steps:\n  - name: a\n    image: alpine\n    run: x\nwhen: always\n",
    )?;
    let out = Command::new(BIN).arg("lint").arg(&file).output()?;
    ensure!(!out.status.success());
    let error = String::from_utf8_lossy(&out.stderr);
    ensure!(
        error.contains(".flowgrid.yml:5: ") && error.contains("when"),
        "{error}"
    );
    std::fs::write(
        &file,
        "steps:\n  - name: a\n    image: alpine\n    run: x\n",
    )?;
    ensure!(
        Command::new(BIN)
            .arg("lint")
            .arg(&file)
            .output()?
            .status
            .success()
    );
    std::fs::remove_file(file)?;
    Ok(())
}

#[tokio::test]
async fn an_image_only_this_host_has_is_refused_by_default() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    let image = format!("flowgrid-e2e-local:{}", std::process::id());
    let context = h.dir.join("image");
    std::fs::create_dir_all(&context)?;
    std::fs::write(
        context.join("Dockerfile"),
        format!("FROM {ALPINE}\nLABEL private=1\n"),
    )?;
    docker(&["build", "-q", "-t", &image, &context.display().to_string()])?;
    h.images.push(image.clone());
    let project = h.project(&image, "true", "true", "").await?;
    h.register("r", &[]).await?;
    let _runner = h.start_runner_with("r", &[])?;
    let run = h.run(&project).await?;
    let page = h.wait_state(&run, "failure", 90).await?;
    ensure!(logs(&page).contains("cannot pull"), "{page}");
    Ok(())
}

/// Where gVisor is installed, CI's `sandbox` job names it in FLOWGRID_RUNTIME. Elsewhere
/// the daemon's second name for runc stands in: it shows the flag reaches the container, not what
/// a sandbox does.
#[tokio::test]
async fn a_runner_uses_the_runtime_asked_for_or_does_not_start() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    let project = h.project(ALPINE, "sleep 30", "true", "").await?;
    h.register("r", &[]).await?;

    let mut refused = h.start_runner_with("r", &["--runtime", "flowgrid-no-such-runtime"])?;
    until("the runner to give up", 30, async || {
        Ok(refused.child.try_wait()?)
    })
    .await?;
    ensure!(!refused.child.wait()?.success());
    until("the reason", 10, async || {
        Ok(refused.output().contains("no runtime named").then_some(()))
    })
    .await?;

    let runtime =
        std::env::var("FLOWGRID_RUNTIME").unwrap_or_else(|_| "io.containerd.runc.v2".to_owned());
    let _runner = h.start_runner_with("r", &["--runtime", &runtime])?;
    let run = h.run(&project).await?;
    let filter = format!("label=flowgrid.runner={}", h.owners[0]);
    let used = until("the step container", 90, async || {
        // The clone container may be gone between the two commands.
        let id = docker(&["ps", "-q", "--filter", &filter])?;
        Ok(docker(&["inspect", "-f", "{{.HostConfig.Runtime}}", &id]).ok())
    })
    .await?;
    ensure!(used == runtime, "{used}");
    let (status, _) = h.post(&format!("{run}/cancel"), &json!({})).await?;
    ensure!(status.is_success(), "cancel: {status}");
    h.wait_state(&run, "cancelled", 60).await?;
    Ok(())
}

/// The image build recipe in docs/SECURITY.md, in an ordinary step: no added capability.
#[tokio::test]
async fn an_image_from_scratch_builds_in_an_ordinary_step() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    let build = "printf 'FROM scratch\\nCOPY README /README\\n' > Dockerfile\n\
        export KANIKO_PRESERVE_CONTEXT=0 KANIKO_PRE_CLEANUP=0 KANIKO_CLEANUP=0\n\
        /kaniko/executor --context dir:///workspace --no-push --destination app:latest \
        --tar-path /workspace/image.tar";
    let project = h
        .project(KANIKO, build, "test -s image.tar && echo image-written", "")
        .await?;
    h.register("r", &[]).await?;
    let _runner = h.start_runner_with("r", &[])?;
    let run = h.run(&project).await?;
    let page = h.wait_state(&run, "success", 240).await?;
    ensure!(logs(&page).contains("image-written"), "{page}");
    Ok(())
}

/// A made-up value. The quotes make `set -x` print it differently from how it is.
const FAKE_VALUE: &str = "fake value 'for' tests & only";

/// A project added by URL whose secret `DEPLOY_PASS` is [`FAKE_VALUE`], with these steps in
/// Alpine: name, script and the secrets the step lists. Returns its API path.
async fn secret_project(h: &Harness, steps: &[(&str, &str, &[&str])]) -> anyhow::Result<String> {
    let steps: String = steps
        .iter()
        .map(|(name, run, secrets)| {
            let step = json!({"name": name, "image": ALPINE, "run": run, "secrets": secrets});
            format!("  - {step}\n")
        })
        .collect();
    let form = json!({"name": "p", "repo_url": REPO, "pipeline": format!("steps:\n{steps}")});
    let (status, answer) = h.post("/api/v1/projects", &form).await?;
    ensure!(status == StatusCode::OK, "add project: {status} {answer}");
    let project = format!("/api/v1/projects/{}", answer["id"]);
    let secret = json!({"name": "DEPLOY_PASS", "value": FAKE_VALUE, "only": []});
    let (status, answer) = h.post(&format!("{project}/secrets"), &secret).await?;
    ensure!(
        status == StatusCode::NO_CONTENT,
        "set the secret: {status} {answer}"
    );
    Ok(project)
}

#[tokio::test]
async fn only_the_step_that_lists_a_secret_has_it() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    // The value is masked in the dump. Its length says whether the step really has it.
    let dump = "echo length=${#DEPLOY_PASS}\nenv | sort";
    let project = secret_project(
        &h,
        &[
            ("before", dump, &[]),
            ("listing", dump, &["DEPLOY_PASS"]),
            ("after", dump, &[]),
        ],
    )
    .await?;
    h.register("r", &[]).await?;
    let _runner = h.start_runner("r")?;
    let run = h.run(&project).await?;
    let page = h.wait_state(&run, "success", 90).await?;

    let log = |step: usize| page["steps"][step]["log"].as_str().unwrap_or_default();
    // Step 0 is the checkout.
    ensure!(
        log(2).contains(&format!("length={}\n", FAKE_VALUE.len()))
            && log(2).contains("DEPLOY_PASS=***\n"),
        "the listing step:\n{page}"
    );
    for other in [1, 3] {
        ensure!(
            log(other).contains("length=0\n") && !log(other).contains("DEPLOY_PASS="),
            "step {other} has it:\n{page}"
        );
    }
    ensure!(!logs(&page).contains(FAKE_VALUE), "{page}");
    Ok(())
}

#[tokio::test]
async fn a_printed_secret_is_masked_live_and_stored() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    let script = r#"set -x
echo "plain=$DEPLOY_PASS"
echo "base64=$(printf %s "$DEPLOY_PASS" | base64)"
echo "url=$(printf %s "$DEPLOY_PASS" | sed "s/ /%20/g; s/'/%27/g; s/&/%26/g")"
set +x
echo all-printed
sleep 10
echo unrelated output stays"#;
    let project = secret_project(&h, &[("print", script, &["DEPLOY_PASS"])]).await?;
    h.register("r", &[]).await?;
    let _runner = h.start_runner("r")?;
    let run = h.run(&project).await?;

    let forms = [
        FAKE_VALUE.to_owned(),
        BASE64_STANDARD.encode(FAKE_VALUE),
        "fake%20value%20%27for%27%20tests%20%26%20only".to_owned(),
        // As `set -x` quotes it.
        FAKE_VALUE.replace('\'', r#"'"'"'"#),
    ];
    let masked = |page: &Value| -> anyhow::Result<()> {
        let log = logs(page);
        for form in &forms {
            ensure!(!log.contains(form), "{form:?} is in the log:\n{page}");
        }
        // Each was printed, and so was the trace.
        for line in [
            "plain=***\n",
            "base64=***\n",
            "url=***\n",
            "+ echo 'plain=***'\n",
        ] {
            ensure!(log.contains(line), "no {line:?} in\n{page}");
        }
        Ok(())
    };

    h.wait_log(&run, "all-printed\n").await?;
    let live = h.json(&run).await?;
    ensure!(live["state"] == "running", "{live}");
    masked(&live)?;

    let page = h.wait_state(&run, "success", 90).await?;
    masked(&page)?;
    ensure!(logs(&page).contains("unrelated output stays\n"), "{page}");
    Ok(())
}

/// A pipeline of `step 1` and `step 2` in one image. JSON strings are YAML strings.
fn two_steps(image: &str, step1: &str, step2: &str) -> String {
    let q = |s: &str| json!(s).to_string();
    let step = |n: &str, run: &str| {
        format!(
            "  - {{name: {}, image: {}, run: {}}}\n",
            q(n),
            q(image),
            q(run)
        )
    };
    format!("steps:\n{}{}", step("step 1", step1), step("step 2", step2))
}

/// `registry:2` behind a password, on the loopback address, holding the private image
/// `acme/private:1`, which has `/private.txt`. The daemon speaks plain http to 127.0.0.0/8.
struct Registry {
    name: String,
    host: String,
    /// Docker's own login, apart from the host's.
    config: String,
}

const REGISTRY_IMAGE: &str =
    "registry@sha256:a3d8aaa63ed8681a604f1dea0aa03f100d5895b6a58ace528858a7b332415373";
const REGISTRY_PASSWORD: &str = "fake-registry-password-for-tests";
/// `bot` and that password, as `htpasswd -B` writes them.
const HTPASSWD: &str = "bot:$2b$05$xyeuV5110o2nBXs5g6.YLee8BR6GNQe4FUIjLACjsB4fNvJv.jWjm\n";
const PRIVATE_TEXT: &str = "only-the-private-image-says-this";

impl Registry {
    /// Returns it, and the private image by digest. The host has no copy of the image after this.
    async fn start(h: &mut Harness) -> anyhow::Result<(Self, String)> {
        let port = free_port()?;
        let auth = h.dir.join("auth");
        std::fs::create_dir_all(&auth)?;
        std::fs::write(auth.join("htpasswd"), HTPASSWD)?;
        let registry = Self {
            name: format!("flowgrid-e2e-registry-{port}"),
            host: format!("127.0.0.1:{port}"),
            config: h.dir.join("docker").display().to_string(),
        };
        let mount = format!("{}:/auth:ro", auth.display());
        let listen = format!("{}:5000", registry.host);
        docker(&[
            "run",
            "-d",
            "--name",
            &registry.name,
            "-p",
            &listen,
            "-v",
            &mount,
            "-e",
            "REGISTRY_AUTH=htpasswd",
            "-e",
            "REGISTRY_AUTH_HTPASSWD_REALM=e2e",
            "-e",
            "REGISTRY_AUTH_HTPASSWD_PATH=/auth/htpasswd",
            REGISTRY_IMAGE,
        ])?;
        let url = format!("http://{}/v2/", registry.host);
        until("the registry", 30, async || {
            Ok(h.http.get(&url).send().await.ok().map(drop))
        })
        .await?;

        let tagged = format!("{}/acme/private:1", registry.host);
        let file = h.dir.join("private.txt");
        std::fs::write(&file, PRIVATE_TEXT)?;
        docker(&["pull", "-q", ALPINE])?;
        let container = format!("{}-build", registry.name);
        docker(&["create", "--name", &container, ALPINE])?;
        let built = docker(&[
            "cp",
            &file.display().to_string(),
            &format!("{container}:/private.txt"),
        ])
        .and_then(|_| docker(&["commit", &container, &tagged]));
        docker(&["rm", "-v", &container])?;
        built?;
        h.images.push(tagged.clone());
        let config = registry.config.as_str();
        docker(&[
            "--config",
            config,
            "login",
            &registry.host,
            "-u",
            "bot",
            "-p",
            REGISTRY_PASSWORD,
        ])?;
        docker(&["--config", config, "push", "-q", &tagged])?;
        let pinned = docker(&[
            "image",
            "inspect",
            "-f",
            "{{index .RepoDigests 0}}",
            &tagged,
        ])?;
        // Which name takes the other with it depends on Docker's image store, so remove each on
        // its own and check that neither is left: the tests are about what the host pulls.
        let _ = docker(&["rmi", &tagged]);
        let _ = docker(&["rmi", &pinned]);
        ensure!(
            docker(&["image", "inspect", &tagged]).is_err()
                && docker(&["image", "inspect", &pinned]).is_err(),
            "the private image is still on the host"
        );
        h.images.push(pinned.clone());
        Ok((registry, pinned))
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        let _ = docker(&["rm", "-fv", &self.name]);
    }
}

/// A project added by URL with one step, `image` running `script`. Returns its API path and id.
async fn image_project(
    h: &Harness,
    name: &str,
    image: &str,
    script: &str,
) -> anyhow::Result<(String, i64)> {
    let step = json!({"name": "use", "image": image, "run": script});
    let form = json!({"name": name, "repo_url": REPO, "pipeline": format!("steps:\n  - {step}\n")});
    let (status, answer) = h.post("/api/v1/projects", &form).await?;
    ensure!(status == StatusCode::OK, "add project: {status} {answer}");
    let id = answer["id"].as_i64().context("id")?;
    Ok((format!("/api/v1/projects/{id}"), id))
}

/// Adds the registry's login and lets the project pull `acme/*` with it.
async fn grant_login(h: &Harness, registry: &Registry, project: i64) -> anyhow::Result<()> {
    let login =
        json!({"registry": registry.host, "username": "bot", "password": REGISTRY_PASSWORD});
    let (status, answer) = h.post("/api/v1/registries", &login).await?;
    ensure!(status == StatusCode::OK, "add login: {status} {answer}");
    let grants = format!("/api/v1/registries/{}/grants", answer["id"]);
    let grant = json!({"project_id": project, "pull": "acme/*"});
    let (status, answer) = h.post(&grants, &grant).await?;
    ensure!(status == StatusCode::NO_CONTENT, "grant: {status} {answer}");
    Ok(())
}

/// A login goes only to a runner limited to named projects. The first runner to register is 1.
async fn limit_runner(h: &Harness, projects: &[i64]) -> anyhow::Result<()> {
    let scope = json!({"restricted": true, "projects": projects});
    let (status, answer) = h.post("/api/v1/runners/1/projects", &scope).await?;
    ensure!(status == StatusCode::NO_CONTENT, "limit: {status} {answer}");
    Ok(())
}

#[tokio::test]
async fn a_private_image_runs_and_its_login_is_in_no_step() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    let (registry, pinned) = Registry::start(&mut h).await?;
    let script = "cat /private.txt; echo; env; cat ~/.docker/config.json || echo no-config";
    let tagged = format!("{}/acme/private:1", registry.host);
    let (project, id) = image_project(&h, "allowed", &tagged, script).await?;
    grant_login(&h, &registry, id).await?;
    h.register("r", &[]).await?;
    limit_runner(&h, &[id]).await?;
    // Without --allow-local-images: the image is pulled, with the login.
    let runner = h.start_runner_with("r", &[])?;
    for _ in 0..2 {
        let run = h.run(&project).await?;
        let page = h.wait_state(&run, "success", 180).await?;
        let log = logs(&page);
        ensure!(
            log.contains(PRIVATE_TEXT) && log.contains("no-config"),
            "{page}"
        );
        ensure!(!log.contains(REGISTRY_PASSWORD), "{page}");
    }
    ensure!(!runner.output().contains(REGISTRY_PASSWORD));
    ensure!(!h.server.output().contains(REGISTRY_PASSWORD));

    // The same image by digest, which the host now has.
    let first = id;
    let (project, id) = image_project(&h, "pinned", &pinned, "cat /private.txt").await?;
    limit_runner(&h, &[first, id]).await?;
    let grants = h.json("/api/v1/registries").await?;
    let grants_of = format!("/api/v1/registries/{}/grants", grants[0]["id"]);
    let (status, answer) = h
        .post(
            &grants_of,
            &json!({"project_id": id, "pull": "acme/private"}),
        )
        .await?;
    ensure!(status == StatusCode::NO_CONTENT, "grant: {status} {answer}");
    let run = h.run(&project).await?;
    let page = h.wait_state(&run, "success", 180).await?;
    ensure!(logs(&page).contains(PRIVATE_TEXT), "{page}");
    Ok(())
}

/// Nothing walls off the projects of one runner from what its daemon holds. So a runner of every
/// project is sent no login, whatever is granted, and pulls nothing private.
#[tokio::test]
async fn an_open_runner_never_holds_a_private_image() -> anyhow::Result<()> {
    let mut h = Harness::start().await?;
    let (registry, pinned) = Registry::start(&mut h).await?;
    let (project, id) = image_project(&h, "granted", &pinned, "cat /private.txt").await?;
    grant_login(&h, &registry, id).await?;
    h.register("r", &[]).await?;
    let _runner = h.start_runner_with("r", &[])?;

    let run = h.run(&project).await?;
    let page = h.wait_state(&run, "failure", 180).await?;
    let log = logs(&page);
    ensure!(!log.contains(PRIVATE_TEXT), "{page}");
    ensure!(
        log.contains("or this runner serves every project"),
        "{page}"
    );
    ensure!(
        docker(&["image", "inspect", &pinned]).is_err(),
        "the private image is on the host"
    );
    Ok(())
}

/// A public image that is also kept in a private repository is still everyone's by its public
/// name: a pull is by name, and nothing is refused for what an image holds.
#[tokio::test]
async fn a_public_image_copied_to_a_private_repository_still_runs_for_others() -> anyhow::Result<()>
{
    let mut h = Harness::start().await?;
    let (registry, _) = Registry::start(&mut h).await?;
    let copy = format!("{}/acme/copy:1", registry.host);
    docker(&["tag", ALPINE, &copy])?;
    h.images.push(copy.clone());
    docker(&["--config", &registry.config, "push", "-q", &copy])?;
    docker(&["rmi", &copy])?;
    let (private, id) = image_project(&h, "copy", &copy, "echo the-copy-ran").await?;
    grant_login(&h, &registry, id).await?;
    let (public, other) = image_project(&h, "public", ALPINE, "echo the-public-one-ran").await?;
    h.register("r", &[]).await?;
    limit_runner(&h, &[id, other]).await?;
    let _runner = h.start_runner_with("r", &[])?;

    for (project, said) in [(private, "the-copy-ran"), (public, "the-public-one-ran")] {
        let run = h.run(&project).await?;
        let page = h.wait_state(&run, "success", 180).await?;
        ensure!(logs(&page).contains(said), "{page}");
    }
    Ok(())
}
