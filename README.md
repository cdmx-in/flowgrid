<div align="center">

# 🏭 MillGate

**A small, fast, self-hosted CI/CD server and job runner, written in Rust.**

[![CI](https://github.com/cdmx-in/millgate/actions/workflows/ci.yml/badge.svg)](https://github.com/cdmx-in/millgate/actions/workflows/ci.yml)
![Status](https://img.shields.io/badge/status-early_development-orange)
![Rust](https://img.shields.io/badge/Rust-1.100.1-b7410e?logo=rust&logoColor=white)
![React](https://img.shields.io/badge/React-UI-149eca?logo=react&logoColor=white)
![SQLite](https://img.shields.io/badge/SQLite-embedded-003b57?logo=sqlite&logoColor=white)
![Docker](https://img.shields.io/badge/Docker-steps-2496ed?logo=docker&logoColor=white)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

[🚀 Run it](#-run-what-exists) · [🔗 Connect GitHub](#-connect-github) · [📄 Pipeline file](#-pipeline-file) · [🗺️ Plan](docs/PLAN.md) · [🔒 Security](SECURITY.md)

Built by **Codemax IT Solutions Pvt. Ltd.**

</div>

> [!WARNING]
> **Early development, Phase 2.** Pipelines from `.millgate.yml` and GitHub by polling are built
> and tested against a fake GitHub API, **not yet with a real GitHub App**. The feature list
> under [What it will be](#-what-it-will-be) is a plan. See [Run what exists](#-run-what-exists)
> and [docs/STATUS.md](docs/STATUS.md).

It aims at what teams actually keep Jenkins for (build on push, deploy to their own hosts,
manual and scheduled jobs) without the JVM, the plugin sprawl or the click-ops.

## ✨ What it will be

- 🧱 **One static binary.** `server` and `runner` are subcommands. Run it under systemd or as a
  container.
- 🛡️ **Works behind a firewall.** Nothing connects in. The server polls GitHub and Bitbucket
  Cloud, and runners call the server.
- 🏃 **Runners you install like GitLab Runner.** Copy the binary to a host, register it with a
  token, enable the service.
- 🎯 **Build, then deploy to your own hosts.** A runner on the target pulls the artifact,
  verifies its checksum and runs the deploy, gated by environment, branch and approval.
- 🗄️ **No external services.** SQLite and a data directory. No separate database, queue or cache.
- 📝 **Pipelines as data.** A short YAML file in the repo. Build steps run in containers.
- 🔐 **Secure by default.** Secrets encrypted at rest and opt-in per step, fork pull requests
  wait for approval and never get secrets, no privileged containers, no string interpolation
  into shell commands.
- 🔌 **Integrations without plugins.** Built in where trust is needed (forge, login,
  notifications). Everything else is a container step or a webhook.

## 🚀 Run what exists

Needs Rust (the version in `rust-toolchain.toml`), Node 20.19+ or 22.12+ to build the web UI,
and, on the runner host, Docker.

```sh
(cd web && npm ci --ignore-scripts && npm run build)   # the web UI, embedded by the next line
cargo build --release

# Server. It prints a one-time setup token in its log.
./target/release/millgate server --data-dir ./data
# Open http://localhost:8080/setup, create the admin, log in,
# then Runners > New registration token.

# Runner, in another shell
./target/release/millgate runner register --server http://127.0.0.1:8080 \
  --token <token> --data-dir ./runner-data
./target/release/millgate runner run --data-dir ./runner-data
```

Then choose Projects > New project (an `https` URL, runner labels, and a pipeline in the
`.millgate.yml` format with as many steps as you need), then Create and run. Or connect GitHub.

- **From another machine, use TLS** (`--tls-cert`, `--tls-key`, or a proxy in front). Plain
  HTTP beyond loopback is refused unless `--insecure-http` says a proxy handles TLS. The
  session cookie is `Secure`, and a runner refuses plain `http` except on loopback. For a
  private CA register with `--ca-file`. `HTTPS_PROXY` is honoured.
- **The web UI** is inside the binary. Without the first command above, `cargo build` and
  `cargo test` still work (the tests use the API), and the pages only say how to build the UI.
  The Dockerfile builds it itself. For UI work, run the server and `npm run dev` in `web/`
  (it proxies `/api` to `127.0.0.1:8080`; also start the server with
  `--external-url http://localhost:5173` so the origin check accepts it).
- Behind a proxy set `--external-url`.
- To run steps under a sandbox runtime, register it with the container daemon and start the
  runner with `--runtime runsc` (or `MILLGATE_RUNTIME`). Untried with gVisor and Kata.
- A step's image is pulled before every step. To use images that exist only on the runner
  host, start the runner with `--allow-local-images`: any pipeline can then use any of them.
- **As services:** copy the binary to `/usr/local/bin`, the unit from [packaging/](packaging)
  to `/etc/systemd/system`, register the runner with `sudo` (default directory
  `/var/lib/millgate-runner`), then `systemctl enable --now`. The units have not been run
  under systemd yet.
- **Users:** *Settings > Users*. A user sees only the projects they are given, as **viewer**
  (read), **operator** (also run and cancel) or **maintainer**. Admins see everything.
  *Settings > Audit* records who changed what.
- **Dedicated runners:** tick *Dedicated* before making a registration token, then pick the
  runner's projects on the Runners page. Other runners take any project.
- **Server as an image:** `docker build -t millgate . && docker run -p 127.0.0.1:8080:8080
  -e MILLGATE_INSECURE_HTTP=true -v millgate-data:/data millgate`. It runs jobs only through a runner elsewhere.
- **Stopping a runner** with `SIGTERM` finishes its current runs first. A second signal
  cancels them.
- **Upgrade the server first, then the runners.** The server accepts the current and previous
  runner protocol and refuses others.

Tests: `cargo test` (needs Docker and access to github.com). After changing SQL, regenerate
`.sqlx/` with [sqlx-cli](https://crates.io/crates/sqlx-cli):
`DATABASE_URL=sqlite://dev.db sqlx database setup && DATABASE_URL=sqlite://dev.db cargo sqlx prepare -- --all-targets`.

## 🔗 Connect GitHub

Start the server with `--external-url`, the address you open in the browser (for a trial,
`--external-url http://localhost:8080`). Nothing on GitHub connects to it.

1. **GitHub** in the menu, then *Connect GitHub* (give an organization name, or leave it
   empty), then *Continue to GitHub*. Create the app. You are sent back to MillGate.
2. Follow *Install it on repositories*, choose a test repository, reload the MillGate page and
   click *Connect*.
3. Add `.millgate.yml` (below) to the repository. What exists at the first poll is not built.

**This has not been tried with a real App.** To check it, and tick the open boxes in
[docs/PLAN.md](docs/PLAN.md#5-phases):

| Do | Expect |
|---|---|
| Steps 1 and 2, then open the app's settings on GitHub | Connected. The app has no webhook. Permissions: contents and pull requests read, statuses write, metadata read |
| Push a commit, push a new tag, open a pull request from a branch, push to it | A run for each within about 30 s. The commit shows `millgate/branch`, `millgate/tag` or `millgate/pr`, pending then success or failure |
| Open a pull request from a fork | A `skipped` run, nothing executed, no status |
| Use a private repository | The checkout step succeeds |
| Leave it idle for more than an hour and watch the server log | No `GitHub rate limit` lines, and pushes are still picked up |

Delete the test app on GitHub afterwards (Settings, Developer settings, GitHub Apps).
MillGate has no button to disconnect yet.

Keep `master.key` from the data directory (or pass `--master-key-file` with 64 hex
characters kept elsewhere). Without it the stored app key cannot be read.

## 📄 Pipeline file

```yaml
# .millgate.yml
clone: { depth: 0 }        # optional. Default 1, shallow. 0 is the full history
cache: [.cargo-home]       # optional. Directories below the workspace, kept between runs
steps:                     # in order, each in its own container, stopping at the first failure
  - name: test
    image: rust:1-slim     # pin by digest in real use. Needs /bin/sh
    run: CARGO_HOME=$PWD/.cargo-home cargo test --locked
    timeout: 30m           # optional: s, m or h, at most the server's --max-step-timeout (1h)
```

Unknown keys, anchors, aliases, tags and files over 64 KiB are refused with file and line.
`millgate lint` says the same before you push.

Every step sees `CI=true`, `MILLGATE_COMMIT`, `MILLGATE_RUN_NUMBER`, `MILLGATE_RUN_URL`, and
by trigger `MILLGATE_BRANCH` (branch and pull request), `MILLGATE_TAG` or
`MILLGATE_PR_NUMBER`. They are values: branch names are never pasted into a script.

## 🚫 What it will not be

- A drop-in Jenkins replacement. It will not run Jenkinsfiles. See the migration section in
  [docs/PLAN.md](docs/PLAN.md#6-migrating-from-jenkins) and the feature-by-feature comparison in
  [docs/JENKINS_REFERENCE.md](docs/JENKINS_REFERENCE.md).
- A sandbox for hostile code in v0.1. Containers share the host kernel. See
  [docs/SECURITY.md](docs/SECURITY.md#4-job-isolation).

## 📦 Deploy target (not available yet)

Trial, one container, on a throwaway machine:

```sh
docker run -d --name millgate -p 127.0.0.1:8080:8080 -e MILLGATE_INSECURE_HTTP=true \
  -v millgate-data:/data \
  -v /var/run/docker.sock:/var/run/docker.sock \
  ghcr.io/cdmx-in/millgate:<version>
```

**Read before using this form:** mounting the Docker socket gives the server container root on
the host. It is for evaluation only.

Real use: the server on one host, and a runner on each build or target host. No inbound port
is needed on any of them from the internet, and none at all on a runner.

```sh
# on each runner host, after verifying the download's checksum
sudo install -m 0755 millgate /usr/local/bin/millgate
sudo millgate runner register --server https://millgate.example.internal --token <token>
sudo install -m 0644 packaging/millgate-runner.service /etc/systemd/system/
sudo systemctl enable --now millgate-runner
```

Layouts and their risks are in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#deployment-layouts).

## 🧪 Planned for the pipeline file (syntax not final)

```yaml
steps:
  - name: build
    image: rust:1-slim
    run: cargo build --release --locked
    secrets: [REGISTRY_TOKEN]     # Phase 3: explicit, per step
    artifacts: [target/release/app, deploy/]   # Phase 4

deploy:                           # Phase 4
  - environment: staging          # which hosts, branches and approvals: set on the server
    run: ./deploy/install.sh      # runs on the target host, in the unpacked artifact
```

## ⏱️ Review this in ten minutes

| Read | To learn | Minutes |
|---|---|---|
| [docs/STATUS.md](docs/STATUS.md) | What exists, what is verified, what is pending | 1 |
| [docs/PLAN.md](docs/PLAN.md) | Scope, four milestones, phases with acceptance checks, open questions | 4 |
| [docs/SECURITY.md](docs/SECURITY.md) | Threat model and the controls each phase must ship | 3 |
| [docs/TECH_STACK.md](docs/TECH_STACK.md) | Each choice, its reason, the rejected alternative | 1 |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Components, network, runners, life of a run and a deploy | 1 |

Coming from Jenkins? [docs/JENKINS_REFERENCE.md](docs/JENKINS_REFERENCE.md) lists Jenkins
features, taken from its source, with what MillGate will do about each.

Also: [CODEMAP](docs/CODEMAP.md) · [CODING_STANDARDS](docs/CODING_STANDARDS.md) ·
[INTEGRATIONS](docs/INTEGRATIONS.md) · [LESSONS](docs/LESSONS.md)

## ⚠️ Top risks

1. **Job isolation.** A CI server runs other people's code. Step containers drop all
   capabilities but share the host kernel. `millgate runner run --runtime <name>` puts them under
   gVisor or Kata once the daemon has it, and the runner does not start if it is missing.
   **It is off by default, and neither sandbox has been tried with MillGate.** The shell
   executor planned for deploys is no boundary at all: a deploy job is a shell on that host.
   See [docs/SECURITY.md](docs/SECURITY.md#4-job-isolation).
2. **Scope.** v0.1 is about twice the size of the first plan. It ships as four milestones, and
   what could be deferred is [open question 14](docs/PLAN.md#7-open-questions). Good small CI
   servers exist (Woodpecker CI is the closest).
3. **Polling has limits.** A change is noticed up to a poll interval plus the length of a
   round late. On GitHub, unchanged repositories cost no rate limit (tested against a fake
   only), and after a round cut short by a limit, the repositories
   left out go first. Bitbucket Cloud (not
   built) allows 1,000 API requests an hour. The
   [request budget](docs/PLAN.md#bitbucket-request-budget) says what that permits.
4. **Building container images inside jobs** is limited. Without added privileges, a step can
   only package files into a `FROM scratch` image (or change a base image's metadata):
   [recipe](docs/SECURITY.md#building-images-in-a-step). A Dockerfile with `RUN` needs a Linux
   capability that MillGate does not grant.

## ⚖️ Licence

[Apache-2.0](LICENSE).

Copyright 2026 Codemax IT Solutions Pvt. Ltd.
