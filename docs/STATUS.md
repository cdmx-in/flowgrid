# Status

Last updated: 2026-12-22

## One line

**Phase 2 built and tested against a local fake of the GitHub API. It has not run against
GitHub with a real App. Four Phase 2 checks and three Phase 1 checks are open. No release.**

## What exists

| Item | State |
|---|---|
| Server | First-run setup, login, projects, run page with live logs and cancel, runners page, optional TLS |
| Web UI | React app in [web/](../web), embedded in the binary, over `/api/v1`: dark and light themes, mobile layout, the run drawn as a millrace, live logs |
| GitHub | App manifest flow, pick a repository, polling of branches, tags and pull requests with conditional requests and rate-limit back-off, one run per change, commit status, fork pull requests recorded as `skipped` |
| Pipeline file | `.millgate.yml`: `steps` (`name`, `image`, `run`, `timeout`), `clone.depth`, `cache`. Strict parser, `millgate lint`. **`when` filters are not built** |
| Public repo by URL | A four-step wizard (source, runners, pipeline, review) creates and edits it. The pipeline is the `.millgate.yml` format, checked by the same parser; admins set source and labels, maintainers the pipeline. Upgrading turns the old two steps into a pipeline and keeps the originals in `projects_legacy_steps` |
| Runner | `register` and `run`, Docker, optional `--runtime`, checkout of a commit, dependency cache volumes, built-in variables, labels, capacity, drain, cancel, cleanup, HTTP proxy, private CA |
| Secrets at rest | The GitHub App key, AES-256-GCM. Installation tokens are kept in memory only |
| Access control | Users, per-project roles, one permission gate, audit log, login limit, dedicated runners. See below |
| Not built | Secrets for steps and fork approval (Phase 3). Shell executor, artifacts, deploy (Phase 4). Bitbucket (Phase 5). `backup` exits 1. Removing a project or the GitHub App. Re-running a GitHub run. API tokens. A host CLI password reset |
| Service units | [packaging/](../packaging): **never started under systemd** |
| CI | [ci.yml](../.github/workflows/ci.yml). Passed on GitHub through Phase 2. **The web UI change is not pushed, so not run there.** The nightly fuzz job has not been seen to run |
| Performance numbers | Only the measurements below. [PLAN.md](PLAN.md#4-targets-not-measured) holds targets |
| Security review | Diff audits of Phases 1 and 2 done, see the log below. The fixes to the Phase 2 findings are not re-audited |
| Public repository | [cdmx-in/millgate](https://github.com/cdmx-in/millgate) |

## Phase 2: what was verified

On 2026-12-22, one Linux amd64 host, Rust 1.100.1, Docker 29.10.2. **"Fake" means
[tests/fake_github](../tests/fake_github/mod.rs), written from GitHub's REST documentation
read the same day. It can share our misreadings.** Clones in the end-to-end test are real,
anonymous clones of `github.com/octocat/Hello-World`.

| Check | Result |
|---|---|
| fmt, clippy `-D warnings`, `cargo test --locked` (29 unit, 10 integration), `cargo deny check` | Pass |
| Baseline, one run per change, restart, lost record, two pushes, tag, pull request, fork, bad and missing file | Pass, against the fake |
| Rate limit: nothing sent while waiting, UI note, runs made afterwards | Pass, against the fake |
| Connect flow, state forgery and reuse, form policy, no webhook in the manifest | Pass, against the fake. **The form was never submitted to GitHub** |
| Tokens: clone token asks for `contents: read` on one repository ID. Key sealed in the database. Token sent by the real clone script, not in `.git/config` | Pass |
| Shallow and full clone, built-in variables, `timeout:`, cache restored by the next run, statuses pending then success or failure | Pass, real runner, fake API |
| Fuzz: pipeline parser 2,267,605 runs, forge answers 4,036,337 runs, 151 s each, nightly-2026-12-15, cargo-fuzz 0.13.2 | No crash |

| Measurement | Result | How |
|---|---|---|
| Requests, 50 idle repositories | 200 per cycle (24,000 an hour at the 30 s default), 0 counted against the limit | Test `unchanged_repositories_cost_no_budget` against the fake, which answers `304`. **That GitHub does the same with our tokens is its documentation, not observed** |
| Push to run | 1.0 s at `--poll-secs 1` | End-to-end test against the fake: the interval plus little. Not the 60 s p95 target |
| Sample project: `pip install boto3 sqlalchemy cryptography pandas` with `PIP_CACHE_DIR` in a cached directory | Empty cache 22.3, 24.3, 21.7 s. Restored 19.4, 20.9, 21.1 s. Downloads came from cache | A temporary edit of the end-to-end test, run three times. Install time dominates on this network |
| Same test with a step that sleeps 5 s on a cache miss | 7.3 to 8.3 s, then 2.7 to 3.9 s | The committed test |

**Open Phase 2 checks**, all needing a real GitHub App or CI. Steps for the first three are in
the [README](../README.md#-connect-github):

1. Connect GitHub with a real account.
2. Push, tag and pull request create runs within 60 s, with statuses.
3. Rate limit and `304` behaviour as GitHub really answers, at scale.
4. Fuzz targets running nightly in CI.

## Top-risk mitigations: what was verified

On 2026-12-22, same host. fmt, clippy `-D warnings`, `cargo test --locked` (30 unit, 12
integration), `cargo deny check`: pass. Not yet through CI or a security review.

| Check | Result | Not verified |
|---|---|---|
| `--runtime`: a missing runtime stops the runner, a registered one reaches the step container | Pass, with `io.containerd.runc.v2`, Docker's second name for runc | **gVisor and Kata were not installed or run.** Podman |
| A round cut short by a rate limit resumes after the last repository tried | Pass, against the fake. The test fails without the change | Real GitHub limits |
| A `FROM scratch` image builds in an ordinary step | Pass, end to end. The tar was also loaded and run once by hand | Pushing to a registry |
| Which Dockerfiles need which capabilities | [Table](SECURITY.md#building-images-in-a-step), `docker run` with the step settings | arm64 |
| [Bitbucket request budget](PLAN.md#bitbucket-request-budget) | Arithmetic. Endpoints and `ETag` header seen on anonymous requests | Anything with a token |

## Access control: what was verified

| Check | Result |
|---|---|
| Every route as no session, disabled user, runner credential, non-member, viewer, operator, maintainer, admin | Pass (`the_role_matrix_holds_for_every_route`) |
| A non-member gets the same bytes for another project and for a missing one | Pass |
| Open log stream ends on removal of access and on disable; demotion applies on the next request | Pass |
| Last admin cannot be disabled or demoted; 429 after ten failed logins; audit rows cannot be changed or deleted | Pass |
| A dedicated runner takes only its projects | Pass, at the queue level, not with a real dedicated runner |
| An admin from before the upgrade is still admin | Pass, on an empty database migrated in two steps, not on a copy of real data |
| Headless Chromium as admin and as a viewer | Pass: the viewer saw one project of two, no Runners entry, no Run or Cancel button, and lost the run page when access was removed |
| Security review of this change | **Pending** |

Differences from the access plan: `run_started`, `run_cancelled` and `login` are recorded just
after the change, not in its transaction. There are no pipeline-editing routes yet, so
maintainer has no action beyond operator's.

## Web UI: what was verified

On 2026-12-22, same host, headless Google Chrome 159, a real runner on Docker, GitHub replaced
by a small local fake.

| Check | Result |
|---|---|
| Every screen, dark, light and 390 px wide: setup, login, projects, add project, project, runs queued, live, passed, failed and cancelled, runners, token, revoke, GitHub connect and repositories | Walked. No Content Security Policy violation, no page error. The console showed only the expected 401 and 404 answers and the blocked `github.com` favicon |
| Markup in a log | Stayed text |
| Manifest form | Posted to `github.com/settings/apps/new`, intercepted before it left the machine |
| Session ended elsewhere while a live run was open | The page went to login |
| 300,000 short lines plus a 2 MB line | 1,625 blocks, 5,090 DOM nodes, frames of 17 ms while scrolling |
| Idle for 20 s, and `prefers-reduced-motion` | No animation running on a finished page |

Not checked: Firefox, Safari, a screen reader, contrast with a tool, a real phone, CPU use
with a profiler.

## Phase 1: what was verified

On 2026-12-22, on one Linux amd64 host, Rust 1.100.1, Docker 29.10.2.

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy `-D warnings`, `cargo test --locked`, `cargo deny check` | Pass |
| Semgrep, osv-scanner, Trivy config, Hadolint, gitleaks | No findings. Commands as in ci.yml |
| Setup, login, add project, Run and live log in a headless Chromium | Pass: text appeared without a reload, markup in the log stayed text |
| Image, amd64: setup and login over HTTP, user 65532, stops in about 1 s, static binary | Pass. The image holds the server, no runner can run in it |
| Private CA and HTTP proxy | Pass **on one host** over the Docker bridge address, not from a second host |
| Drain | Pass with `SIGTERM` to the process, not through systemd |

| Size, amd64 | Bytes | Measured with |
|---|---|---|
| Binary | 12,889,520 (5,567,311 `gzip -9`) | `stat -c %s` on the binary copied out of the image |
| Image | 6,451,970 `gzip -9` | `docker save` piped to gzip |

**Open Phase 1 checks** (unticked in PLAN.md):

1. Server under systemd (the image half is verified).
2. A second host with no inbound port: install, register, enable the service, proxy, private CA.
3. Drain by stopping the runner **service**.

Also not tried: arm64 since the skeleton, rootless Docker or Podman, and a run with inbound
internet traffic blocked at a firewall.

## Deviations from the design documents

- The UI is a React application, not server-rendered pages, at the project owner's request.
- A runner's labels and capacity are fixed at `register`, not set in the service unit.
- `register` does not install the service unit. Copy it from `packaging/`.
- The checkout step also runs `chmod -R a+rwX` on the workspace, and steps run with `umask 000`,
  so that images with a non-root user can write. The volume is private to the run.
- The server speaks **only the current** runner protocol (now 2). The "current and previous"
  rule starts at the first release: a version 1 runner cannot run a version 2 job.
- `/github/created` changes state on a GET, because GitHub's redirect is one. A single-use
  `state` protects it.
- The `/github` page alone allows `form-action https://github.com`.
- A fork pull request is shown as a `skipped` run, with no status on GitHub.
- A commit without `.millgate.yml` creates no run.
- A second direct dependency on the YAML parser (`granit-parser`, already used by
  `serde-saphyr`) refuses anchors, aliases and tags before deserialisation.
- `when` filters, listed for v0.1 in PLAN.md section 3 but in no phase's checks, are not built.

## Known weaknesses

- The login limit is in memory and per peer address (see SECURITY.md section 6). Password
  hashing is limited to four at a time.
- The session cookie is `Secure`, so over plain HTTP login works only on `localhost`.
- Every run takes a Docker network. A host with many networks can exhaust the daemon's default
  address pool (about 31), and runs then fail with that error.
- Step containers can reach whatever the runner host can (no egress control).
- The workspace and cache volumes have no size limit, and caches are never removed.
- Concurrent runs of one project on one runner share its cache volumes while they write.
- Any pipeline of a project can change its cache, so a branch can poison what a later run of
  the default branch reads (same-repository writers only; forks do not run).
- A repository without a `.millgate.yml` at a commit is silently not built.
- Force-pushing a branch back to a commit it already built creates no run.
- The master key sits beside the database unless `--master-key-file` says otherwise.
- The server's GitHub token is restricted to one repository but can set statuses there.
- A rate-limit pause is for the whole server, not per installation.
- The next round starts one interval after the last one ends, so a long round adds to the delay.
- ETags may not survive the hourly token change. That would cost 150 requests an hour at 50
  repositories, not measured against GitHub.
- A run whose claim reply is lost on the way ends as `lost`.
- The extra CA file is used for the server only, not for cloning from a forge with a private CA.
- Private registries are not supported. Step images are pulled before every step (registry rate
  limits apply, and an offline runner needs `--allow-local-images`, which lets any pipeline run
  any image on that host). The pull check was tried on one Docker daemon only, not Podman.
- One database connection, and each open run page polls every 300 ms.
- UI lists reload every 3 to 5 s while visible. A run page keeps the whole log in memory.
- UI files are sent with `no-store`, so each full load fetches them again.
- A live run animates continuously while its page is visible.

## Phase 0: what was verified

On 2026-12-22, on one Linux amd64 host, Rust 1.100.1, Docker 29.10.2, against a throwaway commit
of the working tree.

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy with `-D warnings`, `cargo test`, `cargo deny check` | Pass |
| gitleaks over full history, osv-scanner, Semgrep, Trivy config, Hadolint, zizmor (`--offline`) | No findings. The commands are the ones in ci.yml |
| Canary | gitleaks reported the key generated at run time. `cargo deny` and osv-scanner reported RUSTSEC-2021-0003 |
| Static binary, amd64 and arm64 (musl) | Both statically linked, no `INTERP` header. The arm64 one was cross-linked with `rust-lld` and **not executed** |
| Image, amd64 | Builds, runs, user 65532 |
| Image, arm64 | **Not built** (no arm64 emulation here). ci.yml builds it on an arm64 runner |
| `cargo deny check` on the TECH_STACK.md crates, in a scratch project, musl targets | Pass **without `openidconnect`**. See below |

| Size, skeleton only | Bytes | Compressed (`gzip -9`) | Measured with |
|---|---|---|---|
| Binary, amd64 | 717,496 | 345,930 | `stat -c %s` on the release build |
| Binary, arm64 | 614,128 | 326,443 | same, cross-linked |
| Image, amd64 | 3,092,078 | 1,229,861 | `docker image inspect -f '{{.Size}}'`, `docker save` piped to gzip |

These say nothing about the size of the finished product.

**Open: `openidconnect` 4.1.0 (OIDC, planned for v0.2) fails `cargo deny`.** It requires
`rsa` 0.9 (RUSTSEC-2023-0071, timing side channel, no fix it can use) and pulls in `chrono`
(RUSTSEC-2026-0543, unmaintained). Not needed for v0.1. Decide before OIDC work starts.

**Repository settings (GitHub API):** private vulnerability reporting and push protection are on.
`main` rejects force pushes and deletion. It does not yet require a pull request
or passing checks.

**CI on GitHub (2026-12-22):** all jobs passed, including the canary and both image builds on
native runners. CI-measured, amd64 / arm64: binary 717,496 / 659,624 bytes, `docker save`
piped to `gzip -9` 1,230,135 / 1,208,377 bytes. The arm64 image was run there.

## Decided

- Name: MillGate. Build rather than adopt Woodpecker. Licence: Apache-2.0.
- Language: stable Rust, with mature crates. See [TECH_STACK.md](TECH_STACK.md).
- Shape: one binary for server and runner, SQLite, no in-process plugins, no Jenkinsfile runtime.
- **The server is behind a firewall.** Polling is the main path. Nothing connects in.
- **Runners install natively**, like GitLab Runner, and connect out.
- **Executors:** Docker or Podman, plus an opt-in shell executor on the runner host. Never a
  shell executor on the server.
- **Forges in v0.1:** GitHub and Bitbucket Cloud. Bitbucket Data Center is "later".
- **Deployment to end systems is in v0.1:** artifacts, environments, approval, redeploy.
- Security controls are designed in per phase, see [SECURITY.md](SECURITY.md).

## v0.1 has grown, and how that is handled

v0.1 is about twice the size of the first plan. It now ships as four milestones, each usable
on its own: **M1 Build**, **M2 Team**, **M3 Deploy**, **M4 Bitbucket and release**. See
[PLAN.md](PLAN.md#3-scope).

Moved out of v0.1 to make room: the webhook receiver, OIDC login, and Bitbucket fork PRs. All
three are in v0.2 or v0.3.

## Pending the user

Questions 4 to 13 in [PLAN.md](PLAN.md#7-open-questions). Each has a default and none blocks.
The ones that change the order of work:

- **5:** is single sign-on needed on day one? Default: no, OIDC waits for v0.2.
- **10:** must runners work on Windows or macOS? Default: Linux only.
- **11:** which forge must work first? Default: GitHub in M1, Bitbucket in M4.
- **14:** defer anything from v0.1? Default: nothing is cut.
- **12:** how do target hosts deploy today, and does that need root?
- **13:** which Bitbucket plan, since workspace tokens need Premium.

## What was actually checked while planning

- **Name collisions (2026-12-22):** crates.io and npm exact-name lookups, a GitHub repository
  name search sorted by stars, and one web search per group of names for a CI product of that
  name. Not checked: trademarks, domains, PyPI, Homebrew. Docker Hub lookups were inconclusive.
- **Crate maintenance (2026-12-22):** latest release date on crates.io for the main crates
  named in TECH_STACK.md. Advisories and licences were checked in Phase 0, above.
- **Security skill:** [cdmx-in/security-review](https://github.com/cdmx-in/security-review)
  was read as design reference. It has **not been run** against this project.
- **Jenkins source (2026-12-22):** shallow clones of Jenkins core and 12 plugins, read by
  listing, class documentation, names and targeted searches. Not whole files, nothing built or
  run. Much of the plugin ecosystem was **not read**. Details in
  [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md).
- **GitHub documentation (2026-12-22):** the App manifest flow uses browser redirects and one
  outbound call, and its webhook section is optional. A conditional request answered with 304
  does not count against the primary rate limit. Requests should be made one at a time.
- **Bitbucket Cloud (2026-12-22):** from Atlassian's support pages and the public API
  description at `api.bitbucket.org/swagger.json`.

| Bitbucket Cloud fact | Verified |
|---|---|
| API tokens are the replacement for app passwords. Bearer or Basic auth. Git over HTTPS with user `x-token-auth` | Yes |
| Access tokens: repository, project (Premium), workspace (Premium). Not tied to a user. 25 per resource | Yes |
| OAuth access tokens last two hours | Yes |
| Limits: 1,000 API requests an hour for repository data (up to 10,000 on large paid workspaces with access tokens), 60,000 an hour for git operations, rolling hour | Yes |
| Endpoints exist for: branches and tags, open pull requests, file at a commit, build status on a commit | Yes |
| Build status states: `INPROGRESS`, `SUCCESSFUL`, `FAILED`, `STOPPED` | Yes |
| A pull request carries source and destination repository, so a fork is detectable | Yes |
| Creating a build status needs only the read `repository` scope | From the API description, **not tried** |
| The date app passwords stop working | **No** |
| Whether the OAuth client-credentials grant is supported | **No** |
| Whether conditional requests save rate-limit budget | **No** |
| How repository and workspace access tokens authenticate to git | **No** |

Nothing above was tried against a live account. Phase 5 does that.

## What each pass changed

**Jenkins pass.** Dependency cache, shallow clone and retention moved into v0.1. Undefined
behaviour was pinned down. LESSONS.md was corrected against source.

**Firewall, runners, Bitbucket and deploy pass.**

- Polling replaced webhooks as the v0.1 path. Every phase is tested with inbound traffic blocked.
- Runners became natively installed services with registration, labels, capacity, pause,
  revoke, drain, proxy and private-CA support, and a version check.
- The shell executor moved from "not planned" to v0.1, opt-in, with guardrails. On the server
  it stays "not planned".
- Artifacts, environments, deploy approval and redeploy moved from v0.2 into v0.1.
- Bitbucket Cloud moved from "later" into v0.1, which justifies a small forge interface.
- The pipeline file gained a `deploy:` section. Everything else in it is unchanged.

## Top risks right now

1. **A shell runner is a shell on a production host.** Guardrails are in
   [SECURITY.md](SECURITY.md#4-job-isolation), and they do not make it a sandbox.
2. **Size.** v0.1 doubled. Deferrals are proposed in [PLAN.md](PLAN.md#7-open-questions),
   question 14, and not decided.
3. Job isolation for container steps: a sandbox runtime is possible, off by default and
   untried. The runtime socket is still root on the runner host.
4. Polling: a change is seen up to an interval plus a round late. Rounds are sequential, and
   their length against real GitHub is unmeasured. Bitbucket's budget is on paper only.
5. Image builds with `RUN` need capabilities that steps do not get.

## Phase tracker

| Phase | Name | Milestone | State |
|---|---|---|---|
| 0 | Repository and guardrails | M1 | **Done** 2026-12-22 |
| 1 | Server and native runner | M1 | In progress: 11 of 14 checks, see above |
| 2 | Pipelines as code + GitHub by polling | M1 | In progress: 10 of 14 checks, see above |
| 3 | Secrets, roles, fork trust | M2 | Roles, audit and login limit done. Secrets and fork approval not started |
| 4 | Deploy to end systems | M3 | Not started |
| 5 | Bitbucket Cloud | M4 | Not started |
| 6 | v0.1 release | M4 | Not started |

## Security review log

| Date | Commit | Scope | Tools OK / broken / missing | Open High or Critical |
|---|---|---|---|---|
| 2026-12-22 | `c9cdfd8` | Phase 1 diff, with authz. Findings fixed afterwards | OK: semgrep, trivy, gitleaks, osv-scanner, cargo deny, hadolint. Not run: zizmor | 0 |
| 2026-12-22 | `64bf777` | Phase 2 diff, with authz. 1 Medium, 2 Low, all fixed in `5ae9572`, fixes not re-audited | Auditor: OK cargo deny. Broken: semgrep on the host. Missing: gitleaks and others. Run afterwards on the fixed tree as in ci.yml: semgrep 0 findings, gitleaks no leaks | 0 |

## How to keep this file honest

Update it in the same pull request that changes the state. A phase is "done" only when every
acceptance check in PLAN.md is ticked. Numbers go here only with the method and hardware used.
