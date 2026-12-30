# Architecture

**Design.** Only part is built, see [STATUS.md](STATUS.md). It exists so a reviewer can see the shape in one page.

## Components

```mermaid
flowchart LR
  U[Browser / CLI] -->|HTTPS| S
  S[server: UI, API, queue, secrets, artifacts] --- D[(SQLite + data dir)]
  S -->|poll: branches, tags, PRs. Set status. Register hooks| F[Forge: GitHub, Bitbucket Cloud]
  F -.->|optional: signed webhook, only "look now"| S
  R1[build runner] -->|HTTPS, outbound only| S
  R1 -->|container API| E[Docker or Podman]
  E --> C1[step container]
  R2["deploy runner on a target host (not built)"] -->|HTTPS, outbound only| S
  R2 --> P[deploy script as the job user]
```

Every arrow starts at the side that opens the connection. Nothing points at a runner. The
one arrow from the forge to the server is the dotted one, the optional signed webhook, which
carries no information the server uses: it only makes the server ask the forge sooner.

| Part | Does | Never does |
|---|---|---|
| **server** | Serves UI and API, polls the forges, parses the pipeline file, queues runs, stores secrets, logs and artifacts, reports status to the forge | Runs job code, clones a repository, talks to a container runtime, connects to a runner |
| **runner** | Claims work from the server, runs it with its executor, streams logs back, uploads and downloads artifacts | Listens on a port, decides policy |
| **container executor** | Runs each step in its own container, with a per-run network, workspace volume and cache volume | Gives a step the runtime socket |
| **shell executor** (not built, planned for deploys) | Would run each step as a process of a dedicated job user on the runner's host | Run untrusted work. Isolate anything |

Server and runner are the same binary. Every runner today uses the container executor. Once
there is a shell executor, a runner will have exactly one of the two, chosen by whoever installs
it, and a host that needs both will run two runner services.
## Network: outbound only

| From | To | For |
|---|---|---|
| Browser, CLI | Server | UI and API |
| Runner | Server, HTTPS | Claim jobs, send logs and results, upload and download artifacts |
| Server | Forge API, HTTPS | Poll, fetch the pipeline file, set commit status, mint clone tokens |
| Runner (build) | Forge and registries, HTTPS | Clone, pull images |
| Server | Identity provider, HTTPS, only if an admin set one up | OIDC login: discovery, keys, the token request, userinfo. `HTTPS_PROXY` is honoured |
| Server | The host of a person's picture, HTTPS, at sign-in | The picture. A host other than the issuer's must be on the public internet and is reached directly, **not** through `HTTPS_PROXY` |
| Server | Identity provider (v0.2) | OIDC login |
| Server | OpenSearch, HTTPS, only if an admin turned log shipping on | Send step logs, audit events and run events. See [Log shipping](#log-shipping) |

Not in the table, because it does not exist: any connection from the internet to the server,
from the server to a runner, or from one runner to another. A runner can sit in a different
network segment as long as it can reach the server's HTTPS port. Standard proxy variables and
an extra CA file are honoured by the server and the runner, and the runner passes them to the
clone step.
## Runners

Installed like GitLab Runner: get the binary, register with a single-use token, run as a
systemd service. The server hands out the binary itself, as packages and an install script
([below](#runner-install-files)).

| Property | v0.1 |
|---|---|
| Install | `.deb`, `.rpm` or binary archive (amd64, arm64) with a systemd unit, served by the server, or one `curl … \| sh` line. Container image for those who prefer it. Signed packages and an apt or yum repository later |
| Identity | Registration token is exchanged for a credential kept in a 0600 file |
| Settings | Flags or environment in the service unit: server URL, labels, capacity, proxy, CA file (executor and job user come with the shell executor, not built) |
| Selection | A run names labels. The server offers it only to runners that have every label **and** are assigned to that project |
| Capacity | Runs at once. A shell executor (not built) would be fixed at one |
| Lifecycle | Pause (no new work), revoke (credential dead), drain on service stop |
| Versions | The runner sends its protocol version. The server accepts only its own (now 5). Upgrade the server first, then every runner |
## Who calls the server

Three kinds of caller reach `/api/v1`, and one gate decides each request (`auth::authorize`, from
the `Need` and the token declaration of the route in `routes()`).

| Caller | Proves it with | Reaches | Checked |
|---|---|---|---|
| A person in the browser | Session cookie, with an `Origin` check on changes | Every route their role allows | Role read on every request |
| A script of a user | `Authorization: Bearer fgt_…`, no cookie, no `Origin` check | Only the routes declared for tokens ([API.md](API.md)) | The smallest of the user's role now, the token's scope and its project list |
| A runner | `Authorization: Bearer fgr_…` | `/api/v1/runner/…` | Credential, protocol version, and the run it holds |

How a request authenticated is one value, `Via`, on the `Caller` that handlers receive.
Nothing else asks. The token store, the limits and the OpenAPI document are in
`src/server/tokens/`, and its SQL is in the data layer, `src/server/db/tokens.rs`, like all SQL.

## Life of a run

1. The poller lists branches, tags and open pull requests of each connected repository and
   compares them with the last state it saw. A change becomes a run, once.
2. The server fetches the pipeline file at that commit through the forge API. It is parsed and
   validated. An invalid file creates a failed run with the error and line.
3. Server-side policy decides: start now, or wait for approval (fork PR; approval is not built,
   so it is skipped). It also decides which runners may take the run.
4. The run is queued in SQLite. A runner's long-poll returns it with a lease. Which secrets each
   step gets is decided now, and their values read.
5. The runner prepares an empty workspace, attaches the ref's cache (each branch, tag and pull
   request has its own; none for a run given a secret limited to branches or tags), runs the fixed
   clone step (shallow by default), then each step in order. It stops at the first failure.
   Every step gets the built-in variables: `CI`, commit, branch, PR number, run number, run URL.
   A step also gets the secrets it lists.
6. Output is masked in the runner, sent in small batches, masked again and appended to a log
   file by the server, and pushed to open browsers over SSE.
7. After a step that lists `artifacts:`, the runner packs those paths into one archive (a
   `.tar.gz` for that step), in a container that only reads the workspace. It computes the
   SHA-256 and uploads it. The server checks the digest, reads through the archive and stores it.
8. The runner reports the result and removes what it created. The server sets the commit status.

**Deploys are not built** (a `deploy:` key is refused today). The design: if the pipeline has
`deploy:` entries and the build succeeded, then for each entry, in order:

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

## The data layer

Every statement of the server is in `src/server/db/`, and nothing outside it names `sqlx` or
`sea_orm` (a test fails on it). SQLite, WAL and the one pooled connection are as before; SeaORM
runs on that same connection. In three layers:

```text
routes / background jobs     auth gate: Access::of(&caller)     Access::runner(id)     Access::system()
          |
repositories  db/<area>.rs    pub async fn f(c: &impl Conn, access: &Access, ..)   the visibility rule is applied here
          |
entities (generated, private) and Sql (fixed fragments, bound values)  ->  one SQLite connection
```

- **Who is asking is a type.** `db::Access` is `Admin`, `Member`, `Token`, `Runner` or `System`. Every
  repository function that can return or change a project's data takes one and applies it itself,
  so a handler cannot leave the rule out: it is SQL's row-level security, emulated, because SQLite
  has none. A project the access may not see answers like one that does not exist. The leak matrix
  (`db/leak_tests/`) runs every function as every kind of caller and compares what comes back
  with what that caller may see.
- **A transaction is a `Tx`** and the audit entry of a change is written in it (`audit::change(&tx, ..)`).
  Nothing holds a `Tx` across network I/O.
- **Entities are generated** from the migrated schema (53, one per table); a test fails when
  one drifts. They never leave `db/`: repositories speak plain structs.
- **`Sql`** is for joins, aggregates, keyset paging and the logs; its text is `&'static str` and its
  values are bound. Plans that matter (the Jobs list, the audit log) have tests.
- Details, the allow-list of what may still touch the database from outside `db/`, and how to add
  a query: [DATABASE.md](DATABASE.md#the-data-layer), [CODING_STANDARDS.md](CODING_STANDARDS.md).

## Reading runs across projects: the Jobs list

`GET /api/v1/runs` lists every run the caller may see, newest first, for the Jobs page. It is
the one place that reads runs across projects. The request is parsed in `server/runs_list.rs`
and all its SQL is in `server/db/runs_list.rs`.

- **The caller's access is part of the query.** `Access::of(&caller)` is `Admin` for an admin,
  `Member(user id)` for anyone else and `Token` for an API token with a project list. The access
  chooses the `FROM` clause (for a member, an inner join on `members`; for a token, one on its
  project list), and every query in the module is built from it. Nothing is filtered after
  the fact, so counts, search results, filters, cursors and error messages are made from the
  visible runs only. A project the caller cannot see and one that does not exist answer alike.
- **Keyset pages.** Newest run id first, `before` is the cursor, 25 a page by default and 50 at
  most. The cursor is a plain run id (a search adds its anchor, below). It hides nothing and
  grants nothing: the scope applies in the SQL whatever the id is, so an id from another project
  or past the end only gives the caller's own runs, and a malformed one is a 400. An admin's page
  is one walk of the runs from the newest. A member's is one walk of each of her projects, each
  stopping after a page, merged: nothing is sorted however many runs one project holds.
- **Counts per state** come from the same visible set with every filter but the state one, in the
  same read as the page (one short transaction, no network call inside it). They are made for
  the first page only, and `counts=0` leaves them out, as the Jobs page does for its list of
  finished runs, which sits under the active list that already has them.
- **Search** reads at most the newest 5,000 runs the caller sees at or below its anchor, and the
  answer says when that cut it. The first page's anchor is its newest run, and the cursor
  carries it, so every page looks at the same window while runs arrive. A client that changes
  the anchor only moves the window: it is always 5,000 runs.
- **Waiting reasons** are asked of `queue::waiting_reason` once per project and label set on the
  page, after the connection is let go. A run's start and end are not recorded yet: those two
  fields are null, and are two constants in `runs_list.rs` to change when they are.
- Cancelling from the list is the existing `POST /api/v1/runs/{id}/cancel`. The list only says,
  with `can_cancel`, what that route will accept for this caller.

## What survives what

Jenkins resumes pipelines after a restart and its shell step outlives both controller and
agent restarts ([JENKINS_REFERENCE.md](JENKINS_REFERENCE.md#14-durability-and-resume)).
Flowgrid v0.1 is simpler and says so:

| Event | v0.1 behaviour |
|---|---|
| Server restarts or is upgraded | Runs continue. The runner buffers output and results, and retries until the server is back, also past what a proxy answers meanwhile: a 401, 404, 409 or 426 counts only with Flowgrid's own error body, and 408 and 429 are retried. A run told to stop drops what it still cannot send after 10 seconds. Leases are not expired for time the server was down. Polling resumes from the stored state, so nothing is built twice |
| Runner is stopped with a grace period | It takes no new work and finishes its current runs (drain) |
| Runner is killed or its host dies | The lease expires and the run is `lost`. Automatic re-queue is a v0.2 opt-in, because repeating a deploy is not always safe |
| Runner starts | It removes any container, network, volume, workspace or job-user process left by a previous instance |
| Run is cancelled | The step gets a stop signal, then is killed after a grace period |
| Server restarts (metrics) | Counters (`flowgrid_runs_finished_total`, login failures, the run duration histogram) start from zero, which Prometheus reads as a reset. What the Health page draws comes from the database and survives |
| Server and runner both lost | Finished runs, logs and artifacts are on disk. Running ones are `lost` |
| Server restarts while log shipping is on | It resumes from its checkpoints. A batch that was in the air is sent again and the second copy of each document is refused by its `_id`, so nothing is lost or doubled |
| OpenSearch is down or slow | Nothing on the run path notices. The shipper backs off and the lag grows, one batch in memory. The log files, the database and the runners are not affected |

Re-attaching a restarted runner to its still-running work is deferred.
## The user pages

Every signed-in user, not only admins, has three pages beside the project and run pages:

| Page | Reads | Notes |
|---|---|---|
| Home `/` | `GET /api/v1/home`, every 5 s while visible | One scoped read: needs attention (the latest build of a project or its security check failed, or a run has waited over two minutes, with the reason a runner is not taking it), running and queued runs, project cards with their last ten builds, the security check (of the default branch, else the newest; also a column of the Projects list) and a Run now flag, and the last seven days' tiles. Queries start from the caller's projects in SQL. Lists are capped (48 projects, 30 active, 20 failed and 20 waiting for attention). `src/server/home.rs` |
| Account `/account` | `GET /api/v1/projects`, `/account/sessions` | Profile, password (reusing `POST /api/v1/password`), active sessions, what the role allows per project, and preferences kept in the browser only. `src/server/sessions_list.rs` |
| Help `/help` | none | Static: the words, the roles, the pipeline file, common problems. |

"This week" is the last seven days counted back from now in epoch seconds, not a calendar
week, so no time zone enters it. A run is counted by when it was made. The median duration is
`runs.finished_at - runs.started_at` over the newest 5,000 finished runs of the week; runs from
before those columns existed have neither and are left out of it.

## The web UI map

One page shell (`index.html`, the same for every address; the script picks the page and the API is the gate) serves two portals,
switched at the top of the sidebar. The route table is `web/src/routes.ts`, the sidebar is `web/src/nav.ts`, and a test checks that
every admin page is in the sidebar or is a page below one.

| Portal | Pages |
|---|---|
| App (`/`) | Home, Projects (a project has two tabs, Runs and Activity, and shows its pipeline and notifications on the page), Jobs (every run you may see), Account (profile, password, sessions) with your API tokens at `/account/tokens`, Help, API help |
| Admin (`/mgmt`) | **Overview** (health), **Users** (a user has a page: Overview, Access, Sessions, Activity), **Runners** (a runner has a page, and the install commands), **Projects**, **Authentication** (Single sign-on, API tokens), **Integrations** (GitHub, Bitbucket, Notifications: Google Chat, email, WhatsApp; Jenkins import), **Audit and logs** (Audit log, Activity, Log shipping), **Settings** (how long the logs are kept, and the archive) |

Rules that shape it: a thing has one home (single sign-on is under Authentication, not Integrations; retention is a setting, not part of
the audit log page); an entity has a page of its own and a table row is a real link to it; the audit log and the activity log are
separate pages because one is the permanent record and the other is kept for a limited time. The one page that needs a
different content security policy is `/github/handoff`, where the GitHub App manifest is posted to github.com; every other page,
including the GitHub page, is an ordinary page that the script swaps in without a reload (`web/src/routes.ts`, `FULL_LOAD`).

The design pieces are shared, so that a page is made of parts and not drawn again: `Select`, `Dialog`, `DataTable` (toolbar, table
and pager are one card), `Tabs`, and for the page of one entity `EntityHeader`, `FactCard` and their kin (`web/src/entity-ui.tsx`).
Colour, radius, shadow and spacing come from the tokens in `web/src/style.css`; controls are flat and softly filled, without outlines.
`docs/CODING_STANDARDS.md` ("Web UI") lists the rules a test enforces and the ones a reviewer does.

## Health and metrics

Three views of the same server, all read-only. **Liveness** (`/healthz`) touches nothing.
**Readiness** (`/readyz`) asks the database `SELECT 1` and for its newest migration, and writes a
small file in the data directory, each with a one second limit, one check at a time, kept for a
second, so the single database connection is never queued behind by a crowd of probes. Both are
unauthenticated and answer a fixed word.

**Metrics** (`/metrics`) and the **Health page** (`/api/v1/health/stats`) combine two sources.
Counters of what happened (runs and steps finished, logins, requests, polling rounds) are
atomics in memory, bumped where it happens (`queue::end`, the runner's step route, the login
route, the request guard, the poll loop). Gauges of what is (runs waiting, runners, file sizes,
disk) are read when asked, with a few indexed queries that each take the one connection and give
it back. The metrics page is kept for 5 seconds and built by one scrape at a time, and gives up
after 5 seconds. History for the page (runs per hour and day, durations) is a `GROUP BY` over
`runs.finished_at`, which is why a run now records `started_at` and `finished_at`. There is no
time-series storage: a Prometheus keeps the history that is wanted for longer than a week.

`flowgrid healthcheck` is the same binary asking `/readyz` of the server on this host, for a
container with no shell.

## Deployment layouts

| Layout | What runs where | Use for | Risk |
|---|---|---|---|
| **A. All-in-one container** | Server with an embedded container runner, runtime socket mounted | Trials only | A server bug is root on the host. Fork PR builds are disabled, and so would be the shell executor (not built) |
| **B. Server plus native runners** (recommended) | Server on one host (container or systemd). Build runners on other hosts with a rootless runtime. Once built, a shell runner on each target host | Production | A container escape reaches a build host that holds nothing else. A deploy job (not built) could do what its job user can do on that target |
| **C. Two containers on one host** | Server container (no socket) and runner container (socket) | Small installs, trusted repositories | A job escape reaches the host the server is on |

Illustrative layout B, not final:

```sh
# server host
docker run -d --name flowgrid -p 443:8443 -v flowgrid-data:/data -v /etc/flowgrid:/tls:ro \
  -e FLOWGRID_LISTEN=0.0.0.0:8443 -e FLOWGRID_TLS_CERT=/tls/cert.pem -e FLOWGRID_TLS_KEY=/tls/key.pem \
  ghcr.io/cdmx-in/flowgrid:<version> server

# each runner host: no inbound port needed, and no Flowgrid installed beforehand
curl -q -fsSL --proto '=https' --tlsv1.2 https://flowgrid.example.internal/install/runner.sh \
  | FLOWGRID_TOKEN=<token> sudo --preserve-env=FLOWGRID_TOKEN sh
```

Why each risk exists, and what reduces it, is in [SECURITY.md](SECURITY.md#4-job-isolation).
## Runner install files

A host that is about to become a runner does not have Flowgrid, so the server carries the runner
and serves it. That keeps the runner at the version whose protocol the server speaks (the server
accepts only its own, and refuses the rest with a message).

| Route | Serves |
|---|---|
| `GET /install/manifest.json` | The server's version and protocol version, its configured external URL (or `null`), and each file: `kind` (`deb`, `rpm`, `tar`), `arch` (`amd64`, `arm64`), `version`, `name`, `size`, `sha256`. `404` with `no packages available` when there are none |
| `GET /install/SHA256SUMS` | The same list in `sha256sum -c` format |
| `GET /install/packages/<name>` | One file, streamed from disk with its length, `Content-Disposition: attachment`, and an `ETag` (its SHA-256). At most 8 downloads at once and 2 from one address, then `503` with `Retry-After`. A download that takes more than 10 minutes is cut off and gives its place back |
| `GET /install/runner.sh` | The install script ([source](../src/server/install_runner.sh)), with the server's address filled in |

They are public (the host that asks has no credential yet) and read-only, and hold no secret:
the one-time registration token travels only from the runner to `/api/v1/runner/register`. They sit
in the route table with `Public`, and the public-route and role-matrix tests name them, so a
new public route fails a test until someone decides.

- **Where the files come from.** One directory, `--package-dir` or `FLOWGRID_PACKAGE_DIR`, default
  `/usr/share/flowgrid/packages`. The directory is listed, at most 512 entries of it, and the listing
  is kept for 3 seconds (one request makes a new one, the others wait or use it; a name that cannot be a
  package is answered with `404` before any of that). Only regular files
  whose names are exactly `flowgrid-runner_<version>_<amd64|arm64>.deb`,
  `flowgrid-runner-<version>-<release>.<x86_64|aarch64>.rpm` or `flowgrid-linux-<amd64|arm64>.tar.gz` count.
  A requested name is **compared with** that listing and never joined into a path, so there is no
  traversal to get wrong, and a link or a directory with a package's name is not served. Hashes are
  kept by size and time, so a file is read once. **Of each format and architecture exactly one version is
  offered: the newest**, compared as dpkg compares (0.10.0 is newer than 0.9.0, a `~git…` build is older
  than its release), so the script and the page have nothing to choose between, and cannot choose an older
  one by mistake. A missing or empty directory is not an error: the
  endpoints answer `404` and the server runs as before.
- **Architectures.** The image build makes the packages of the architecture it runs on, so an image
  holds one architecture's files. Nothing is invented: the manifest lists what the directory holds.
  Mount the other architecture's files to serve both ([packaging/README.md](../packaging/README.md#architectures)).
- **The address in the script** is `FLOWGRID_EXTERNAL_URL` and nothing else, never the `Host`
  header. It is checked at startup, and the server refuses to start with a value that is not
  `http(s)://host[:port]` made of letters, digits, dots, hyphens and an IPv6 address. It is
  checked again when the script is made. Without it the script is a stub that says to set it and exits 1.
  The Runners page shows the same address (the manifest carries it as `external_url`) in the
  commands it prints, and falls back to the browser's address, with a warning, when there is none.
- **The script** is POSIX `sh`, fully downloaded before anything runs, and fails with a plain sentence at each step. It
  takes the token from the environment only (`--token` is refused, with a sentence that says to set `FLOWGRID_TOKEN`), and `--server`, which must be the server the script came from.
  Details: [README](../README.md#-install-a-runner).

## Data

One directory on the server holds everything:

| Path | Content |
|---|---|
| `/data/flowgrid.db` | SQLite: users, sessions, tokens, projects (and where each one's code comes from), members, forge connections and last-seen refs, secrets and registry logins (encrypted), runners, runs, steps, notification channels, the Jenkins importer's findings, the audit log (`audit_entries`, `audit_changes`, `audit_chain`) and the event log (`events`). One migration, `migrations/0001_init.sql`; every table, key and rule is in [DATABASE.md](DATABASE.md) |
| `/data/logs/` | One append-only file per step. Log shipping reads them and never changes them |
| `/data/artifacts/` | One `.tar.gz` for each step that kept files, named by its row. Read through on arrival, never unpacked on the server |
| `/data/master.key` | Only if no key was supplied from outside |

On a runner host: its credential file, cache volumes or directories (safe to delete), and
per-job workspaces that are removed after each job.

Backup is a consistent SQLite snapshot plus the directories. The key is left out unless asked.

Retention: runs older than the configured age are pruned with their logs and artifacts,
**except** the artifacts of the last five successful deploys of each environment. One global
setting in v0.1, per-project settings and pinned runs in v0.2. Kept files have their own age
(`--artifact-days`, 30) and are removed by the hour, and a project past `--artifact-project-mb`
loses its oldest, sparing the default branch's newest from other refs. Each log line is stored with its timestamp from the start, so the format does not
have to change later.
## Log shipping

An optional task inside the server sends three kinds of document to OpenSearch: step logs, audit
events and run events. It is off until an admin turns it on, and then only what was chosen.

```mermaid
flowchart LR
  L[(step log files)] --> T
  A[(audit_entries)] --> T
  E[(events: run.*)] --> T
  T[shipper task: batch, bulk, per-item results] -->|HTTPS, _bulk, create with a fixed _id| O[(OpenSearch)]
  T --> C[(checkpoints in SQLite)]
```

- **Sources stay the truth.** Nothing is copied into a queue. A checkpoint is the byte offset of a
  step's file, or the highest id of `audit_entries` or of `events`. It moves after a batch is
  resolved, in the same transaction as the counters.
- **At least once, without duplicates.** `_id` is derived from the instance, the run, the step and
  the byte offset (or the row id), and the index name from the event's own UTC time. A retry or
  a restart sends the same `_id` to the same index, and a second `create` is a `409`, which counts
  as delivered. This holds across midnight, a month end and a year end, in the three index
  rotations (daily, monthly, yearly).
- **Cannot slow a run.** A separate task, bounded buffers, one batch in memory, no database
  connection held over the network. Runner log uploads and logins do not wait for it.
- **Run events are the `run.*` rows of `events`**, the event log the rest of the server already writes
  (created, started, succeeded, failed, ...), so that a run's history is recorded in one place. The stream
  is still called `run_events`; its checkpoint is an `events` id.

Details, the fields, the account it writes with and the retention policy: [INTEGRATIONS.md](INTEGRATIONS.md#log-shipping-to-opensearch).
The tables are `log_shipping_destinations` (settings and counters), `log_shipping_step_offsets`,
and `log_shipping_streams`, in the one migration, and their SQL is one file (`src/server/db/shipping.rs`).

## The audit log and the event log

Two logs, both in the database and both written through one module, `server/audit/`.

| | Audit log | Event log |
|---|---|---|
| Says | who changed what, who was refused | what happened: transitions, never heartbeats |
| Written | in the transaction of the change, with the before and after of each field | after the fact, best effort: it never fails what it describes |
| Kept | for ever unless an admin sets a retention, and then only what a full export reached | 90 days and 1,000,000 rows by default, pruned every ten minutes |
| Protected | append-only triggers, a hash chain, a check of the chain | none needed |
| Read by | admins | admins; a project's members, for that project |

A request carries its id, address and user agent in a task-local set once at the edge, so that
every entry written under it, however deep, has them. The one database connection is never held
across slow work: the check of the chain, the export and the pruning take a page at a time.
`registry.rs` is the one place that says what an action is called, how serious it is, which icon
draws it and what sentence it makes, as a list of parts the UI renders as text. Background tasks
(`audit::events::start`): look for runner and rate-limit transitions every five seconds; prune,
and check the chain, every ten minutes.

## Deliberately absent

A message broker, a cache server, a second database, a plugin host, a custom wire protocol, an
inbound endpoint through which a forge can start a run (the webhook route only asks for a
fetch). The runner speaks plain HTTPS and JSON to the same server that serves the UI.
