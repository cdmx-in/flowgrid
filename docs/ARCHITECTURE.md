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
6. The runner creates a network and a workspace volume, runs the fixed clone step, then each
   step in order. It stops at the first failure.
7. Output is masked in the runner, sent in small batches, masked again and appended to a log
   file by the server, and pushed to open browsers over SSE.
8. The runner reports the result and removes the containers, network and volume.
9. The server sets the commit status on the forge.

If the runner stops renewing its lease, the run is marked `lost`.

Run states: `queued`, `awaiting_approval`, `running`, then one of `success`, `failure`,
`cancelled`, `timed_out`, `lost`.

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
| `/data/master.key` | Only if no key was supplied from outside |

Backup is a consistent SQLite snapshot plus the directories. The key is left out unless asked.

## Deliberately absent

A message broker, a cache server, a second database, a plugin host, a custom wire protocol.
The runner speaks plain HTTPS and JSON to the same server that serves the UI.
