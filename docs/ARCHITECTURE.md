# Architecture

**Design.** Only part is built, see [STATUS.md](STATUS.md). It exists so a reviewer can see the shape in one page.

## Components

```mermaid
flowchart LR
  U[Browser / CLI] -->|HTTPS| S
  S[server: UI, API, queue, secrets, artifacts] --- D[(SQLite + data dir)]
  S -->|poll: branches, tags, PRs. Set status| F[Forge: GitHub, Bitbucket Cloud]
  R1[build runner] -->|HTTPS, outbound only| S
  R1 -->|container API| E[Docker or Podman]
  E --> C1[step container]
  R2[deploy runner on a target host] -->|HTTPS, outbound only| S
  R2 --> P[deploy script as the job user]
```

Every arrow starts at the side that opens the connection. Nothing points at a runner, and
nothing points from the forge to the server.

| Part | Does | Never does |
|---|---|---|
| **server** | Serves UI and API, polls the forges, parses the pipeline file, queues runs, stores secrets, logs and artifacts, reports status to the forge | Runs job code, clones a repository, talks to a container runtime, connects to a runner |
| **runner** | Claims work from the server, runs it with its executor, streams logs back, uploads and downloads artifacts | Listens on a port, decides policy |
| **container executor** | Runs each step in its own container, with a per-run network, workspace volume and cache volume | Gives a step the runtime socket |
| **shell executor** | Runs each step as a process of a dedicated job user on the runner's host | Runs untrusted work. Isolates anything |

Server and runner are the same binary. A runner has exactly one executor, chosen by whoever
installs it. A host that needs both runs two runner services.

## Network: outbound only

| From | To | For |
|---|---|---|
| Browser, CLI | Server | UI and API |
| Runner | Server, HTTPS | Claim jobs, send logs and results, upload and download artifacts |
| Server | Forge API, HTTPS | Poll, fetch the pipeline file, set commit status, mint clone tokens |
| Runner (build) | Forge and registries, HTTPS | Clone, pull images |
| Server | Identity provider (v0.2) | OIDC login |

Not in the table, because it does not exist: any connection from the internet to the server,
from the server to a runner, or from one runner to another. A runner can sit in a different
network segment as long as it can reach the server's HTTPS port. Standard proxy variables and
an extra CA file are honoured by the server and the runner, and the runner passes them to the
clone step.

## Runners

Installed like GitLab Runner: copy the binary, register with a single-use token, run as a
systemd service.

| Property | v0.1 |
|---|---|
| Install | Static Linux binary (amd64, arm64) with a shipped systemd unit. Container image for those who prefer it. Packages later |
| Identity | Registration token is exchanged for a credential kept in a 0600 file |
| Settings | Flags or environment in the service unit: server URL, executor, labels, capacity, job user, proxy, CA file |
| Selection | A run names labels. The server offers it only to runners that have every label **and** are assigned to that project |
| Capacity | Runs at once. Fixed at one for the shell executor |
| Lifecycle | Pause (no new work), revoke (credential dead), drain on service stop |
| Versions | The runner sends its protocol version. The server accepts the current and previous one. Upgrade the server first |

## Life of a run

1. The poller lists branches, tags and open pull requests of each connected repository and
   compares them with the last state it saw. A change becomes a run, once.
2. The server fetches the pipeline file at that commit through the forge API. It is parsed and
   validated. An invalid file creates a failed run with the error and line.
3. Server-side policy decides: start now, or wait for approval (fork PR). It also decides which
   secrets this run may use and which runners may take it.
4. The run is queued in SQLite. A runner's long-poll returns it with a lease.
5. The runner prepares an empty workspace, attaches the project's cache (read-only for
   untrusted runs), runs the fixed clone step (shallow by default), then each step in order.
   It stops at the first failure. Every step gets the built-in variables: `CI`, commit, branch,
   PR number, run number, run URL.
6. Output is masked in the runner, sent in small batches, masked again and appended to a log
   file by the server, and pushed to open browsers over SSE.
7. Paths listed under `artifacts:` are packed into one archive. The runner computes its
   SHA-256 and uploads it. The server checks the digest and stores the file.
8. The runner reports the result and removes what it created. The server sets the commit status.

If the pipeline has `deploy:` entries and the build succeeded, then for each entry, in order:

9. The server checks the entry's environment: is this branch allowed, is this a pull request,
   is approval required. A deploy that needs approval waits here and holds no runner.
10. The deploy job goes to each runner assigned to that environment, one at a time. The runner
    downloads the artifact, verifies the SHA-256, unpacks it into an empty directory and runs
    the entry's script as the job user. No clone happens on the target.
11. The server records the deployment: environment, run, commit, digest, who started it, who
    approved it, result per host.

Run states: `queued`, `awaiting_approval`, `running`, then one of `success`, `failure`,
`cancelled`, `timed_out`, `lost`. A queued run always shows why it is waiting. Each deploy
entry has the same states.

A pull request run builds the PR's head commit. Building the merge result is a v0.3 option.

## What survives what

Jenkins resumes pipelines after a restart and its shell step outlives both controller and
agent restarts ([JENKINS_REFERENCE.md](JENKINS_REFERENCE.md#14-durability-and-resume)).
millgate v0.1 is simpler and says so:

| Event | v0.1 behaviour |
|---|---|
| Server restarts or is upgraded | Runs continue. The runner buffers output and results, and retries until the server is back. Leases are not expired for time the server was down. Polling resumes from the stored state, so nothing is built twice |
| Runner is stopped with a grace period | It takes no new work and finishes its current runs (drain) |
| Runner is killed or its host dies | The lease expires and the run is `lost`. Automatic re-queue is a v0.2 opt-in, because repeating a deploy is not always safe |
| Runner starts | It removes any container, network, volume, workspace or job-user process left by a previous instance |
| Run is cancelled | The step gets a stop signal, then is killed after a grace period |
| Server and runner both lost | Finished runs, logs and artifacts are on disk. Running ones are `lost` |

Re-attaching a restarted runner to its still-running work is deferred.

## Deployment layouts

| Layout | What runs where | Use for | Risk |
|---|---|---|---|
| **A. All-in-one container** | Server with an embedded container runner, runtime socket mounted | Trials only | A server bug is root on the host. Fork PR builds and the shell executor are disabled |
| **B. Server plus native runners** (recommended) | Server on one host (container or systemd). Build runners on other hosts with a rootless runtime. A shell runner on each target host | Production | A container escape reaches a build host that holds nothing else. A deploy job can do what its job user can do on that target |
| **C. Two containers on one host** | Server container (no socket) and runner container (socket) | Small installs, trusted repositories | A job escape reaches the host the server is on |

Illustrative layout B, not final:

```sh
# server host
docker run -d --name millgate -p 443:8443 -v millgate-data:/data -v /etc/millgate:/tls:ro \
  -e MILLGATE_LISTEN=0.0.0.0:8443 -e MILLGATE_TLS_CERT=/tls/cert.pem -e MILLGATE_TLS_KEY=/tls/key.pem \
  ghcr.io/cdmx-in/millgate:<version> server

# each runner host: no inbound port needed
sudo install -m 0755 millgate /usr/local/bin/millgate        # after verifying the checksum
sudo millgate runner register --server https://millgate.example.internal --token <token>
sudo install -m 0644 packaging/millgate-runner.service /etc/systemd/system/
sudo systemctl enable --now millgate-runner
```

Why each risk exists, and what reduces it, is in [SECURITY.md](SECURITY.md#4-job-isolation).

## Data

One directory on the server holds everything:

| Path | Content |
|---|---|
| `/data/millgate.db` | SQLite: users, sessions, tokens, projects, members, forge connections and last-seen refs, secrets (encrypted), runners, environments, runs, steps, artifacts (name, size, digest), deployments, audit log |
| `/data/logs/` | One append-only file per step |
| `/data/artifacts/` | One opaque archive per upload, never unpacked on the server |
| `/data/master.key` | Only if no key was supplied from outside |

On a runner host: its credential file, cache volumes or directories (safe to delete), and
per-job workspaces that are removed after each job.

Backup is a consistent SQLite snapshot plus the directories. The key is left out unless asked.

Retention: runs older than the configured age are pruned with their logs and artifacts,
**except** the artifacts of the last five successful deploys of each environment. One global
setting in v0.1, per-project settings and pinned runs in v0.2. Each log line is stored with
its timestamp from the start, so the format does not have to change later.

## Deliberately absent

A message broker, a cache server, a second database, a plugin host, a custom wire protocol, an
inbound endpoint for the forge. The runner speaks plain HTTPS and JSON to the same server that
serves the UI.
