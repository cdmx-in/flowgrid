//! The container executor: a network and a workspace volume per run, a container per step.

use super::{Refused, RunOptions, Server, archive, clone, keep, native};
use crate::mask::{self, Masker};
use crate::protocol::{
    ARTIFACT_ENTRIES, Finish, Job, LOG_CAP, LOG_CHUNK, LogReply, Login, REPORT_CAP, ReportReply,
    State, StepReport,
};
use anyhow::{Context, bail};
use bollard::Docker;
use bollard::auth::DockerCredentials;
use bollard::container::LogOutput;
use bollard::models::{
    ContainerCreateBody, HostConfig, HostConfigLogConfig, Ipam, IpamConfig, Mount, MountType,
    NetworkCreateRequest, VolumeCreateRequest,
};
use bollard::query_parameters::{
    AttachContainerOptionsBuilder, CreateContainerOptionsBuilder, CreateImageOptionsBuilder,
    ListContainersOptionsBuilder, ListNetworksOptionsBuilder, ListVolumesOptionsBuilder,
    LogsOptionsBuilder, RemoveContainerOptionsBuilder, StopContainerOptionsBuilder,
    WaitContainerOptions,
};
use futures_util::{StreamExt, TryStreamExt};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

const WORKSPACE: &str = "/workspace";
const PIDS_LIMIT: i64 = 1024;
const RUNNER_LABEL: &str = "flowgrid.runner";
const RUN_LABEL: &str = "flowgrid.run";
/// Caches outlive runs, so they do not carry [`RUNNER_LABEL`].
const CACHE_LABEL: &str = "flowgrid.cache";
/// Cache volumes a runner keeps of one project: past it, those unused the longest go.
// ponytail: a count, not bytes: a cache has no size limit.
const MAX_CACHES: usize = 32;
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
    /// Where a step's kept files wait to be uploaded, and when each cache was last used.
    data_dir: PathBuf,
    /// The cache volumes that the runs under way use, by run.
    in_use: tokio::sync::Mutex<Vec<(i64, String)>>,
}

/// A step's output on its way to the server. Kept until the server has it.
struct Log<'a> {
    path: String,
    /// Masked: offsets count these bytes, not what the step printed.
    bytes: Vec<u8>,
    sent: usize,
    /// For a step whose standard output is a report: that output, kept apart from the log.
    report: Option<Vec<u8>>,
    masker: &'a Masker,
    stream: mask::Stream,
}

impl Log<'_> {
    fn push(&mut self, data: &[u8]) {
        let mut masked = Vec::new();
        self.masker.push(&mut self.stream, data, &mut masked);
        self.keep(&masked);
    }

    /// The step is over: what was held back as the start of a secret goes too.
    fn end(&mut self) {
        let mut masked = Vec::new();
        self.masker.end(&mut self.stream, &mut masked);
        self.keep(&masked);
    }

    fn keep(&mut self, data: &[u8]) {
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

/// What the run page says when the server had no room for a step's files.
const NOT_KEPT: &str = "Files this run was to keep were not: the server had no room for them. The \
                        log of the step says why.";

/// Sends until the server has it, however long the server is away, unless the run is to stop.
async fn deliver(
    server: &Server,
    cancel: &mut watch::Receiver<bool>,
    request: impl Fn() -> reqwest::RequestBuilder,
) -> Result<(), Refused> {
    unless_stopped(cancel, async {
        while server.send(request()).await?.is_none() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(())
    })
    .await
}

/// How long what is unsent may still take once the run is to stop. Then it is dropped.
const LAST_WORDS: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// `send` to its end, but for no longer than [`LAST_WORDS`] once the run is to stop: a server
/// that cannot take it would otherwise hold the run, and the runner, for ever.
async fn unless_stopped(
    cancel: &mut watch::Receiver<bool>,
    send: impl Future<Output = Result<(), Refused>>,
) -> Result<(), Refused> {
    tokio::select! {
        sent = send => sent,
        () = async {
            cancelled(cancel).await;
            tokio::time::sleep(LAST_WORDS).await;
        } => {
            tracing::warn!("the run is to stop and the server does not take what it has: dropped");
            Ok(())
        }
    }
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

/// What a failed pull with no login says beside the runtime's own words, when those are a
/// registry's refusal.
fn unsigned_hint(error: &str) -> &'static str {
    let error = error.to_ascii_lowercase();
    let refusals = [
        "unauthorized",
        "denied",
        "authentication required",
        "no basic auth",
        "may require",
    ];
    if refusals.iter().any(|words| error.contains(words)) {
        " (no registry login of this project covers this image, or this runner serves every \
         project and is sent none: an administrator grants one, or limits the runner)"
    } else {
        ""
    }
}

struct Container<'a> {
    login: Option<&'a Login>,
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
    /// It scans the folder above the workspace: see [`native::from_above`].
    from_above: bool,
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
        keep::remove_stale(&dir);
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
            data_dir: dir,
            in_use: Default::default(),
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
        match self.docker.remove_container(id, Some(options)).await {
            // Never made, or removed already.
            Ok(())
            | Err(bollard::errors::Error::DockerResponseServerError {
                status_code: 404, ..
            }) => {}
            Err(error) => tracing::warn!(%error, id, "cannot remove container"),
        }
    }

    /// Runs the job and reports it. Nothing is left behind, whatever happens.
    pub async fn execute(&self, server: &Server, job: Job, mut cancel: watch::Receiver<bool>) {
        let run_id = job.run_id;
        // One for the whole run: a step may print what an earlier one saved.
        let mut full = false;
        let (masker, outcome) = match Masker::new(job.masked()) {
            Ok(masker) => {
                let outcome = self
                    .steps(server, &job, &masker, &mut cancel, &mut full)
                    .await;
                (masker, outcome)
            }
            // Nothing runs that could not be masked.
            Err(error) => (Masker::default(), Err(error.into())),
        };
        if let Err(error) = self.remove_leftovers(Some(run_id)).await {
            tracing::error!(error = format!("{error:#}"), run_id, "cleanup failed");
        }
        self.in_use.lock().await.retain(|(run, _)| *run != run_id);
        let mut finish = match outcome {
            Ok(state) => Finish {
                state,
                error: String::new(),
            },
            Err(error) if error.downcast_ref::<Gone>().is_some() => return,
            Err(error) => {
                let error = masker.text(&format!("{error:#}"));
                tracing::warn!(error, run_id, "run failed");
                Finish {
                    state: State::Failure,
                    error,
                }
            }
        };
        if full {
            finish.error = format!("{NOT_KEPT} {}", finish.error).trim_end().to_owned();
        }
        let path = format!("runs/{run_id}/finish");
        if deliver(server, &mut cancel, || server.post(&path).json(&finish))
            .await
            .is_err()
        {
            tracing::warn!(run_id, "the server no longer wants the result");
        }
    }

    /// The volumes of the job's cache directories: one for each, of this runner, project and
    /// ref. Then the project's volumes past [`MAX_CACHES`] are removed.
    async fn caches<'a>(&self, job: &'a Job) -> anyhow::Result<Vec<(String, &'a String)>> {
        let mut volumes = Vec::new();
        if job.cache.is_empty() {
            return Ok(volumes);
        }
        // Held to the end, so that no other run removes a volume while this one takes it.
        let mut in_use = self.in_use.lock().await;
        let used = self.data_dir.join("caches");
        for path in &job.cache {
            let name = cache_name(&self.owner, job.project_id, &job.cache_scope, path);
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
            // The file's time says when the volume was last used.
            if let Err(error) =
                std::fs::create_dir_all(&used).and_then(|()| std::fs::write(used.join(&name), ""))
            {
                tracing::warn!(%error, %name, "cannot note that a cache was used");
            }
            in_use.push((job.run_id, name.clone()));
            volumes.push((name, path));
        }
        if let Err(error) = self.trim_caches(job.project_id, &in_use).await {
            tracing::warn!(error = format!("{error:#}"), "cannot remove old caches");
        }
        Ok(volumes)
    }

    /// Only volumes this runner made for this project, by name, and none that a run uses.
    async fn trim_caches(&self, project: i64, in_use: &[(i64, String)]) -> anyhow::Result<()> {
        let label = format!("{CACHE_LABEL}={}", self.owner);
        let filters = HashMap::from([("label", vec![label])]);
        let listed = self
            .docker
            .list_volumes(Some(
                ListVolumesOptionsBuilder::new().filters(&filters).build(),
            ))
            .await?;
        let prefix = format!("flowgrid-cache-{}-{project}-", self.owner);
        let used = self.data_dir.join("caches");
        // A volume never noted, as one of an earlier version, counts as the oldest.
        let mut mine: Vec<_> = listed
            .volumes
            .unwrap_or_default()
            .into_iter()
            .map(|volume| volume.name)
            .filter(|name| name.starts_with(&prefix))
            .map(|name| {
                let at = std::fs::metadata(used.join(&name)).and_then(|m| m.modified());
                (at.ok(), name)
            })
            .collect();
        mine.sort();
        let over = mine.len().saturating_sub(MAX_CACHES);
        let idle = mine
            .into_iter()
            .filter(|(_, name)| !in_use.iter().any(|(_, held)| held == name));
        for (_, name) in idle.take(over) {
            let options = None::<bollard::query_parameters::RemoveVolumeOptions>;
            match self.docker.remove_volume(&name, options).await {
                Ok(()) => drop(std::fs::remove_file(used.join(&name))),
                Err(error) => tracing::warn!(%error, %name, "cannot remove a cache"),
            }
        }
        Ok(())
    }

    async fn steps(
        &self,
        server: &Server,
        job: &Job,
        masker: &Masker,
        cancel: &mut watch::Receiver<bool>,
        // Set when the server had no room for a step's files.
        full: &mut bool,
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

        let volumes = self.caches(job).await?;

        let mut env = clone::env();
        env.extend(clone::credential(&job.repo_url, &job.clone_token));
        // Without the checkout there is nothing to go on with.
        let mut on_failures = vec![String::new()];
        let mut containers = vec![anyhow::Ok(Container {
            login: None,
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
            from_above: false,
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
            // A step the server refused does not start.
            let built = match step.refused.as_str() {
                "" => built,
                why => Err(anyhow::anyhow!("{why}")),
            };
            // A step this runner cannot build fails as that step, and `on_failure` applies.
            containers.push(built.map(|built| {
                let caches = step_caches(&built.env, &volumes);
                let secrets = step.secrets.iter();
                let secrets = secrets.map(|secret| format!("{}={}", secret.name, secret.value));
                Container {
                    login: step.login.as_ref(),
                    image: built.image,
                    command: built.command,
                    // Last, so that nothing of the run's can stand in for them.
                    env: env.into_iter().chain(built.env).chain(secrets).collect(),
                    caches,
                    timeout: step.timeout_secs.map_or(self.step_timeout, |s| {
                        self.step_timeout.min(Duration::from_secs(s))
                    }),
                    report: built.report,
                    offline: native::offline(&step.uses),
                    from_above: native::from_above(&step.uses),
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
            deliver(server, cancel, || server.post(&path).json(&running))
                .await
                .map_err(|_| Gone)?;

            let mut log = Log {
                path: format!("{path}/log"),
                bytes: Vec::new(),
                sent: 0,
                report: None,
                masker,
                stream: mask::Stream::default(),
            };
            let step_name = format!("{}-{idx}", scope.name);
            let deadline = container.as_ref().ok().map(|c| Instant::now() + c.timeout);
            // The checkout keeps nothing.
            let paths = idx
                .checked_sub(1)
                .and_then(|i| job.steps.get(i))
                .map_or(&[][..], |step| &step.artifacts);
            let mut caches = Vec::new();
            let result = match container {
                Ok(container) => {
                    log.report = container.report.then(Vec::new);
                    if !paths.is_empty() {
                        caches.clone_from(&container.caches);
                    }
                    self.step(server, &step_name, &scope, container, &mut log, cancel)
                        .await
                }
                Err(error) => Err(error),
            };
            let (mut state, mut exit_code) = match &result {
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
            // A failed step's files are kept too, such as its test report. These two states
            // with no error mean that the step's container ran.
            if !paths.is_empty()
                && result.is_ok()
                && matches!(state, State::Success | State::Failure)
            {
                let kept = Kept {
                    name: format!("{step_name}-files"),
                    step_path: &path,
                    volume: &scope.name,
                    caches,
                    paths,
                    max: job.artifact_max,
                };
                match self.keep(server, &scope, kept, &mut log, cancel).await {
                    Ok(false) => {}
                    Ok(true) => (state, exit_code) = (State::Cancelled, None),
                    Err(error) if error.downcast_ref::<Gone>().is_some() => {
                        return Err(Gone.into());
                    }
                    // A full server is not the step's failure.
                    Err(error) if error.downcast_ref::<NoRoom>().is_some() => {
                        log.push(format!("flowgrid: {error}\n").as_bytes());
                        *full = true;
                    }
                    Err(error) => {
                        log.push(
                            format!("flowgrid: cannot keep the files: {error:#}\n").as_bytes(),
                        );
                        // What the step was to leave is part of what it was to do.
                        if state == State::Success {
                            (state, exit_code) = (State::Failure, None);
                        }
                    }
                }
            }
            log.end();
            // The whole log arrives before the step is reported done.
            unless_stopped(cancel, async {
                while !log.flush(server).await? {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Ok(())
            })
            .await
            .map_err(|_| Gone)?;
            let done = report(state, exit_code);
            deliver(server, cancel, || server.post(&path).json(&done))
                .await
                .map_err(|_| Gone)?;
            if let Some(end) = after(state, &on_failure, &mut failed) {
                return Ok(end);
            }
        }
        Ok(failed.unwrap_or(State::Success))
    }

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

    /// A step's image is pulled before the step, with the run's login or none. The pull is no
    /// wall between the projects of one runner: what its daemon holds, a project it serves can
    /// run, by digest or through a registry of its own that names the same content. So a login
    /// goes only to a runner limited to named projects. Our pinned clone image, and with
    /// `--allow-local-images` any image, is used from the daemon where it is there.
    async fn pull(&self, image: &str, login: Option<&Login>) -> anyhow::Result<()> {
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
        let credentials = login.map(|login| DockerCredentials {
            username: Some(login.username.clone()),
            password: Some(login.password.clone()),
            serveraddress: Some(login.registry.clone()),
            ..Default::default()
        });
        let refused = |error: bollard::errors::Error| {
            let hint = match login {
                None => unsigned_hint(&error.to_string()),
                Some(_) => "",
            };
            anyhow::Error::new(error).context(format!("cannot pull {image}{hint}"))
        };
        // Docker signs a mirror's requests with the same login as Docker Hub's.
        if login.is_some_and(|login| login.registry == "docker.io")
            && let Ok(info) = self.docker.info().await
            && info
                .registry_config
                .and_then(|config| config.mirrors)
                .is_some_and(|mirrors| !mirrors.is_empty())
        {
            tracing::warn!(
                "this runner's daemon has a registry mirror, which with the classic image store is sent the Docker Hub login"
            );
        }
        let options = CreateImageOptionsBuilder::new()
            .from_image(&reference)
            .build();
        self.docker
            .create_image(Some(options), None, credentials)
            .try_collect::<Vec<_>>()
            .await
            .map_err(refused)?;
        Ok(())
    }

    async fn step(
        &self,
        server: &Server,
        name: &str,
        scope: &Scope,
        container: Container<'_>,
        log: &mut Log<'_>,
        cancel: &mut watch::Receiver<bool>,
    ) -> anyhow::Result<(State, Option<i64>)> {
        let deadline = Instant::now() + container.timeout;
        tokio::select! {
            result = self.pull(&container.image, container.login) => result?,
            () = cancelled(cancel) => return Ok((State::Cancelled, None)),
            () = tokio::time::sleep_until(deadline) => return Ok((State::TimedOut, None)),
        }
        let mut command = container.command.into_iter();
        let read_only = container.report;
        let (workspace, start) = if container.from_above {
            (native::UNDER, native::ABOVE)
        } else {
            (WORKSPACE, WORKSPACE)
        };
        let mounts = std::iter::once((scope.name.clone(), workspace.to_owned()))
            .chain(container.caches)
            .map(|(source, target)| Mount {
                typ: Some(MountType::VOLUME),
                read_only: Some(read_only && target == workspace),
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
            working_dir: Some(start.to_owned()),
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
        // However watching it ends, the container goes: one left running could change the
        // workspace under the steps after it, and under the check before their files are packed.
        let result = self.watch(server, name, deadline, log, cancel).await;
        self.remove_container(name).await;
        if container.from_above {
            log.report = log.report.take().map(native::without_folder);
        }
        result
    }

    /// Starts a step's container and follows it to its end. The caller removes it.
    async fn watch(
        &self,
        server: &Server,
        name: &str,
        deadline: Instant,
        log: &mut Log<'_>,
        cancel: &mut watch::Receiver<bool>,
    ) -> anyhow::Result<(State, Option<i64>)> {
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
        // When the log stream ended. It can end while the step runs, as when the daemon
        // rotates its file, so only the container says that the step is over.
        let mut log_ended = None;
        let mut said_short = false;
        loop {
            let reason = tokio::select! {
                chunk = output.next(), if log_ended.is_none() => {
                    match chunk {
                        Some(chunk) => route(chunk?, log),
                        None => log_ended = Some(Instant::now()),
                    }
                    continue;
                }
                _ = tick.tick() => {
                    if let Some(at) = log_ended {
                        let seen = self.docker.inspect_container(name, None).await?.state;
                        // A step told to stop is not waited for: its container goes anyway.
                        if stopping.is_some() || seen.and_then(|s| s.running) != Some(true) {
                            break;
                        }
                        if !said_short && at.elapsed() >= Duration::from_secs(2) {
                            said_short = true;
                            log.push(b"flowgrid: the log ended before the step did: later output is missing\n");
                        }
                    }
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
fn route(chunk: LogOutput, log: &mut Log<'_>) {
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

/// The files to keep of one step.
struct Kept<'a> {
    /// Of the container that packs them.
    name: String,
    step_path: &'a str,
    /// The workspace volume.
    volume: &'a str,
    /// The step's cache volumes, so that a path inside one is found.
    caches: Vec<(String, String)>,
    paths: &'a [String],
    max: u64,
}

impl Executor {
    /// Packs and uploads the files a step named. `Ok(true)`: the run was cancelled meanwhile.
    async fn keep(
        &self,
        server: &Server,
        scope: &Scope,
        kept: Kept<'_>,
        log: &mut Log<'_>,
        cancel: &mut watch::Receiver<bool>,
    ) -> anyhow::Result<bool> {
        log.push(b"flowgrid: keeping files\n");
        if log.flush(server).await.is_err() {
            bail!(Gone);
        }
        self.pull(clone::IMAGE, None).await?;
        let result = tokio::select! {
            result = self.pack_and_send(server, scope, &kept, log) => result.map(|()| false),
            () = cancelled(cancel) => Ok(true),
            () = tokio::time::sleep(keep::TRANSFER) => Err(anyhow::anyhow!(
                "not done after {} seconds",
                keep::TRANSFER.as_secs()
            )),
        };
        self.remove_container(&kept.name).await;
        // Left when the look at the caches was interrupted.
        self.remove_container(&look(&kept.name)).await;
        result
    }

    /// A container of our own to read what a step left: no network, no capabilities, no
    /// environment of the run's, and everything it mounts read-only. The mounts are volumes and
    /// where each goes.
    async fn reader(
        &self,
        scope: &Scope,
        name: &str,
        command: Vec<String>,
        mounts: Vec<(String, String)>,
    ) -> anyhow::Result<()> {
        let mounts = mounts
            .into_iter()
            .map(|(source, target)| Mount {
                typ: Some(MountType::VOLUME),
                source: Some(source),
                target: Some(target),
                read_only: Some(true),
                ..Default::default()
            })
            .collect();
        let mut command = command.into_iter();
        let body = ContainerCreateBody {
            image: Some(clone::IMAGE.to_owned()),
            entrypoint: Some(command.by_ref().take(1).collect()),
            cmd: Some(command.collect()),
            working_dir: Some(WORKSPACE.to_owned()),
            labels: Some(scope.labels.clone()),
            host_config: Some(HostConfig {
                privileged: Some(false),
                runtime: self.runtime.clone(),
                cap_drop: Some(vec!["ALL".to_owned()]),
                security_opt: Some(vec!["no-new-privileges".to_owned()]),
                network_mode: Some("none".to_owned()),
                mounts: Some(mounts),
                memory: Some(self.memory),
                memory_swap: Some(self.memory),
                nano_cpus: Some(self.nano_cpus),
                pids_limit: Some(PIDS_LIMIT),
                // The output is the archive: the daemon must not copy it to the host's disk.
                log_config: Some(HostConfigLogConfig {
                    typ: Some("none".to_owned()),
                    config: None,
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let options = CreateContainerOptionsBuilder::new().name(name).build();
        self.docker.create_container(Some(options), body).await?;
        Ok(())
    }

    /// Waits for a started container, and whether it succeeded.
    async fn succeeded(&self, name: &str) -> anyhow::Result<bool> {
        let exit = self
            .docker
            .wait_container(name, None::<WaitContainerOptions>)
            .next()
            .await;
        match exit {
            Some(Ok(done)) => Ok(done.status_code == 0),
            Some(Err(bollard::errors::Error::DockerContainerWaitError { .. })) | None => Ok(false),
            Some(Err(error)) => Err(error.into()),
        }
    }

    /// The caches to mount for packing: all the step had, or none if the workspace could turn
    /// the path of one into another directory of the packing container.
    async fn safe_caches(
        &self,
        scope: &Scope,
        kept: &Kept<'_>,
        log: &mut Log<'_>,
    ) -> anyhow::Result<Vec<(String, String)>> {
        let caches = outer(&kept.caches);
        if caches.is_empty() {
            return Ok(caches);
        }
        let dirs = caches.iter().filter_map(|(_, target)| {
            let below = target.strip_prefix(WORKSPACE)?.strip_prefix('/')?;
            Some(below.to_owned())
        });
        let name = look(&kept.name);
        let workspace = vec![(kept.volume.to_owned(), WORKSPACE.to_owned())];
        self.reader(scope, &name, keep::plain_dirs(dirs), workspace)
            .await?;
        let plain = async {
            self.docker.start_container(&name, None).await?;
            self.succeeded(&name).await
        }
        .await;
        self.remove_container(&name).await;
        if plain? {
            return Ok(caches);
        }
        log.push(
            b"flowgrid: a cache's path is not a plain directory: files in caches are not kept\n",
        );
        Ok(Vec::new())
    }

    async fn pack_and_send(
        &self,
        server: &Server,
        scope: &Scope,
        kept: &Kept<'_>,
        log: &mut Log<'_>,
    ) -> anyhow::Result<()> {
        let mut mounts = vec![(kept.volume.to_owned(), WORKSPACE.to_owned())];
        mounts.extend(self.safe_caches(scope, kept, log).await?);
        let command = keep::command(ARTIFACT_ENTRIES, kept.max, kept.paths);
        self.reader(scope, &kept.name, command, mounts).await?;
        // Attached before the start, so that no output is missed.
        let options = AttachContainerOptionsBuilder::new()
            .stdout(true)
            .stderr(true)
            .stream(true)
            .build();
        let mut output = self
            .docker
            .attach_container(&kept.name, Some(options))
            .await?
            .output;
        self.docker.start_container(&kept.name, None).await?;
        let mut sink = keep::Sink::create(&self.data_dir, &kept.name, kept.max).await?;
        while let Some(chunk) = output.next().await {
            match chunk? {
                LogOutput::StdOut { message } => sink.write(&message).await?,
                other => log.push(&other.into_bytes()),
            }
        }
        if !self.succeeded(&kept.name).await? {
            bail!("packing failed");
        }
        let (file, size, sha256) = sink.close().await?;
        // Nothing matched: there is no archive.
        if size == 0 {
            return Ok(());
        }
        // Read as whatever unpacks it will read it, before anything is sent.
        let (read, limits) = (
            file.to_owned(),
            archive::Limits {
                bytes: kept.max,
                entries: ARTIFACT_ENTRIES,
            },
        );
        tokio::task::spawn_blocking(move || archive::check(std::fs::File::open(read)?, limits))
            .await??;
        match keep::upload(server, kept.step_path, file, size, &sha256).await? {
            keep::Sent::Kept => Ok(()),
            keep::Sent::Not(why) => bail!("the server did not take them: {why}"),
            keep::Sent::Full(why) => bail!(NoRoom(why)),
            keep::Sent::Gone => bail!(Gone),
        }
    }
}

/// The name of the container that looks at the cache paths before `packer` mounts them.
fn look(packer: &str) -> String {
    format!("{packer}-look")
}

/// The caches that are not inside another: a nested one's path is read inside its parent's
/// volume, which earlier runs wrote and which can hold a link there.
fn outer(caches: &[(String, String)]) -> Vec<(String, String)> {
    caches
        .iter()
        .filter(|(_, target)| {
            !caches
                .iter()
                .any(|(_, other)| target.starts_with(&format!("{other}/")))
        })
        .cloned()
        .collect()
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
    let mut hash = hex_sha256(data);
    hash.truncate(8);
    hash
}

fn hex_sha256(data: &[u8]) -> String {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, data);
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// A cache volume is one ref's. All of the hash: whoever pushes chooses the ref's name, and
/// must not find one that lands on another ref's volume.
fn cache_name(owner: &str, project: i64, scope: &str, path: &str) -> String {
    // Neither a ref's name nor a path holds a NUL.
    let hash = hex_sha256(format!("{scope}\0{path}").as_bytes());
    format!("flowgrid-cache-{owner}-{project}-{hash}")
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

/// The server had no room for a step's files, and says why.
#[derive(Debug)]
struct NoRoom(String);

impl std::fmt::Display for NoRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the files are not kept: {}", self.0)
    }
}

impl std::error::Error for NoRoom {}

#[cfg(test)]
mod tests {
    use super::{Container, Executor, Log, Scope, Server};
    use super::{State, after, deliver, outer, run_subnets, step_caches};
    use crate::mask::{self, Masker};
    use crate::protocol::{Job, JobStep, Secret};
    use axum::http::{Method, StatusCode, Uri};
    use bollard::Docker;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    /// A runner whose daemon and server are both `daemon`.
    async fn stand_in(daemon: axum::Router) -> anyhow::Result<(Executor, Server)> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = format!("http://{}", listener.local_addr()?);
        tokio::spawn(async move { axum::serve(listener, daemon).await });
        let executor = Executor {
            docker: Docker::connect_with_http(&address, 5, bollard::API_DEFAULT_VERSION)?,
            owner: String::new(),
            stop_grace: 1,
            step_timeout: Duration::from_secs(60),
            allow_local_images: true,
            runtime: None,
            subnets: Vec::new(),
            memory: 0,
            nano_cpus: 0,
            data_dir: std::path::PathBuf::new(),
            in_use: Default::default(),
        };
        let server = Server {
            client: super::super::client(&address, None)?,
            base: address,
            credential: String::new(),
        };
        Ok((executor, server))
    }

    fn container() -> Container<'static> {
        Container {
            login: None,
            image: "image".to_owned(),
            command: vec!["true".to_owned()],
            env: Vec::new(),
            caches: Vec::new(),
            timeout: Duration::from_secs(60),
            report: false,
            offline: false,
            from_above: false,
        }
    }

    fn new_log(masker: &Masker) -> Log<'_> {
        Log {
            path: String::new(),
            bytes: Vec::new(),
            sent: 0,
            report: None,
            masker,
            stream: mask::Stream::default(),
        }
    }

    #[tokio::test]
    async fn a_step_whose_log_ends_early_is_waited_for() -> anyhow::Result<()> {
        let looks = Arc::new(AtomicUsize::new(0));
        let daemon = axum::Router::new().fallback(move |uri: Uri| {
            let looks = looks.clone();
            async move {
                let path = uri.path();
                if path.ends_with("/create") {
                    (StatusCode::CREATED, r#"{"Id":"one","Warnings":[]}"#)
                } else if !path.ends_with("/json") {
                    // The log, too: it ends at once.
                    (StatusCode::OK, "")
                } else if looks.fetch_add(1, Ordering::SeqCst) < 10 {
                    // Still running, where the daemon says 0 for the exit code.
                    (StatusCode::OK, r#"{"State":{"Running":true,"ExitCode":0}}"#)
                } else {
                    (
                        StatusCode::OK,
                        r#"{"State":{"Running":false,"ExitCode":1}}"#,
                    )
                }
            }
        });
        let (executor, server) = stand_in(daemon).await?;
        let scope = Scope {
            name: String::new(),
            labels: std::collections::HashMap::new(),
        };
        let masker = Masker::default();
        let mut log = new_log(&masker);
        let (_sender, mut cancel) = tokio::sync::watch::channel(false);
        let ended = executor
            .step(&server, "step", &scope, container(), &mut log, &mut cancel)
            .await?;
        assert_eq!(ended, (State::Failure, Some(1)));
        let said = String::from_utf8_lossy(&log.bytes);
        assert!(said.contains("later output is missing"), "{said}");
        Ok(())
    }

    #[tokio::test]
    async fn a_run_told_to_stop_gives_up_on_what_it_cannot_send() -> anyhow::Result<()> {
        // A server that takes nothing.
        let broken = axum::Router::new().fallback(|| async { StatusCode::INTERNAL_SERVER_ERROR });
        let (_executor, server) = stand_in(broken).await?;
        let (stop, mut cancel) = tokio::sync::watch::channel(false);
        let request = || server.post("runs/1/finish");
        let wanted = deliver(&server, &mut cancel, request);
        let waited = tokio::time::timeout(Duration::from_secs(2), wanted).await;
        assert!(waited.is_err(), "gave up on a run that is still wanted");
        stop.send_replace(true);
        let dropped = deliver(&server, &mut cancel, request);
        let waited = tokio::time::timeout(Duration::from_secs(5), dropped).await;
        assert!(matches!(waited, Ok(Ok(()))), "{waited:?}");
        Ok(())
    }

    /// The daemon here is a stand-in that fails one call about a step's container, and notes
    /// what it is asked to remove.
    #[tokio::test]
    async fn a_step_s_container_is_removed_however_the_daemon_fails_it() -> anyhow::Result<()> {
        for failing in ["/start", "/logs", "/json", "nothing"] {
            let removed = Arc::new(Mutex::new(Vec::new()));
            let seen = removed.clone();
            let daemon = axum::Router::new().fallback(move |method: Method, uri: Uri| {
                let seen = seen.clone();
                async move {
                    let path = uri.path();
                    if path.contains("/containers/") && path.ends_with(failing) {
                        return (StatusCode::INTERNAL_SERVER_ERROR, r#"{"message":"broken"}"#);
                    }
                    if method == Method::DELETE {
                        let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                        seen.push(path.to_owned());
                        (StatusCode::NO_CONTENT, "")
                    } else if path.ends_with("/create") {
                        (StatusCode::CREATED, r#"{"Id":"one","Warnings":[]}"#)
                    } else if path.ends_with("/start") || path.ends_with("/logs") {
                        (StatusCode::OK, "")
                    } else {
                        (StatusCode::OK, r#"{"State":{"ExitCode":0}}"#)
                    }
                }
            });
            let (executor, server) = stand_in(daemon).await?;
            let scope = Scope {
                name: String::new(),
                labels: std::collections::HashMap::new(),
            };
            let masker = Masker::default();
            let mut log = new_log(&masker);
            let (_sender, mut cancel) = tokio::sync::watch::channel(false);
            let result = executor
                .step(&server, "step", &scope, container(), &mut log, &mut cancel)
                .await;
            assert_eq!(
                result.is_ok(),
                failing == "nothing",
                "{failing}: {result:?}"
            );
            let removed = removed.lock().unwrap_or_else(PoisonError::into_inner);
            assert!(
                removed.len() == 1 && removed[0].ends_with("/containers/step"),
                "{failing}: {removed:?}"
            );
        }
        Ok(())
    }

    /// The end of what a step said is held back while it could be the start of a secret, and the
    /// lines about its kept files come after what it printed: the log ends only after those.
    #[tokio::test]
    async fn a_step_s_log_is_masked_and_whole_after_its_files() -> anyhow::Result<()> {
        const TOKEN: &str = "not-a-real-token-value";
        // Starts as the last line of the log ends.
        const TAIL: &str = "tail\nnot-a-real-value";
        let daemon = axum::Router::new().fallback(|method: Method, uri: Uri| async move {
            let path = uri.path();
            let (status, body) = if path.ends_with("/attach") {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    r#"{"message":"broken-tail"}"#.into(),
                )
            } else if method == Method::DELETE || path.ends_with("/start") {
                (StatusCode::NO_CONTENT, String::new())
            } else if path.ends_with("/logs") {
                let line = format!("printed {TOKEN}\n");
                let mut frame = vec![1, 0, 0, 0];
                frame.extend((line.len() as u32).to_be_bytes());
                frame.extend(line.as_bytes());
                (StatusCode::OK, String::from_utf8(frame).unwrap_or_default())
            } else if path.ends_with("/networks/create") {
                (StatusCode::CREATED, r#"{"Id":"one","Warning":""}"#.into())
            } else if path.ends_with("/volumes/create") {
                let volume =
                    r#"{"Name":"v","Driver":"local","Mountpoint":"/","Labels":{},"Scope":"local","Options":{}}"#;
                (StatusCode::CREATED, volume.into())
            } else if path.ends_with("/containers/create") {
                (StatusCode::CREATED, r#"{"Id":"one","Warnings":[]}"#.into())
            } else if path.ends_with("/containers/json") || path.ends_with("/networks") {
                (StatusCode::OK, "[]".into())
            } else if path.ends_with("/volumes") {
                (StatusCode::OK, "{}".into())
            } else if path.contains("/containers/") {
                (StatusCode::OK, r#"{"State":{"ExitCode":0}}"#.into())
            } else {
                (StatusCode::OK, "{}".into())
            };
            (status, body)
        });
        let stored = Arc::new(Mutex::new(Vec::new()));
        let seen = stored.clone();
        let api = axum::Router::new().fallback(move |uri: Uri, body: axum::body::Bytes| {
            let seen = seen.clone();
            async move {
                // Every log is taken, and only step 1's is looked at.
                let Some(offset) = uri.query().and_then(|q| q.strip_prefix("offset=")) else {
                    return String::new();
                };
                let offset: usize = offset.parse().unwrap_or_default();
                if uri.path().ends_with("/steps/1/log") {
                    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                    seen.extend_from_slice(&body);
                }
                format!(r#"{{"next":{}}}"#, offset + body.len())
            }
        });
        let mut addresses = Vec::new();
        for router in [daemon, api] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            addresses.push(format!("http://{}", listener.local_addr()?));
            tokio::spawn(async move { axum::serve(listener, router).await });
        }
        let executor = Executor {
            docker: Docker::connect_with_http(&addresses[0], 5, bollard::API_DEFAULT_VERSION)?,
            owner: String::new(),
            stop_grace: 1,
            step_timeout: Duration::from_secs(60),
            allow_local_images: true,
            runtime: None,
            subnets: Vec::new(),
            memory: 0,
            nano_cpus: 0,
            data_dir: std::path::PathBuf::new(),
            in_use: Default::default(),
        };
        let server = Server {
            client: super::super::client(&addresses[1], None)?,
            base: addresses[1].clone(),
            credential: String::new(),
        };
        let secret = |name: &str, value: &str| Secret {
            name: name.to_owned(),
            value: value.to_owned(),
        };
        let job = Job {
            run_id: 1,
            project_id: 1,
            repo_url: "https://example.invalid/r".to_owned(),
            commit: String::new(),
            depth: 1,
            clone_token: String::new(),
            cache: Vec::new(),
            cache_scope: String::new(),
            env: Vec::new(),
            artifact_max: 1 << 20,
            steps: vec![JobStep {
                image: "alpine".to_owned(),
                script: "make".to_owned(),
                timeout_secs: None,
                on_failure: String::new(),
                uses: String::new(),
                with: Default::default(),
                headers: Default::default(),
                artifacts: vec!["dist".to_owned()],
                secrets: vec![secret("TOKEN", TOKEN), secret("TAIL", TAIL)],
                refused: String::new(),
                login: None,
            }],
        };
        let (_sender, cancel) = tokio::sync::watch::channel(false);
        // A log the server does not get is sent again and again: do not wait for ever.
        tokio::time::timeout(
            Duration::from_secs(20),
            executor.execute(&server, job, cancel),
        )
        .await?;
        let stored = stored.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(
            String::from_utf8_lossy(&stored),
            "printed ***\nflowgrid: keeping files\nflowgrid: cannot keep the files: Docker \
             responded with status code 500: broken-tail\n"
        );
        Ok(())
    }

    /// A check's step through the whole run: its standard output goes to the server as the report,
    /// what else it says is the step's log, masked, and it sees the workspace read-only and no
    /// network.
    #[tokio::test]
    async fn a_scanner_step_sends_its_report_apart_from_its_masked_log() -> anyhow::Result<()> {
        const TOKEN: &str = "not-a-real-clone-value";
        let created = Arc::new(Mutex::new(Vec::new()));
        let seen = created.clone();
        let daemon = axum::Router::new().fallback(move |method: Method, uri: Uri, body: String| {
            let seen = seen.clone();
            async move {
                let path = uri.path();
                let frame = |stream: u8, text: &str| {
                    let mut frame = vec![stream, 0, 0, 0];
                    frame.extend((text.len() as u32).to_be_bytes());
                    frame.extend(text.as_bytes());
                    String::from_utf8(frame).unwrap_or_default()
                };
                let (status, answer) = if path.ends_with("/containers/create") {
                    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                    seen.push(serde_json::from_str::<serde_json::Value>(&body).unwrap_or_default());
                    (StatusCode::CREATED, r#"{"Id":"one","Warnings":[]}"#.into())
                } else if method == Method::DELETE || path.ends_with("/start") {
                    (StatusCode::NO_CONTENT, String::new())
                } else if path.ends_with("/logs") {
                    let said = format!("scanning with {TOKEN}\n");
                    (StatusCode::OK, frame(1, "{\"runs\":[]}") + &frame(2, &said))
                } else if path.ends_with("/networks/create") {
                    (StatusCode::CREATED, r#"{"Id":"one","Warning":""}"#.into())
                } else if path.ends_with("/volumes/create") {
                    let volume = r#"{"Name":"v","Driver":"local","Mountpoint":"/","Labels":{},"Scope":"local","Options":{}}"#;
                    (StatusCode::CREATED, volume.into())
                } else if path.ends_with("/containers/json") || path.ends_with("/networks") {
                    (StatusCode::OK, "[]".into())
                } else if path.contains("/containers/") {
                    (StatusCode::OK, r#"{"State":{"ExitCode":0}}"#.into())
                } else {
                    (StatusCode::OK, "{}".into())
                };
                (status, answer)
            }
        });
        let sent = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        let api = axum::Router::new().fallback(move |uri: Uri, body: String| {
            let seen = seen.clone();
            async move {
                let path = uri.path().to_owned();
                let next = body.len();
                seen.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((path, body));
                format!(r#"{{"next":{next},"refused":""}}"#)
            }
        });
        let mut addresses = Vec::new();
        for router in [daemon, api] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            addresses.push(format!("http://{}", listener.local_addr()?));
            tokio::spawn(async move { axum::serve(listener, router).await });
        }
        let executor = Executor {
            docker: Docker::connect_with_http(&addresses[0], 5, bollard::API_DEFAULT_VERSION)?,
            owner: String::new(),
            stop_grace: 1,
            step_timeout: Duration::from_secs(60),
            allow_local_images: true,
            runtime: None,
            subnets: Vec::new(),
            memory: 0,
            nano_cpus: 0,
            data_dir: std::path::PathBuf::new(),
            in_use: Default::default(),
        };
        let server = Server {
            client: super::super::client(&addresses[1], None)?,
            base: addresses[1].clone(),
            credential: String::new(),
        };
        let job = Job {
            run_id: 1,
            project_id: 1,
            repo_url: "https://example.invalid/r".to_owned(),
            commit: String::new(),
            depth: 1,
            clone_token: TOKEN.to_owned(),
            cache: Vec::new(),
            cache_scope: String::new(),
            env: Vec::new(),
            artifact_max: 1 << 20,
            steps: vec![JobStep {
                image: String::new(),
                script: String::new(),
                timeout_secs: None,
                on_failure: String::new(),
                uses: "gate-gitleaks".to_owned(),
                with: Default::default(),
                headers: Default::default(),
                artifacts: Vec::new(),
                secrets: Vec::new(),
                refused: String::new(),
                login: None,
            }],
        };
        let (_sender, cancel) = tokio::sync::watch::channel(false);
        tokio::time::timeout(
            Duration::from_secs(20),
            executor.execute(&server, job, cancel),
        )
        .await?;
        let sent = sent.lock().unwrap_or_else(PoisonError::into_inner);
        let to = |end: &str| -> String {
            let bodies = sent.iter().filter(|(path, _)| path.ends_with(end));
            bodies.map(|(_, body)| body.as_str()).collect()
        };
        assert_eq!(to("/steps/1/report"), r#"{"runs":[]}"#);
        assert_eq!(to("/steps/1/log"), "scanning with ***\n");
        assert!(to("/finish").contains("success"), "{}", to("/finish"));
        let created = created.lock().unwrap_or_else(PoisonError::into_inner);
        let host = &created
            .last()
            .ok_or_else(|| anyhow::anyhow!("no container"))?["HostConfig"];
        assert_eq!(host["NetworkMode"], "none");
        assert_eq!(host["Mounts"][0]["ReadOnly"], true);
        Ok(())
    }

    #[test]
    fn a_cache_inside_another_is_not_mounted_for_packing() {
        let at = |path: &str| (path.to_owned(), format!("/workspace/{path}"));
        assert_eq!(
            outer(&[at("a/b"), at("a"), at("a-c"), at("d/e")]),
            [at("a"), at("a-c"), at("d/e")]
        );
    }

    #[test]
    fn a_refusal_without_a_login_says_so() {
        for error in ["unauthorized", "denied: denied", "pull access denied for x"] {
            assert!(!super::unsigned_hint(error).is_empty(), "{error}");
        }
        assert!(super::unsigned_hint("manifest unknown").is_empty());
    }

    #[tokio::test]
    async fn a_report_is_the_standard_output_alone_and_is_sent_to_the_server() {
        use super::{Instant, Log, REPORT_CAP, Server, route, send_report, take_report};
        use bollard::container::LogOutput;
        use std::time::Duration;

        let masker = crate::mask::Masker::default();
        let mut log = Log {
            path: String::new(),
            bytes: Vec::new(),
            sent: 0,
            report: Some(Vec::new()),
            masker: &masker,
            stream: crate::mask::Stream::default(),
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

    /// A volume's name is one ref's, and of a project's volumes only so many are kept: the
    /// least used go, never one a run holds, never another project's.
    #[tokio::test]
    async fn a_cache_is_one_ref_s_and_a_project_keeps_only_so_many() -> anyhow::Result<()> {
        let name = |scope| super::cache_name("1-ab", 7, scope, "target");
        assert_ne!(name("branch main"), name("branch evil"));
        assert_ne!(name("branch main"), name("tag main"));
        assert_eq!(name("branch main"), name("branch main"));

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/test-data/cache-volumes-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(dir.join("caches"))?;
        // One of an earlier version, never noted, then `old-0` the longest unused. One of
        // project 71, which is not project 7.
        let mine = |n: &str| format!("flowgrid-cache-1-ab-7-{n}");
        let other = "flowgrid-cache-1-ab-71-old".to_owned();
        let mut listed = vec![other, mine("earlier"), mine("held")];
        for i in 0..super::MAX_CACHES {
            listed.push(mine(&format!("old-{i}")));
        }
        for (age, volume) in listed
            .iter()
            .enumerate()
            .filter(|(_, v)| **v != mine("earlier"))
        {
            let file = std::fs::File::create(dir.join("caches").join(volume))?;
            file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(age as u64))?;
        }
        listed.push(name("branch main"));
        let volumes: Vec<_> = listed
            .iter()
            .map(|name| {
                serde_json::json!({"Name": name, "Driver": "local", "Mountpoint": "/",
                "Labels": {}, "Scope": "local", "Options": {}})
            })
            .collect();
        let removed = Arc::new(Mutex::new(Vec::new()));
        let seen = removed.clone();
        let daemon = axum::Router::new().fallback(move |method: Method, uri: Uri| {
            let (seen, volumes) = (seen.clone(), volumes.clone());
            async move {
                let path = uri.path();
                if method == Method::DELETE {
                    let name = path.rsplit('/').next().unwrap_or_default().to_owned();
                    seen.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(name);
                    (StatusCode::NO_CONTENT, String::new())
                } else if path.ends_with("/create") {
                    let made = serde_json::json!({"Name": "v", "Driver": "local",
                        "Mountpoint": "/", "Labels": {}, "Scope": "local", "Options": {}});
                    (StatusCode::CREATED, made.to_string())
                } else {
                    let list = serde_json::json!({"Volumes": volumes, "Warnings": []});
                    (StatusCode::OK, list.to_string())
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = format!("http://{}", listener.local_addr()?);
        tokio::spawn(async move { axum::serve(listener, daemon).await });
        let executor = Executor {
            docker: Docker::connect_with_http(&address, 5, bollard::API_DEFAULT_VERSION)?,
            owner: "1-ab".to_owned(),
            stop_grace: 1,
            step_timeout: Duration::from_secs(60),
            allow_local_images: true,
            runtime: None,
            subnets: Vec::new(),
            memory: 0,
            nano_cpus: 0,
            data_dir: dir.clone(),
            in_use: tokio::sync::Mutex::new(vec![(2, mine("held"))]),
        };
        let job: Job = serde_json::from_value(serde_json::json!({
            "run_id": 1, "project_id": 7, "repo_url": "", "commit": "", "depth": 1,
            "clone_token": "", "cache": ["target"], "cache_scope": "branch main",
            "env": [], "steps": [],
        }))?;
        let got = executor.caches(&job).await?;
        assert_eq!(got[0].0, name("branch main"));
        // MAX_CACHES + 3 of project 7: the run's own, `held` and the old ones.
        assert_eq!(
            *removed.lock().unwrap_or_else(PoisonError::into_inner),
            [mine("earlier"), mine("old-0"), mine("old-1")]
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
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
