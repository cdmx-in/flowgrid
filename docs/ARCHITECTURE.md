# Architecture

**Planned.** Nothing here is built. It exists so a reviewer can see the shape in one page.

## Components

```mermaid
flowchart LR
  U[Browser / CLI] -->|HTTPS| S
  F[Forge: GitHub] -->|signed webhook| S
  S -->|API: file at SHA, commit status| F
  S[server: UI, API, queue, secrets] --- D[(SQLite + data dir)]
  R[runner] -->|HTTPS long-poll, outbound only| S
  R -->|container API| E[Docker or Podman]
  E --> C1[step container]
  E --> C2[step container]
```

| Part | Does | Never does |
|---|---|---|
| **server** | Serves UI and API, verifies webhooks, parses the pipeline file, queues runs, stores secrets and logs, reports status to the forge | Runs job code, clones a repository, talks to a container runtime |
| **runner** | Polls for work, creates the per-run network and volume, starts one container per step, streams logs back | Listens on a port, stores secrets on disk, decides policy |
| **step container** | Runs one step's commands with the workspace mounted | Sees the Docker socket, other runs, or secrets it did not list |

Server and runner are the same binary and the same image, started with different subcommands.

## Life of a run

1. The forge sends a webhook. The server checks size, rate and signature, drops duplicates.
2. The server asks the forge API for the commit, the fork status and the pipeline file at that SHA.
3. The file is parsed and validated. An invalid file creates a failed run with the error and line.
4. Server-side policy decides: start now, or wait for approval (fork PR). It also decides which
   secrets this run may use and which runner pool may take it.
5. The run is queued in SQLite. A runner's long-poll returns it with a lease.
6. The runner creates a network and an empty workspace volume, mounts the project's cache
   (read-only for untrusted runs), runs the fixed clone step (shallow by default), then each
   step in order. It stops at the first failure. Every step gets the built-in variables: `CI`,
   commit, branch, PR number, run number, run URL.
7. Output is masked in the runner, sent in small batches, masked again and appended to a log
   file by the server, and pushed to open browsers over SSE.
8. The runner reports the result and removes the containers, network and volume.
9. The server sets the commit status on the forge.

Run states: `queued`, `awaiting_approval`, `running`, then one of `success`, `failure`,
`cancelled`, `timed_out`, `lost`. A queued run always shows why it is waiting.

A pull request run builds the PR's head commit. Building the merge result is a v0.3 option.

## What survives what

Jenkins resumes pipelines after a restart and its shell step outlives both controller and
agent restarts ([JENKINS_REFERENCE.md](JENKINS_REFERENCE.md#14-durability-and-resume)).
millgate v0.1 is simpler and says so:

| Event | v0.1 behaviour |
|---|---|
| Server restarts or is upgraded | Runs continue. The runner buffers output and results, and retries until the server is back. Leases are not expired for time the server was down |
| Runner is stopped with a grace period | It takes no new work and finishes its current runs (drain) |
| Runner is killed or its host dies | The lease expires and the run is `lost`. Automatic re-queue is a v0.2 opt-in, because repeating a deploy is not always safe |
| Runner starts | It removes any container, network or volume left by a previous instance |
| Run is cancelled | The step gets a stop signal, then is killed after a grace period |
| Server and runner both lost | Finished runs and logs are on disk. Running ones are `lost` |

Re-attaching a restarted runner to its still-running containers is deferred.

## Deployment layouts

| Layout | Containers | Use for | Risk |
|---|---|---|---|
| **A. All-in-one** | 1: server with an embedded runner, Docker socket mounted | Trials, a single trusted team | A server bug is root on the host. Fork PR builds are disabled |
| **B. Split, one host** | 2: server (no socket) and runner (socket) | Small production, trusted repositories | A job escape reaches the host the server is on |
| **C. Split, separate hosts** (recommended) | 2 or more: server on one host, runners elsewhere, rootless | Production. Required before running anything untrusted | A job escape reaches only a runner host that holds nothing else |

Illustrative layout B, not final:

```yaml
services:
  server:
    image: ghcr.io/cdmx-in/millgate:<version>
    command: server
    ports: ["8080:8080"]
    volumes: ["data:/data"]
  runner:
    image: ghcr.io/cdmx-in/millgate:<version>
    command: runner --server http://server:8080
    volumes: ["/var/run/docker.sock:/var/run/docker.sock"]
volumes: { data: {} }
```

Why the socket risk exists at all, and what reduces it, is in
[SECURITY.md](SECURITY.md#4-job-isolation).

## Data

One directory holds everything:

| Path | Content |
|---|---|
| `/data/millgate.db` | SQLite: users, sessions, tokens, projects, members, secrets (encrypted), runners, runs, steps, webhook deliveries, audit log |
| `/data/logs/` | One append-only file per step |
| `/data/artifacts/` | v0.2. One opaque archive per upload |
| Cache volumes | On the runner host, not in `/data`. One per project and cache key. Safe to delete |
| `/data/master.key` | Only if no key was supplied from outside |

Backup is a consistent SQLite snapshot plus the directories. The key is left out unless asked.

Retention: runs older than the configured age are pruned with their logs. One global setting
in v0.1, per-project settings and pinned runs in v0.2. Each log line is stored with its
timestamp from the start, so the format does not have to change later.

## Deliberately absent

A message broker, a cache server, a second database, a plugin host, a custom wire protocol.
The runner speaks plain HTTPS and JSON to the same server that serves the UI.
