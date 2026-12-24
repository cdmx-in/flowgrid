# Plan

Planning document. What is built is ticked in section 5 and described in [STATUS.md](STATUS.md).

## 1. Goal

A self-hosted CI/CD server and job runner that is easier to run and nicer to use than Jenkins:
fast, small, simple to deploy, secure by default, with integrations that do not need a plugin
system.

Three requirements shape v0.1:

1. **It works behind a firewall.** The server makes outbound calls only. Nothing on the
   internet has to reach it.
2. **Runners install natively**, like GitLab Runner: one binary on a host, registered with a
   token, running as a service, connecting out to the server.
3. **It deploys to end systems.** A runner on the target host pulls the built artifact and
   runs the deploy there.

**Non-goals:** running Jenkinsfiles, a hosted multi-tenant service, a plugin marketplace,
high availability across regions, replacing a build system (it runs your build, it is not one).

## 2. Why build this

Honest check first: good small CI servers exist. **Woodpecker CI** is the closest (Go, server +
agent, SQLite, container steps, several forges). If the brief were only "small CI on push",
adopting it would be the zero-code answer.

The case for building:

1. **Jenkins is also a job runner and a deploy tool.** Teams keep it for parameterised manual
   jobs, scheduled jobs and agents on target hosts, with per-job permissions. Newer CI tools
   treat these as an afterthought.
2. **Security posture is designed in**, not configured later: fork approval, opt-in secrets,
   no interpolation, no privileged mode, policy on the server and never in the repo file.
3. **One binary** for server and runner, with a first-run wizard and no config files.
4. **Ownership** of roadmap and release cadence.

If those four are not worth the effort, adopt Woodpecker. Decided: build.

## 3. Scope

### v0.1, in four milestones

**v0.1 is now about twice the size of the first plan.** Polling for two forges, native
runners, a shell executor, artifacts and deployments all moved in. So it ships as four
milestones, each usable on its own and each tagged as a pre-release.

| Milestone | Tag | You can | Phases |
|---|---|---|---|
| **M1 Build** | `v0.1.0-alpha.1` | Run CI on push, PR and tag for GitHub repos, from behind a firewall, on natively installed runners. One trusted team, no secrets yet | 0 to 2 |
| **M2 Team** | `v0.1.0-alpha.2` | Add users with roles, secrets with masking, approval for fork PRs, audit log | 3 |
| **M3 Deploy** | `v0.1.0-beta.1` | Build an artifact and deploy it to target hosts, with environments, approval and redeploy | 4 |
| **M4 Bitbucket and release** | `v0.1.0` | Use Bitbucket Cloud repos the same way. Signed release, backup, audits, measured targets | 5 to 6 |

What v0.1 contains when all four are done:

| Area | In v0.1 |
|---|---|
| Shape | One binary: `server`, `runner`, `lint`, `backup`. SQLite. Runs natively under systemd or as a container |
| Change detection | **Polling**, outbound only: push, pull request and tag. Plus an **optional signed webhook** per repository, which only makes the next poll immediate and lets polling slow down. It makes the server reachable from the forge, a deliberate exception: optional for GitHub, needed in practice for Bitbucket Cloud |
| Forges | GitHub (App, set up through the browser) and Bitbucket Cloud (access token). Commit build status on both |
| Runners | Native install, token registration, system service, outbound only, proxy and private CA, labels, capacity, pause, revoke, drain, version check |
| Executors | Docker or Podman. Shell on the runner host, opt-in, with guardrails |
| Pipelines | YAML file, sequential steps, `when` filters, per-step timeout, shallow clone, dependency cache |
| Deploy | Artifacts with SHA-256, environments mapped to runners on target hosts, allowed branches, approval, redeploy of an earlier run |
| People | Local users, four fixed roles, API tokens, audit log (hash-chained, with before and after) and event log |
| Secrets | Encrypted at rest, opt-in per step, per-environment secrets, log masking |
| Operations | Web UI with live logs, re-run, cancel. Retention that keeps deployed artifacts. Backup and restore. Signed binary and image, SBOM. Built early: `/healthz`, `/readyz`, `flowgrid healthcheck`, the Health page and a token-guarded Prometheus `/metrics` ([INTEGRATIONS.md](INTEGRATIONS.md#health-and-metrics)) |
| Operations | Web UI with live logs, re-run, cancel. Retention that keeps deployed artifacts. Backup and restore. Signed binary and image, SBOM |
| Logs elsewhere | Optional shipping of step logs, audit events and run events to OpenSearch 2.x, checkpointed and off by default (built, see [INTEGRATIONS.md](INTEGRATIONS.md#log-shipping-to-opensearch)). Other destinations, and shipping the server's own process log, are not planned: Fluent Bit or Docker's logging driver does that |

### Moved out of v0.1 to make room

| Moved to v0.2 | Why it can wait |
|---|---|
| OIDC login | Local users and roles are enough to start. Say so if single sign-on is needed on day one (question 5) |
| Webhook receiver | The server is not reachable from the forge. When it arrives, a webhook only triggers an immediate poll |
| OIDC login | Local users and roles are enough to start. Say so if single sign-on is needed on day one (question 5). **Built anyway, ahead of its slice** (Google, AuthBridge, generic). See the checks after Phase 3 |
| Building Bitbucket PRs that come from forks | Needs short-lived tokens. Same-repository PRs are built |

The webhook receiver was on this list and came back into v0.1 at the project owner's request:
signed, per repository, registered through the forge's API, and only an accelerator for polling
(Phase 5, [SECURITY.md](SECURITY.md#7-change-detection-polling-first)).

### After v0.1

| | Planned |
|---|---|
| **v0.2** | *Job runner:* parameterised manual jobs (typed form from `params:`), cron schedules, several named pipelines per project with a server-side rule for who may trigger each. *Pipelines:* steps that run on failure or always, `allow_failure`, `retry`, service containers, secret files, private registry credentials, submodules and LFS, path filter and `[skip ci]`, a published JSON Schema for editors. *Deploy:* approver must differ from author, deploy to several hosts in parallel, `.deb` and `.rpm` runner packages. *Operations:* OIDC login, webhooks as an accelerator, notifications (Slack, email, signed generic webhook), cancel superseded runs and concurrency limits, opt-in re-queue of lost runs, pin a run and per-project retention, last-used on secrets, status badge and latest-run link, pause a project, CLI `run --follow`, local run (`exec`) |
| **v0.2** | *Job runner:* parameterised manual jobs (typed form from `params:`), cron schedules, several named pipelines per project with a server-side rule for who may trigger each. *Pipelines:* steps that run on failure or always, `allow_failure`, `retry`, service containers, secret files, private registry credentials, submodules and LFS, path filter and `[skip ci]`, a published JSON Schema for editors. *Deploy:* approver must differ from author, deploy to several hosts in parallel, `.deb` and `.rpm` runner packages. *Operations:* OIDC login, webhooks as an accelerator, notifications (Google Chat and email are built, see [below](#notifications-google-chat-and-email-built-ahead-of-v02); Slack and the signed generic webhook are **not built**), cancel superseded runs and concurrency limits, opt-in re-queue of lost runs, pin a run and per-project retention, last-used on secrets, status badge and latest-run link, pause a project, health page, `/metrics`, CLI `run --follow`, local run (`exec`) |
| **v0.2** | *Job runner:* parameterised manual jobs (typed form from `params:`), cron schedules, several named pipelines per project with a server-side rule for who may trigger each. *Pipelines:* steps that run on failure or always, `allow_failure`, `retry`, service containers, secret files, private registry credentials, submodules and LFS, path filter and `[skip ci]`, a published JSON Schema for editors. *Deploy:* approver must differ from author, deploy to several hosts in parallel, `.deb` and `.rpm` runner packages. *Operations:* OIDC login, notifications (Slack, email, signed generic webhook), cancel superseded runs and concurrency limits, opt-in re-queue of lost runs, pin a run and per-project retention, last-used on secrets, status badge and latest-run link, pause a project, health page, `/metrics`, CLI `run --follow`, local run (`exec`) |
| **v0.2** | *Job runner:* parameterised manual jobs (typed form from `params:`), cron schedules, several named pipelines per project with a server-side rule for who may trigger each. *Pipelines:* steps that run on failure or always, `allow_failure`, `retry`, service containers, secret files, private registry credentials, submodules and LFS, path filter and `[skip ci]`, a published JSON Schema for editors. *Deploy:* approver must differ from author, deploy to several hosts in parallel, `.deb` and `.rpm` runner packages (built, served by the server and tried in containers; signing and a repository are open: [SECURITY.md](SECURITY.md#runner-install-files-and-packages)). *Operations:* OIDC login, webhooks as an accelerator, notifications (Slack, email, signed generic webhook), cancel superseded runs and concurrency limits, opt-in re-queue of lost runs, pin a run and per-project retention, last-used on secrets, status badge and latest-run link, pause a project, health page, `/metrics`, CLI `run --follow`, local run (`exec`) |
| **v0.3** | Gitea/Forgejo and GitLab, OIDC tokens for jobs (cloud access without stored keys), GitHub login, parallel steps, PR builds of the merge result, automatic trust for PR authors with write permission, Bitbucket fork PRs, public read-only projects, Jenkins import for the declarative subset with Jenkins-named variable aliases, image builds with `RUN` ([design](SECURITY.md#building-images-in-a-step)), signed artifacts |
| **Later, only on real demand** | Bitbucket Data Center, Windows and macOS runners (question 10), matrix builds, restart from a failed step, runner re-attach after its own restart, automatic rollback, pipeline-to-pipeline triggers, named locks, duration estimates and trends, declarative instance config, Kubernetes executor, S3 storage, JUnit summaries, automatic TLS (ACME), Postgres |
| **Not planned** | In-process plugin API, Groovy or Jenkinsfile runtime, any expression language, script console, replay of an edited pipeline, **a shell executor on the server**, LDAP and SAML (use an OIDC bridge), custom roles, per-job trigger tokens in URLs, telemetry |

v0.2 is too large for one release. It ships in slices, ordered by the answer to question 7.

**Checked against Jenkins source.** [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md) lists what
Jenkins does, with a verdict per feature. That pass moved the dependency cache, shallow clone
and retention into v0.1 and pinned down behaviour the first plan left undefined.
## 4. Targets (not measured)

These are goals. None has been measured. Phase 6 measures each with a script committed to the
repo and publishes the result in STATUS.md with hardware and method, whether met or not.

| Target | Goal |
|---|---|
| Binary and image size, compressed | ≤ 30 MB |
| Server memory, idle | ≤ 50 MB RSS |
| Cold start to serving requests | ≤ 1 s |
| Push on GitHub to run created, by polling, 50 repos | ≤ 60 s p95 |
| Push on Bitbucket Cloud to run created, by polling | Set in Phase 5 after measuring. Its limit of 1,000 API requests an hour is the constraint |
| Run created to first step starting (image cached, runner idle) | ≤ 3 s p95 |
| Run list and run page response, 100k runs stored | ≤ 100 ms p95 |
| Step output to browser | ≤ 1 s p95 |
| Clean hosts to first green run, following the README | ≤ 10 min, server and one native runner |

No comparison with Jenkins is claimed. If one is wanted, Phase 6 runs the same job on the same
host on both and reports the numbers.

## 5. Phases

Sizes are relative (S, M, L), not calendar estimates. A phase is done when every box is ticked.
Every phase from 1 on is tested with **all inbound traffic from the internet blocked**.

### Phase 0: repository and guardrails (S). No product code.

- [x] Name, build-or-adopt and licence decided.
- [x] Public repo holds these docs. `main` is protected. Private vulnerability reporting is on.
- [x] A skeleton binary prints its version. CI runs format, lint, test, `cargo deny`, gitleaks
      over full history, and zizmor. Every GitHub Action is pinned by commit SHA.
- [x] Canary job: a planted fake key and a pinned vulnerable crate each make their scanner fail.
      This proves the gates fire. An exit code of 0 proves nothing.
- [x] Static binary and image build for amd64 and arm64. Sizes recorded in STATUS.md.
- [x] `cargo deny check` is green for the dependency set in TECH_STACK.md. YAML crate confirmed.

### Phase 1: server and native runner (M)

- [ ] Server starts from the binary under systemd, and from the image. The setup page accepts
      the one-time token from the log and creates the admin.
- [ ] On a second Linux host with no inbound port open: install the binary, register with a
      token, enable the service. The runner shows as online. Repeated through an HTTP proxy
      and against a server certificate from a private CA.
- [x] Add a public repo by URL, click Run on a fixed two-step pipeline. Both steps run in
      containers, logs stream live, status is right for a passing and a failing step.
- [x] Labels and capacity: a run goes only to a runner with every requested label, and a
      runner never holds more runs than its capacity.
- [x] Pause a runner: it gets no new runs. Revoke it: its credential stops working at once.
- [x] A runner speaking an unsupported protocol version is refused with a clear message and
      shown as outdated. Documented rule: upgrade the server first.
- [x] Kill the runner mid-run: the run becomes `lost` within the lease timeout. Start it again:
      no container, network or volume of the lost run remains.
- [ ] Stop the runner service with a grace period: it finishes its current run first (drain).
- [x] Restart the server mid-run: the run finishes with a complete log.
- [x] Cancel stops a step that ignores the stop signal, by killing it after the grace period.
- [x] With no runner online, the run page says why the run is waiting.
- [x] A step whose image runs as a non-root user can write to the workspace.
- [x] Integration test inspects a step container: not privileged, all capabilities dropped,
      `no-new-privileges`, no host mounts, no container-runtime socket.
- [x] Route-table test: every non-public route answers 401 or 403 without a session.

### Phase 2: pipelines as code + GitHub by polling (L). Completes M1.

- [ ] "Connect GitHub" finishes using only the user's browser and outbound calls from the
      server. The App it creates has no webhook of its own (Phase 5 adds one hook per repository).
- [ ] A push, a new tag and a pull request update each create a run within the polling target,
      and commit status goes pending, then success or failure.
- [x] The same change seen twice (two cycles, or a server restart mid-cycle) creates one run.
- [x] Connecting a repo that already has branches and tags starts no runs.
- [x] Two pushes to one branch between cycles create one run, for the newest commit. Documented.
- [x] A pull request from a fork is recognised from the API answer and does not run.
      (Approval arrives in Phase 3.)
- [ ] The forge answers "rate limited": polling waits until the reset time, the UI shows the
      delay, and no change is lost. Unchanged repos cost no rate-limit budget. Requests per
      hour at 50 repos are measured and recorded.
- [x] The run page shows the commit, its author and what triggered it. A PR run builds the
      PR's head commit and reports status on that commit.
- [x] Pipeline with an unknown key, an anchor or an oversized file fails with file and line.
      `flowgrid lint` gives the same error locally.
- [x] The clone is shallow by default. `clone: { depth: 0 }` fetches full history.
- [x] The second run of a sample project restores its dependency cache. Both durations recorded.
- [x] Steps see the documented built-in variables (`CI`, commit, branch, PR number, run number,
      run URL). A test dumps and compares them.
- [x] A step `timeout:` is enforced and cannot exceed the server's maximum.
- [ ] Fuzz targets for the pipeline parser and the forge-response parsers run nightly, no panic.

### Phase 3: secrets, roles, fork trust (L). Completes M2.

Project secrets for steps are built. Environment secrets and fork approval are not. A box is
ticked only once its check has passed.

- [ ] After creating a secret, `strings` on the database file and on a backup shows no plaintext.
      No UI or API path returns a stored value.
- [ ] A step that prints a secret shows `***` live and in the stored log, in each of these forms:
      plain, base64 at any alignment, URL-encoded, and shell-quoted as `set -x` prints it.
- [ ] A step without a `secrets:` entry has none in its environment (test dumps the environment).
- [ ] A fork PR waits in `awaiting approval`. Once approved it runs with zero secrets, on a runner
      marked untrusted, with a read-only cache. All asserted by test.
- [x] Role matrix test: viewer, operator, maintainer, admin against every route.
- [x] Jobs: one list of every run across the caller's projects, filtered and paged. Tested that a
      member of one project never sees, counts, searches, filters by, pages into or cancels a run of
      another, and measured on 50,000 runs in 200 projects. Not yet seen by the security skill.
- [x] Repeated failed logins return 429.
- [x] A signed-in user has a home (what needs attention, what runs, their projects, the week),
      an account page (profile, password, their own sessions with sign-out, their access,
      browser-only preferences) and a help page. The home read is scoped to their projects in
      its SQL, and a member of one project never sees another's names, runs or counts, by test.
- [x] API tokens ([API.md](API.md)): a token never does more than its user (role now, scope, project
      list), each route declares what a token may do and a test fails for one that does not, only a
      hash is stored, every kind of bad token gets one answer. Not yet reviewed by
      `/security-audit --authz`.
- [x] Every change is an audit entry with before and after, in its transaction, in a hash chain
      that is checked; the event log shows runs, runners and polling; a member sees only their
      project's events. Tests for each, see STATUS.md.
- [ ] `/security-audit --authz` run, no confirmed High or Critical open.

### Single sign-on (built ahead of v0.2)

- [x] Authorization code flow with PKCE (S256), `state` and `nonce`; the ID token's signature
      (RS256, ES256), `iss`, `aud`, `azp`, `exp`, `iat`, `nbf`, `nonce` and `at_hash`; the key set
      refetched once for an unknown `kid` and then rate limited; discovery over https only.
      Against a fake provider (`src/server/sso_tests.rs`).
- [x] Identity by `(provider, issuer, sub)`. Creating users and linking by email are off by
      default. A new user has no password, no role, no project. Disabled users are refused.
- [x] The crate decision: `openidconnect` fails `cargo deny`, so the client is our own on
      `aws-lc-rs` ([TECH_STACK.md](TECH_STACK.md#honest-notes)).
- [x] The discovery document and key set of Google, and of an AuthBridge, parse (copies, read
      2026-12-22).
- [ ] **Google, for real.** Register the redirect address in a Google Cloud OAuth client (type
      Web application), add the provider, sign in with an address on the allowed domain, with
      *Create users* on. Expect a user with no projects. Then an address outside the list:
      refused, with a reference that is in the audit log.
- [ ] **AuthBridge, for real.** Create an application with `redirect_uris` and, separately,
      `post_logout_redirect_uris` (the sign-out address `<external URL>/login`). Add the
      provider, sign in, then *Log out*: you should land on the Flowgrid login page with the
      AuthBridge session gone. Check that `email_verified` is true in its ID tokens, before
      anyone turns on link-by-email.
- [ ] A security review of this change (`/security-audit --diff --authz`).
- [ ] The fuzz target `id_token` run for a while (needs nightly `cargo-fuzz`; it only compiles
      so far).

### Phase 4: deploy to end systems (L). Completes M3.

- [ ] A build step lists `artifacts:`. The artifact is downloadable afterwards and the SHA-256
      shown in the UI equals `sha256sum` of the download.
- [ ] An upload whose digest does not match, or that exceeds the size cap, is rejected.
- [ ] A shell runner is installed on a target host with a dedicated job user and assigned to an
      environment by an admin. It refuses to start if the job user is root.
- [ ] Push to an allowed branch: the build runs on a container runner, then the deploy runs on
      the target host. The runner pulls the artifact over its outbound connection, verifies
      the digest, unpacks it and runs the script as the job user. The environment page shows
      run, commit, who and when.
- [ ] An artifact altered on the server's disk is refused on the target (digest mismatch).
- [ ] An archive entry with `../`, an absolute path, or a link pointing outside is refused.
- [ ] A deploy from a branch the environment does not allow is skipped with a visible reason.
      PR runs never deploy. An untrusted run is never offered to a shell runner, and the
      runner refuses one if offered (both ends tested).
- [ ] An environment that needs approval: the deploy waits, a maintainer approves, the audit
      log records both people, and no runner is held while it waits.
- [ ] Redeploy an earlier run: same artifact, digest verified again, same script as that run.
- [ ] Two deploys to one environment run one after the other, never interleaved.
- [ ] With a short retention age, artifacts of the last five successful deploys of each
      environment are still there.
- [ ] After a deploy job: its workspace is gone, no process of the job user remains, and the
      next job does not see a file or variable left behind (test plants both).
- [ ] An environment's secrets reach only deploy jobs of that environment.
- [ ] `/security-audit --authz` run, no confirmed High or Critical open.

### Phase 5: Bitbucket Cloud (M)

- [x] The forge interface is extracted from the GitHub code (`server/repo.rs`, one `Repo`
      type, and the shared transport in `forge/mod.rs`). GitHub tests pass with their
      assertions unchanged; the manifest test was extended on purpose, see below.
- [ ] Connect a workspace by pasting an access token. Repos are listed. The token is stored
      encrypted, and a token with write scopes produces a warning. *Built and tested against a
      fake. Open: a real token, and whether Bitbucket says the scopes (`x-oauth-scopes`).*
- [x] Two tokens: the admin token (statuses, webhooks) stays on the server, and runners get a
      separate read-only clone token, refused if Bitbucket says it can write or manage
      webhooks. Without one, runs wait unless an admin accepts the admin token (audited, warned).
- [ ] A real read-only repository, project or workspace token clones with `x-token-auth`, and
      Bitbucket reports its scopes. Which plans allow it. Which scope a build status needs.
- [ ] A push, a new tag and a same-repository pull request each create a run by polling.
      Build status appears on the commit in Bitbucket: in progress, then successful or failed.
      *Passes against the fake. Open: Bitbucket Cloud.*
- [x] A pull request from a fork is recognised (source repository differs from destination)
      and is not built. Documented as a v0.1 limit.
- [ ] API use at 10, 25 and 50 repos is measured against the 1,000 requests an hour limit. The
      poll interval adapts to stay under it ([budget](#bitbucket-request-budget)). The resulting
      delay is published. *The interval adapts (`bitbucket_floor`: 155 s, 386 s, 772 s). Not
      measured against Bitbucket.*
- [ ] A 429 answer is handled like the GitHub rate-limit case. *Passes against the fake.*
- [ ] Every Phase 2 polling check passes for Bitbucket. *Against the fake, all but the
      real-API ones.*
- [x] **Webhooks, both forges.** A correctly signed delivery gets its run without waiting for
      a poll. No, wrong, other-repository, other-forge or SHA-1 signature, a changed body, an
      unknown key, an oversized body: refused alike, and nothing changes. A delivery naming a
      commit the forge lacks makes no run. The same delivery twice makes one run.
- [x] A hook is registered through the forge's API when a repository is connected and the
      address is `https`, with a secret of its own stored encrypted, and removed when the
      repository is disconnected. The Bitbucket token and the secrets are in no log line, no
      API answer and not in the database file in the clear.
- [x] A repository with a hook that has delivered is polled every 15 minutes (GitHub) or hour
      (Bitbucket). When the hook is gone, or a change comes that no delivery announced, it is
      polled at the usual rate again.
- [ ] A real GitHub App creates the hook (`repository_hooks: write`), and a delivery verifies.
- [ ] Bitbucket Cloud creates the hook with `secret`, and its `X-Hub-Signature` verifies.

#### Bitbucket request budget

Phase 5 has to be designed inside this. The limit is **1,000 API requests in a rolling hour**
for repository data ([Atlassian](https://support.atlassian.com/bitbucket-cloud/docs/api-request-limits/),
read 2026-12-22; more on large paid workspaces). Git operations have their own limit of 60,000.
Nothing here has been tried against an account.

Keep 300 an hour for what a change costs (pull request list, pipeline file, commit, two build
statuses: about 5, so about 60 runs an hour). That leaves 700 for watching `N` repositories.
With one page per list, the shortest interval is `requests per repository × N × 3600 / 700`:

| Watching with | Per repository and round | 10 repos | 25 repos | 50 repos |
|---|---|---|---|---|
| `refs/branches`, `refs/tags`, `pullrequests` | 3 | 2.6 min | 6.4 min | 12.9 min |
| `refs` (branches and tags together), `pullrequests` | 2 | 1.7 min | 4.3 min | 8.6 min |
| git `info/refs` for branches and tags, `pullrequests` only when a ref moved and in a slow sweep | 0 API when idle | 30 s | 30 s | 30 s |

The third row is the design to build, **and is not built**: Phase 5 as it stands uses the
first row, with the interval adapting to the budget, and webhooks (below) to spend less.
50 repositories every 30 s is 6,000 git requests an hour.
`GET <repo>.git/info/refs?service=git-upload-pack` is one unpaged request, needs no clone and
no `git` binary. Pages matter for the other rows: 100 refs and 50 pull requests each, so a
repository with 1,800 branches costs 19 requests a round. A pull request opened on a branch
that did not move is seen by the sweep: at 500 requests an hour, within 6 minutes for 50
repositories.

**Webhooks change what is spent.** A repository whose hook has delivered is polled once an
hour (3 requests), so 50 of them cost 150 an hour and leave the rest of the 700 for repositories
without a hook. The interval for those is `3 × n × 3600 / (700 − 3 × hooked)` seconds, at least
`--poll-secs`. Hook-triggered fetches are 3 requests each, at most one per 30 s per repository.
A repository whose hook has not delivered yet counts as without one, so a quiet repository
costs its share until its first delivery.

To check first, with a real token: that `info/refs` counts as a git operation and takes the
access token; whether the limit is per token or per account (the page says "user ID");
whether a `304` is free (the API sends `ETag`, the documentation says nothing); and that a
build status needs no more than read access.

### Notifications: Google Chat and email, built ahead of v0.2

Done early at the owner's request. Slack and a signed generic webhook are still v0.2 and **not
built**. Design: [INTEGRATIONS.md](INTEGRATIONS.md#notifications-google-chat-email-and-whatsapp),
[SECURITY.md](SECURITY.md#notifications). Its tables are in [DATABASE.md](DATABASE.md).

- [x] A run ending in each final state queues one message per subscribed channel, in the
      transaction that ends the run. The same finish reported twice, and a restart between the
      queueing and the sending, send once.
- [x] Per project and channel: every finish, failures only, failures and the first success
      after one. Checked over a sequence of runs, including a cancel between and another branch.
- [x] The Chat card is checked against the structure the Cards v2 reference allows, for all five
      states, with and without the button. Cards and mails are checked in as golden files.
- [x] Text from a repository (`<script>`, quotes, emoji, 5,000 characters, line breaks,
      `<users/all>`) comes out escaped, cut and off the headers.
- [x] Only `chat.googleapis.com` is accepted, and redirects are not followed. Secrets are not in
      the database file, the API, the audit log or the log.
- [x] Moving an email channel needs the password typed again, and the stored password is sealed
      for where it goes. A channel is open to no project until an admin says so, and a
      maintainer sees and connects only channels open to their project. A dead channel fills
      only its own 200 slots, and the drops are counted. Overlapping runs report one recovery.
- [x] Mail over TLS and STARTTLS: a real handshake against a test server, trusted through an
      authority pasted for the channel, refused with another or none, with no password sent.
- [x] Retries on a timeout, `429` and `5xx`, bounded at 5. No retry on another `4xx`. A failing
      or hanging channel changes no run and delays no other channel.
- [x] The email renders in headless Chromium at 320, 600 and 1000 px, light and dark, for all
      five states. Colour pairs checked at 4.5:1 or better.
- [ ] **Post a card to a real Google Chat space.** In a space: Apps and integrations, Webhooks,
      add one. In Admin > Integrations > Notifications add a Google Chat channel with that address, and press
      *Send test notification* for each of the five states. Expect: a card with a title, the
      status line, the details and an *Open run* button that opens the run page (set
      `--external-url` first); the notification preview on a phone reads the `fallbackText`;
      the status colours and icons look as intended. Then add the channel to a project with
      *every finish* and cancel a queued run.
- [ ] **Send through a real mail server.** Add an email channel (a real submission server, port
      587 with STARTTLS, and one with TLS on 465), *Send test notification* for each state, and
      open the mail in Gmail (web and phone), Outlook (desktop and web) and Apple Mail, in light
      and dark. Expect: the band and the button as in the preview, the plain-text part readable,
      no clipped message, the button working in Outlook desktop. With a wrong password the
      test says "refused the username or password (535)". With a self-signed certificate it says
      the secure connection failed.
- [ ] Failures and recovery on a real project: a failing run, then a passing one, with
      *failures and the first success after one*: two messages, the second saying it is the
      first success after a failure.
- [ ] Restart the server while a send is failing: the message is sent after the restart, once.
- [ ] Behind an HTTPS proxy (`HTTPS_PROXY` set): a Chat test message arrives. Honoured through
      reqwest's system proxy, not tested.
- [ ] `/security-audit --diff` on this change.

### Phase 6: v0.1 release (M). Completes M4.

- [ ] Server on one host, runners on others, rootless container runtime: documented and tested
      on clean VMs. The integration suite passes against Docker and against rootless Podman.
- [ ] `backup`, then `restore` on a fresh host, reproduces projects, runs, artifacts and (with
      the key) secrets.
- [ ] Upgrade test: an older database migrates forward automatically after a backup is taken.
      A runner one release older keeps working.
- [ ] Retention test: with a short age set, old runs and their logs are pruned.
- [ ] Binary and image are signed, with checksums, an SBOM and a provenance attestation. The
      documented verify command passes.
- [ ] `/security-audit --deep --authz` and `/security-audit-dast` against a disposable local
      instance: no confirmed High or Critical open. Summary in STATUS.md.
- [ ] Every target in section 4 measured and published.
- [ ] Someone who has not seen the project gets from README to a green run on a native runner
      in 10 minutes (timed once).
## 6. Migrating from Jenkins

Realistic version: **there is no drop-in path.** Jenkinsfiles are Groovy programs that call
plugins. We will not run them.

What exists is a reader and converter, built for a subset and checked against a fake
Jenkins and once, read-only, against a real one, with the first and less strict version of its
rules, which was not repeated after they were tightened (see
[STATUS.md](STATUS.md#jenkins-importer-what-was-verified)). An admin connects
Flowgrid to a Jenkins with a read-only API token (`GET` only). The importer lists every job,
analyses its `config.xml` as data (never running Groovy), and says for each job whether it is
ready, ready with notes, partial or manual, with coded reasons and a suggested Flowgrid
alternative for each. Where a faithful conversion exists it writes a draft `.flowgrid.yml`,
which the strict parser has read back identical. From the web page (Admin > Integrations > Jenkins import) an admin
can then create projects from the jobs they pick, after a dry-run preview. The same engine is
the command `flowgrid migrate jenkins`, which writes the report and the drafts into a
directory and creates nothing. How it works, what converts and what does not, and the
checklist for the move: [MIGRATING_FROM_JENKINS.md](MIGRATING_FROM_JENKINS.md).

| Jenkins | Flowgrid | Moves how | The importer |
|---|---|---|---|
| Pipeline job (Jenkinsfile) | `.flowgrid.yml` | Rewrite. Mostly `sh` steps become `run:` lines | Declarative pipelines typed into the job: `sh` steps become steps. A Jenkinsfile in the repository is not visible to the Jenkins API: the draft is a skeleton with the repository |
| Freestyle job | A pipeline with steps | Copy the shell scripts | A step per shell step. Windows batch and plugin builders: manual |
| Multibranch project | Nothing to create | Every branch, PR and tag of a connected repo runs | One project per job, with the repository and a skeleton step, and a note on discovery |
| SCM polling | Built in, the default | Nothing to configure | A warning (`scm_poll_builtin`): a project made by URL is never polled, only a repository connected under Admin > Integrations > GitHub is |
| Agent on a host, label, executors | Native runner, label, capacity | Install the runner binary and register it | Labels become suggested runner labels, set on the project |
| Agent that runs shell directly on the host | Shell executor, opt-in | Enable it on that runner and assign it on the server | Not detected. Every step needs an image, so a job that names none gets a placeholder to choose (`image_required`) |
| `agent { docker }` | `image:` on each step | Rewrite | The image is carried over. `args` and `dockerfile` are findings |
| `withCredentials`, `credentials()` | `secrets:` on the step | Rewrite | Listed as `credentials_binding:*`. Values are never imported (Jenkins does not give them out) |
| `archiveArtifacts`, `stash` to another node | `artifacts:`, pulled by the deploy job | Rewrite | Noted. Not converted |
| `input` before a deploy | Approval on the environment | Configure on the server | Blocker (`input_step`) |
| Credentials | Secrets | Re-enter by hand. Rotate them while you are there | A scanner flags secrets typed into scripts (`possible_secret`, a blocker). Such a job is imported only when the admin agrees, with the secret text replaced in the project's pipeline |
| `post { always, failure }` | `when: { status: … }` (v0.2) | Rewrite | Not converted (`post_actions`, a blocker unless it only notifies, reports, archives or tidies) |
| `parallel` | Parallel steps (v0.3) | Sequential until then | Steps one after another (`parallel_stages`) |
| `timeout`, `retry`, build discarder | `timeout:` (v0.1), `retry:` (v0.2), retention (v0.1) | Rewrite | `timeout` is carried over, with a warning. `retry` is noted |
| Build parameters, cron trigger | `params:`, schedule (v0.2) | Rewrite | Findings (blockers). String, text, boolean and choice defaults are exported as environment variables |
| `BUILD_NUMBER`, `GIT_COMMIT`, `BRANCH_NAME` | Our own names. Jenkins-named aliases as an option (v0.3) | Edit scripts, or wait for the aliases | Not rewritten in scripts |
| `tools` | The step's image | Pick an image | `tools_block` |
| Shared libraries, scripted pipelines, plugin steps | None | Replace with a script in the repo or a container step | Manual, with the reasons. Never guessed |
| Build history | None | Not migrated. Keep Jenkins read-only for as long as history matters | Not read |

Suggested path: run both side by side, move one repository at a time, start with the jobs the
importer calls ready. **Still planned:** importing from a Jenkinsfile in a repository (the
importer cannot see it), `when` and `post`, parameters and schedules (v0.2), Jenkins-named
variable aliases (v0.3), API tokens so that the command can import as well as report.

The full feature-by-feature comparison is in [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md).
## 7. Open questions

**Decided:** the name is Flowgrid. Build rather than adopt. Apache-2.0. The server is behind a
firewall, so polling is the main path (question 9), and the fallback for an optional signed
webhook that the project owner asked for. Runners install natively. GitHub and
Bitbucket Cloud in v0.1. Deployment to end systems in v0.1.

**Open.** Each has a default and none blocks.

| # | Question | Default if no answer |
|---|---|---|
| 4 | Will it run untrusted code, such as fork PRs on public repos? | No. Team repos, fork PRs gated. If yes, stronger isolation moves into v0.1 |
| 5 | Is single sign-on needed on day one? | No. Local users in v0.1, OIDC in v0.2. If yes, it returns to v0.1 and M4 grows. **Answered: yes, for Google and AuthBridge.** It is built, tested against a fake, and not yet tried with a real provider |
| 6 | Pipeline file in YAML or TOML? | YAML, strict subset (familiar to CI users) |
| 7 | Which Jenkins features are in use today: parameters, cron, shared libraries, which plugins? | Unknown. The answer sets the order of v0.2 |
| 8 | Expected size: repos, concurrent jobs, runners, target hosts? Are private registries or service containers needed on day one? | ≤ 50 repos, ≤ 20 concurrent jobs, 1 to 5 build runners, up to 20 target hosts. Both features stay in v0.2 |
| 10 | Must runners work on Windows or macOS hosts? | No. Linux only in v0.1, amd64 and arm64 |
| 11 | Which forge holds the repos that must work first? | GitHub in M1, Bitbucket in M4. If Bitbucket comes first, Phases 2 and 5 swap |
| 12 | How do the target hosts deploy today: a script, Compose, systemd units, packages? Does the deploy need root on the target? | A script run as an unprivileged user. Root-only actions go through specific `sudo` rules the host owner writes |
| 13 | Which Bitbucket plan? Workspace access tokens need Premium | Repository access tokens or a service account's API token |
| 14 | What, if anything, leaves v0.1 to shorten it? Proposal below | Nothing is cut |

**Question 14: proposal.** Nothing is cut until you say so. In the order I would take them:

| # | Defer to v0.2 | Saves | You give up |
|---|---|---|---|
| a | Bitbucket (Phase 5): v0.1.0 is GitHub only | A whole phase (M): a second forge client, its budget, its audit | Bitbucket repositories stay on Jenkins longer. Wrong choice if they matter first (question 11) |
| b | Approval of fork pull requests (they stay `skipped`), untrusted runner pool and read-only cache | About a third of Phase 3 | No CI for outside contributors. No loss for team-only repositories |
| c | Four roles become two, admin and viewer | Most of the role matrix | No "may run but not administer". Every deploy approver is an admin |
| d | Deploy approval and redeploy | Part of Phase 4 | A push to an allowed branch deploys with no second person. Rolling back means a revert and a rebuild |

Recommended: **a and b**, if the repositories that matter are private and on GitHub. Keep d:
deploying is why the tool exists, and approval is its main guard. Either way, run M1 on real
repositories before starting M2, and re-decide with that experience.
