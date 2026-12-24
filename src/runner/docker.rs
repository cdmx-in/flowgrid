//! The container executor: a network and a workspace volume per run, a container per step.

use super::{Refused, RunOptions, Server, clone, native};
use crate::protocol::{
    Finish, Job, LOG_CAP, LOG_CHUNK, LogReply, REPORT_CAP, ReportReply, State, StepReport,
};
use anyhow::{Context, bail};
use bollard::Docker;
use bollard::container::LogOutput;
use bollard::models::{
    ContainerCreateBody, HostConfig, HostConfigLogConfig, Ipam, IpamConfig, Mount, MountType,
    NetworkCreateRequest, VolumeCreateRequest,
};
use bollard::query_parameters::{
    CreateContainerOptionsBuilder, CreateImageOptionsBuilder, ListContainersOptionsBuilder,
    ListNetworksOptionsBuilder, ListVolumesOptionsBuilder, LogsOptionsBuilder,
    RemoveContainerOptionsBuilder, StopContainerOptionsBuilder,
};
use futures_util::{StreamExt, TryStreamExt};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

const WORKSPACE: &str = "/workspace";
const PIDS_LIMIT: i64 = 1024;
const RUNNER_LABEL: &str = "flowgrid.runner";
const RUN_LABEL: &str = "flowgrid.run";
/// Caches outlive runs, so they do not carry [`RUNNER_LABEL`].
const CACHE_LABEL: &str = "flowgrid.cache";

pub struct Executor {
    docker: Docker,
    /// Value of the label that marks what this runner created, and may remove.
    owner: String,
    stop_grace: i32,
    step_timeout: Duration,
    allow_local_images: bool,
    /// `None` is the daemon's default.
    runtime: Option<String>,
    /// The /28s a run's network may use. Empty: the daemon picks.
    subnets: Vec<String>,
    memory: i64,
    nano_cpus: i64,
}

/// A step's output on its way to the server. Kept until the server has it.
struct Log {
    path: String,
    bytes: Vec<u8>,
    sent: usize,
    /// For a step whose standard output is a report: that output, kept apart from the log.
    report: Option<Vec<u8>>,
}

impl Log {
    fn push(&mut self, data: &[u8]) {
        let cap = LOG_CAP as usize;
        // One byte past the cap is kept, so that the server sees it and marks the cut.
        let room = (cap + 1).saturating_sub(self.bytes.len());
        self.bytes.extend_from_slice(&data[..data.len().min(room)]);
    }

    /// Sends what it can. `Ok(true)` when the server has everything.
    async fn flush(&mut self, server: &Server) -> Result<bool, Refused> {
        while self.sent < self.bytes.len() {
            let end = self.bytes.len().min(self.sent + LOG_CHUNK);
            let request = server
                .post(&format!("{}?offset={}", self.path, self.sent))
                .body(self.bytes[self.sent..end].to_vec());
            let Some(response) = server.send(request).await? else {
                return Ok(false);
            };
            let Ok(reply) = response.json::<LogReply>().await else {
                return Ok(false);
            };
            self.sent = usize::try_from(reply.next)
                .unwrap_or(usize::MAX)
                .min(self.bytes.len());
        }
        Ok(true)
    }
}

/// Sends until the server has it, however long the server is away.
async fn deliver(
    server: &Server,
    request: impl Fn() -> reqwest::RequestBuilder,
) -> Result<(), Refused> {
    while server.send(request()).await?.is_none() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(())
}

/// Resolves when the run has to stop. The watch guard is not held across the caller's awaits.
async fn cancelled(switch: &mut watch::Receiver<bool>) {
    let _ = switch.wait_for(|stop| *stop).await;
}

/// What the steps of one run share. The network and the workspace volume both bear `name`.
struct Scope {
    name: String,
    labels: HashMap<String, String>,
}

struct Container {
    image: String,
    command: Vec<String>,
    env: Vec<String>,
    /// Cache volumes and where they go.
    caches: Vec<(String, String)>,
    timeout: Duration,
    /// Its standard output is a report: kept apart from the log, and the workspace read-only.
    report: bool,
    /// It runs with no network, and not the run's.
    offline: bool,
}

/// What a step's end does to the run: `Some` ends it here. A failure that the run goes on
/// past (`continue`) is kept in `failed`, to be the run's state at the end. A cancel always ends.
fn after(state: State, on_failure: &str, failed: &mut Option<State>) -> Option<State> {
    match (state, on_failure) {
        (State::Success, _) => None,
        (State::Cancelled, _) => Some(state),
        (_, "ignore") => None,
        (_, "continue") => {
            failed.get_or_insert(state);
            None
        }
        _ => Some(state),
    }
}

impl Executor {
    pub async fn connect(runner_id: i64, options: &RunOptions) -> anyhow::Result<Self> {
        // `DOCKER_HOST` selects another socket, such as a rootless Docker or Podman.
        let docker = Docker::connect_with_defaults()?
            .negotiate_version()
            .await
            .context("cannot reach the container runtime")?;
        // Asked for and absent must stop the runner, never fall back to a weaker one.
        if let Some(name) = &options.runtime {
            let known = docker.info().await?.runtimes.unwrap_or_default();
            anyhow::ensure!(
                known.contains_key(name),
                "the container daemon has no runtime named {name:?}"
            );
        }
        // The runner ID is unique per server only, so the daemon's runners are told apart
        // by the data directory as well.
        let dir = std::fs::canonicalize(&options.data_dir)?;
        let suffix = short_hash(dir.as_os_str().as_encoded_bytes());
        Ok(Self {
            docker,
            owner: format!("{runner_id}-{suffix}"),
            stop_grace: i32::try_from(options.stop_grace).unwrap_or(i32::MAX),
            step_timeout: Duration::from_secs(options.step_timeout),
            allow_local_images: options.allow_local_images,
            runtime: options.runtime.clone(),
            subnets: match &options.run_subnets {
                Some(range) => run_subnets(range)?,
                None => Vec::new(),
            },
            memory: i64::from(options.memory_mb) * 1024 * 1024,
            nano_cpus: i64::from(options.cpus) * 1_000_000_000,
        })
    }

    /// Removes containers, networks and volumes this runner created, for one run or all.
    pub async fn remove_leftovers(&self, run_id: Option<i64>) -> anyhow::Result<()> {
        let mut labels = vec![format!("{RUNNER_LABEL}={}", self.owner)];
        if let Some(run_id) = run_id {
            labels.push(format!("{RUN_LABEL}={run_id}"));
        }
        let filters = HashMap::from([("label", labels)]);
        let containers = self
            .docker
            .list_containers(Some(
                ListContainersOptionsBuilder::new()
                    .all(true)
                    .filters(&filters)
                    .build(),
            ))
            .await?;
        for id in containers.into_iter().filter_map(|c| c.id) {
            self.remove_container(&id).await;
        }
        let networks = self
            .docker
            .list_networks(Some(
                ListNetworksOptionsBuilder::new().filters(&filters).build(),
            ))
            .await?;
        for name in networks.into_iter().filter_map(|n| n.name) {
            if let Err(error) = self.docker.remove_network(&name).await {
                tracing::warn!(%error, %name, "cannot remove network");
            }
        }
        let volumes = self
            .docker
            .list_volumes(Some(
                ListVolumesOptionsBuilder::new().filters(&filters).build(),
            ))
            .await?;
        for volume in volumes.volumes.unwrap_or_default() {
            if let Err(error) = self
                .docker
                .remove_volume(
                    &volume.name,
                    None::<bollard::query_parameters::RemoveVolumeOptions>,
                )
                .await
            {
                tracing::warn!(%error, name = volume.name, "cannot remove volume");
            }
        }
        Ok(())
    }

    async fn remove_container(&self, id: &str) {
        // `v` also removes the anonymous volumes an image declares.
        let options = RemoveContainerOptionsBuilder::new()
            .force(true)
            .v(true)
            .build();
        if let Err(error) = self.docker.remove_container(id, Some(options)).await {
            tracing::warn!(%error, id, "cannot remove container");
        }
    }

    /// Runs the job and reports it. Nothing is left behind, whatever happens.
    pub async fn execute(&self, server: &Server, job: Job, mut cancel: watch::Receiver<bool>) {
        let run_id = job.run_id;
        let outcome = self.steps(server, &job, &mut cancel).await;
        if let Err(error) = self.remove_leftovers(Some(run_id)).await {
            tracing::error!(error = format!("{error:#}"), run_id, "cleanup failed");
        }
        let finish = match outcome {
            Ok(state) => Finish {
                state,
                error: String::new(),
            },
            Err(error) if error.downcast_ref::<Gone>().is_some() => return,
            Err(error) => {
                tracing::warn!(error = format!("{error:#}"), run_id, "run failed");
                Finish {
                    state: State::Failure,
                    error: format!("{error:#}"),
                }
            }
        };
        let path = format!("runs/{run_id}/finish");
        if deliver(server, || server.post(&path).json(&finish))
            .await
            .is_err()
        {
            tracing::warn!(run_id, "the server no longer wants the result");
        }
    }

    async fn steps(
        &self,
        server: &Server,
        job: &Job,
        cancel: &mut watch::Receiver<bool>,
    ) -> anyhow::Result<State> {
        let name = format!("flowgrid-{}-{}", self.owner, job.run_id);
        let labels = HashMap::from([
            (RUNNER_LABEL.to_owned(), self.owner.clone()),
            (RUN_LABEL.to_owned(), job.run_id.to_string()),
        ]);
        let scope = Scope { name, labels };
        self.create_network(&scope).await?;
        self.docker
            .create_volume(VolumeCreateRequest {
                name: Some(scope.name.clone()),
                labels: Some(scope.labels.clone()),
                ..Default::default()
            })
            .await
            .context("cannot create the run's workspace")?;

        // One volume per project and directory, on this runner only.
        let mut volumes = Vec::new();
        for path in &job.cache {
            let name = format!(
                "flowgrid-cache-{}-{}-{}",
                self.owner,
                job.project_id,
                short_hash(path.as_bytes())
            );
            self.docker
                .create_volume(VolumeCreateRequest {
                    name: Some(name.clone()),
                    labels: Some(HashMap::from([(
                        CACHE_LABEL.to_owned(),
                        self.owner.clone(),
                    )])),
                    ..Default::default()
                })
                .await
                .context("cannot create a cache")?;
            volumes.push((name, path));
        }

        let mut env = clone::env();
        env.extend(clone::credential(&job.repo_url, &job.clone_token));
        // Without the checkout there is nothing to go on with.
        let mut on_failures = vec![String::new()];
        let mut containers = vec![anyhow::Ok(Container {
            image: clone::IMAGE.to_owned(),
            command: clone::command(&job.repo_url, &job.commit, job.depth),
            env,
            // Elsewhere, so that the checkout starts from an empty workspace.
            caches: volumes
                .iter()
                .enumerate()
                .map(|(i, (name, _))| (name.clone(), format!("/cache/{i}")))
                .collect(),
            timeout: self.step_timeout,
            report: false,
            offline: false,
        })];
        for step in &job.steps {
            let mut env: Vec<String> = [
                "CI=true",
                "GIT_CONFIG_COUNT=1",
                "GIT_CONFIG_KEY_0=safe.directory",
                "GIT_CONFIG_VALUE_0=/workspace",
            ]
            .map(String::from)
            .to_vec();
            // Values from the repository, such as a branch name, are only ever values.
            env.extend(job.env.iter().map(|(k, v)| format!("{k}={v}")));
            let built = if step.uses.is_empty() {
                // The script is an argument, never spliced into the wrapper. The umask lets
                // later steps of another user change what this one wrote.
                let command = [
                    "/bin/sh",
                    "-c",
                    r#"umask 000; exec /bin/sh -e -c "$1""#,
                    "sh",
                    &step.script,
                ]
                .map(String::from)
                .to_vec();
                Ok(native::Action {
                    image: step.image.clone(),
                    command,
                    env: Vec::new(),
                    report: false,
                })
            } else {
                native::action(&step.uses, &step.with, &step.headers, |name| {
                    std::env::var(name).ok()
                })
            };
            // A step this runner cannot build fails as that step, and `on_failure` applies.
            containers.push(built.map(|built| {
                let caches = step_caches(&built.env, &volumes);
                Container {
                    image: built.image,
                    command: built.command,
                    // Last, so that nothing of the run's can stand in for them.
                    env: env.into_iter().chain(built.env).collect(),
                    caches,
                    timeout: step.timeout_secs.map_or(self.step_timeout, |s| {
                        self.step_timeout.min(Duration::from_secs(s))
                    }),
                    report: built.report,
                    offline: native::offline(&step.uses),
                }
            }));
            on_failures.push(step.on_failure.clone());
        }

        let mut failed = None;
        for (idx, (container, on_failure)) in containers.into_iter().zip(on_failures).enumerate() {
            if *cancel.borrow() {
                return Ok(State::Cancelled);
            }
            let path = format!("runs/{}/steps/{idx}", job.run_id);
            let report = |state, exit_code| StepReport { state, exit_code };
            let running = report(State::Running, None);
            deliver(server, || server.post(&path).json(&running))
                .await
                .map_err(|_| Gone)?;

            let mut log = Log {
                path: format!("{path}/log"),
                bytes: Vec::new(),
                sent: 0,
                report: None,
            };
            let step_name = format!("{}-{idx}", scope.name);
            let deadline = container.as_ref().ok().map(|c| Instant::now() + c.timeout);
            let result = match container {
                Ok(container) => {
                    log.report = container.report.then(Vec::new);
                    self.step(server, &step_name, &scope, container, &mut log, cancel)
                        .await
                }
                Err(error) => Err(error),
            };
            let (mut state, exit_code) = match &result {
                Err(error) if error.downcast_ref::<Gone>().is_some() => return Err(Gone.into()),
                Ok(done) => *done,
                Err(error) => {
                    // The reason, such as an image that does not exist, belongs in the log.
                    log.push(format!("flowgrid: {error:#}\n").as_bytes());
                    (State::Failure, None)
                }
            };
            // A scanner that ran to its end has a report, and the step is not done until the
            // server has taken it.
            if let (State::Success, Some(found), Some(deadline)) =
                (state, log.report.take(), deadline)
            {
                let report = format!("{path}/report");
                let (taken, why) = take_report(server, &report, found, cancel, deadline).await?;
                if let Some(why) = why {
                    log.push(format!("flowgrid: {why}\n").as_bytes());
                }
                state = taken;
            }
            // The whole log arrives before the step is reported done.
            while !log.flush(server).await.map_err(|_| Gone)? {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            let done = report(state, exit_code);
            deliver(server, || server.post(&path).json(&done))
                .await
                .map_err(|_| Gone)?;
            if let Some(end) = after(state, &on_failure, &mut failed) {
                return Ok(end);
            }
        }
        Ok(failed.unwrap_or(State::Success))
    }

    /// A step's image must be pullable, so that a pipeline cannot run whatever happens to
    /// be on the host, such as an image built there for another project. Only our pinned
    /// clone image, or `--allow-local-images`, uses a local copy unasked.
    /// The daemon picks the addresses, unless the operator gave a range: then the first /28 of
    /// it that is free. The daemon refuses a taken one, so two runs never share a subnet.
    async fn create_network(&self, scope: &Scope) -> anyhow::Result<()> {
        let request = |subnet: Option<&String>| NetworkCreateRequest {
            name: scope.name.clone(),
            labels: Some(scope.labels.clone()),
            ipam: subnet.map(|subnet| Ipam {
                config: Some(vec![IpamConfig {
                    subnet: Some(subnet.clone()),
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            ..Default::default()
        };
        if self.subnets.is_empty() {
            self.docker.create_network(request(None)).await.context(
                "cannot create the run's network (if Docker's address pools are used up, \
                 set FLOWGRID_RUN_SUBNETS on the runner)",
            )?;
            return Ok(());
        }
        for subnet in &self.subnets {
            match self.docker.create_network(request(Some(subnet))).await {
                Ok(_) => return Ok(()),
                Err(error) if error.to_string().contains("overlaps") => {}
                Err(error) => return Err(error).context("cannot create the run's network"),
            }
        }
        bail!("cannot create the run's network: every subnet of FLOWGRID_RUN_SUBNETS is in use")
    }

    async fn pull(&self, image: &str) -> anyhow::Result<()> {
        if (self.allow_local_images || image == clone::IMAGE)
            && self
                .docker
                .inspect_image(
                    image,
                    None::<bollard::query_parameters::InspectImageOptions>,
                )
                .await
                .is_ok()
        {
            return Ok(());
        }
        // Without a tag or digest the API would pull every tag.
        let name = image.rsplit('/').next().unwrap_or(image);
        let reference = if name.contains([':', '@']) {
            image.to_owned()
        } else {
            format!("{image}:latest")
        };
        let options = CreateImageOptionsBuilder::new()
            .from_image(&reference)
            .build();
        self.docker
            .create_image(Some(options), None, None)
            .try_collect::<Vec<_>>()
            .await
            .with_context(|| format!("cannot pull {image}"))?;
        Ok(())
    }

    async fn step(
        &self,
        server: &Server,
        name: &str,
        scope: &Scope,
        container: Container,
        log: &mut Log,
        cancel: &mut watch::Receiver<bool>,
    ) -> anyhow::Result<(State, Option<i64>)> {
        let deadline = Instant::now() + container.timeout;
        tokio::select! {
            result = self.pull(&container.image) => result?,
            () = cancelled(cancel) => return Ok((State::Cancelled, None)),
            () = tokio::time::sleep_until(deadline) => return Ok((State::TimedOut, None)),
        }
        let mut command = container.command.into_iter();
        let read_only = container.report;
        let mounts = std::iter::once((scope.name.clone(), WORKSPACE.to_owned()))
            .chain(container.caches)
            .map(|(source, target)| Mount {
                typ: Some(MountType::VOLUME),
                read_only: Some(read_only && target == WORKSPACE),
                source: Some(source),
                target: Some(target),
                ..Default::default()
            })
            .collect();
        let body = ContainerCreateBody {
            image: Some(container.image),
            entrypoint: Some(command.by_ref().take(1).collect()),
            cmd: Some(command.collect()),
            env: Some(container.env),
            working_dir: Some(WORKSPACE.to_owned()),
            labels: Some(scope.labels.clone()),
            // Nothing here comes from the repository or the project. No step can ask for more.
            host_config: Some(HostConfig {
                privileged: Some(false),
                runtime: self.runtime.clone(),
                cap_drop: Some(vec!["ALL".to_owned()]),
                security_opt: Some(vec!["no-new-privileges".to_owned()]),
                network_mode: Some(if container.offline {
                    "none".to_owned()
                } else {
                    scope.name.clone()
                }),
                mounts: Some(mounts),
                memory: Some(self.memory),
                memory_swap: Some(self.memory),
                nano_cpus: Some(self.nano_cpus),
                pids_limit: Some(PIDS_LIMIT),
                // The daemon keeps its own copy of the output, on the host's disk.
                log_config: Some(HostConfigLogConfig {
                    typ: Some("json-file".to_owned()),
                    config: Some(HashMap::from([
                        // A report is read as it is written: rotation must not overtake it.
                        (
                            "max-size".to_owned(),
                            if container.report { "64m" } else { "16m" }.to_owned(),
                        ),
                        ("max-file".to_owned(), "2".to_owned()),
                    ])),
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let options = CreateContainerOptionsBuilder::new().name(name).build();
        self.docker.create_container(Some(options), body).await?;
        self.docker.start_container(name, None).await?;

        let options = LogsOptionsBuilder::new()
            .follow(true)
            .stdout(true)
            .stderr(true)
            .build();
        let mut output = self.docker.logs(name, Some(options));
        let mut tick = tokio::time::interval(Duration::from_millis(300));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut stopping: Option<State> = None;
        let mut stopper = tokio::task::JoinSet::new();
        loop {
            let reason = tokio::select! {
                chunk = output.next() => match chunk {
                    Some(chunk) => {
                        route(chunk?, log);
                        continue;
                    }
                    None => break,
                },
                _ = tick.tick() => {
                    if log.flush(server).await.is_err() {
                        bail!(Gone);
                    }
                    continue;
                }
                () = cancelled(cancel), if stopping.is_none() => State::Cancelled,
                () = tokio::time::sleep_until(deadline), if stopping.is_none() => State::TimedOut,
            };
            stopping = Some(reason);
            // The stop signal now, and a kill if the step is still there after the grace period.
            let docker = self.docker.clone();
            let (name, grace) = (name.to_owned(), self.stop_grace);
            stopper.spawn(async move {
                let options = StopContainerOptionsBuilder::new().t(grace).build();
                if let Err(error) = docker.stop_container(&name, Some(options)).await {
                    tracing::warn!(%error, "cannot stop container");
                }
            });
        }
        while stopper.join_next().await.is_some() {}
        let exit_code = self
            .docker
            .inspect_container(name, None)
            .await?
            .state
            .and_then(|s| s.exit_code);
        self.remove_container(name).await;
        let state = match stopping {
            Some(reason) => reason,
            None if exit_code == Some(0) => State::Success,
            None => State::Failure,
        };
        Ok((state, exit_code))
    }
}

/// Where a container's output goes. A report step's standard output is its report, at most one
/// byte more than a report may have, so that too much is seen. All else is the log.
fn route(chunk: LogOutput, log: &mut Log) {
    match (chunk, &mut log.report) {
        (LogOutput::StdOut { message }, Some(report)) => {
            let room = (REPORT_CAP + 1).saturating_sub(report.len());
            report.extend_from_slice(&message[..message.len().min(room)]);
        }
        (chunk, _) => log.push(&chunk.into_bytes()),
    }
}

/// Gives the server a scanner's report. `Ok(Err(why))`: it is not one the server takes.
async fn send_report(
    server: &Server,
    path: &str,
    report: Vec<u8>,
) -> anyhow::Result<Result<(), String>> {
    if report.len() > REPORT_CAP {
        return Ok(Err(format!(
            "the report is over {} MiB",
            REPORT_CAP / (1024 * 1024)
        )));
    }
    loop {
        let request = server.post(path).body(report.clone());
        if let Some(response) = server.send(request).await.map_err(|_| Gone)?
            && let Ok(reply) = response.json::<ReportReply>().await
        {
            return Ok(match reply.refused.as_str() {
                "" => Ok(()),
                why => Err(format!("the server refused the report: {why}")),
            });
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// [`send_report`] for as long as the step may still run: a run that is cancelled, or a step
/// whose time is up, does not wait for a server that cannot take the report. The step's state
/// after it, and what to say in the log.
async fn take_report(
    server: &Server,
    path: &str,
    report: Vec<u8>,
    cancel: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> anyhow::Result<(State, Option<String>)> {
    Ok(tokio::select! {
        sent = send_report(server, path, report) => match sent? {
            Ok(()) => (State::Success, None),
            Err(why) => (State::Failure, Some(why)),
        },
        () = cancelled(cancel) => (State::Cancelled, None),
        () = tokio::time::sleep_until(deadline) => {
            let why = "the server did not take the report in the step's time";
            (State::TimedOut, Some(why.to_owned()))
        }
    })
}

/// A cache is a path the pipeline wrote, which a symlink can turn into /usr/local/bin. A step
/// whose own env holds a key, such as zscan's or qa-sephire's, gets none, so there is nowhere
/// for it to put a program that reads the key back.
fn step_caches(built_env: &[String], volumes: &[(String, &String)]) -> Vec<(String, String)> {
    if built_env.is_empty() {
        volumes
            .iter()
            .map(|(name, path)| (name.clone(), format!("{WORKSPACE}/{path}")))
            .collect()
    } else {
        Vec::new()
    }
}

/// The /28s of an IPv4 range from /16 to /28.
fn run_subnets(range: &str) -> anyhow::Result<Vec<String>> {
    let parsed = range.split_once('/').and_then(|(ip, bits)| {
        Some((
            u32::from(ip.parse::<Ipv4Addr>().ok()?),
            bits.parse::<u32>().ok()?,
        ))
    });
    let Some((start, bits @ 16..=28)) = parsed else {
        bail!("FLOWGRID_RUN_SUBNETS: an IPv4 range from /16 to /28, such as 10.250.200.0/24");
    };
    anyhow::ensure!(
        start & (u32::MAX >> bits) == 0,
        "FLOWGRID_RUN_SUBNETS: {range} does not start on a /{bits} boundary"
    );
    Ok((0..1_u32 << (28 - bits))
        .map(|n| format!("{}/28", Ipv4Addr::from(start + n * 16)))
        .collect())
}

fn short_hash(data: &[u8]) -> String {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, data);
    digest.as_ref()[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The server no longer wants this run from us.
#[derive(Debug)]
struct Gone;

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the run is no longer ours")
    }
}

impl std::error::Error for Gone {}

#[cfg(test)]
mod tests {
    use super::{State, after, run_subnets, step_caches};

    #[tokio::test]
    async fn a_report_is_the_standard_output_alone_and_is_sent_to_the_server() {
        use super::{Instant, Log, REPORT_CAP, Server, route, send_report, take_report};
        use bollard::container::LogOutput;
        use std::time::Duration;

        let mut log = Log {
            path: String::new(),
            bytes: Vec::new(),
            sent: 0,
            report: Some(Vec::new()),
        };
        let out = |message: &'static str| LogOutput::StdOut {
            message: message.into(),
        };
        route(out("{\"runs\""), &mut log);
        let message = "scanning".into();
        route(LogOutput::StdErr { message }, &mut log);
        route(out(":[]}"), &mut log);
        assert_eq!(log.report.as_deref(), Some(&br#"{"runs":[]}"#[..]));
        assert_eq!(log.bytes, b"scanning");
        let message = vec![b'x'; REPORT_CAP + 10].into();
        route(LogOutput::StdOut { message }, &mut log);
        let kept = log.report.take().unwrap();
        assert_eq!(kept.len(), REPORT_CAP + 1, "enough to see it is too much");

        let app = axum::Router::new()
            .route(
                "/api/v1/runner/r",
                axum::routing::post(|body: String| async move {
                    let refused = if body == "{}" { "" } else { "not a report" };
                    axum::Json(serde_json::json!({ "refused": refused }))
                }),
            )
            // An answer that is none: the report is sent again and again.
            .route(
                "/api/v1/runner/down",
                axum::routing::post(|| async { "no" }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Server {
            client: reqwest::Client::new(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            credential: "c".to_owned(),
        };
        tokio::spawn(async move { axum::serve(listener, app).await });
        let send = |report: &[u8]| send_report(&server, "r", report.to_vec());
        assert_eq!(send(b"{}").await.unwrap(), Ok(()));
        let why = send(b"[]").await.unwrap().unwrap_err();
        assert!(why.contains("not a report"), "{why}");
        assert!(send(&kept).await.unwrap().unwrap_err().contains("MiB"));

        // Neither a cancel nor the step's own time waits for that server.
        let (stop, mut cancel) = tokio::sync::watch::channel(false);
        let soon = Instant::now() + Duration::from_millis(50);
        let ended = take_report(&server, "down", b"{}".to_vec(), &mut cancel, soon).await;
        assert_eq!(ended.unwrap().0, State::TimedOut);
        stop.send(true).unwrap();
        let late = Instant::now() + Duration::from_secs(60);
        let ended = take_report(&server, "down", b"{}".to_vec(), &mut cancel, late).await;
        assert_eq!(ended.unwrap(), (State::Cancelled, None));
    }

    #[test]
    fn a_step_with_its_own_key_gets_no_cache() {
        let cache = "c".to_owned();
        let path = "deps".to_owned();
        let volumes = [(cache.clone(), &path)];
        assert_eq!(
            step_caches(&[], &volumes),
            [(cache.clone(), "/workspace/deps".to_owned())],
            "a script step mounts its caches"
        );
        assert_eq!(
            step_caches(&["FG_KEY=x".to_owned()], &volumes),
            [],
            "a step with its own env (zscan, qa-sephire) mounts none, \
             so a symlink in a cache cannot shadow a program it runs"
        );
    }

    #[test]
    fn a_range_is_cut_into_28s() {
        let all = run_subnets("10.250.200.0/24").unwrap();
        assert_eq!(all.len(), 16);
        assert_eq!(all[1], "10.250.200.16/28");
        assert_eq!(all[15], "10.250.200.240/28");
        assert_eq!(run_subnets("10.0.0.16/28").unwrap(), ["10.0.0.16/28"]);
        for bad in [
            "10.0.0.0/29",
            "10.0.0.0/8",
            "10.0.0.1/24",
            "10.0.0.0",
            "fd00::/24",
            "",
        ] {
            assert!(run_subnets(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_failure_stops_goes_on_or_is_ignored() {
        let mut failed = None;
        for (state, how) in [(State::Success, ""), (State::Failure, "ignore")] {
            assert_eq!(after(state, how, &mut failed), None);
        }
        assert_eq!(failed, None);
        assert_eq!(after(State::TimedOut, "continue", &mut failed), None);
        assert_eq!(after(State::Failure, "continue", &mut failed), None);
        assert_eq!(
            failed,
            Some(State::TimedOut),
            "the first failure is the run's"
        );
        for how in ["", "continue", "ignore"] {
            assert_eq!(
                after(State::Cancelled, how, &mut failed),
                Some(State::Cancelled)
            );
        }
        assert_eq!(after(State::Failure, "", &mut failed), Some(State::Failure));
    }
}
