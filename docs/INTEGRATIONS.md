# Integrations

**Mostly planned.** Built: GitHub and Bitbucket Cloud by polling and signed webhooks (tested only against fakes),
local users and single sign-on (OpenID Connect), personal API tokens ([API.md](API.md)), [health and
metrics](#health-and-metrics), Google Chat, email and WhatsApp notifications, [log shipping to
OpenSearch](#log-shipping-to-opensearch), the read-only Jenkins importer, and the runner install files. Versions
refer to the scope table in [PLAN.md](PLAN.md#3-scope).

## How integrations work without plugins

Three mechanisms cover everything. None of them loads third-party code into the server.

| Mechanism | For | Example |
|---|---|---|
| **Built in** | Things that need the server's trust: source access, login, secrets, status reporting, deploys | GitHub App, Bitbucket token, environments |
| **A container step** | Any tool that has an image | Trivy, Terraform, kubectl, Helm, AWS CLI, Ansible, k6 |
| **API and webhooks** | Anything else, in either direction | Trigger a run with `curl` and a personal token ([API.md](API.md)). Receive a signed event on every state change (webhooks: v0.2) |

The rule for adding a built-in: only when it must hold a credential or make a trust decision on
the server. Otherwise it is a container step and we maintain nothing.
## Built-in integrations by release

| Area | Integration | When | Notes |
|---|---|---|---|
| **Source** | GitHub: App set up through the browser, polling for push, PR and tag, commit status | v0.1 (M1) | Short-lived tokens, no personal access token stored. The App has no webhook of its own, and may add one per repository |
| | Bitbucket Cloud: access token, polling for push, same-repository PR and tag, commit build status, webhook | v0.1 (M4). Built against a fake | See the comparison below. Never tried against Bitbucket Cloud |
| | Bitbucket Cloud pull requests from forks | v0.3 | Needs short-lived tokens |
| | Gitea / Forgejo, GitLab | v0.3 | |
| | Bitbucket Data Center | Later | Different API and authentication |
| | Any git host, triggered through the API | v0.1 | Public repos first, credentials with v0.2 |
| **Change detection** | Polling, outbound only | v0.1 | The default, and the fallback |
| | Webhooks from GitHub and Bitbucket Cloud | v0.1. Built against fakes | Optional for GitHub, needed in practice for Bitbucket. Registered through the forge's API at connect, `https` only. A valid webhook only triggers an immediate poll, and lets polling slow down |
| **Login** | Local users | v0.1 | |
| | OIDC: Google, AuthBridge and any provider with a discovery document (Keycloak, Authentik, Entra ID, Okta, GitLab, ...) | Built early, in v0.1's tree | One generic implementation with presets for Google and AuthBridge. Tried only against a fake provider. See [README](../README.md#-single-sign-on) |
| | GitHub login | v0.3 | |
| | LDAP, SAML | Not planned | Put an OIDC bridge in front |
| **Triggers** | Push, pull request, tag, manual, API | v0.1 | |
| | Manual with typed parameters, cron | v0.2 | |
| **Runners** | Native Linux binary as a systemd service, or the container image | v0.1 | amd64 and arm64. Outbound only, proxy and private CA supported |
| | `.deb` and `.rpm` packages | v0.2 | |
| | Windows and macOS | Later | Open question 10 |
| **Execution** | Docker, and Podman through its compatible API | v0.1 | Tested against both |
| | Shell on the runner host | v0.1, opt-in | For deploys and host-bound builds. No isolation, see [SECURITY.md](SECURITY.md#4-job-isolation) |
| | gVisor or Kata, through the runner's runtime setting | v0.1 | `--runtime`, built, not the default, untried with either sandbox |
| | Private registries | v0.2 | |
| | Kubernetes | Later | |
| | SSH executor, shell executor on the server | Not planned | The runner goes to the host, not the other way round |
| **Deploy** | Artifacts with SHA-256, environments mapped to runners, allowed branches, approval, redeploy | v0.1 (M3) | The target's runner pulls. Nothing connects to the target |
| | Parallel deploy to several hosts, approver must differ from author | v0.2 | |
| | Signed artifacts | v0.3 | |
| **Notifications** | Commit status on the forge | v0.1 | |
| | Google Chat (Cards v2 through an incoming webhook), email (SMTP, HTML and plain text) | **Built.** Not tried against a real Chat space or a real mail server | A maintainer picks channels and when, per project. [Details](#notifications-google-chat-email-and-whatsapp) |
| | WhatsApp (an approved template through Meta's Business Cloud API) | **Built.** Only run against a fake server, never against real WhatsApp | [Details](#whatsapp-what-you-need-from-meta) |
| | Slack, signed generic webhook | v0.2, **not built** | The generic webhook also covers Mattermost, Discord, Teams and chat tools with compatible hooks |
| **Secrets** | Built-in encrypted store, project and environment scope | v0.1 | |
| | Short-lived OIDC tokens for jobs: AWS, GCP, Azure, Vault | v0.3 | The job fetches cloud or vault secrets itself, so no per-vendor code on the server |
| **Storage** | Local disk for logs and artifacts | v0.1 | |
| | S3-compatible | Later | |
| **Observability** | Liveness and readiness endpoints, `flowgrid healthcheck`, the Health page | v0.1, built | See [Health and metrics](#health-and-metrics) |
| | JSON logs, audit events on stdout | v0.1 | Ready for any log shipper or SIEM |
| | Prometheus `/metrics` | v0.1, built | Off until a token is set. Never scraped by a real Prometheus yet |
| **Observability** | Health endpoint, JSON logs, audit events on stdout | v0.1 | Ready for any log shipper or SIEM |
| | Log shipping to OpenSearch 2.x: step logs, audit events, run events | v0.1, **built** | Checkpointed, at least once, off by default. [Details below](#log-shipping-to-opensearch) |
| | Prometheus `/metrics` | v0.2 | |
| | OpenTelemetry traces | Later | |
| **Interfaces** | REST API with personal tokens: list projects, read runs and logs, start and cancel runs, with the user's own permissions and never more. `lint` command | v0.1, built | [API.md](API.md). Admin operations are not part of it |
| | CLI for run, logs and local `exec` | v0.2 | |
| **Jenkins** | Side-by-side operation, converter for declarative Jenkinsfiles, Jenkins-named variable aliases | v0.3 | Best effort. See [PLAN.md](PLAN.md#6-migrating-from-jenkins) and the feature comparison in [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md) |
| **Jenkins** | Importer: reads a Jenkins, reports per job, drafts `.flowgrid.yml`, creates projects on request | Built. A fake in tests, one real Jenkins read once | Read-only, admins only. See [below](#jenkins-importer-read-only) and [MIGRATING_FROM_JENKINS.md](MIGRATING_FROM_JENKINS.md) |
| | Side-by-side operation, Jenkins-named variable aliases | v0.3 | See [PLAN.md](PLAN.md#6-migrating-from-jenkins) and the feature comparison in [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md) |
## Health and metrics

Built. Tested against the server's own router and the real binary on sockets (plain and
TLS). **Not tried with a real Prometheus, Alertmanager, blackbox exporter or load balancer**;
the scrape settings and rules below were written from the metric names and not evaluated
(`promtool check rules` was not run).

| Path | Who | Answers |
|---|---|---|
| `GET /healthz` | Anybody, no database | `200 {"status":"ok"}` while the process runs |
| `GET /readyz` | Anybody | `200 {"status":"ready"}`, or `503 {"status":"not_ready","failing":"database"}`. The check that fails is `database` (does not answer `SELECT 1` in 1 s), `migrations` (the newest one is missing) or `data_dir` (a small file cannot be written) |
| `GET /metrics` | The metrics token, or an admin's session | Prometheus text format 0.0.4. **404 while no token is set** |
| `GET /api/v1/health/stats` | Admins | The numbers of the Health page, as JSON |

The two health paths say a fixed word and the name of the failing check, and nothing else: no
version, path, host or error text. They use no session and are not counted by the login limit.
The readiness check runs at most once a second, one at a time, so a crowd of callers costs one
query. Liveness stays 200 while readiness fails.

**`flowgrid healthcheck`** is for the container's `HEALTHCHECK`, because the image has no shell,
curl or wget. It asks `/readyz` at `--listen` (`FLOWGRID_LISTEN`, default `127.0.0.1:8080`; an
address that means "all" becomes the loopback), prints one line and exits 0 or 1, and gives up
after 3 seconds. It **refuses any address that is not this host's** (loopback, or one the host
has) before connecting, and reads at most a kilobyte of an answer. Without a certificate it speaks HTTP. With `--tls`, or `FLOWGRID_TLS_CERT` set
(as for the server), it speaks HTTPS and **does not verify the certificate**: it asks an address
of this host and sends only `GET /readyz`, so there is nothing for an impostor to take, and a
check that needed the name in the certificate would fail for the wrong reasons. The proxy
settings are ignored.

```yaml
# compose.yaml, under the server's service
healthcheck:
  test: ["CMD", "/usr/local/bin/flowgrid", "healthcheck"]
  interval: 30s
  timeout: 5s
  start_period: 20s
  retries: 3
```

**Metrics.** Set `FLOWGRID_METRICS_TOKEN` (at least 32 printable characters, no spaces) or
`FLOWGRID_METRICS_TOKEN_FILE`. A shorter one stops the server at start. Prefer these to the flag,
which shows in the process list. Send `Authorization: Bearer <token>`. The token is kept as a
digest, compared in constant time, and appears in no log, error, audit entry or page. A token
file is read up to 1 KiB, and the server logs a warning if group or others can read it (`chmod 600`).

| Family (all `flowgrid_`) | Type | Labels | From |
|---|---|---|---|
| `build_info`, `process_start_time_seconds`, `process_uptime_seconds`, `process_resident_memory_bytes` | gauge | `version` on the first | The process. Memory from `/proc`, absent elsewhere |
| `ready` | gauge | | The readiness check |
| `runs`, `queue_oldest_age_seconds` | gauge | `state`: queued, awaiting_approval, running | Database. Queue depth is `runs{state="queued"}` |
| `runs_finished_total`, `steps_finished_total` | counter | `state`: success, failure, cancelled, timed_out, lost, skipped | Memory, **from zero at every start** |
| `run_duration_seconds` | histogram | `le` (1 s to 2 h) | Memory, same. Runs that passed, failed or timed out |
| `runners` | gauge | `state`: online, paused, offline, outdated, revoked | Database. A runner is the first state it fits, in that order of precedence |
| `runner_capacity_slots`, `runner_slots_in_use` | gauge | | Database. Capacity counts online runners that are not paused |
| `runner_heartbeat_age_seconds` | gauge | `stat`: min, max | Database. Absent without runners |
| `poll_cycles_total`, `poll_errors_total`, `poll_last_success_timestamp_seconds`, `poll_duration_seconds` | | `forge` | Memory. A round with nothing connected is a clean round |
| `forge_rate_limit_pause_seconds`, `forge_rate_limit_remaining` | gauge | `forge` | The forge client. `remaining` is the last answer's, absent until there is one |
| `database_size_bytes`, `database_wal_size_bytes` | gauge | | File sizes |
| `data_dir_used_bytes`, `log_stored_bytes` | gauge | | A walk of the data directory every five minutes, absent until the first |
| `data_dir_filesystem_size_bytes`, `data_dir_filesystem_free_bytes` | gauge | | `statvfs` |
| `login_failures_total`, `login_lockouts_total` | counter | | Memory |
| `password_hashing_permits_in_use`, `password_hashing_permits_limit` | gauge | | The hashing semaphore |
| `http_requests_total` | counter | `group`: ui, api, runner, health, metrics. `class`: 2xx to 5xx | Memory. Never a path |
| `scrape_collect_seconds` | gauge | | How long the last page took to collect |

About 80 series, whatever the number of projects, runs, runners and users. No label holds a
name, URL, branch, commit or user. **Finished runs are counters in memory, not read from the
table**, so they reset when the server restarts (Prometheus handles that), and the table is
never scanned for a scrape. The Health page reads history from the database instead, which is
why `runs` has `started_at` and `finished_at`.

A scrape runs at most one at a time, reads the database with a few indexed queries, and is
kept for 5 seconds, so scraping more often than that costs nothing. The Health page's JSON is
kept the same way, so any number of open tabs cost one set of queries every 5 seconds. If the database does not
answer within 5 seconds the scrape ends with 503 and gives the connection back.

```yaml
# prometheus.yml
scrape_configs:
  - job_name: flowgrid
    scheme: https
    metrics_path: /metrics
    scrape_interval: 30s
    authorization:
      type: Bearer
      credentials_file: /etc/prometheus/flowgrid-metrics-token
    static_configs:
      - targets: ["flowgrid.example.internal"]
```

```yaml
# rules.yml. Windows below are for the default poll interval of 30 s. A window must hold
# several polling rounds: with --poll-secs above 200, widen the 15m ones to four intervals.
groups:
  - name: flowgrid
    rules:
      - alert: FlowgridDown            # also fires on 401, 404 and 503 from the scrape
        expr: up{job="flowgrid"} == 0
        for: 2m
      - alert: FlowgridNotReady
        expr: flowgrid_ready == 0
        for: 2m
      - alert: FlowgridQueueStuck      # a run has waited, and there was room for it, or no room at all
        expr: |
          flowgrid_queue_oldest_age_seconds > 900
          and on() (flowgrid_runner_slots_in_use < flowgrid_runner_capacity_slots
                    or flowgrid_runner_capacity_slots == 0)
        for: 5m
      - alert: FlowgridNoRunnerOnline  # some runner is silent or outdated, and none is online
        expr: |
          flowgrid_runners{state="online"} == 0
          and on() sum(flowgrid_runners{state=~"offline|outdated"}) > 0
        for: 10m
      - alert: FlowgridPollFailing     # nearly every round of the last 15 minutes had an error
        expr: |
          increase(flowgrid_poll_errors_total{forge="github"}[15m])
            / increase(flowgrid_poll_cycles_total{forge="github"}[15m]) > 0.9
        for: 10m
      - alert: FlowgridPollStalled     # no round ended in 15 minutes: the poller itself is stuck
        expr: increase(flowgrid_poll_cycles_total{forge="github"}[15m]) == 0
        for: 5m
      - alert: FlowgridDiskNearlyFull
        expr: |
          flowgrid_data_dir_filesystem_free_bytes / flowgrid_data_dir_filesystem_size_bytes < 0.10
          or flowgrid_data_dir_filesystem_free_bytes < 1073741824
        for: 10m
```

What these do and do not say. `QueueStuck` stays quiet while every slot is busy: a long queue
behind busy runners is load, not a fault. `NoRunnerOnline` stays quiet on a new installation
(no runners) and while every runner is paused on purpose. `PollFailing` is a ratio of rounds, so
it does not depend on the interval, has nothing to say before the first round (a division by
zero is no alert), and **fires for as long as any one repository cannot be read**, as it does
during a rate-limit pause: a round counts as failed when any repository in it failed. The Health
page names the repository. `PollStalled` is for a poller that has stopped, and is only right
while rounds come at least every few minutes: with a long `--poll-secs` it fires constantly
unless its window grows with it. `poll_last_success_timestamp_seconds` is for a dashboard: it is 0 until the first round with no
error, and it moves on an installation that polls nothing. `DiskNearlyFull` says nothing where
the disk size cannot be read (the series is absent).

**The Health page** (admins, in the menu between Runners and Settings) shows the verdict
(healthy, degraded with reasons, not ready), the queue, runs of the last 24 hours and 7 days
with success rate and median and 95th-percentile duration, runners, polling, the server and its
disk, and the counters for failed logins. Each thing that is wrong has a "what to do" line.
A server on which no runner can take a build is degraded: none registered or online, or those
online only run security checks, are paused or serve no project. It
refreshes every 10 seconds while the tab is visible, and keeps the last numbers with a "Stale"
mark if a refresh fails. Run counts are read from the `runs_finished` index alone, which holds
every run of the week; durations come from the 5,000 newest finished runs of it, and
a run that was refused at once is dated by its creation and has no duration.

## Jenkins importer (read-only)

The one integration that talks to a Jenkins. The server (for the wizard) or the `flowgrid
migrate jenkins` command (for the CLI) calls it. It holds an API token, so it is built in, and
only an admin can use it.

| | |
|---|---|
| Direction | Outbound only, `GET` only. The client has no way to send another method |
| Address | https. Plain http only after an explicit, stored and audited acknowledgement. A private CA can be pasted. There is no way to skip certificate checks |
| Credential | A user and an API token, as HTTP Basic. Stored sealed under the master key, or used for one session, or read from an environment variable by the command |
| Reads | `whoAmI/api/json`, `me/api/json`, `api/json` with a `tree` (the job list of the root and of each folder, a probe, the version when the `X-Jenkins` header is missing), `job/<path>/config.xml`, `pluginManager/api/json`, `computer/api/json`. Nothing else |
| Never | Starts a build, changes a setting, follows a redirect to another host, runs a script, reads a credential's value |
| Limits | 5,000 jobs, 10 folder levels, 5 MiB an answer, 12,000 requests a scan, 30 s a request |
| A scan | One task per connection at a time. An admin can cancel it, it stops at its next request, and one that runs longer than two hours is stopped. A job whose configuration could not be fetched keeps what an earlier scan stored |
| Errors shown | Three sentences: could not reach Jenkins, Jenkins refused the user name or token, Jenkins did not answer as expected. No body, header or address. A connection test is audited |
| Proxy | `HTTPS_PROXY` and `NO_PROXY` are honoured, except for a loopback address |

Threats and what stops them: [SECURITY.md](SECURITY.md#14-importing-from-jenkins).

## GitHub and Bitbucket Cloud side by side

Both work with outbound access only. What differs, and what is still unverified, is in
[STATUS.md](STATUS.md#what-was-actually-checked-while-planning).

| | GitHub | Bitbucket Cloud |
|---|---|---|
| Connect | Create an App from the setup page. Browser redirects and one outbound call | Paste an access token and name the workspace |
| Credential held by the server | App private key. It mints one-hour tokens | The admin token (reads, build statuses, webhooks), long-lived, which never leaves the server, and a clone token that only reads. Rotate both |
| Which credential | GitHub App | Workspace access token (Premium), repository access token, or a service account's API token, for the admin token. For cloning, a token with Repository read only. App passwords are being retired and are not supported. Which plan gives read-only repository-scoped tokens is not verified: [SECURITY.md](SECURITY.md#5-secrets) |
| Clone credential given to a job | One repository, read-only, one hour | The clone token: read-only, long-lived, and for every repository it can see. Without one, runs wait, unless an admin accepts that runners get the admin token |
| Find changes | List branches, tags and open PRs. Unchanged answers are free (conditional requests) | Same lists. Every request counts |
| Webhook | A hook per repository, made with the "Webhooks" repository permission of the App. `X-Hub-Signature-256` | A hook per repository, made with the token's Webhooks scope. `X-Hub-Signature` |
| Polling once a hook has delivered | Every 15 minutes | Every hour |
| Request budget | About 5,000 an hour per installation (recalled, not re-checked) | 1,000 an hour, rolling. More only on large paid workspaces |
| Fork detection | From the pull request's head repository | Source repository differs from destination |
| Fork PRs built | After approval | Not in v0.1 |
| Build status | Commit status: pending, success, failure, error | Build status: in progress, successful, failed, stopped |
| Read the pipeline file | Contents API at the commit | Source API at the commit |

The forge interface is exactly those rows: connect, list repositories, list refs and pull
requests, read a file at a commit, clone credential, set status, and create and delete a
hook. It is the `Repo` type in `server/repo.rs`.
## Notifications: Google Chat, email and WhatsApp

Built ahead of the plan, as one module (`src/server/notify/`). **It has been run against a fake
Chat endpoint and a fake mail server written for the tests, and against the real
`chat.googleapis.com` once, with a made-up key (it answered 400). It has not posted to a real
space or sent through a real mail server. WhatsApp has only ever talked to a fake server: not one
request has gone to Meta.** The steps to check that are in
[PLAN.md](PLAN.md#notifications-google-chat-and-email-built-ahead-of-v02).

| | |
|---|---|
| **Events** | A run ending in any final state: succeeded, failed, cancelled, timed out, lost. A run whose pipeline file is invalid never ran and sends nothing |
| **Channels** | An admin adds them under Admin > Integrations > Notifications: add, edit, disable, delete, *Send test notification*. At most 50. Moving an email channel (server, port, encryption, username or certificate) needs the password typed again, and the stored password is sealed for where it goes, so a row edited in the database cannot send it elsewhere |
| **Who may use a channel** | Set by an admin per channel: *every project*, or a list of projects. Off by default. A maintainer sees, and can connect, only the channels open to their project, and one that is not answers like one that does not exist. An admin can connect any project. Taking a project off the list, or turning *every project* off, removes the choices of the projects that are no longer listed |
| **Rule per project** | A maintainer or admin chooses, for each channel: *every finish*, *failures only* (failed, timed out, lost) or *failures and the first success after one*. "After one" means the run before it of the same branch, tag or pull request, not counting cancelled runs. Runs are compared by number: if two overlap and both pass, only the one that finishes first is reported as the recovery |
| **Google Chat** | A `cardsV2` message with a header, a status line, decorated-text rows (project, branch, tag or pull request, short commit and subject, duration, runner, the failing step) and an *Open run* button, plus `fallbackText` for notifications. Only the address Chat gives, `https://chat.googleapis.com/v1/spaces/ID/messages?key=...&token=...`, is accepted. No image is used |
| **Email** | One multipart message, HTML and plain text, over SMTP with STARTTLS or TLS from the first byte, a username and password, a sender and up to 10 recipients. The server's certificate is checked against the host's trusted authorities and, if an admin pasted one for the channel, that private authority. A 600 px table layout with inline styles (the narrow-screen rules in a `<style>` of their own, the dark-mode ones in another), a coloured band that also says the state in words, a bulletproof *Open run* button. No remote image, no tracking, no script |
| **WhatsApp** | One approved *template* message to each of up to 20 phone numbers, through the Business Cloud API: a `POST` to `https://graph.facebook.com/<version>/<phone number ID>/messages` with the token as a bearer. The host is fixed in the code (nobody types an address), the version is one constant. [What you need from Meta](#whatsapp-what-you-need-from-meta) |
| **Links** | Built only from `--external-url`. Without it the message has no button, and the test result says so |
| **Delivery** | Through an outbox written in the transaction that ends the run. A worker sends, one task per channel, so a broken channel holds up only itself. A timeout, `429` or a `5xx` is retried up to 5 times (30 s, 2 min, 8 min, 32 min); any other answer is not. A channel holds at most 200 unsent messages: more are dropped, counted on the channel (shown with a warning, and reset when an admin changes it), and no other channel is affected. A finish reported twice, or a restart between the queueing and the sending, never makes a second message. Only a crash between a send and the write of its result can |

What a message never holds: log text, environment values, the error text a runner reported,
a secret. The project name, ref, commit subject, step name and runner name come from
repositories and from the people who run them: they are cut, stripped of control and
direction-changing characters, escaped in HTML, and in Chat have their angle brackets
replaced, because `<users/all>` in a Chat text mentions the whole space. Detail in
[SECURITY.md](SECURITY.md#notifications).

Limits: delivery is at least once (the crash above sends that one message again); an SMTP host
given as a name is not resolved and checked, so a name that points at an internal address is
accepted (the channel is an admin's to make; an address that is written as one is checked, in
every notation); a connection is made per message, with no pool; a maintainer cannot see or
remove a choice an admin made for a channel that is not open to that project.

### WhatsApp: what you need from Meta

**Never tried against real WhatsApp.** Flowgrid's side was built from Meta's documentation and run
against a fake server in the tests; nobody has held a token. Expect to adjust. The screens named
here are those of Meta's documentation as it was known, and may have moved.

A business may start a conversation only with an approved **template**; a free-form message is
allowed only within 24 hours after the person last wrote to the business. Flowgrid always starts
the conversation, so it always sends a template, and the page asks for its name.

| You need | Where it comes from |
|---|---|
| A WhatsApp Business account and a sending phone number | Meta Business settings, WhatsApp Manager. For trying it, Meta's API setup gives a test number, which can message only the numbers you add as allowed recipients (otherwise `131030`) |
| The **phone number ID** | WhatsApp, API setup: the ID of the sending number, digits only. It is not the phone number itself |
| An **access token** with the `whatsapp_business_messaging` permission | A system user of the business, with the account assigned, generates a token that does not expire. The temporary token on the API setup page lasts 24 hours and is for trying only |
| A **template**, approved, category *Utility*, with this body and four text parameters in this order | WhatsApp Manager, message templates. Give an example for each parameter when Meta asks |
| The template's **language code** | The one it was registered in: `en_US`, `en`, `pt_BR`... |
| **Recipients** who have agreed to be messaged | Their numbers in international form: a plus sign, the country code and the number, 8 to 15 digits (`+919876543210`). Meta's policy needs opt-in; Flowgrid does not check it |

The body to register, exactly (the parameters are not at the start or the end, which Meta does
not allow):

```
Flowgrid: run {{2}} of {{1}} {{3}}.

Open the run: {{4}}

Sent by Flowgrid, your CI server.
```

| Parameter | Is | Example |
|---|---|---|
| `{{1}}` | The project name, cut to 60 characters on one line | `billing-api` |
| `{{2}}` | The run number | `17` |
| `{{3}}` | What happened to the run, in words | `succeeded`, `failed`, `was cancelled`, `timed out`, `was lost` |
| `{{4}}` | The link to the run, from `--external-url`. Without it, a sentence that says there is none (Meta refuses an empty parameter) | `https://ci.example/runs/42` |

The *Send a test* button sends the same template with `Sample project (test)` and run `42` to every
recipient. It tells you what Meta said, as one of Flowgrid's own sentences: the template missing
(`132001`), the wrong number of parameters (`132000`), a bad or expired token (`190`), a number that
is not allowed (`131030`) and so on. **Meta's own words are never shown or kept**, because they can
quote the number, and only the code in them is read. "Meta accepted it" does not mean the phone
showed it.

- **Cost** is Meta's: it charges for template messages by its own price list. Flowgrid sends one
  message to each recipient for each run that matches the project's rule, so *failures only* costs
  least.
- **Failures:** a timeout, a rate limit (`4`, `80007`, `130429`, `131056`, HTTP `429`) or a server error is
  retried like the others (up to 5 tries). A refusal is not. One refused number does not stop the
  others, and when a retry is due only the numbers that were not messaged yet are tried again
  (`notify_outbox_deliveries`, which holds a hash of the number, not the number), so nobody is billed
  twice for a timeout. An answer that concerns the whole channel (token, template, account) ends the try
  at once.
- **Personal data:** the numbers are shown to admins on the channel's page and nowhere else. They
  are not logged and not in the audit log, and in a sentence they read `+91 ••••• 1234`.
- **The token** is stored encrypted, bound to the channel and the phone number ID, and never shown
  again; leave the field empty to keep it. Changing the phone number ID needs the token typed again.

## Log shipping to OpenSearch

**Built, off by default.** The server sends three kinds of document to an OpenSearch 2.x
cluster, each kind chosen by an admin:

| Kind | `event_type` | Source | One document per |
|---|---|---|---|
| Step logs | `step_log` | The step's log file, as the runner uploaded it | Line |
| Audit events | `audit` | `audit_entries` | Row |
| Run events | `run_event` | The `run.*` rows of the event log (`events`) | Run created, started, finished |

Not shipped: Flowgrid's own process log (what the server prints). Use Fluent Bit or Docker's
logging driver for that. Not built: Elasticsearch, Loki, Splunk and Datadog (a different
destination later), AWS SigV4 signing for the managed AWS service, and OpenSearch data streams
(see "Why daily, monthly or yearly indices" below).

**Where:** *Admin > Audit and logs > Log shipping* is the status page (`/mgmt/logs/shipping`),
and *Set up log shipping* the wizard (`/mgmt/logs/shipping/setup`). Everything is the
admin's. The wizard walks through seven steps: what is shipped, connect, prepare OpenSearch,
permissions, what to ship, verify and turn on, done. It remembers the non-secret values in the
browser and can be left and resumed.

### How delivery works

There is no queue and no second copy of the logs. The step logs are append-only files and the
audit table is append-only, so the shipper reads from them and keeps a checkpoint:

- `log_shipping_step_offsets`: for each step, the byte offset shipped.
- `log_shipping_streams`: for the audit table and the run events, the highest row shipped.
- Both move in the same transaction as the counters, after a batch is resolved.

A pass sends one batch at a time with `_bulk`: at most 500 documents or 5 MiB (settable from 1 to
5,000 and 16 KiB to 10 MiB), at least every 2 seconds (1 to 60). Each document is a `create`
with a deterministic `_id`:

| Kind | `_id` |
|---|---|
| Step log line | `<instance>-<run_id>-<step_index>-<byte offset of the line>` |
| Audit event | `<instance>-audit-<audit id>` |
| Run event | `<instance>-run-<run event id>` |

So a retry, a restart in the middle of a batch, or a reset of the checkpoints cannot make a
second document: the second `create` is answered `409`, which counts as delivered.

- **Per item.** The answer is read item by item. Only the items that failed are sent again.
  **Only a refusal of the document itself** is skipped: `mapper_parsing_exception` or
  `document_parsing_exception` (a `400`). It is counted, logged **without the line**, and left
  behind, so that one document cannot hold the stream up for ever. **Everything else is retried**,
  with exponential back-off (1 s doubling to 60 s, half of it random), nothing is moved, nothing
  is thrown away, and the status page shows the error: a `429` or a `5xx`, a `401`, `403` or `404`,
  and every other `400` too (a shard limit, `index_closed_exception`, `invalid_index_name_exception`,
  an alias without a write index, a `strict_dynamic_mapping_exception` from a template of someone
  else's): those are about the cluster and are the same for every document after it. A `413` for a
  whole request halves the batch, and for one small document is retried like the rest.
- **A fixed setting is used at once.** Changing the address, the sign-in, the prefix, the
  rotation, the instance name or gzip ends the retries of the batch in the air and makes it
  again from the new settings, without a pause and resume.
- **It cannot slow a run.** It is a task of its own. It reads files with a 64 KiB buffer and
  one line at a time (a line is cut at 16 KiB with a visible `... [line truncated, N more bytes]`
  marker), never holds the database connection across a network call, and holds one batch in
  memory however far behind it is. A slow or dead OpenSearch only raises the lag. Off means no
  request is made and no file is read.
- **Lines.** Split on `\n` only, never merged. Invalid UTF-8 is replaced, NUL is removed, a
  trailing `\r` is dropped, empty lines are skipped. A last line without a newline waits until its
  run has ended. A finished step is marked done 30 seconds after its run ended, once its file is read to the end.
- **A long history stays cheap.** Steps are looked at in pages after a cursor, so that two hundred
  runs that sit waiting cannot hide a newer one. A watermark (`first_run_id`) moves up to the oldest run
  that still has something to look at, and the offsets of the steps below it are forgotten: the
  table does not grow with every step ever run. Run events that are shipped, of a run that is over,
  are deleted; when run events are not being shipped, those older than 30 days. The status page
  counts at most 100,000 waiting rows ("100,000 or more") and reuses the count for five seconds.
- **The request.** Hard timeout (30 s), answer capped at 4 MiB, no redirect followed, `HTTPS_PROXY`
  and `NO_PROXY` honoured except for a cluster on loopback, gzip request bodies optional (off by default).
- **First turn-on.** Only what happens after is shipped, unless *Also send what is already
  recorded* is ticked (a run still going is shipped from its first line either way). Turning it
  off and on again resumes where it stopped. *Reset checkpoints* ships everything again.
- **Retention of Flowgrid's files is unchanged.** Nothing is deleted or changed. Cleaning up in
  OpenSearch is OpenSearch's job (the optional retention policy below).

### Why daily, monthly or yearly indices

An index is named `<prefix>-<suffix>`: `-YYYY.MM.DD` (daily, the default), `-YYYY.MM` (monthly) or
`-YYYY` (yearly), from the **event's own time, in UTC**. Not the time of sending, not the time zone
of the server. That is what makes the `_id` work as a guard: OpenSearch only refuses a second
document with the same `_id` **within one index**, so a retry or a restart after midnight, or after
a month or a year ends, has to go to the same index as the first try.

A step log line has no time of its own, so it goes to the index of the time its **run was
created**, and that is its `@timestamp` too: the same line is always the same document, whenever
it is read. When Flowgrid read it is in `read_at`, and the order of the lines of a step is
`line_offset`. In Discover a run's lines therefore sit at the time of the run's creation.

| Choice | For | Against |
|---|---|---|
| Daily | High volume, fine-grained deletion | Many small indices and shards when the volume is low |
| Monthly | A balanced choice for most installations | |
| Yearly | Low volume, the fewest shards | Coarse deletion, one index grows all year |

Keep shards between about 10 and 50 GB. The default of one primary shard fits all but very large
installations. Changing the rotation affects only documents shipped from then on. Documents
already shipped stay where they are. *Reset checkpoints* writes everything again under the
current naming, so after a change of prefix, instance name or rotation it makes duplicates across
old and new names: the confirmation says so.

Data streams were **not built**: they accept only `create`, which is what is used, but a data
stream's duplicate check is per backing index and rollover would need a rollover action in the
retention policy. The time-suffixed indices give a simpler and stronger guarantee.

### What the wizard's buttons do

| Button | Request | Notes |
|---|---|---|
| Test connection | `GET /`, `GET _cluster/health`, `GET _plugins/_security/api/account`, `GET _index_template/<prefix>` | Shows name, version, status, TLS and authentication. Whether the account may **write** cannot be checked without writing, so it says *could not be verified*, never *ok*. The security account call returns role names, not permissions |
| Preview index template | the same reads | Shows the exact JSON of the `PUT`. With the cluster not reachable, what a new template would be |
| Create or Update index template | `PUT _index_template/<prefix>` | Reads first. Identical: nothing is sent. Made by someone else and different: reported, and only replaced by *Update*. `_meta.version` is 1, then goes up by one for each change. Never touches an index |
| Create retention policy | `PUT _plugins/_ism/policies/<prefix>-retention` | Optional, asks for a confirmation, says it deletes data. Update uses `if_seq_no` and `if_primary_term` |
| Create first index | `PUT <prefix>-<suffix>` | For the current period. Nothing happens if it exists |
| Send test event | `_bulk` with `refresh=wait_for` as the stored account, then `_search` by `_id` with the credentials for the step if given | One labelled document with a random `_id` (`flowgrid-test-…`). Without credentials that may search: *written, not verified* |
| Remove test event | `DELETE <index>/_doc/<id>` with the credentials for the step | Only the document the last test event made |

Each step can take **different credentials, used once and never stored**: setting up a template
or a policy needs more rights than writing logs does. They are sent with the request, and are
not in the database, the audit log, the server log or the browser's storage.

*Retention.* ISM deletes an index N days after the index was **created**, not after its newest
document. With monthly or yearly indices, "30 days" would delete an index that is still being
written. So the button asks for *keep documents at least X days* and sets `min_index_age` to
X plus the rotation period (1, 31 or 366 days). The page says *documents are kept between X and
X+31 days*. When the rotation changes, the policy is offered an update. The policy attaches to
indices **created after it**, through `ism_template`: make it before the first index.

### The document

```json
{
  "@timestamp": "2026-12-22T16:54:02.000Z",
  "event_type": "step_log",
  "read_at": "2026-12-22T16:55:20.114Z",
  "instance": "fg-3fa91c0e",
  "run_id": 42,
  "run_number": 7,
  "step_index": 2,
  "step_name": "test",
  "project_id": 3,
  "project_name": "billing-api",
  "line_offset": 1840,
  "line": "test result: ok. 128 passed; 0 failed"
}
```

Fields are `snake_case`; `@timestamp` is the one exception. `truncated: true` marks a cut line.
Audit documents carry `audit_id`, `actor`, `actor_id`, `action`, `detail`, `user_id`,
`project_id`, `runner_id`. Run events carry `event` (`created`, `started`, `finished`), `state`,
`run_id`, `run_number`, `project_id`, `project_name`, `trigger`, `branch`, `commit_sha`,
`runner_name` and, when finished, `duration_seconds`. A run given back to the queue and claimed
again makes a second `started`.

The template maps `@timestamp` and `read_at` as `date`, ids and counts as `long`, names and `event_type` as
`keyword` (`ignore_above` 1024), `line` and `detail` as `text` with a `keyword` sub-field
(`ignore_above` 512). It sets `dynamic: false`: a field it does not know is kept in the document
and not indexed, so that a newer Flowgrid is never refused by an older template, and no field
can be created from outside. Defaults: 1 shard, 1 replica, refresh every 5 s, priority 200.

### The account Flowgrid writes with

The account that is **stored** in Flowgrid can create indices and add documents, and nothing else.
Verified on OpenSearch 2.19.9 (see [STATUS.md](STATUS.md#log-shipping-what-was-verified)):

```
PUT _plugins/_security/api/roles/flowgrid_log_writer
{
  "cluster_permissions": ["cluster_monitor", "indices:data/write/bulk"],
  "index_permissions": [{
    "index_patterns": ["flowgrid-2*"],
    "allowed_actions": ["create_index", "index"]
  }]
}

PUT _plugins/_security/api/internalusers/flowgrid_logs
{ "password": "<choose a long password>", "opendistro_security_roles": ["flowgrid_log_writer"] }
```

OpenSearch 3 refuses a bulk write without the cluster permission `indices:data/write/bulk`
(`403`, seen on 3.10.1); 2.19.9 did without it. `index` holds the same action for the index itself,
and the `write` group is not needed. `cluster_monitor` is for the test connection. Replace `flowgrid-` with your prefix. The role has no
template, policy, read or delete rights on purpose. **`index` cannot be limited to creating
documents**: it also lets the account overwrite one that has the same `_id`, so a leaked
password can add documents, and can replace those of these indices, but cannot read, search or
delete them. The pattern is `<prefix>-2*` (the prefix, a dash and a year) on the role, the
template and the retention policy, so that none of them reaches an index of someone else's that only
starts with the prefix. The wizard lists any that exist already and match, and refuses a prefix that starts with
`security`, `opendistro` or `opensearch`.

Looking for the **test event** needs `search`, and removing it `delete`. The stored account has
neither, so the wizard asks for credentials for that step (used once, not stored): without them the
test event is written and reported *sent, not verified*.

**Privacy.** OpenSearch has no per-project permissions for these documents: anyone who can read
`<prefix>-*` reads the logs of every project, private repositories included. Give the readers of the
index the same standing as the people who may read every repository.

**The name of the server** (`instance`) is made up when shipping is first set up (`fg-` and eight
hexadecimal digits), so that two servers never share one by default. The wizard shows it and asks
for a confirmation, and it stays as it is. It is in every document and `_id`.

### Finding the logs in Dashboards

Create an index pattern `<prefix>-*` with the time field `@timestamp`, open Discover, and filter
`event_type:step_log`, `audit` or `run_event`. To follow one run: `run_id`. Lines of one step
are in `line_offset` order. An optional *Dashboards address* (https only) puts an *Open in
Dashboards* link on the status page.

### Versions checked

The OpenSearch documentation (the `main` branch of `opensearch-project/documentation-website`,
which is the current "latest" and describes 3.x, read 2026-12-22) for: the Bulk API, create and
get index template, the ISM API and policies, default action groups, the security roles, users,
account and API key APIs. Everything that is sent was then run against a real OpenSearch
**2.19.9**, with the security plugin on. OpenSearch's own API keys (`Authorization: ApiKey`) came
in 3.7: on 2.x use a user name and password. Not checked: any version before 2.19.

## Things people expect that are container steps, not integrations

Security scanners, SARIF upload, test reporting, deploy tools, cloud CLIs, code-quality
services, package publishing. Each is an image and a few lines of pipeline. We will publish
example pipelines rather than wrappers.

## Security rules every integration follows

- The server reaches out, nothing reaches in. If an inbound integration is added later, it is
  authenticated before parsing: signature or token, constant-time compare.
- Outbound webhooks are signed, time out, and never show the response body to users. (A Chat
  webhook is not signed by us: the address itself carries Google's key and token.)
- The server reaches out, nothing reaches in. The one inbound integration is the signed
  webhook: authenticated before parsing, by signature, constant-time compare, and it can only
  make the server fetch from the forge sooner. Any later inbound integration follows the same rules.
- Outbound webhooks are signed, time out, and never show the response body to users.
- Credentials for an integration are stored encrypted, like any secret, and are write-only.
- Prefer short-lived tokens over stored keys wherever the other side supports them.
- An integration never widens what a fork pull request can reach.

Detail in [SECURITY.md](SECURITY.md).
