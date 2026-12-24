<div align="center">

# Flowgrid

**Self-hosted CI/CD in one Rust binary: a server, outbound-only runners, and a calm web UI with an audit trail you can verify.**

[![CI status of the main branch](https://github.com/cdmx-in/flowgrid/actions/workflows/ci.yml/badge.svg)](https://github.com/cdmx-in/flowgrid/actions/workflows/ci.yml)
![Project status: pre-release](https://img.shields.io/badge/status-pre--release-orange)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
![Built with Rust 1.100.1](https://img.shields.io/badge/Rust-1.100.1-b7410e?logo=rust&logoColor=white)
![Web UI built with React](https://img.shields.io/badge/React-UI-149eca?logo=react&logoColor=white)
![Data kept in one SQLite file](https://img.shields.io/badge/SQLite-one_file-003b57?logo=sqlite&logoColor=white)
![Steps run in Docker containers](https://img.shields.io/badge/Docker-steps-2496ed?logo=docker&logoColor=white)

[Quick start](#quick-start) · [How it works](#how-a-change-becomes-a-green-build) · [AI native](#ai-native) · [Tour](#tour) · [Screens](#screens) · [Docs](#documentation)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/jobs-dark.webp">
  <img src="docs/assets/screens/jobs-light.webp" alt="The Flowgrid Jobs page: running and queued runs on top, finished runs below, with filters" width="900">
</picture>

<sub>Screens show demo data: synthetic users, projects and runs.</sub>

</div>

> [!WARNING]
> **Early development, no release yet.** What is described here is built and covered by automated tests, but almost all of it against **local fakes** of GitHub, Bitbucket Cloud, an OpenID Connect provider, Google Chat, a mail server and Jenkins. Log shipping was also run against real OpenSearch 2.19.9 and 3.10.1 containers, and the Jenkins importer once, read-only, against a real Jenkins.
> **Not yet tried:** a real GitHub App, Bitbucket Cloud, a completed Google or AuthBridge sign-in, a real Chat space, or a real model behind the AI assistant. **Does not work yet:** Kata Containers. **Not built:** fork approval, deploy jobs. See [docs/STATUS.md](docs/STATUS.md) for exactly what was checked and how.

## Why Flowgrid

- **One static binary.** `flowgrid server` and `flowgrid runner` are subcommands of the same Rust binary. The server image is distroless, non-root and carries its own web UI.
- **Keep what a build makes.** A step lists `artifacts:`; download them from the run page or the API, with their SHA-256.
- **Runners that dial out**, like GitHub Actions or GitLab Runner. Nothing ever connects in to a build host. The server hands out the runner as a `.deb`, an `.rpm` or an archive, with checksums and a one-line install script that the Runners page fills in for you.
- **One SQLite file, access you can reason about.** Users get a role per project (viewer, operator, maintainer). Every change lands in a hash-chained audit log with the before and after of each field, and the log can check itself.
- **Forges without plugins, and webhooks that are never trusted.** GitHub App, Bitbucket Cloud or any public `https` repository. A signed webhook only makes the server fetch the refs itself, so a forged or replayed delivery cannot start a run. Pull requests from forks are recorded as skipped and not run.
- **Secrets per step.** Write-only and encrypted at rest, given only to the steps that list them, and limited to branches or tags if you choose. Logs are masked, which is a courtesy, not a boundary.
- **Private images.** Steps run images from Docker Hub, ghcr.io or your own registry, with a login an admin grants per project. The login never enters a container, and only a runner limited to named projects is sent it.
- **Sign-in and alerts built in.** OpenID Connect single sign-on (Google and AuthBridge presets, any other provider with PKCE), Google Chat cards and email, personal API tokens, a token-guarded Prometheus `/metrics`, and OpenSearch log shipping with daily, monthly or yearly indices.
- **A UI you want to look at.** Dark and light themes, a mobile layout and a soft ambient background, under a strict content security policy: no inline script, no `eval`.

Coming from Jenkins? The **migration assistant** reads a Jenkins with `GET` requests only, never runs Groovy, says honestly what each job needs (ready, ready with notes, partial, manual) and drafts a `.flowgrid.yml` where a faithful one exists. See [docs/MIGRATING_FROM_JENKINS.md](docs/MIGRATING_FROM_JENKINS.md).

## How a change becomes a green build

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/diagrams/flow-dark.svg">
  <img src="docs/assets/diagrams/flow-light.svg" alt="Animated diagram: a push or signed webhook makes the Flowgrid server fetch refs from the forge and queue a run. A runner on your build host asks the server for work over outbound https, runs each step in its own container and streams the logs back. People get live logs, notifications, an audit log and optional log shipping." width="900">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/diagrams/runner-dark.svg">
  <img src="docs/assets/diagrams/runner-light.svg" alt="Diagram: the runner inside your network opens an https connection to the Flowgrid server to register, poll for work and send logs. Nothing connects in to the runner." width="640">
</picture>

## AI native

Nothing here is needed to run builds, and no model is called until an admin switches the
assistant on.

- **Ask why.** *Why did it fail?* and *Why was it slow?* on a run page, answered by a model you
  choose behind any OpenAI-compatible endpoint (LiteLLM, vLLM, Ollama or a hosted API). What
  looks like a secret is removed first, the page shows exactly what was sent, and nothing the
  model says is acted on. The "slow" answer works from times the server measured.
- **Your agent can read your CI.** An MCP server at `/mcp`: projects, runs, timing and step logs,
  and with a write token start and cancel. It has your token's permissions and never more.
- **Or hand it the API.** An [agent skill](skills/flowgrid/SKILL.md) teaches a coding agent to
  find why a run failed, using your API token.
- **Timing without a model.** Queue wait, each step against its usual time, and "slower than
  usual" on every run page.

Explanations can be wrong and redaction can miss a secret: redacted log excerpts go to whatever
model the admin chose ([what is sent](docs/SECURITY.md#15-the-ai-assistant-and-the-mcp-server)).
So far the assistant has only talked to fake model servers, and MCP to the official inspector
([status](docs/STATUS.md#ai-features-what-was-verified)). Setup:
[AI assistant](docs/GETTING_STARTED.md#ai-assistant) ·
[MCP](docs/GETTING_STARTED.md#connect-an-agent-mcp).

## Tour

<img src="docs/assets/demos/tour.gif" alt="Recording: sign in, open a project, press Run now, and watch the steps turn green as the log streams" width="800">

<sub>Sign in, open a project, **Run now**, watch the log stream. No container runtime was available where this was recorded, so a script played the runner by writing into the database; everything else is the real UI and API.</sub>

<img src="docs/assets/demos/audit-log.gif" alt="Recording: filtering the audit log by category and search, then opening an entry that shows the before and after of a pipeline change" width="800">

<sub>The audit log: filter, then open an entry to see exactly what changed, with the hash that chains it to the one before.</sub>

<img src="docs/assets/demos/themes.gif" alt="Recording: switching between the dark and light themes, then the account preferences" width="800">

## Screens

<table>
<tr>
<td align="center"><a href="docs/assets/screens/home-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/home-dark.webp"><img src="docs/assets/screens/home-light.webp" alt="Home page with this week's numbers, what needs attention and what runs now" width="280"></picture></a><br><sub>Home</sub></td>
<td align="center"><a href="docs/assets/screens/run-live-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/run-live-dark.webp"><img src="docs/assets/screens/run-live-light.webp" alt="A running build with its steps and a streaming log" width="280"></picture></a><br><sub>Live run</sub></td>
<td align="center"><a href="docs/assets/screens/run-failed-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/run-failed-dark.webp"><img src="docs/assets/screens/run-failed-light.webp" alt="A failed build with the failing step open" width="280"></picture></a><br><sub>Failed step</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/assets/screens/overview-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/overview-dark.webp"><img src="docs/assets/screens/overview-light.webp" alt="The health overview with runs, success rate, queue and runners" width="280"></picture></a><br><sub>Health</sub></td>
<td align="center"><a href="docs/assets/screens/runners-install-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/runners-install-dark.webp"><img src="docs/assets/screens/runners-install-light.webp" alt="The Add a runner panel with the install, register and service commands" width="280"></picture></a><br><sub>Add a runner</sub></td>
<td align="center"><a href="docs/assets/screens/audit-log-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/audit-log-dark.webp"><img src="docs/assets/screens/audit-log-light.webp" alt="An audit entry with the before and after of a pipeline change and its hash" width="280"></picture></a><br><sub>Audit entry</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/assets/screens/users-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/users-dark.webp"><img src="docs/assets/screens/users-light.webp" alt="The users list with roles, status and access" width="280"></picture></a><br><sub>Users</sub></td>
<td align="center"><a href="docs/assets/screens/tokens-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/tokens-dark.webp"><img src="docs/assets/screens/tokens-light.webp" alt="Personal API tokens with scope, projects and expiry" width="280"></picture></a><br><sub>API tokens</sub></td>
<td align="center"><a href="docs/assets/screens/sso-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/sso-dark.webp"><img src="docs/assets/screens/sso-light.webp" alt="Editing a single sign-on provider, with the redirect address to register" width="280"></picture></a><br><sub>Single sign-on</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/assets/screens/notifications-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/notifications-dark.webp"><img src="docs/assets/screens/notifications-light.webp" alt="Notification channels: Google Chat and email" width="280"></picture></a><br><sub>Notifications</sub></td>
<td align="center"><a href="docs/assets/screens/shipping-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/shipping-dark.webp"><img src="docs/assets/screens/shipping-light.webp" alt="The log shipping setup wizard for OpenSearch" width="280"></picture></a><br><sub>Log shipping</sub></td>
<td align="center"><a href="docs/assets/screens/jenkins-dark.webp"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/jenkins-dark.webp"><img src="docs/assets/screens/jenkins-light.webp" alt="The Jenkins migration analysis: how many jobs convert as they are" width="280"></picture></a><br><sub>Jenkins migration</sub></td>
</tr>
</table>

<p align="center">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/m-home-dark.webp"><img src="docs/assets/screens/m-home-light.webp" alt="Home page on a phone" width="150"></picture>
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/m-jobs-dark.webp"><img src="docs/assets/screens/m-jobs-light.webp" alt="Jobs page on a phone" width="150"></picture>
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/m-run-dark.webp"><img src="docs/assets/screens/m-run-light.webp" alt="A running build on a phone" width="150"></picture>
</p>

## Quick start

```sh
git clone https://github.com/cdmx-in/flowgrid && cd flowgrid
docker compose up -d --build                      # 1 CPU, 256 MiB, read-only, no capabilities
docker compose logs flowgrid | grep setup_token   # the one-time setup token
```

The limits and every setting are in [`compose.yaml`](compose.yaml) and explained in [Run the server in a container](docs/GETTING_STARTED.md#run-the-server-in-a-container-with-limits).

Open <http://127.0.0.1:8080/setup>, paste the token and create the admin (an email address and a password, which is what you sign in with). Then **Runners → New registration token**: the page prints the commands for your build host, with the token filled in:

```sh
curl -q -fsSL --proto '=https' --tlsv1.2 https://flowgrid.example.com/install/runner.sh | sudo sh -s -- --no-register
FLOWGRID_TOKEN=<token> sudo --preserve-env=FLOWGRID_TOKEN flowgrid runner register --server https://flowgrid.example.com
sudo systemctl enable --now flowgrid-runner
```

A runner on another machine needs the server at an `https` address (`FLOWGRID_EXTERNAL_URL`, plus TLS in front or `FLOWGRID_TLS_CERT` and `FLOWGRID_TLS_KEY`) and Docker on the build host. Then **Projects → New project**: an `https` repository URL and a short `.flowgrid.yml`, as many steps as you like, each in its own container:

```yaml
steps:
  - name: test
    image: rust:1-slim
    run: cargo test --locked
    timeout: 30m
```

Everything else, including building from source, GitHub and Bitbucket, SSO and notifications, is in [docs/GETTING_STARTED.md](docs/GETTING_STARTED.md).

## Documentation

[Status and what was verified](docs/STATUS.md) · [Architecture](docs/ARCHITECTURE.md) · [Security](docs/SECURITY.md) · [Database](docs/DATABASE.md) · [API](docs/API.md) · [Integrations](docs/INTEGRATIONS.md) · [Getting started](docs/GETTING_STARTED.md) · [Migrating from Jenkins](docs/MIGRATING_FROM_JENKINS.md) · [CI](docs/CI.md) · [Plan](docs/PLAN.md) · [Tech stack](docs/TECH_STACK.md) · [Reporting a vulnerability](SECURITY.md)

## What it is not

Not a drop-in Jenkins replacement: it does not run Jenkinsfiles. Not a sandbox for hostile code: step containers drop all capabilities but share the host kernel, `--runtime runsc` works only with gVisor's host networking, and Kata does not work yet ([docs/SECURITY.md](docs/SECURITY.md#4-job-isolation)).

## License

[Apache-2.0](LICENSE). Built by Codemax IT Solutions Pvt. Ltd.
