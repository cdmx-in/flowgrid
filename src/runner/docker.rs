//! The container executor: a network and a workspace volume per run, a container per step.

use super::{Refused, RunOptions, Server, clone, native};
use crate::mask::{self, Masker};
use crate::protocol::{Finish, Job, LOG_CAP, LOG_CHUNK, LogReply, Login, State, StepReport};
use anyhow::{Context, bail};
use bollard::Docker;
use bollard::auth::DockerCredentials;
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
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

const WORKSPACE: &str = "/workspace";
const PIDS_LIMIT: i64 = 1024;
const RUNNER_LABEL: &str = "flowgrid.runner";
const RUN_LABEL: &str = "flowgrid.run";
/// Caches outlive runs, so they do not carry [`RUNNER_LABEL`].
const CACHE_LABEL: &str = "flowgrid.cache";
/// How long a registry's answer that anyone may have a digest is good for.
const PUBLIC_FOR: Duration = Duration::from_secs(6 * 60 * 60);

pub struct Executor {
    docker: Docker,
    /// Value of the label that marks what this runner created, and may remove.
    owner: String,
    stop_grace: i32,
    step_timeout: Duration,
    allow_local_images: bool,
    /// Podman asks the registry on every pull, and cannot be asked about an image on its own.
    podman: bool,
    public: Public,
    /// `None` is the daemon's default.
    runtime: Option<String>,
    /// The /28s a run's network may use. Empty: the daemon picks.
    subnets: Vec<String>,
    memory: i64,
    nano_cpus: i64,
}

/// A step's output on its way to the server. Kept until the server has it.
struct Log<'a> {
    path: String,
    /// Masked: offsets count these bytes, not what the step printed.
    bytes: Vec<u8>,
    sent: usize,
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

/// The digest references that a registry has answered for without a login, and when. Asking
/// counts as a pull with Docker Hub, so it is not asked again for a while. Only what anyone may
/// have is kept: a login is asked about every time.
#[derive(Default)]
struct Public(Mutex<HashMap<String, Instant>>);

impl Public {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn holds(&self, reference: &str) -> bool {
        self.lock()
            .get(reference)
            .is_some_and(|at| at.elapsed() < PUBLIC_FOR)
    }

    fn add(&self, reference: &str) {
        let mut held = self.lock();
        // ponytail: emptied when full, and filled again by asking. A real LRU if a runner ever
        // sees this many digests in six hours.
        if held.len() >= 1000 {
            held.clear();
        }
        held.insert(reference.to_owned(), Instant::now());
    }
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
        " (no registry login of this project covers this image: an administrator grants one)"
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
        let version = docker.version().await?;
        let podman = version
            .components
            .is_some_and(|all| all.iter().any(|c| c.name == "Podman Engine"));
        Ok(Self {
            docker,
            podman,
            public: Public::default(),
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
        // One for the whole run: a step may print what an earlier one saved.
        let (masker, outcome) = match Masker::new(job.masked()) {
            Ok(masker) => {
                let outcome = self.steps(server, &job, &masker, &mut cancel).await;
                (masker, outcome)
            }
            // Nothing runs that could not be masked.
            Err(error) => (Masker::default(), Err(error.into())),
        };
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
                let error = masker.text(&format!("{error:#}"));
                tracing::warn!(error, run_id, "run failed");
                Finish {
                    state: State::Failure,
                    error,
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
        masker: &Masker,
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
                masker,
                stream: mask::Stream::default(),
            };
            let step_name = format!("{}-{idx}", scope.name);
            let result = match container {
                Ok(container) => {
                    self.step(server, &step_name, &scope, container, &mut log, cancel)
                        .await
                }
                Err(error) => Err(error),
            };
            let (state, exit_code) = match &result {
                Err(error) if error.downcast_ref::<Gone>().is_some() => return Err(Gone.into()),
                Ok(done) => *done,
                Err(error) => {
                    // The reason, such as an image that does not exist, belongs in the log.
                    log.push(format!("flowgrid: {error:#}\n").as_bytes());
                    (State::Failure, None)
                }
            };
            log.end();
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

    /// A step's image must be pullable by this run, with its login or none, so that a pipeline
    /// cannot run whatever happens to be on the host, such as a private image pulled for another
    /// project. Only our pinned clone image, or `--allow-local-images`, uses a local copy unasked.
    async fn pull(&self, image: &str, login: Option<&Login>) -> anyhow::Result<()> {
        if self.allow_local_images && login.is_some() {
            tracing::warn!(
                image,
                "this runner has a registry login and --allow-local-images: any project can run \
                 the images it pulls"
            );
        }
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
        // Docker's own image store answers a pull by digest with the copy the host has, and asks
        // no registry whether this login, or none, may have it. So the registry is asked first,
        // whether or not the image looks to be here: it can be, under another name.
        let by_digest = reference.contains('@') && !self.podman;
        if by_digest && !(login.is_none() && self.public.holds(&reference)) {
            self.docker
                .inspect_registry_image(&reference, credentials.clone())
                .await
                .map_err(refused)?;
            if login.is_none() {
                self.public.add(&reference);
            }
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
        let mounts = std::iter::once((scope.name.clone(), WORKSPACE.to_owned()))
            .chain(container.caches)
            .map(|(source, target)| Mount {
                typ: Some(MountType::VOLUME),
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
                network_mode: Some(scope.name.clone()),
                mounts: Some(mounts),
                memory: Some(self.memory),
                memory_swap: Some(self.memory),
                nano_cpus: Some(self.nano_cpus),
                pids_limit: Some(PIDS_LIMIT),
                // The daemon keeps its own copy of the output, on the host's disk.
                log_config: Some(HostConfigLogConfig {
                    typ: Some("json-file".to_owned()),
                    config: Some(HashMap::from([
                        ("max-size".to_owned(), "16m".to_owned()),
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
                        log.push(&chunk?.into_bytes());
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

    #[test]
    fn only_what_anyone_may_have_is_remembered_and_not_for_ever() {
        let public = super::Public::default();
        assert!(!public.holds("a@sha256:1"));
        public.add("a@sha256:1");
        assert!(public.holds("a@sha256:1"));
        assert!(!public.holds("b@sha256:1"));
        for i in 0..1000 {
            public.add(&format!("x{i}"));
        }
        assert!(public.lock().len() <= 1000);
    }

    #[test]
    fn a_refusal_without_a_login_says_so() {
        for error in ["unauthorized", "denied: denied", "pull access denied for x"] {
            assert!(!super::unsigned_hint(error).is_empty(), "{error}");
        }
        assert!(super::unsigned_hint("manifest unknown").is_empty());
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
