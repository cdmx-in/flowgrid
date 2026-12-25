# Status

Last updated: 2026-12-25

## One line

**Phase 2 built and tested against a local fake of the GitHub API. Bitbucket Cloud (Phase 5)
and signed webhooks for both forges are built and tested against local fakes. None of it has
run against GitHub with a real App, against Bitbucket Cloud, or with a real webhook delivery.
Four Phase 2 checks, three Phase 1 checks and the Phase 5 live checks are open. No release.**
The Jenkins importer is built, tested against a fake Jenkins, and was run once, read-only, against a real one, with the first version of its rules. The rules were made stricter afterwards and the real Jenkins was not scanned again.

The work of thirteen branches built side by side is merged in one tree: the new interface (two portals, soft
theme), the user pages, personal API tokens, the Jobs list, health and metrics, notifications, Bitbucket and
webhooks, single sign-on, the runner packages, the Jenkins importer, log shipping, the background, and the hash-chained
audit log with its event log. What was checked after the merge is under [The merge](#the-merge-what-was-verified). The fifteen migrations were then replaced by one, normalized schema: [The schema](#the-schema-what-was-verified).

## The schema is frozen, and the first review of the security check

2026-12-25. **`migrations/0001_init.sql` is never edited again**: the owner declared the first release,
and every later change is a numbered file. **An install older than that (`v0.1.0-alpha.1` included)
cannot be upgraded automatically**: the server refuses to start on its database and says so. Where
sections below say the init migration was edited in place or a database thrown away, that was the
rule until then. Tests pin the file's checksum, upgrade a first-release database with a row in every
table through every migration, and run the table rebuild of [DATABASE.md](DATABASE.md#rebuilding-a-table)
on every table that others refer to.

Also fixed, each with a test: Trivy passed over a repository's top-level `dev/`, `sys/` and `proc/`
(a test with the pinned image, in CI too); "Run again" could fill the queue of checks of every
project; the daily re-check turned a passed commit `pending` or `error`; an older check that ended
later overwrote a newer one's status; Home and the Projects lists did not show security checks.

**After this upgrade:** upgrade the security runners too, or those folders are still passed over. A
re-check of a commit that had passed marks nothing as new, so what is already in them on a default
branch joins the baseline without blocking: read the Security tab.

## Real systems, 2026-12-24

| What | Result | How |
|---|---|---|
| Mail through a real Postfix (Debian 12): STARTTLS and implicit TLS with a private CA, SASL sign-in, delivery to a mailbox; a wrong password and an untrusted certificate refused for good | Pass, here and in CI | `tests/mail/run.sh` |
| The runner as a systemd service on Ubuntu 26.04, amd64 and arm64: installed by the server's own script, a run; stopped mid-run (the run finishes, a new one waits); started again; killed (systemd restarts it); uninstalled with `--purge` | Pass, in CI | `tests/install/systemd.sh` |
| The end-to-end tests with every step and clone container under gVisor `release-20261223.0` | 13 of 13 pass, **with `runsc install -- --network=host`**. Without it, 9 failed: nothing resolves a name | CI job `sandbox` |
| The same under Kata Containers 4.5.0 | **Fail**, 9 of 13: the guest kernel boots, and every clone ends in `Could not resolve host` | CI, once; not kept as a job |

**Not tried:** a hosted mail service; upgrading a package under systemd; the server's unit file; a
runtime sandbox on arm64. **To make Kata work**, and gVisor without host networking, the runner
would have to give step containers a resolver they can reach.

## AI features: what was verified

2026-12-24, on the branch that added them.

- **Tests** against an in-process fake of an OpenAI-compatible endpoint: nothing is sent while the
  assistant is off or a project is left out; planted secrets (AWS, GitHub and `sk-` keys, a JWT, a
  bearer token, a password in a URL, a private key, an address, the author's name) do not arrive;
  the endpoint's key is in no answer, audit entry or database file; a redirect is not followed and
  an upstream error is not repeated; text in a log that gives orders changes nothing; the limit of
  questions; the reasons code already knows are said without a call; an empty answer from a model
  that spent its tokens reasoning is reported as such.
- **MCP tests**: both eras of the protocol, headers that do not match, a foreign `Origin`, no
  token and a session cookie refused; a user without access is told "not found" by every tool; a
  read token starts and cancels nothing.
- **By hand**, on a throwaway server with rows written into its own database (no runner, no
  Docker): the admin page saved a plain-http private address only after the acknowledgement, and
  *Test* reached it; both questions were asked from the run page against a fake model; the
  official MCP inspector's command line listed the tools and called `get_run` and
  `read_step_log`. Pages looked at in both themes at 390 and 1440 px.

**Not tried:** any real model, or a real proxy such as LiteLLM, so neither the quality of an answer
nor which parameters a given proxy accepts is known. Step timing with a real runner (the stamps
are taken where the server receives the runner's existing reports; `tests/e2e.rs` was not run).
An MCP client other than the inspector. No security audit of these parts.

## What exists

| Item | State |
|---|---|
| Server | First-run setup, login, projects, run page with live logs and cancel, runners page, optional TLS |
| Web UI | React app in [web/](../web), embedded in the binary, over `/api/v1`: dark and light themes, mobile layout, the run drawn as a millrace, live logs, a Jobs page listing every run across the caller's projects |
| GitHub | App manifest flow, pick a repository, polling of branches, tags and pull requests with conditional requests and rate-limit back-off, one run per change, commit status, fork pull requests recorded as `skipped` |
| Bitbucket Cloud | Paste an access token and a read-only clone token (both sealed; runners get only the clone token), pick repositories, polling of branches, tags and open pull requests, one run per change, build status (in progress, successful, failed), fork pull requests `skipped`, the clone token as the clone credential. Same polling code as GitHub (`server/poll.rs`), one `Repo` type in `server/repo.rs` for what differs. Polling is no faster than 700 requests an hour allow. Branches, tags and pull requests are three requests per round: the git `info/refs` design in PLAN.md is **not** built |
| Connect in place | An admin connects a project added by URL to a GitHub or Bitbucket repository, one or many at once, keeping its runs, members and secrets ([how](GETTING_STARTED.md#connect-a-project-added-by-url)). Tried against fakes and a stand-in only, **not** against GitHub or Bitbucket |
| Webhooks | `POST /api/v1/hooks/<key>` for both forges: per-repository secret, signature checked in constant time before anything is parsed, 1 MiB cap, and then only an immediate fetch of that repository through the poller's code path. Registered through the forge's API when a repository is connected (and retried hourly for those without), removed by *Disconnect*. Only with an `https` `--external-url`. A repository whose hook has delivered is polled every 15 minutes (GitHub) or hour (Bitbucket) instead of every `--poll-secs`, and goes back to the fast rate when the hook is removed or misses a change |
| Pipeline file | `.flowgrid.yml`: `steps` (`name`, `image`, `run`, `timeout`), `clone.depth`, `cache`. Strict parser, `flowgrid lint`, `when` run conditions and `[skip ci]` ([what was verified](#run-conditions-what-was-verified)) |
| Public repo by URL | A four-step wizard (source, runners, pipeline, review) creates and edits it. The pipeline is the `.flowgrid.yml` format, checked by the same parser; admins set source and labels, maintainers the pipeline. Upgrading turns the old two steps into a pipeline and keeps the originals in `projects_legacy_steps` |
| Jenkins importer | `flowgrid migrate jenkins` and Admin > Integrations > Jenkins import (`/mgmt/integrations/jenkins`, admins only): a read-only client, a safe reader of `config.xml`, a reader of declarative Jenkinsfiles that never runs Groovy, a class and coded findings per job, a draft `.flowgrid.yml` read back by the strict parser, a secret scanner, a six-step wizard that previews and then creates projects through the New project code, reports in Markdown and CSV. Eleven `jenkins_` tables, new crate `roxmltree` 0.21.2. Run once, read-only and from the command line, against a real Jenkins (225 jobs, with the first, less strict version of the rules, not repeated); the wizard never. See [MIGRATING_FROM_JENKINS.md](MIGRATING_FROM_JENKINS.md) |
| Runner | `register` and `run`, Docker, optional `--runtime`, checkout of a commit, dependency cache volumes (one set per ref), built-in variables, labels, capacity, drain, cancel, cleanup, HTTP proxy, private CA |
| Secrets at rest | The GitHub App key, the Bitbucket token, every webhook secret and every step secret, AES-256-GCM. GitHub installation tokens are kept in memory only |
| Step secrets | `secrets:` on a script or `browser-test` step. Set on a project's Secrets tab by maintainers, write-only, for every branch, tag and pull request or for listed branches and tags. Masked by the runner and again by the server. Runner protocol 5. Environment secrets, fork approval and `rotate-key` are **not** built. See [SECURITY.md](SECURITY.md#5-secrets) |
| Registry logins | Private step images from Docker Hub, ghcr.io and other registries. Set by admins under Integrations, sealed, granted per project with a pattern of repositories. A login is sent only to a runner limited to named projects, and the projects of one runner share its images. Runner protocol 5. Tried against a `registry:2` with a password on Docker 29.3.1; **not** against Docker Hub or ghcr.io themselves, and the end-to-end tests run in CI only. Pushing images is **not** built. See [SECURITY.md](SECURITY.md#private-images-on-a-runner) |
| Log shipping | Step logs, audit events and run events to OpenSearch 2.x, off by default, with a wizard and a status page. Checkpointed, at least once, no duplicates. Daily, monthly or yearly indices. See below |
| User pages | Home, Account and Help for every signed-in user, over `GET /api/v1/home` and the user's own session list. See below |
| Health and metrics | `/healthz`, `/readyz`, `flowgrid healthcheck` and an image `HEALTHCHECK`, a token-guarded Prometheus `/metrics`, and an admin-only Health page. Built and tested, **never scraped by a real Prometheus**. See below and [INTEGRATIONS.md](INTEGRATIONS.md#health-and-metrics) |
| Notifications | Google Chat (Cards v2 through a webhook), email (SMTP, HTML and text) and WhatsApp (an approved template through Meta's Business Cloud API): channels set by an admin, chosen per project by a maintainer, sent from an outbox with bounded retries. **Not tried against a real Chat space, mail server or WhatsApp: WhatsApp has only ever talked to a fake server in the tests.** Slack and a signed generic webhook are not built. See below |
| Single sign-on | OpenID Connect login with presets for Google and AuthBridge, per-provider domain list, create users and link by email (both off by default), RP-initiated logout, a name and picture from the provider, a `why` word on the sign-in page for a refusal. **Tried only against a fake provider.** See below |
| Access control | Users, per-project roles, one permission gate, login limit, dedicated runners. See below |
| Audit log and event log | Every state change an entry with before and after in one transaction, hash-chained and checkable; events for what happens; Audit log, Activity and a project's Activity tab in the UI. See "Audit log and event log: what was verified" |
| Kept files | `artifacts:` on a step: one `.tar.gz` a step, uploaded by the runner, downloaded from the run page and the API, removed by age. See [below](#kept-files-artifacts-what-was-verified) |
| Not built | Fork approval, environment secrets and `rotate-key` (Phase 3). Shell executor, deploy (Phase 4). Bitbucket request budget by git `info/refs`, and Bitbucket fork pull requests (Phase 5, v0.3). `backup` exits 1. Removing a project, the GitHub App or the Bitbucket connection (a repository can be disconnected). Re-running a forge run (a security check can be run again). Admin operations in the API (tokens are for the user's own work). A host CLI password reset |
| Step timing | Each step's start and end by the server's clock, queue wait and why a run waited, each step's share, median and p90 of the last 20 successful runs of the same trigger, "slower than usual", first run on a runner, pipeline changed. On the run page and `GET /api/v1/runs/{id}/timing`. No model involved. See [AI features](#ai-features-what-was-verified) |
| AI assistant | Off until an admin saves an OpenAI-compatible endpoint (Admin > Integrations > AI assistant), and a per-project switch. *Why did it fail?* and *Why was it slow?* on a run, for operators, on a press only. Findings of the security check are asked about without a press. **Tried only against fake model servers, never a real model** |
| MCP server | `POST /mcp` with an API token: list projects and runs, get a run, its timing, a step's log, and with write scope start and cancel. Revision 2026-07-28 and the `initialize` handshake of older ones |
| API | Personal API tokens: list projects, read runs and logs, start and cancel runs, with the user's own permissions and never more. OpenAPI document, rate limit, one error shape, cursor pages. [API.md](API.md). Not built: admin operations, OAuth2 client credentials, a CLI, client libraries |
| Runner install | The server serves the runner as `.deb`, `.rpm` and archive, with checksums and an install script (`/install/…`), and the Runners page prints the commands. See [Runner install: what was verified](#runner-install-what-was-verified). **Unsigned. Never run on a real systemd host. arm64 not built or run here** |
| Service units | [packaging/](../packaging): the runner unit is in the packages and CI runs it under systemd ([below](#real-systems-2026-12-24)). The server unit is not packaged, and has not been run |
| CI | [ci.yml](../.github/workflows/ci.yml). Passed on GitHub through Phase 2. **The web UI change is not pushed, so not run there.** The nightly fuzz job has not been seen to run |
| Performance numbers | Only the measurements below. [PLAN.md](PLAN.md#4-targets-not-measured) holds targets |
| Security review | Diff audits of Phases 1 and 2 done, and an audit of the merged tree on 2026-12-23 ([below](#security-audit-2026-12-23)): 3 Medium and 9 Low findings, fixed. See the log below. No independent review |
| Public repository | [cdmx-in/flowgrid](https://github.com/cdmx-in/flowgrid) |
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
| Connect flow, state forgery and reuse, form policy, no app-level webhook in the manifest (it now also asks for the repository permission to make one hook per repository) | Pass, against the fake. **The form was never submitted to GitHub** |
| Tokens: clone token asks for `contents: read` on one repository ID. Key sealed in the database. Token sent by the real clone script, not in `.git/config` | Pass |
| Shallow and full clone, built-in variables, `timeout:`, cache restored by the next run, statuses pending then success or failure | Pass, real runner, fake API |
| Fuzz: pipeline parser 2,267,605 runs, forge answers 4,036,337 runs, 151 s each, nightly-2026-12-15, cargo-fuzz 0.13.2 | No crash |

| Measurement | Result | How |
|---|---|---|
| 50,000 runs in 200 projects, a member of 5 of them (1,250 runs), the whole request through the router in this process, median of 15, milliseconds, SQLite optimised, one run | Admin: unfiltered 2.2 (0.8 without the counts), one project 0.5, running only 1.7, search 5.3 to 5.5. Member of 5: unfiltered 1.6 (1.2 without the counts), one project 0.5, running only 0.5, search 3.9 to 5.1 | Test `fifty_thousand_runs_are_read_through_indexes`, run from a `target/opt` build (`CARGO_PROFILE_DEV_OPT_LEVEL=3`). In the plain test build (SQLite not optimised) roughly two to three times slower |
| The same 50,000 runs with 45,000 of them in one project, and a member of that project only | A page 0.4 ms. With the counts, which read 45,000 index entries, 4.4 to 4.5. A search 3.4 to 3.6. Nothing is sorted: the page walks that project's index and stops. Before, the page sorted every run the member could see | Test `a_member_of_the_one_busy_project_sorts_nothing`, same build, two runs. A reviewer measured 124 ms a page for 450,000 runs in one project before the change |
| The slow case | An admin filter that no index serves (a runner, a time range, a branch with a kind) reads runs newest first until the page is full, or all of them: 11 to 13 ms at 50,000 runs, optimised. Linear in the number of runs | Same test. Counts for such a filter also read each run. A per-state counter table or retention is the upgrade, see the comment on `counts_query` in `runs_list.rs` |
| Query plans | Page and counts, admin and member, 13 filter combinations. Every run table access is a search by an index or the row id, or an index scan. A page sorts only for queued or running runs alone. Counts are read from an index alone when there is no filter, a state or a project, and by reading the runs otherwise: the test names which, so a new filter is a decision | `EXPLAIN QUERY PLAN`, asserted by the same test, printed with `--nocapture` |

Not verified: `started_at` and `finished_at` (the columns do not exist yet: the API sends null
and the page shows no duration, the helper that will use them is tested but the SQL switch is
not); the dropdown's `multiple` mode (the page does not use it); Firefox, Safari, a screen
reader, a real phone; `cargo deny` (not installed here); the Docker end-to-end tests (this host
has no free Docker address pool). `.sqlx/` is unchanged: the Jobs queries are not macro-checked,
see [CODING_STANDARDS.md](CODING_STANDARDS.md).

Differences from the access plan: `run_started`, `run_cancelled` and `login` are recorded just
after the change, not in its transaction. There are no pipeline-editing routes yet, so
maintainer has no action beyond operator's.
## Bitbucket Cloud and webhooks: what was verified

On 2026-12-22, same host, Rust 1.100.1. **"Fake" means [tests/fake_bitbucket](../tests/fake_bitbucket/mod.rs),
written from Atlassian's API description, and [tests/fake_github](../tests/fake_github/mod.rs)
extended with hooks. Both can share our misreadings. Neither forge was contacted.**
`cargo fmt --check` and `cargo clippy --all-targets --locked -- -D warnings`: pass.
`cargo test --bin flowgrid` (79 unit and server tests, 29 of them new, no network, no Docker):
pass, repeatedly. The new tests are in `server/hook_tests.rs`, `server/hooks.rs`,
`server/poll.rs`, `server/security_tests.rs`, `runner/clone.rs`, `forge/answers.rs` and
`forge/bitbucket.rs`. **The end-to-end suite (Docker, github.com) did not run through for this
change.** Its GitHub test was tried: the fake, the server and a real runner process got as far as
a claimed run, which then failed to create its network, because the Docker daemon of this host
has no address pool left (the known weakness below). The other end-to-end tests were not run.
`lint_reports_what_a_run_would` passes. The fuzz target was extended and **not built or run**.

| Check | Result |
|---|---|
| Baseline, one run per change, pages of results, a push, tag, same-repository pull request and fork pull request, build statuses in progress then successful or failed, once each | Pass, against the fake. The fork's commit is never asked for |
| A pull request's head, which Bitbucket gives as 12 characters, is made whole through the commit endpoint before the pipeline file is read | Pass, against a fake that does the same. **That the real API shortens it is from memory of the API, not seen** |
| Clone: the workspace token and the repository's current name (after a rename) | Pass. The runner uses `x-token-auth` for `bitbucket.org` URLs. **How workspace tokens authenticate to git is unverified** |
| A signed delivery makes a run with a one-hour poll interval, without waiting for the timer (about 0.1 s, in-process) | Pass, Bitbucket. GitHub through the same code, driven by hand |
| No signature, wrong secret, another repository's secret, changed body, the other forge's header, SHA-1, malformed and non-ASCII signatures, an unknown key, a body over 1 MiB: refused, the same answer for each, and the database, the poller and the fake forge are untouched | Pass. The test fails with the signature check removed (tried) |
| A signed delivery that names a commit the forge does not have: the repository is fetched, the commit never asked for, no run | Pass |
| The same signed delivery twice, and later: no second run; at most one fetch per 5 s (GitHub) or 30 s (Bitbucket) per repository | Pass |
| A disconnected repository's old, once-valid delivery: refused like an unknown one. The hook is removed at the forge | Pass. If the forge cannot be told, the admin is told and the hook is ignored |
| Hook registered when a repository is connected (both forges), not without an `https` address, a refusal is kept for the page and polling is unaffected, tried again after an hour | Pass |
| Polling: unproven hook, as `--poll-secs`. Proven hook: 15 min / 1 hour. Hook removed: back at once. A change no delivery announced: back to the fast rate. Bitbucket never faster than 155 s for 10, 386 s for 25, 772 s for 50 repositories | Pass |
| The Bitbucket token and the hook secrets: not in any API answer, any log line (every level, whole process), nor `flowgrid.db` and its WAL | Pass |
| A 429 on Bitbucket pauses its polling and not GitHub's, and loses nothing | Pass, against the fake |
| Runners get a read-only clone token and never the admin token. A clone token Bitbucket says can write, administer or manage webhooks is refused, so is the admin token itself; one whose scopes Bitbucket does not report is kept with "could not verify". Without one, runs wait; accepting the admin token instead is audited and shown on every Bitbucket project and in Settings | Pass, against the fake, which refuses a read-only token anything but a `GET`. Each check fails with its fix removed (tried) |
| A flood of 40 different valid deliveries makes at most the 20 polls the Bitbucket bucket holds. An exact replay is dropped | Pass |
| A project disconnected between loading and registering gets no hook, and one disconnected while the forge makes the hook has it taken down again. A leftover key on a project that follows nothing is refused | Pass |
| A hook of ours that the forge made while we saw a timeout is deleted before the new one is made, and other people's hooks are left | Pass, both forges |
| A key that is not `fghook_` and 64 hex characters never reaches the database. 200 KiB is taken by the route and 1.5 MiB refused by the route's own limit | Pass |
| A pull request head that the forge resolves to a commit not starting with the head's own characters is not built | Pass |
| A rate-limit wait lasts as long as the forge said, in milliseconds. Whole seconds cut one short by up to a second | Fixed, with a test that starts in the last 50 ms of a second |
| Every route in the route table and the role matrix, the new public route included; every name in the database schema is snake_case | Pass |

**Open checks**, all needing the real thing. Steps are in the README
([GitHub](../README.md#-connect-github), [Bitbucket](../README.md#-connect-bitbucket-cloud)):

- [ ] Bitbucket Cloud with a real token: connect, list, push, tag, pull request, fork pull
      request, private clone, build status.
- [ ] That a workspace (or repository) access token can create a hook (the `webhook` scope),
      that `secret` is accepted and that `X-Hub-Signature` is `sha256=` and the hex HMAC-SHA256
      of the body. That `x-oauth-scopes` is sent, which the write-scope warning depends on.
- [ ] Whether `info/refs` counts as a git operation, whether a `304` is free and whether the
      limit is per token or per account (PLAN.md budget). Measure 10, 25 and 50 repositories.
- [ ] A real GitHub App: that `repository_hooks: write` in the manifest is accepted, that an
      installation token with only that permission can create and delete a hook, and that a
      delivery arrives (a `ping` too) and verifies.
- [ ] A hook behind the real reverse proxy: a body up to 1 MiB passes, and a larger one is
      refused without hurting the proxy.
- [ ] A real read-only token: that Bitbucket takes `x-token-auth` with it, that it lists the
      workspace, which plans and token types allow Repository read alone, and whether
      `x-oauth-scopes` is sent for it. Which scope a build status needs.
- [ ] Security review of this change (`/security-audit --diff` with `--authz`): **pending**.

## Runner install: what was verified

On 2026-12-22, one Linux amd64 host (kernel 5.14), Docker 29.3.1, nfpm 2.49.2, Rust 1.100.1,
Node 24.22.3. **Nothing was tried on a real systemd host, on arm64, or against another machine over
a real network.** There is no systemd in the containers: the packages' scripts and the installer are
watched calling a stand-in `systemctl`, which shows what they ask of systemd and not that systemd
accepts it. Packages and the server's answers are also served only from this one machine.

| Check | Result |
|---|---|
| `cargo fmt --check`, `cargo clippy --locked --all-targets -D warnings`, `cargo test --locked --bin flowgrid` (68 tests, 19 of them for `/install/`), `cargo deny check` (0.22.3) | Pass. `tests/e2e.rs` was **not run**: it creates Docker networks, which this host cannot, and it needs github.com |
| `npm ci --ignore-scripts`, `npm run build`, `npm test` (25 tests, 2 files) | Pass |
| The `/install/` tests fail when the check they guard is removed | Seen to fail, for four removals: the address check at startup, the lookup by listed name, the file-type check, the download cap. (The startup test used to hang when the check was missing, and so started a server on the default data directory; it now has a data directory of its own and a timeout) |
| `shellcheck -S style` (koalaman/shellcheck, `sh` and `bash`) on the install script, the packaging scripts and the test scripts | No findings |
| Hadolint on the Dockerfile, zizmor `--offline` on ci.yml | No findings |
| Packages built twice, in two containers with different host names, from the same binary and `FLOWGRID_BUILD` | Identical SHA-256 for the `.deb`, the `.rpm`, the archive and `SHA256SUMS`, and identical to the files that the Docker build put in the image. A build of another commit has another version (`0.0.0~git1700000000.abc1234` against `0.0.0~git1700000100.def5678`). **The binary itself is not claimed to be reproducible** |
| `lintian` on the `.deb` (Debian 12), run again after the last change | No errors. Warnings: `maintainer-script-calls-systemctl` (two: deliberate, see [packaging/README.md](../packaging/README.md#scripts)), `no-manual-page`, `non-standard-dir-perm` 0700 and `non-standard-file-perm` 0640 (both deliberate), `shared-library-lacks-prerequisites` (the binary is static), `syntax-error-in-debian-changelog` (nfpm's changelog is not Debian's format; without one lintian reports an error) |
| `rpmlint` 2.9.0 on the `.rpm` (Fedora) | 0 errors with two filters that say why (`statically-linked-binary`, `non-readable` for the 0640 settings file). Warnings: `no-manual-page-for-binary`, `incoherent-version-in-changelog` |
| Install script in Ubuntu 24.04, Debian 12, Rocky 9, Alma 9 and Alpine 3.25 against a real server on `127.0.0.1:8199`, with real registration tokens ([tests/install/](../tests/install)) | Pass: 113, 113, 117, 117 and 89 checks. Each: a cut-off script runs nothing; fresh install with options; files, owners, modes, unit and settings file; `runner.json` mode 0600; no token in the output, in `runner.json` or in sampled process command lines; the install ignores a `~/.curlrc` that names a dead proxy and a `TMPDIR` that anyone may write, and leaves nothing in `/tmp`; the server's package directory is swapped between runs: **a rebuild of the same version number is put in again** (apt and dnf call it "already installed"), **a newer version is installed**, a hand-edited `runner.env` is kept, and **an older version than the host has is refused** unless `--version` names it (apt without `--allow-downgrades`; dnf asked the order by `rpm.vercmp`; the archive by `sort -V`); the stand-in `systemctl` saw `daemon-reload`, `try-restart --no-block` on upgrade, nothing enabled by the package, `enable --now` from the script, `disable --now` on remove; remove keeps the credential, `--uninstall --purge` deletes it, `--purge` alone is refused; a used token, no token, a version the server lacks, a bad capacity or label, a name that starts with a dash, an unsupported CPU, Docker missing or silent, an ordinary user with `sudo` (passing the token with `--preserve-env`) and one without; on Alpine, which has BusyBox `wget` and no `curl`, the installer refuses before doing anything |
| The same, other cases | Plain `http` on another host refused before any download. A server without `FLOWGRID_EXTERNAL_URL` gives a script that says so and exits 1. A server with no packages: the script says why. A package damaged on the way (a proxy flips one byte): `checksum mismatch`, nothing installed, nothing registered |
| The script against a fake server, no Flowgrid (`tests/install/fake.sh`) | `--server` accepted, `--token` refused with a sentence that says to use `FLOWGRID_TOKEN` (both forms, and the token is not echoed), `--server` naming another server refused, a redirected list or package not followed, mismatch aborts, a list with two packages of one kind or a name with a slash refused, `http` non-loopback refused without asking for a package, the token reached `flowgrid runner register` in its environment and in no argument |
| Package inspection in the containers | `dpkg-deb -I -c`, `dpkg -V`, `rpm -qpl --scripts -K`, `rpm -V`, `rpm -qp --recommends`: owners root, conffile and `config(noreplace)`, a container runtime recommended and nothing required |
| Image | Builds. 38.3 MB on disk against 18.4 MB without the packages: **+19.9 MB**, which is the three files (the packages are compressed already, so the registry copy grows as much: `docker save` gzip about 28 MB). The final image is still distroless, and its `USER` and entrypoint did not change |
| The Runners page in headless Chrome (a dev server in front of the real server), 320, 768, 1280 and 1920 px, both colour schemes | Walked in six states: no packages, packages without a token, token just created, plain http, no external URL, runner connected. `ui-review`: no horizontal scroll at six widths; one polish finding fixed (Copy button height on touch). Screenshots are not committed |

**Not verified:** a restart on upgrade under a real `systemd` (the rest is in [Real systems](#real-systems-2026-12-24)); the packages on
arm64 (CI builds them on an arm64 runner; this host could not); `dnf` and `apt` with real mirrors
beyond the containers' own; the older distributions (RHEL 8, Ubuntu 20.04); `yum`; a private CA
(`--ca-file`) end to end; a real browser other than headless Chrome; the copy button over plain
`http` on a second machine; GPG signing, an `apt` or `yum` repository (not built).

## Top-risk mitigations: what was verified

On 2026-12-22, same host. fmt, clippy `-D warnings`, `cargo test --locked` (30 unit, 12
integration), `cargo deny check`: pass. Not yet through CI or a security review.

| Check | Result | Not verified |
|---|---|---|
| `--runtime`: a missing runtime stops the runner, a registered one reaches the step container | Pass, with `io.containerd.runc.v2`, Docker's second name for runc | gVisor and Kata: see [Real systems](#real-systems-2026-12-24). Podman |
| A round cut short by a rate limit resumes after the last repository tried | Pass, against the fake. The test fails without the change | Real GitHub limits |
| A `FROM scratch` image builds in an ordinary step | Pass, end to end. The tar was also loaded and run once by hand | Pushing to a registry |
| Which Dockerfiles need which capabilities | [Table](SECURITY.md#building-images-in-a-step), `docker run` with the step settings | arm64 |
| [Bitbucket request budget](PLAN.md#bitbucket-request-budget) | Arithmetic. Endpoints and `ETag` header seen on anonymous requests | Anything with a token |

## Built-in steps: what was verified

- Each type's command, as the runner builds it, was run in its real image with all
  capabilities dropped, on one workspace with planted problems and one without: gitleaks, Trivy,
  Semgrep, Newman and curl passed the clean one and failed the other; Playwright passed a
  one-case project.
- `zscan` and `qa-sephire` were run against **a fake of each service only**, written from their
  source. No real ZScan or QA Sephire was called.
- **Not run:** a real runner executing a built-in step. The build host had no free Docker
  network.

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

Differences from the access plan: there are no pipeline-editing routes yet, so maintainer has no
action beyond operator's. (Entries used to be written just after some changes, not in their
transaction: the audit work below made that one transaction.)
## User pages: what was verified

On 2026-12-22, same host, Rust 1.100.1, headless Chrome 151, a throwaway server on a database
filled by SQL (6 users, 12 projects, about 800 runs in every state; and a second one with 200
projects and 50,000 runs).

| Check | Result |
|---|---|
| fmt, clippy `-D warnings`, `cargo test --bin flowgrid` (71 tests, 21 of them new), `cargo deny check` | Pass. `cargo test` also builds `tests/e2e.rs`; **the end-to-end tests were not run**: they need Docker networks, and this host has no free address pool |
| `npm ci`, `tsc`, `vite build`, `npm test` (37 tests: user-agent parser, relative time, week window, strips, roles table checked against the route table in `mod.rs`, preferences with bad stored values, the README example) | Pass |
| A member sees no name, error text, id, count or tile of a project that is not theirs, in any list of the home read; an admin sees all; removing access shows at once | Pass (test) |
| "Run now" flag equals what the run route does, for each role, on a URL project and a GitHub one | Pass (test) |
| Tiles on a seeded week: success rate, median (odd and even), empty week, boundary second, runs after "now", skipped, manual only | Pass (test). No clock or calendar function in the SQL (test greps for them) |
| Sessions: only mine, this one marked, no token or hash in a response, the token absent from the database file, another user's id answers as a missing one, ended session dead at its next request, others ended and this kept, last-seen written once a minute, audit rows | Pass (tests) |
| Names in all migrations are snake_case and every foreign key has an index | Pass (test), after adding four missing indexes |
| `GET /api/v1/home`, seeded with 200 projects and 50,000 runs (5,669 in the week), **debug build**, in-process, 30 calls | Admin (all 200 projects, 48 cards): median 29 ms, 26 to 39 ms. A member of 3 projects: median 2.8 ms. A user with none: 1.5 ms. Through HTTP with curl: 35 ms and 12 ms. **Not measured in a release build**, which SQLite benefits from. Measured before the attention totals were added to the read; not repeated |
| Home, Account (four sections) and Help, as admin, operator on 3 projects, viewer on 1, and a user with none; 320, 768, 1280, 1920 px; dark and light | Looked at, and no horizontal overflow (page width minus window width was 0 in every one). axe (wcag2aa) found no violation on any page in either theme; it could not decide contrast of the heading and the first tab over the grid background, and by hand their pairs are 5.4 to 12 to 1 |
| Layout detector of the `ui-review` skill, 360 to 1920 px | Fixed: small tap targets of stand-alone links and of the check boxes. Left: overlaps it reports in the home rows (wrapped inline text) and in closed help sections (hidden content), judged false on screenshots; the pipeline example scrolls sideways inside its box on a phone |
| An account that signs in only through single sign-on | **Only simulated:** the session answer was replaced in the browser with `password: false`. The server has no such field at this commit, so the check is not wired |
| Hostile `User-Agent` (markup, control characters, 5,000 bytes, invalid UTF-8) | Cut to 200 bytes and cleaned on the server. The page prints only a browser and system name from a fixed list (test) |

Not checked: Firefox, Safari, a screen reader, a real touch screen (headless Chrome applies
no `pointer: coarse` rules, so the 44 px targets are by the stylesheet, not by a finger), a
release build, and the shells of another worktree.

## API tokens: what was verified

On 2026-12-22, same host, Rust 1.100.1. Docker was not used: the end-to-end tests need new Docker
networks, and the address pools of this host are used up, so `tests/e2e.rs` **compiles but was not
run** with this change.

| Check | Result |
|---|---|
| fmt, clippy `-D warnings`, `cargo test --bin flowgrid` (97 tests, 48 of them new), `cargo test --no-run --locked` | Pass |
| `cargo deny check` | **Not run: cargo-deny is not installed here.** No crate was added and `Cargo.lock` did not change |
| `.sqlx/` | Regenerated for the new queries (18 files added, none changed, after a review round that changed two statements) by compiling against a migrated database with `SQLX_OFFLINE_DIR`, since sqlx-cli is not installed. Builds offline afterwards |
| The whole token appears only in the creation response | Pass: the database file and its write-ahead log, every later response, the audit rows and captured log output were searched for a planted token. Only the public id and a SHA-256 are stored |
| Unknown id, wrong secret, malformed, expired, revoked, disabled and deleted user | Pass: one status, one body. A token in a URL, a body, a cookie or another scheme is never accepted |
| Bearer with a cookie, and the origin check | Pass: a bad token beside a good cookie is 401, a good token beside someone else's cookie acts as the token's user, a cookie request without `Origin` is refused, a token request needs none |
| Read token on every write route; project list on ids 2 to 12 (exists or not); live role changes | Pass: 403 on every write route; one identical 404 for a project outside the list and one that does not exist; a demotion, removal or disabling applies on the next request |
| An admin's write token on every route not declared for tokens | Pass: 401 or 403 on all of them, and nothing was created, changed or audited. A test fails for a route that is not declared |
| Role matrix with token principals (read, write, project list, expired, revoked, a viewer's write) on every route | Pass |
| Limits: 20 tokens (also 40 inserts at once on eight connections, and 30 requests at once), expiry bounds, no-expiry setting and its audit, 429 with headers and recovery, one `last_used_at` write for 40 requests | Pass. The rate test uses 120 a minute so that it can wait for recovery. The default of 60 is checked as a value |
| Failed attempts: three scripts on one address with an expired token and one with a revoked one, and someone spraying unknown ids; and someone spraying a known public id | Pass: the scripts are never counted or answered 429, the sprayer gets 300 and then 429 without a lookup (the test takes the table away to prove it), a locked id answers like any bad token without a lookup, and the holder of a token is never shut out, used or not, also after a restart (the server remembers the hash the database holds for any id it looked up). There is a ceiling of 50 unknown ids a second for the whole server, tested with a given clock. **The one-minute lock and the ten-minute windows are tested on the counters with given times, not by waiting** |
| Making a token: password asked and counted like login guesses, old session with a password accepted, account without a password (empty, `!`, another marker) needs a session under ten minutes, address in the audit row | Pass |
| A password change, and an admin's reset, end the user's tokens by default and not when told not to, with the count audited | Pass |
| A token on a public route that changes something (`/login`, `/setup`, runner registration) | Pass: 403, nothing done, the cookie's session untouched |
| Refusals in the log: a few lines, with public id, route and address, never the secret; a bad token is not logged | Pass |
| Audit: creation, revocation, revoke all, admin revoke, the setting, aggregated use of an expired token, and a change made with a token (name and public id, never the secret) | Pass |
| OpenAPI document: valid 3.1 structure, same set as the route table, examples have the shape of real responses | Pass. The shape is keys and kinds of values, not the values |
| Pages: a cursor stays stable while runs are added | Pass |
| Real server, `curl`: a user made a read and a write token; list projects, trigger a run with no `Origin` and no cookie, read its state, cancel it, 404 for a project off the list, 403 for the read token and for token routes, 401 after revoking, 401 for a made-up token and for a token in the URL; the audit log names the token; the secrets were in no file under the data directory and not in the server log | Pass, once, by hand |
| UI in headless Chrome, both colour schemes at 320, 768, 1280 and 1920 px: tokens (empty, populated, expired, expiring, revoked), creating, the one-time panel, revoking, the admin page, the API page | Looked at and fixed (copy buttons were 22 px high, snippet text 11.5 px, the panel overflowed). No horizontal scroll, no console error, no failed request. The UI-review script's remaining hits are the lowercase token and project names it takes for pills, controls of the surrounding frame, and text inside collapsed sections. Native selects were not opened. **Checked against another worktree's stylesheet, not the one in this tree** |
| Web: `npm ci --ignore-scripts`, `npm run build`, `npm test` (16 tests, 12 new) | Pass |
| Security review of this change | **Pending** |

Not verified: HTTP behind a proxy that adds its own `Authorization` header (the rule is tested with
a made-up JWT, not with a real proxy), a client behind NAT sharing an address with a guesser, a
real clipboard in a non-secure context, a screen reader, Firefox and Safari.

Differences from the plan: the rate limit is also a flag (`--api-rate-limit`). `events`, the live
log stream, is closed to tokens: a stream would have to ask the token again as it goes, so scripts
read the log with `GET /runs/{id}`. Lists keep their array shape and name the next page in headers,
so that the UI's calls are unchanged. Times are Unix seconds, as the audit log's already were.

## Health and metrics: what was verified

On 2026-12-22, same host, Rust 1.100.1, Docker 29.10.2, headless Google Chrome through
`agent-browser`. `runs` gained `started_at` and `finished_at`; `.sqlx/` was
regenerated by compiling against a migrated database (no `sqlx-cli` here), and the offline
build (`SQLX_OFFLINE=true --locked`) passes.

| Check | Result |
|---|---|
| `cargo fmt --check`, clippy `-D warnings`, `cargo test --locked` for the unit tests (85) and `tests/health.rs` (9), `cargo deny check` (cargo-deny 0.22.3) | Pass. Duplicate-crate warnings only, none from the new crate |
| `npm run build` (`tsc --noEmit`, `vite build`) and `npm test` (21 tests, 17 of them new) | Pass |
| **`tests/e2e.rs`** | **Not run.** It needs Docker and github.com and makes a Docker network per run, and this host's address pools are used up |
| Probes: ready, database closed, database busy (503 within the limit, liveness 200), data directory gone or a file, a migration missing, a crowd of 60 callers (one wait), the verdict kept for a second, nothing in any body or header but a fixed word, no session needed, the login limiter untouched in both directions | Pass, against the router |
| Metrics: 404 off, 401, 403, 200 for the token and for an admin session, token and sessions mixed, short or odd tokens refused at start and never quoted, token absent from the log, the page and `--help` | Pass, router and real binary |
| The page under a strict reader written for the test (HELP, TYPE, samples, escapes, no repeated series, `_total` only on counters, histograms cumulative and ending in `+Inf` with a matching count) | Pass, after a scripted sequence with the values checked: runs in four states, steps through the runner routes, five runners in five states, 12 wrong logins |
| 500 projects, 2,000 runs and 30 users added | The set of series is the same (about 80). **Scrape time was not measured** |
| Two scrapes in the window | One read of the database. Ten at once, one read. Twenty Health page calls at once: one read, and one run of the readiness checks for 60 callers |
| Database held busy | The scrape ends with 503 at its limit and the next login is not delayed |
| Deliberate breaks (any token accepted, any session accepted, the data directory not checked, the readiness lock dropped, the stats cache off, the healthcheck's own-host test off) | Each made a test fail |
| `flowgrid healthcheck`: ready, from `FLOWGRID_LISTEN`, for `0.0.0.0`, with `HTTP_PROXY` set, not ready (`data_dir`, one line), server gone, a listener that never answers (3.0 s), another machine's address refused at once, an answer cut off after a kilobyte,  plain and with TLS (certificate for another name, `--tls` and `FLOWGRID_TLS_CERT`) | Pass, real binary on loopback |
| The image built from this Dockerfile, run once | `docker inspect` said `healthy` at its first check, which printed `ready`. `docker exec` of the check against a wrong port exited 1. Not tried: TLS in the container, a not-ready container |
| Health page in Chrome, screenshots read at 320, 360, 768, 1280 and 1920 px (the detector and an overflow check at 1024 and 1366 too), an empty installation and a seeded one (runs, runners and projects inserted into a scratch database), light, dark at 1280 only, and with the server stopped (the "Stale" notice, then recovery) | Walked. No horizontal scroll at any width, the runner table becomes stacked cards when its card is narrow. Console: only the expected 401 and 502 answers |
| `ui-review` detector at the six widths | Candidates that were not ours: the menu (shared) and, in the closed "Show as a table", cells that a closed disclosure still reports a position for (not visible). One real: the "Manage runners" link was 22 px high on a phone, now 32 |
| Text contrast of every text on the page, measured in the browser against its real background | At least 4.87 to 1 (light) and 5.37 to 1 (dark) |

**Not checked:** a real Prometheus, Alertmanager, `promtool check rules` or load balancer (the
rules in INTEGRATIONS.md are unevaluated), Firefox, Safari, a screen reader, a real phone,
arm64, the rate-limit budget against real GitHub headers (only a fake says anything), the Health
page on a long-lived installation with real runs, and the cost of a scrape with a large
`runs` table. Security review of this change: **pending**.

## Notifications: what was verified

On 2026-12-22, same host. "Fake" means a Chat endpoint and an SMTP server written in the test
code (`src/server/notify/tests.rs`), speaking only what the code uses. **They can share our
misreadings of Google's reference and of SMTP.**

| Check | Result |
|---|---|
| fmt, clippy `-D warnings`, `cargo test --bin flowgrid --locked` (92 unit tests, 40 of them notifications, 2 schema names), `cargo deny check` | Pass. `.sqlx/` regenerated |
| Three end-to-end tests that need no container (lint, protocol refusal, loopback and proxy) | Pass. The other ten need Docker and github.com and **were not run**: they make containers and networks on a shared host |
| `npm ci --ignore-scripts`, `npm run build` (`tsc --noEmit`, `vite build`), `npm test` | Pass |
| Card for all five states, with and without the button, against the structure the Cards v2 reference lists (fields, one content field per widget, icon names, https links, no image, 32 KB) | Pass. The validator is in the tests and refuses a card with an extra field, a made-up icon or a script tag |
| Golden files for cards and mails | Checked in under `src/server/notify/golden/`, for review |
| Hostile text (`<script>`, quotes, emoji, 5,000 characters, CR and LF, `<users/all>`, right-to-left override) | Escaped in HTML, brackets replaced in Chat, cut, one line in the subject, no extra header |
| Address check: `http`, `…@evil.example`, lookalikes, trailing dot, other port, IP, metadata address; redirects | Refused. A `302` is not followed |
| Secrets in the database files, every API answer, the audit log and the captured server log | None found |
| Moving an email channel (server, port, encryption, username, certificate) without the password | Refused, nothing changed, the other server saw no connection. Typed again: sent to the new place. A row edited in the database to point elsewhere cannot open the password sealed for the old place, by the test button or the outbox |
| Who may use a channel: maintainer of a project, channels open to all, to a list, to none | The maintainer sees and connects only the open ones. One that is not answers byte for byte like a missing one. An admin can connect any. Removing a project from the list removes its choice |
| A channel with 200 unsent messages, and another with none | The first drops and counts, the second is unaffected |
| Two overlapping runs that both pass after a failure, in either finishing order | One recovery message |
| A run given back to the queue (`started_at` back to NULL), claimed again, then finished; a run cancelled before it started | One message, a duration from the second start. No duration for the run that never started |
| `::ffff:` addresses, `0x7f.1`, `127.1`, loopback, link-local, metadata | Checked as the address they hold, or refused as names |
| Mail over TLS and over STARTTLS, a certificate authority generated in the test and pasted into the channel | Delivered, the login sent only inside TLS. With another authority or none: refused, no login tried |
| Retry on `5xx`, `429` and timeout, none on `400`, `403`, `404`, redirect; mail the same with `451` and `421` against `550` and `535` | Bounded at 5 tries, as specified |
| Failing or hanging channel | Run result unchanged, the other channel delivered while it hangs |
| Same finish twice, server restarted between queueing and sending, then restarted again | One message |
| Rules over a sequence of twelve runs with cancels and another branch | As specified |
| Non-admin, viewer, operator, maintainer, non-member on every new route | Refused, with nothing changed or recorded. The role matrix includes the new routes |
| Test button: works for chat and mail, sanitised errors for `500`, timeout, `535`, `550`, unreachable | Pass, none of the server's words or any address in the text |
| Links with a forged `Host`, `X-Forwarded-Host`, `Forwarded`; external URL unset, trailing slash, a path, `javascript:`, no scheme | Only the configured address is used. Unset or not http(s): no button, and the test result says so |
| Real server and a mail sink on loopback, headless Chromium: test mail, a cancelled run mailed to two recipients | Worked |
| One real request to `chat.googleapis.com` with a made-up key and token | Answered `400`. Shows the address is reachable and what a wrong key looks like. It says nothing about the card |
| Email in headless Chromium at 320, 600 and 1000 px, light and dark, five states, plus hostile text | Looked at, in `notify-preview/` of the session scratchpad. AA contrast checked for every text and background pair (lowest 5.93:1) |
| Admin > Integrations > Notifications and the project's Notifications, headless Chromium, dark and light, 1280 and 390 px | Looked at. A narrow-screen overlap in the project list was found and fixed |

**Not verified:** a real Chat space (the card's look, `fallbackText` in a phone notification,
`knownIcon` values in webhook messages, button colour contrast); a real mail server (the
handshake and certificate chain of a real server, `AUTH` as real servers do it, the message in
Gmail, Outlook and Apple Mail: only a test server's TLS was used); `HTTPS_PROXY`; the 1-message-a-second Chat quota at volume; a
security review. The steps are in [PLAN.md](PLAN.md#notifications-google-chat-and-email-built-ahead-of-v02).

Differences from what one might assume: a cancelled run is told only to channels set to every
finish, and does not count as a failure or break a failure-then-success pair. The `fallbackText`
field is used, not `text`: `text` would show a second line above the card and is parsed for
mentions. Slack, a signed generic webhook and per-user preferences are not built.

## WhatsApp: what was verified

On 2026-12-23, same host. **Everything here was run against a fake Graph API endpoint written in
the test code (`src/server/notify/tests/whatsapp.rs`), which answers what Meta's documentation says it
answers. Nothing was ever sent to Meta or to a real phone: there was no token, none was asked
for, and no request left this host. The code can share our misreadings of Meta's reference, of its
error codes, and of what an approved template needs.** The API version (`v23.0`) was written from
memory and is one constant in `whatsapp.rs`.

| Check | Result |
|---|---|
| Template message for each number: path, bearer header, `messaging_product`, `template.name`, `language.code`, one `body` component with four text parameters in the order project, run number, outcome in words, link | Pass, for each of the five states, by the test button and by a run that ends |
| The four parameters with hostile text, no external URL (a sentence in place of the link, never an empty parameter), a nameless project | One line, cut, never empty |
| Meta's error codes `190`, `10`, `200`, `131030`, `131026`, `131047`, `131049`, `131056`, `132000`, `132001`, `132012`, `132015`, `131031`, `131042`, `133010`, `100`, `130429`, an unknown code, HTTP `401`, `403`, `404`, `429`, `500`, an HTML body, an empty body, a 100 KB body, a code after 40 KB of padding, a hang, a redirect | Each is one of our sentences with the code; the answer's own words, the token, the number and the host never appear. A redirect is not followed |
| Retries: timeout, `429`, `5xx`, rate-limit codes retried up to 5 times; refusals once | Bounded at 5 tries, as for the others |
| Three numbers, the second answers `503`: the retry | The first number is not messaged again (4 requests, not 5), all three are written down |
| Three numbers, the second refused (`131030`) | The others are sent; the message is `failed` once, naming `+14 ••••• 2671` and "1 of 3 recipients"; not retried |
| A template wrong for every number, three numbers | One request |
| A channel that hangs beside a Google Chat channel | Chat delivered; WhatsApp gave up after 5 tries without holding it up |
| Token and numbers in every API answer, the audit log, the captured server log, the queue's error text and the database files | The token is nowhere. The numbers are only on the channel's page (to an admin). In sentences they are masked |
| Validation: letters in the ID, short ID, upper case or spaced template name, odd language code, no plus, leading 0, 7 and 16 digits, spaces, 21 numbers, no numbers, a token with a space or a line break, fields of another kind, unknown fields | 400 (or 422 for a field that does not exist), nothing stored, nothing of the input in the answer |
| Changing the sending number without the token, with it, and the token alone | Refused, sent to the new number, sent with the new token |
| Rows edited in the database: a number ID that is not digits, half of two kinds, a template of ''; another sending number; a recipient that is not a number | The table refuses the first; the token does not open for the second; nothing is sent for the third |
| Who may do what: viewer, operator, maintainer, outsider on every channel route; a maintainer on a project | Refused, nothing changed, recorded or sent. A maintainer sees the kind and the name, not the number, the ID or the template, only when the channel is open to the project; the rule decides what is sent |
| Leak matrix for `delivered_to` and `mark_delivered`, and a refusal test for every admin and worker function of `db::notify` | Pass, every non-admin access refused, nothing changed |
| Page: the dropdown lists Google Chat, Email and WhatsApp with their icons; the WhatsApp form, its checks, its edit form ("Stored, not shown"), the table row, in a headless Chromium on a scratch server on loopback | Looked at (light theme, 1280 px). The test button was **not** pressed there either |

`cargo test --locked --bin flowgrid`: 592 passed, 0 failed, 5 ignored. fmt, clippy `-D warnings` and
`cargo deny check` pass, with no new dependency. `--test health` and `--test jenkins_cli` pass. In
`web/`: `tsc --noEmit`, `npm test` (the template text is compared with the one in `whatsapp.rs`) and
`npm run build` pass.

**Not verified:** anything against real WhatsApp. That a template with this text and four text
parameters is approved by Meta, and in which category; the exact error codes and their meaning today;
whether Meta accepts the number with or without the plus (it is sent without); that `v23.0` is
still served; what a phone shows; the price; the rate limits; and the screens named in
[INTEGRATIONS.md](INTEGRATIONS.md#whatsapp-what-you-need-from-meta). The steps to check it are in
[GETTING_STARTED.md](GETTING_STARTED.md#notifications). The dark theme, narrow screens and a screen reader were not looked at
for the new form.

## Single sign-on: what was verified

On 2026-12-22, same host. **"Fake" means [tests/fake_oidc](../tests/fake_oidc/mod.rs), written
from the specifications and from the two real discovery documents. It can share our
misreadings.** `cargo test --bin flowgrid`: 100 passed, 1 ignored (a server for looking at the
pages), of which 37 are the SSO scenarios in `src/server/sso_tests.rs` and 13 are in `src/oidc/`.
fmt, clippy `-D warnings` and `cargo deny check` pass, with no change to `Cargo.lock`.

| Check | Result |
|---|---|
| Sign-in with Google-shaped claims (`hd`) and AuthBridge-shaped claims, RS256 and ES256, `client_secret_basic`, `client_secret_post` and a public client | Pass, against the fake |
| State missing, wrong, replayed, expired, another provider's, and from another browser | Pass |
| PKCE verifier sent, and a wrong one refused by the fake. Redirect URI exact, and the provider refuses every variant of it | Pass |
| Wrong `iss`, `aud`, `azp`, `exp`, `nbf`, `iat`, `nonce`, `at_hash`, no `sub`; the skew either side | Pass |
| `alg: none`, HS256 with the public key, a wrong key under the same `kid`, a key of the wrong type, an unknown `kid` (one refetch, then rate limited), key rotation | Pass |
| Discovery naming another issuer, `http` issuers, a provider changed to another issuer | Pass |
| `email_verified` false or missing, domain not allowed, a lookalike domain, `hd` missing or wrong | Pass |
| Create users off and on, link by email off and on, never on an unverified address, never a second time for a user who has a sign-in at that provider, a changed address keeps the user | Pass |
| A claim that says admin, a group or a role | Ignored |
| A disabled user, a session dying with the disable, an SSO account against the password login, an empty password included | Pass |
| Only failed callbacks count against the address; fifty-five sign-ins from one address hold nothing; a start costs nothing, is refused when it says cross-site, and is capped at ten flows an address; three tabs sign in at once | Pass |
| A user made by one provider is never what another provider links by email; only the account's own address links; never an admin, never a user with a sign-in at any provider | Pass |
| Switching a provider off, repointing it or deleting it ends its sessions, and the audit row counts them | Pass |
| An account with no password costs the same verification, of the decoy, as an unknown name (a counter on `verify`) | Pass |
| A flood of failures is five audit rows an address and a count; a provider that is down is not asked again for 15 s; a provider that does not list S256 is refused; `token_type` must be Bearer; domains match in ASCII; the sealed ID token is bound to its session | Pass |
| Open redirects through `next`; the logout redirect and the redirect URI built from the external URL | Pass |
| Token endpoint answering 500, 400, a redirect, nothing, two megabytes, an endless body, garbage | Each ends the sign-in in under 5 s. The redirect is not followed. Nothing the provider said is in the reply, the audit log or the server log |
| Client secret, ID token, access token, code, verifier and session token in no API answer, log line, audit row or database file (`strings`-style scan of the database and its journal) | Pass |
| Two callbacks with one state at once | One session, one request to the provider |
| Every new route in the route table and the role matrix; cross-origin posts refused on the admin routes | Pass |
| Audit entry for each provider change, link, unlink, email change and sign-in outcome | Pass |
| Every table, column, index and trigger name is lower snake case | Pass (`every_table_column_index_and_trigger_is_snake_case`) |
| The real documents of Google and of an AuthBridge (copies in `src/oidc/fixtures/`, the AuthBridge host name replaced) parse | Pass |
| Chromium: sign-in page with 0, 1 and 3 providers, the settings page and a user's sign-ins at 320, 768, 1280 and 1920 px, then the `ui-review` checks at six widths. A real sign-in and sign-out through the Vite dev server and the fake | No overflow or clipping on these pages. Four small findings, fixed |
| Node tests of the UI helpers (`web/test/sso.test.mjs`) | Pass |

**Not verified:** a real Google or AuthBridge (open boxes in [PLAN.md](PLAN.md#single-sign-on-built-ahead-of-v02));
the end-to-end test with Docker (`tests/e2e.rs`), which this host's exhausted address pools
would break, so it was not run; the `id_token` fuzz target (it compiles on stable, running it
needs nightly `cargo-fuzz`); Firefox and Safari; a security review of this change.

## Password sign-in switch and group rules: what was verified

On 2026-12-24, same host, against the fake provider only. **Not tried with a real Google or
AuthBridge.** `cargo test --bins --test health --test
jenkins_cli`: 688 passed, 6 ignored (e2e left out). fmt and clippy `-D warnings` pass. The built server
was also run on loopback: the stored switch off refuses a password (`403`), and
`FLOWGRID_FORCE_PASSWORD_LOGIN=true` brings it back; `docker compose config` passes the variable only
when it is set.

| Check | Result |
|---|---|
| Password sign-in: on by default; off only from a session made by single sign-on (`409` otherwise); then refused without looking at the password; back with `--force-password-login`, and when the last provider is disabled or deleted; audited once with before and after | Pass |
| Group lists trimmed, deduped, bounded at 20 names of 128 characters, refused for Google, required in every change | Pass |
| Allowed groups asked at every sign-in; a claim that is missing or not names lets nobody in; userinfo read only when the token has no claim | Pass |
| Admin groups give and take the admin role of accounts with no password, never of the last admin or of an account with a password; an admin linked by email only from an admin group; with no rules the claim is ignored | Pass |

**Not verified:** how any real provider shapes `groups`; the path of
`FLOWGRID_FORCE_PASSWORD_LOGIN` into a running container; `tests/e2e.rs`, which cannot run on this host.

## Jenkins importer: what was verified

"Fake" means [tests/fake_jenkins](../tests/fake_jenkins/mod.rs) and the sample files in
[tests/jenkins_golden](../tests/jenkins_golden), written from Jenkins' documented JSON API and
from remembered configuration files. **They can share our misreadings of Jenkins.** The checks
are tests, so each row names one.

| Check | Result |
|---|---|
| Safe XML: a DOCTYPE (entity bombs, XXE, external DTD) is refused before anything is expanded, 200,000 nested or 200,000 sibling elements, bytes that are not UTF-8, an empty file (`xml::tests`, samples `hostile_*`) | Pass |
| Groovy reader: string escapes, unterminated strings, 5,000 levels of nesting, code that is not a call is not guessed at (`groovy::tests`) | Pass |
| Draft writer: scripts that look like YAML, tabs, carriage returns, unicode line breaks, a 14,000-byte script, hostile names and job names, each read back by the strict parser and compared byte for byte (`draft::tests`) | Pass |
| Secret scanner: 18 cases found, 16 look-alikes ignored, previews of at most four characters, redaction of the matched text and of whole private keys, which Jenkins variables a script reads, a 200,000-character line (`scan::tests`) | Pass |
| Each sample `config.xml` against its expected result, every draft through `pipeline::parse`, a draft exactly when the class is not manual, every finding code has words and appears in a sample, and a set of jobs that would run differently once imported (a branch, a second checkout, a schedule, a post step, a Jenkins variable in a condition, a lock) is never `ready` (`golden_tests::a_job_that_would_run_differently_is_never_ready`) | Pass, 65 samples |
| Client against the fake: only `GET`, the token only as Basic credentials, a refusal does not echo anything and is not retried, plain http refused before any request, a redirect to another host never followed, caps on answer size, jobs, folder depth, requests, time, malformed and hostile listings, https with a pasted private CA and refusal without it (`client_tests`) | Pass |
| Server, over HTTP against the fake: connect, test, scan, preview, apply, apply again, reports; the preview equals what was created; a stale plan is refused; a re-scan keeps an edited draft until the job changes; a hostile job name makes no project outside the rules; the token is in no response, audit row, log line or database file; plain http is acknowledged and audited; only admins reach any route (`server::jenkins_tests`, `access_tests`) | Pass |
| Server, the stricter paths (`server::jenkins_tests`): a job with secret text is refused until agreed, then created with the text replaced by `__REDACTED_SECRET__`, and the stored draft, the job page, the reports and the command's files hold no secret from the start (the draft is made without it, and an edit that has one is refused); an unreadable job keeps what an earlier scan stored and a skipped folder deletes nothing; a scan can be cancelled and removing a connection stops it; a test is audited, plain http is tested only for a saved and acknowledged connection, and failures read as three sentences | Pass |
| The `jenkins_` tables: snake_case names, STRICT, enums checked, every foreign key indexed (`the_tables_follow_the_data_layer_rules`) | Pass |
| The command as a process: files only under `--out` (hostile names included), drafts accepted by `flowgrid lint`, exit codes 0, 10, 1 and 2, the token in no output or file, a token argument refused, plain http refused without the flag (`tests/jenkins_cli.rs`) | Pass |
| Web helpers: filters, sorting, paging, selection, plan rules, report names, 12-hour time, no native dropdown or browser dialog in the page files (`web/test/jenkins.test.mjs`) | Pass |
| The wizard in a browser against the fake, every step, the job drawer, the confirmations and all dropdowns, dark and light, at 320, 360, 768, 1280 and 1920 px, then the `ui-review` pass (touch targets, a dropdown running off the screen and a table header fixed, other findings judged false positives) | Done by hand and by the review tool; the screenshots are not kept in the repository |
| One read-only run of `flowgrid migrate jenkins` against a real Jenkins (2026-12-22, 225 jobs, credentials from an environment file, https with the system certificate roots, 100 ms between requests) | The client signed in, listed and read every one of the 225 jobs, and the plugin and node lists were readable. One pipeline job without a definition is reported `config_unreadable`. With the first version of the rules the 29 jobs with a draft were partial and the other 196 manual, none ready. Every draft passes the strict parser by construction. **The classifications were not checked by hand.** The rules were made stricter after this run (they only raise severities and add findings: nothing moved to a better class, nothing needs a draft that had none) and **the real Jenkins was not scanned again**, so "not ready" still holds for these jobs, but the split and the per-code counts of this run are not the current ones |

Not verified:

- **The stricter rules on a real Jenkins.** See the row above: the rules changed after the one real run.
- **More than one real Jenkins.** One installation was read once, from the command line. The web
  wizard was not used against it. Other Jenkins versions, other plugin configuration files and
  the permissions each endpoint needs beyond what that user could read are unchecked.
- Two fuzz targets (`jenkins_config`, `jenkins_script`) exist and compile, but **were not run**:
  this host has no nightly toolchain or `cargo-fuzz`. A deterministic mutation test over the
  samples runs in `cargo test` instead (`damaged_samples_never_panic_and_never_make_a_draft_the_parser_refuses`).
- Tests that need Docker networks cannot run on this host, so none of this change was run with
  a real runner building an imported project.
- Importing from a Jenkinsfile in a repository: the importer cannot see it.

New with this change: eleven tables, all `jenkins_`, the crate
`roxmltree` 0.21.2 (MIT OR Apache-2.0 by its manifest, one dependency, `memchr`, already in the
tree), and `zeroize` 1.9.2 as a direct dependency (already in the tree through other crates; it
wipes the Jenkins token from memory when it is dropped). Run on 2026-12-22, one Linux amd64 host, Rust 1.100.1: `cargo fmt`, `cargo clippy
--all-targets -- -D warnings` and `cargo deny check` (advisories, bans, licenses, sources) pass;
`cargo test --bin flowgrid` 101 passed, `cargo test --test jenkins_cli` 5 passed (and one ignored test that only keeps a fake Jenkins up); in `web/`,
`npm ci --ignore-scripts`, `npm run build`, `npm test` (32) and `npm audit` pass. **`tests/e2e.rs`
was not run**: it needs Docker networks, which this host cannot create. The `.sqlx/` data was
regenerated with the macros' offline-directory setting, as `sqlx-cli` is not installed here.

## Audit log and event log: what was verified

On 2026-12-23, one Linux amd64 host, Rust 1.100.1, Node 24. The old `audit` table became
`audit_entries` and `audit_changes`, and the
events are new. **Not run here:** `cargo deny check` (not installed), the Docker end-to-end tests
(no free address pool), `cargo sqlx prepare` (no sqlx-cli; the two stale query files of the old
table were deleted and no `query!` statement was changed or added: the new SQL is in
`audit/store/` and checked by the tests), a real GitHub App, Firefox and Safari, a screen reader.

| Check | Result |
|---|---|
| `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `cargo test --bin flowgrid` | 117 passed, 3 ignored: the two seeders of `tests/preview.rs`, and the 600,000-row test below, which CI runs alone because it loads the host and starved the tests that depend on the clock |
| `npm ci --ignore-scripts`, `npm run build`, `npm test` in `web/` | Pass, 31 tests |
| Before and after of users, access, project settings, pipelines, runners, one entry for each change, nothing for a save that changes nothing | Pass |
| The audit write and the change roll back together (a trigger makes each half fail) | Pass |
| A sentinel in every secret field is nowhere in the database file and its journal, any answer or export, search, or the server log | Pass |
| Both audit tables refuse `UPDATE` and `DELETE`; entries outlive the user, project and runner they name | Pass |
| Chain: ten ways of changing the log (entry, change, link, time, removed, newest removed, added, traded places) each found where it happened; a break is written once; a prune after an export verifies, one nothing declares does not | Pass |
| Every route that changes state is in `guard.rs` and writes the entry it declares | Pass |
| A member of project A cannot list, count, search, page into or fetch by id anything of B, and every id was tried | Pass |
| Audit, export, check and settings routes: admins only, cross-origin refused, the export itself an entry | Pass |
| Seeded 100,000 entries and 500,000 events: every page and filter uses an index and answers in 1 to 7 ms (the bound in the test is 100 ms), a search in 30 to 130 ms (500 ms), a full check 1.9 s and an export of 50,000 entries 1.6 s with another statement waiting 20 ms at worst | Pass, in a build without optimisation (`cargo test --bin flowgrid -- --ignored a_log_of_this_size --nocapture` prints the plans and times) |
| Registry: every definition complete, every template valid, `docs/AUDIT_ACTIONS.md` is the registry, icons drawn | Pass |
| Chromium at 320, 768, 1280 and 1920 px, both schemes: table, filters, time range, pagination, entry dialog with each kind of diff, Activity, a member's tab, banners, empty and error states | Looked at. `ui-review` found overflow at 768 px, small tap targets and sorting unreachable on cards: fixed |

After an independent review (2026-12-23) these were changed: refused writes are bounded (one entry for each person and route in ten minutes, 20 a person and 200 in all in an hour, an index for the question), a pipeline is kept as hashes and a redacted diff and never whole, entries written during a check of the chain are no break and a check and a prune cannot run together, the whole chain is checked daily, only a JSON export taken to its end counts as an archive, and a run's start and end are columns written by the statements that claim and end it.

Not provided, said plainly: the chain is not signed and not anchored outside the database (see
SECURITY.md 6.1). No route removes a project or a registration token, so there is nothing to
audit for those. The Activity page has no export. Nothing here emits `webhook.rejected` or
`integration.failed` yet: the registry and `events::on_change` are ready for the branches that
add webhooks and notifications. Run duration comes from `runs.started_at`, set when a runner
claims the run; runs from before the upgrade show their time since creation.

## The merge: what was verified

On 2026-12-23, same host. Thirteen branches, each built on its own from the same commit, were put in one tree, one
after the other, in this order: the interface, user pages, API tokens, Jobs, health, notifications, Bitbucket,
single sign-on, runner packages, Jenkins importer, log shipping, the background, the audit log. After each, the
build and the type check were run; after the last, everything below. **The Docker end-to-end tests
(`cargo test --test e2e`) were not run**, nor `tests/install/run.sh`: both need Docker networks, which this host
cannot make.

| Check | Result |
|---|---|
| `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo deny check` | Pass |
| `.sqlx/` regenerated from the merged migrations (281 files, none stale), `SQLX_OFFLINE=true cargo check --all-targets --locked` | Pass (regenerated again for the single migration: see [The schema](#the-schema-what-was-verified)) |
| `cargo test --locked --bin flowgrid` | 508 passed, 5 ignored (a real OpenSearch, the 600,000-row audit log, two that fill a directory to look at, one that serves a fake provider until it is killed) |
| `cargo test --locked --test jenkins_cli`, `--test health` | 5 passed, 1 ignored (the fake Jenkins kept up for looking at); 9 passed |
| `npm ci --ignore-scripts`, `tsc --noEmit`, `npm run build`, `npm test` | Pass, 243 tests, among them `standards.test.mjs` with no violation |
| `cargo build --release --locked` | Pass |
| The fifteen migrations of the branches on an empty database; every name is snake_case and every foreign key has an index (on the schema as merged) | Pass (tests), since replaced by the one migration of [The schema](#the-schema-what-was-verified) |
| Every route is in the role matrix, every route that changes state is in `audit/tests/guard.rs`, every route is declared for tokens | Pass (tests) |

What the merge changed, beyond putting the parts side by side:

- **One definition of `runs.started_at` and `runs.finished_at`:** nullable. The claim sets the start, giving a run
  back clears it, ending a run sets the end (`queue.rs`). Health's index is `runs_finished`.
- **Sessions** carry the columns of the user pages and the provider and sealed ID token of single sign-on; a new session's id and
  times come from column `DEFAULT`s. A session made by a provider builds its `Client` like a password sign-in does.
- **The session user** says `password`, `email` and `sso_provider`, and the session answer says the server's `version`.
- **The audit log is `audit_entries`.** Every other part still writes with `audit::record`, which the log kept; the 43 action names they
  wrote are registered, so none is guessed. Log shipping reads the log through the same columns (who, what, to what, the note and the *names*
  of the changed fields, never a before or an after value).
- **A token that names projects** sees only those in the Jobs list too (`Scope::Token`), and a read token is never offered "cancel".
- **One error shape,** `{"error":{"code","message"}}`, for every part (Jenkins, hooks, health and metrics included).
- **Times are 12-hour everywhere** (`time.ts`); the audit range picker is the shared `DateTimeInput`.
- **Paths:** the old ones (`/settings/*`, `/runners`, `/github`, `/health`, `/mgmt/tokens`, `/mgmt/integrations/sso` and
  `/mgmt/integrations/log-shipping`) redirect in `routes.ts`; the server's `/mgmt/{*page}` serves every admin page.

Not done at the time (built since: the user page's Sessions tab): an admin could not list or end another user's sessions one by one (the user page says how many are open, and
disabling the account or resetting the password ends them); the data layer was reworked afterwards: see [The schema](#the-schema-what-was-verified).

## The data layer: what was verified

On 2026-12-23, same host, Rust 1.100.1, after [The schema](#the-schema-what-was-verified). SQLite stays. Every statement of
the server (every `query!`, `query_as!`, `query_scalar!` and runtime `sqlx` query of 35 production files) was
moved into `src/server/db/`, behind **SeaORM** on the same one pooled connection, and "row-level security" is emulated by
a typed `Access` that every repository function applies itself. The HTTP API, `openapi.json`, the JSON, the audit entries
and the web UI did not change. The design and the rules: [DATABASE.md](DATABASE.md#the-data-layer),
[SECURITY.md](SECURITY.md#scoped-data-access-row-level-security-emulated), the reasons for the reversal of "no ORM":
[TECH_STACK.md](TECH_STACK.md).

| What | Result | How |
|---|---|---|
| Dependencies | `sea-orm` 2.0.4 without default features (`sqlx-sqlite`, `runtime-tokio`, `macros`, `sqlite-use-returning-for-3_35`: no `chrono`, `time`, `uuid`, `rust_decimal`, no TLS). Its `sqlx` is `^0.9`, so **one `sqlx` (0.9.1)** is in `Cargo.lock`, which grew by 27 packages (325 to 352; `sea-schema` and its derive are locked and not compiled). `sqlx` keeps `runtime-tokio`, `sqlite`, `macros`, `migrate` (`macros` only for `sqlx::migrate!`: no `query!` is left). `cargo deny check`: advisories, bans, licences and sources ok; one new duplicate warning (`heck` 0.4.1 and 0.5.0) | `cargo deny check`; `cargo tree` |
| No compile-time database | `.sqlx/` (308 files) is deleted, `SQLX_OFFLINE` is gone from the Dockerfile, `.dockerignore` and the docs; `cargo check --all-targets --locked` passes with no `.sqlx/` and no `DATABASE_URL`. The entities are plain Rust | `cargo check --all-targets --locked` |
| Entities | 52, one per table, generated from the migrated schema (`UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`), private to `db/`. Three tests: the files equal what the schema generates; the compiled entities equal the schema in column names and order, types, nullability and primary key; a changed column, type, null or key is noticed by the generator | `server::db::entity_tests` |
| Where SQL is | 267 `pub async fn` in 26 files of `src/server/db/` (13,184 lines with the tests and the matrix; that count included methods of `Db`, `Tx` and `Sql` and functions of the tests: the matrix counts 257 repository functions in 20 files, see [Review fixes](#review-fixes)). **Nothing outside `db/` names `sqlx`, `sea_orm`, a raw statement or an entity; the allow-list is empty** (`ALLOWED` and `PENDING` in `db/conventions_tests.rs` are `[]`, and a test fails on a stale entry). Test code (`#[cfg(test)]`, test files) is exempt: it seeds and inspects with plain SQL on `app.db`, which exists only in test builds. `Inner.db` is `#[cfg(test)]` | `server::db::conventions_tests` (it reads the production source, tested against a sample) |
| Who may call `Access::system()` | 11 files, each with its reason (background loops, upkeep, scans, the cached health page, the metrics scrape), listed in DATABASE.md; a test fails for a file that is not listed | `only_listed_files_make_a_system_access` |
| **Leak matrix** | Fixture: 3 projects, 5 users, 2 runners (one restricted to A), 4 tokens, rows of every project-owned table in each project. **254 repository functions** had an entry (257 after the review fixes): **49 reads** (each run as 12 accesses: 588 runs, each must return exactly the rows of the projects that access may see), **25 writes** (each tried by 12 accesses on 3 projects and on a missing one, on a fresh copy of the database: 1,200 attempts, each must change something only for an access that sees the project with at least the role), **180 open** (pre-login lookups, a caller's own rows, admin-only tables, each with a reason; the admin-only functions of the audit log, users, sessions, tokens, SSO, runners, Jenkins, forge settings, shipping and health are also tried as every non-admin access in tests of their own and must refuse). A meta-test fails for a `pub async fn` of `db/` without an entry, for an entry without a function and for an open entry without a reason | `server::db::leak_tests` (37 tests in `server::db`) |
| The matrix catches a mistake | The harness is run against functions that forget the rule (a read that lists every project, a write that checks nothing, one that checks visibility only, one that declares a lower role than it checks): all fail. Removing the `access.condition` from `projects::list` makes `every_scoped_read_returns_exactly_what_the_access_may_see` fail with "MemberA ... are [10, 11, 12], and that access may see [10]". Removing `.within` from `shipping::candidates` fails it too | the same, and by hand |
| Tests | `cargo test --locked --bin flowgrid`: **565 passed**, 0 failed, 5 ignored (529 before; 36 new in `db` and the areas); `--test jenkins_cli` 5 passed, 1 ignored; `--test health` 9 passed. The heavy ignored test (600,000 rows) passes alone. The two known timing flakes (`a_short_budget_starves_no_repository`, `metrics_tests::the_page_follows_what_happened`) did not fail. `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`: clean. Web: `tsc --noEmit`, `npm run build` pass, `npm test` 242 of 243: one test reads the README's pipeline example and the README was rewritten by another change | the commands |
| Release | `cargo build --release --locked` with `FLOWGRID_REQUIRE_UI=1`: 2 min 28 s, 20.9 MB, maximum 2.2 GB of memory. Smoke on `127.0.0.1` with a scratch data directory: `/healthz` 200, `/readyz` `{"status":"ready"}`, setup and login with curl, `GET /api/v1/projects` `[]`, a project added (`{"id":1}`), a run started (`{"id":1}`, `queued`), home, runs, audit, health stats, runners, users and me all 200, a restart on the same file, the server stopped by its pid. The static musl build of the Dockerfile was not run (no Docker here); `cargo deny` checks both musl targets and the new crates are pure Rust | by hand |
| Query latency (plain test build, in process, 50,000 runs in 200 projects, same host and load, before = the sqlx code, after = the repositories) | Jobs list, admin, no filter 8.85 to 8.47 ms; admin without counts 4.05 to 4.16; member of 5, no filter 5.05 to 5.88 (+16%, inside the noise of one run); member of 5 with `runner=1` 47.1 to 48.1; `GET /home`, admin 27.2 to 27.0; `GET /home`, member of 5 23.2 to 3.7 (the visibility predicate replaced a left join). Audit log with 600,000 entries and events: every page and filter 0.7 to 1.2 ms, each by the same index as before (the plans are asserted), the events of a member's project 0.8 ms; the search 139 ms (30 to 130 ms before, bound 500: +7% over the top of the old range, a scan done by SQLite); checking 20,000 chained entries 0.51 s. **No regression above 20%** | `runs_list_tests` (plans asserted and unchanged), `a_log_of_this_size_is_read_by_index_and_within_the_bound --ignored`; the "before" of the runs list and home was measured by the area agent on the same host with the old code, the audit "before" is the range recorded in [the audit log section](#audit-log-and-event-log-what-was-verified) |

What changed on purpose, small and visible:

- **A runner sees only the runs of the projects it serves** (`Access::Runner`), where before a claimed run kept working if an
  admin narrowed the runner's projects meanwhile: its next heartbeat now says "cancel" and its step, log and finish calls get 409.
  The run it held for a project it no longer serves ends at once as `cancelled`, "the runner no longer serves this project"
  (it used to end a lease later as `lost`, "the runner stopped responding": see [Review fixes](#review-fixes)).
- **A token with a project list sees only those projects on the home page** (before, `home` used the user's flags alone), and the
  project names in a token's list are shown only for projects its user still sees.
- **Writes check the role inside the repository**, as a second lock behind the route's gate (`within_role`): a token's role is capped
  by its scope there too. Every HTTP outcome is the same.
- **A change and its audit entry are one `Tx` on every route**; routes that wrote the audit entry on a bare connection afterwards
  (the Jenkins connection test, scan start and cancel, draft save) now write it in a short transaction of its own, so that it is atomic.
- **`audit::AuditTx`, the temporary bridge between the old and the new types, was removed** when the last caller moved: `audit::change`
  and `audit::record` take `&db::Tx` or `&db::Db`.

Known limits of the layer: the visibility rule is in the repositories and proven by the matrix, not enforced by the database
(SQLite has no row-level security); SQL written as text (`Sql`) is no longer checked by the compiler, its tests are the check (a typo
in a rarely run statement shows at run time, which the matrix, the plan tests and the area tests are there to catch); the 180 "open"
functions are claims of the author and a reviewer reads them (the reason is in the entry, and the ones that refuse non-admins
are tested).

## The schema: what was verified

On 2026-12-23, same host, Rust 1.100.1, Node 24, after [The merge](#the-merge-what-was-verified). The project is
deployed nowhere else, so the fifteen migrations of the branches were replaced by **one**, `migrations/0001_init.sql`
(52 tables, 366 columns, 54 foreign keys, 52 indexes, 11 triggers, one view at the time; 53 tables, 371 columns, 55 foreign-key columns in 51 constraints, 54 indexes, 11 triggers and one view after the WhatsApp ledger and the review fixes), with no upgrade steps. The database of the
trial server on port 8086 is on the old schema and was not touched. The rules, every table with its `ON DELETE` policy and
an ER diagram are in [DATABASE.md](DATABASE.md).

What changed in the design:

- **Names and types:** every table `STRICT`; every foreign key `<singular table>_id` with an index and an explicit `ON DELETE`;
  every time `<what>_at` as `INTEGER` seconds (`last_seen_at`, `lease_expires_at`, `available_at`, `last_occurred_at`,
  `next_attempt_at`, `last_delivery_at`, `occurred_at`); `protocol_version`, `step_index`, `github_installation_id`,
  `github_app_id`; the keys of the Jenkins tables are `id`. Every state, kind, role, outcome and flag has a `CHECK`.
- **Lists are tables:** runner and project labels (`runner_labels`, `project_labels`), an SSO provider's scopes and email domains,
  a mail channel's recipients (`notify_channel_recipients`, which replaced the JSON `config` of a channel), the scopes Bitbucket
  reported for the clone token. The API and the audit log still show the comma-separated text, made in the query.
- **A project's source left `projects`:** `source_kind` (`url`, `github`, `bitbucket`) and one row in the table of that kind
  (`project_url_sources` holds the address and the pipeline text, the forge tables the repository number and `full_name`), the
  poll state in `project_polls`, the webhook in `project_hooks`. The clone address of a forge project is derived, not stored.
  Triggers make the url row and the poll row and refuse a project becoming a forge project; a composite key lets a source row
  exist only under a project of its kind.
- **Label matching is done in SQL** at the claim (no label of the project missing from the runner's), with the same meaning as
  before, and new tests for several labels, whole words, no labels, repeats and refused spellings.
- **Log shipping reads `events`:** `run_events` and its two triggers are gone; the run documents come from the `run.*` events.
  Differences, all in the shipper's tests: a `created` document says `queued` unless the run was refused at once; the end events
  are written after the commit (a crash in between loses one, where the trigger did not); events pruned by their retention
  before shipping are not counted as skipped.
- **Sessions** get their id and times from column defaults, so the backfill trigger is gone. Tests of the old migrations
  (an old audit table carried over, old steps and sessions upgraded, an existing admin kept) were deleted: there is nothing to upgrade.

| Check | Result |
|---|---|
| `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings` (`SQLX_OFFLINE=true`), `cargo deny check` | Pass (advisories, bans, licenses, sources ok) |
| `.sqlx/` regenerated against the one migration (308 files, none stale), `SQLX_OFFLINE=true cargo check --all-targets --locked` | Pass |
| `cargo test --locked --bin flowgrid` | 529 passed, 5 ignored (a real OpenSearch, the 600,000-row audit log, two that fill a directory to look at, one that serves a fake provider until it is killed) |
| `cargo test --locked --test jenkins_cli`, `--test health` | 5 passed, 1 ignored; 9 passed |
| `tsc --noEmit`, `npm run build`, `npm test` (web was not changed) | Pass, 243 tests |
| `schema_tests.rs` on the schema (11 tests): snake_case; all tables STRICT; keys named `id`, foreign keys named for their table; every foreign key indexed and with an `ON DELETE`; a `CHECK` for every state, kind, role, outcome and flag; every `_at` is `INTEGER`; no time or list spelled any other way; a row in every table (`schema_seed.sql`) with `PRAGMA foreign_key_check`, `integrity_check` and `quick_check` clean; each project has exactly the source row of its kind; what deleting a user, a project, a runner, a provider does; what the tables refuse | Pass |
| `cargo build --release --locked`, then the binary on a scratch data directory and `127.0.0.1:18097`: `/healthz` 200, `/readyz` 200 `{"status":"ready"}`, one migration recorded (`init`), `integrity_check` ok, `foreign_key_check` empty | Pass |

Not run: the Docker end-to-end tests (`tests/e2e.rs`, no address pool on this host; it holds no SQL), `tests/install/run.sh`, fuzz.
The audit code once still read and wrote `schema_version = 0` entries (the unchained ones of the old import). It does not any more:
see [Review fixes](#review-fixes).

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

## Log shipping: what was verified

On 2026-12-22, one Linux amd64 host, Rust 1.100.1. **"Fake" means `src/server/shipper/fake_os.rs`,
written from the OpenSearch documentation read the same day. It can share our misreadings.**
"Real" is a throwaway `opensearchproject/opensearch:2.19.9` container (single node, security
plugin on, the demo CA, 512 MB heap), started for the check and removed after.

| Check | Result |
|---|---|
| fmt, clippy `-D warnings`, `cargo deny check`, offline `.sqlx` build, `npm run build` and `npm test` (24 tests, one of them refusing a raw dropdown, a browser dialog, an inline style or an uppercase transform in the log shipping files) | Pass |
| 127 unit tests of the server, 77 of them for shipping: delivery, retry, restart, 429 back-off, every class of per-item and whole-request error (only a refusal of the document itself is skipped), a fixed password picked up at once, a long history and 250 idle steps, a 200 MB log with a dead cluster, index names at the edges of a day, month and year for audit rows, step logs and run events, switching rotation, template and policy create and update, test event as the writer and as the account of the step, secrets, run event pruning, the trigger and code lists of final states, role matrix, origin check | Pass, against the fake. One run of 4 had an older, time-based test (`a_short_budget_starves_no_repository`) fail on a loaded machine and pass alone |
| Every table, column, index and trigger name is `snake_case`; every foreign key of the new tables has an index | Pass |
| **Real OpenSearch 2.19.9** (`cargo test real_opensearch -- --ignored`): connection over https with a private CA and basic auth, a wrong CA, a wrong password, template create and update (the cluster's own spelling of it still compares equal), the ISM policy create and update with `if_seq_no`, the first index with the policy attached, the least-privilege account of INTEGRATIONS.md (create indices and add documents, in `<prefix>-2*`), a test event written as that account and found and removed with the credentials of the step, events dated 2019-12-31 23:59:59, 2020-01-01 and 2020-02-29 landing in the right index in **all three rotations**, and shipping everything again (reset) creating no duplicate | Pass |
| The wizard and the status page, walked through against that cluster in headless Chrome at 320, 768, 1280 and 1920 px, with the error states, and `ui-review` | Pass. 0 broken, 0 degraded, four polish items. It found three small defects, fixed: targets under 24 px, a select narrower than its text at 320 px, and the stepper. No Content Security Policy violation when served by the binary |

What the real cluster taught, and the code now does: the first `GET` of a policy before any exists
answers `404 index_not_found_exception` for `.opendistro-ism-config`, not a plain "no such
policy"; the security plugin names the missing permission in its `403` and the page shows it;
ISM attaches a policy to a new index a few seconds after it is created, from a background job;
`index` includes `indices:data/write/bulk*` for the index; a test event with `refresh=wait_for` on a
new index waits for its first refresh (up to the refresh interval).

**2026-12-24, OpenSearch 3.10.1 and 2.19.9** (same test, throwaway single-node containers): 3.10.1
refused the writer's bulk request until its role also had the cluster permission
`indices:data/write/bulk`, which the wizard and INTEGRATIONS.md now give; both versions pass with it.
The test itself had stopped running: its `audit_at` helper left the audit chain's head behind.

**Not verified:** OpenSearch before 2.19, or between 2.19.9 and 3.10.1. A cluster without the ISM or the
security plugin (the fake answers as such, the real one was not run that way). An `ApiKey`
header against OpenSearch 3.7 or later. A cluster behind a proxy, `HTTPS_PROXY` against a real
proxy (tested with a small proxy of our own, on this host's own address). Elasticsearch: the
"not OpenSearch" answer was tested against the fake only. Throughput on a real volume. Firefox
and Safari. A screen reader. The Rust end-to-end tests of `tests/e2e.rs` were not run on this
host: they need Docker networks, and its address pool is used up.

## Security audit: 2026-12-23

The `security-audit` method over the merged tree before it was committed (base `c669cd6`), on one
Linux host: scanners first, then a read of the places listed under "Not findings" in the full
report, and every candidate re-read in the code before it counted. The full report is kept outside
the repository (it is a map of what was wrong).

| | |
|---|---|
| Tools run | gitleaks 8.30.1 on the tree (repo config: 0 findings; no config: 21, every one a documented synthetic fixture) and on the 32 commits of history (0); trivy 0.77.0, vulnerabilities, secrets and misconfiguration, also with dev dependencies (0 vulnerabilities in `Cargo.lock`, `fuzz/Cargo.lock` and `web/package-lock.json`, Dockerfile 27 of 27 checks); semgrep 1.136.0 with eight rule sets (10 notes, none a flaw); cargo deny 0.22.3 and `npm audit` (0); actionlint, zizmor, shellcheck (clean). Each scanner was first shown to find a planted canary, with the in-repo suppressions off |
| Not run | trufflehog, osv-scanner (CI runs it in a container), grype, syft, checkov, hadolint, `cargo audit`. No DAST, no live probe, no fuzzing run, no Docker end-to-end tests |
| Findings | 0 Critical, 0 High, **3 Medium, 9 Low** (one Low is a documentation claim), all fixed, each with a test written first and seen to fail on the old code. 7 further points confirmed and left as they are (Info), and 7 suspected |
| Fixed | A stored log-shipping secret or SSO client secret no longer follows a new address or issuer without being typed again; Jenkins discovery has a cap on folders and a job's labels, plugins and findings are bounded; the step-log cap holds under parallel posts; a heartbeat names at most 64 runs; a runner name is one plain line; the audit diff hides quoted keys and the password of a URL; a refused request with an API token is audited with the token; a database without its `master.key` is not started with a new key; `.env`, `master.key` and `runner.json` are ignored; the audit-log "bounded" claim says what it does not bound |
| Remains, and why | ~~Behind a reverse proxy every client shares the proxy's address~~ (fixed afterwards by `--trusted-proxy`: see [Review fixes](#review-fixes)). A host name that resolves to an internal address is accepted by the Jenkins, mail and OpenSearch settings (documented in SECURITY.md; admin only). Packages are unsigned. A compromised runner can report a green run, and ~~a same-repository branch shares a cache with the others~~ (fixed afterwards: a cache is one ref's). The audit chain has no anchor outside the database. No `__Host-` cookie prefix (the HSTS header is sent now: see [Review fixes](#review-fixes)) |
| Not covered | Anything against real GitHub, Bitbucket, an identity provider, mail, Chat, a sandbox runtime or systemd; the WhatsApp channel and the GitHub hand-off page were added during the audit and read only briefly |

A clean scan is not a proof of security: see [SECURITY.md](../SECURITY.md) for what has not been checked.

## The security check: what was verified

Slice 1a of the autopilot design: the server's own run on each new commit, its findings, exceptions,
and the `flowgrid/security` status. [SECURITY.md section 16](SECURITY.md#16-the-security-check) says
what it does and does not do.

**Upgrade order: the server first, then the runners.** The runner protocol version is unchanged, so
existing build runners keep working. A runner for security checks must be this version or newer (an
older one does not know the steps, and the check fails). Then: register a runner with a token of the
*Security checks* pool, switch the check on per project, and make `flowgrid/security` a required
status on the forge.

**The database** was the init migration edited in place, for the last time (it is frozen now). Columns, tables and indexes are only added,
each new column nullable or with a default, and no rows are seeded. One thing is not a plain addition: the
index `runs_once` now has `WHERE ... AND gate = ''`, so it has to be dropped and made again, or the
check's run is refused as a duplicate of the build.

| Check | Result |
|---|---|
| A repository with a `.semgrepignore` of `*`, gitleaks and Trivy ignore files and comments, `nosemgrep`, a comment asking for a false alarm; the three pinned images with the runner's commands | Each tool still reports. The reports, taken by the server: 37 findings, 15 blocking, the planted token not in the database |
| A repository with nothing to find | All three write a valid empty report |
| After two reviews, 2026-12-24: the pinned images run without a network on small repositories | Semgrep not logged in puts the code in the snippet ("requires login" only in its own fingerprints); with `--max-target-bytes=0` a 1.1 MB file is scanned; Trivy fetches a Terraform module source, with `--offline-scan` too, and a `pom.xml` repository without it; the configuration template gives each hit its own resource or message; gitleaks skips `node_modules`, `package-lock.json` and a `.png` |
| A third review, 2026-12-24: each way found to hide a finding, before and after, through the clone, prepare and scan steps in the pinned images | After: a committed symlink no longer moves code into `.git`; a rename that cannot be made fails the step; a comment with a TAB or a form feed hides nothing from Trivy; a file over 1 MB is a finding; secrets in `node_modules`, images, lock files and `vendor/` are found. A directory named `.semgrepignore` did not change what Semgrep 1.190.0 read. With no config named, gitleaks 8.30.1 reads a `.gitleaks.json` holding TOML beside a `.gitleaks.toml`, and a `.gitleaks.yaml` beside a directory of that name; with the environment variable the check set until then it reads neither (`cmd/root.go`, and the pinned image both ways). `--config` closes it. gitleaks skips PDF, archive, program and database files by their first bytes |
| A fourth review, 2026-12-24, on the pinned images | gitleaks passed over any file with an archive extension anywhere in its name: 532 of 95,976 names, the same ones the rules of its archive library (`mholt/archives` 0.1.2) give. After: none, with the paths reported as committed; real zip, tar, gzip, bzip2, xz, Zstandard, Brotli and zlib files still report nothing; UTF-16 with a byte order mark is read. Semgrep passed over every name that is not UTF-8: now the step fails. Trivy reports nothing for a configuration file it cannot parse: documented |
| Merged with secrets, kept files, registry logins and `main`, 2026-12-24 | Unit and integration tests; each seam undone in turn fails a test (the gate not passed to the claim or to the masker, the gate ignored by the secret or the login rule, a check held back or holding a build, changed paths measured against checks). A database of `main` (5655515) and one of `feat/registries` (288c028), with a row in every table and 500 runs, upgraded with `to-schema.js`: no row or value changed, no object differing from a new database, the server starts and is ready. A check run in real containers beside the other features was **not** run: this host has no network left to give a run |
| Deleted or `ignore`-everything pipeline file, a scanner with no report, new against known, an exception, pools, a fork, a report from the wrong step or too large | Pass, in `server/gate_tests.rs`, against the fake GitHub API with scripted runner calls |
| The upgrade of a database made from the previous migration, with a row in every table | No row lost, no schema difference, foreign keys clean, the server opens it and is ready. On a made-up database, not a copy of real data. Run again with `steps.unscanned`, `runs.by_hand` and the indexes `runs_gate_sha` and `runs_gate_started`: no row or value lost, nothing missing against a new database (the server was not started on this one) |
| The server binary in a headless Chromium at 1440 and 390 px, 2026-12-24, with a stand-in for GitHub and the model, and a script in the runner's place sending the three tools' reports from the first row (for the default branch, without the token and the code findings) | Check switched on, runner token for security checks made and used. The default branch passed. A branch with a planted token and a command run from the request was red with 4 new findings, the token in no question to the model and not in the database files. One answer rated, one exception made, the run started again was red with 3. The repository had no `.flowgrid.yml` |
| The same set-up at 360, 768, 1280 and 1920 px, light and dark: the Security tab, a check's page, its three dialogs, the runner pool picker, runners and jobs, with paths, titles, rules and reasons at their longest, and the running, unfinished, nothing-found, off and load-error states | Layout faults found and fixed. One left, not of this change: at 360 px *Jobs* scrolls sideways by 23 px because of the top bar |
| A report of 10,000 findings, the most taken (`server/gate_tests.rs`, debug build) | 0.7 s. Before the query was fixed the same test took 112 s, holding the one database connection |

**Slice 1b, the model's opinion** ([SECURITY.md section 16](SECURITY.md#what-the-model-is-asked-about-findings)).
Tested against the fake model server only: a comment telling the model to call a High finding a false
alarm (it obeys; the check stays red and the finding still blocks), a planted secret (in no request
and in no table), the per-project switch, a failing endpoint, one question per finding, and a
maintainer's right or wrong. **No real model has been asked**, so nothing is known about how often its
answers are right. Set-up: in *AI assistant*, the model `gpt-6-luna` through the gateway with a key of
its own that has a monthly budget; the budget is the gateway's, Flowgrid caps only the number of
questions (10 a check, 100 a day). A person is not notified of "not sure": it is shown on the page.
The audit log's actor for a question is the server, not a kind of its own.

**Not verified:** the check on a real runner from claim to verdict (its pieces are tested apart: the
images and commands by hand, the hand-over of a report in `runner/docker.rs` without Docker, the
server with scripted calls); real GitHub or Bitbucket; a large repository's time and report size; a
runner behind a proxy fetching Trivy's database.

## Review fixes

On 2026-12-23, same host, after two independent reviews of the merged tree (a code review and a security review) and the
security audit above. Every finding was read again in the current code before it was changed, and each fix has a test. Those of the
admin token, the revoke of a missing runner and "Run now" for Bitbucket were seen to fail on the old code; those of the refused
change and its audit entry, the steps of a refused run, the narrowed runner, the Jenkins edit and the shipper checkpoint were seen
to fail with the fix taken out; the rest add something the old code does not have (a field, a route, a flag, a limit).

| Finding | What changed |
|---|---|
| A viewer or a read-only token could make the server build a 2 GiB answer from run logs (33 steps of 10 MiB, a control byte is six bytes of JSON) | The run page sends the newest 256 KiB of a step and 2 MiB for all of them, and each step says how much it left out (`skipped`); the log stream sends 64 KiB a step and 256 KiB a tick; `GET /api/v1/runs/{id}/steps/{idx}/log` sends the whole log of a step, 64 KiB at a time (a read token may use it). The UI says "Showing the newest part of this log" with a download link. Measured on the reviewer's case, in a test: 12,586,521 bytes at most (all NULs, the worst case) |
| An admin's API token passed `require_admin()` | `Access::administers()` is admin by session or the system; `require_admin()` and the admin-or-owner checks of tokens and sessions use it, and the route gate refuses a token on any `Need::Admin` route whatever `declared.rs` says (a test builds the mistake). Admin tokens are must-refuse cases in the leak matrix |
| An audit entry for a change that was refused | The change is made first and its entry written after, in the one transaction; a repository that answers "nothing changed" ends the request with 403 or 404, and the admin flag is asked again inside the transaction (`auth::still_admin`) |
| No timeout, no limit | The head of a request has 30 s, all of its body 30 s (408 on the routes that read it before they know who calls), 512 requests at once (503 `Retry-After`, `/healthz` and `/readyz` exempt), 256 log streams; `src/server/edge.rs` |
| One client behind a proxy locks out everyone | `--trusted-proxy` (`FLOWGRID_TRUSTED_PROXY`): the right-most `X-Forwarded-For` address that is not a proxy, read only from a proxy; used by the sign-in limit, the single sign-on cap, the install limit and the audit log |
| No HSTS | `Strict-Transport-Security: max-age=31536000` when the server serves TLS or `--external-url` is `https://` |
| Revoking a runner that does not exist froze the server 30 s and answered 500 (a transaction alive while the next statement waited for the one connection) | 404 at once, for revoke, pause and resume; a test with a 5 s guard. No other `begin()` site holds a `Tx` across another store call |
| Home offered "Run now" for a Bitbucket project, which answers 409 | The card carries `forge` (`github`, `bitbucket` or empty) and `can_run` follows it; the 409 says "a connected repository"; the test seeds a Bitbucket project |
| A run refused for no repository address kept `queued` steps for ever and was not counted | Its steps are not made, and it is counted as the failure it is (`queue::Made`) |
| Narrowing a runner's projects ended its runs as `lost`, "the runner stopped responding" | They end at once as `cancelled`, "the runner no longer serves this project" |
| Editing a Jenkins connection into an existing address and user answered 500 | 409, as when it is made |
| `schema_version = 0` was dead code in the audit chain | `CHECK (schema_version = 1)`; the unchained branch, `unchained()`, the API fields and their use in the UI are gone |
| `MAX(number)` and the claim's count scanned a project's or a runner's history | `runs_number` `UNIQUE (project_id, number)` and `runs_runner_state (runner_id, state)`; `runs_project` and `runs_runner_id` stay, because the lists need their order by id and a sort would come back without them |
| The run-event shipper walked the event log tail at every pass when no run was new | The checkpoint moves to the newest event when a pass finds no run event (read before the run events, so none is skipped) |
| The runner Status filter "Paused" never matched; an "Awaiting approval" chip and a `pending` option for states nothing writes; Admin > Projects > Members opened an unfiltered list | Fixed (a test for the first), removed, and the link filters by the project |
| The create form for a token was inline | It is a `Dialog`, and the token is shown in it once, as for a runner's registration token. The token lists and the Jenkins jobs table stay as they are (see below) |
| Duplicated helpers, stale claims, an incomplete fuzz loop | `is_loopback` once (`src/net.rs`), `hex` and `sha256_hex` once (`src/hash.rs`), `queue::create` and `queue::cancel` only in tests, the nightly fuzz loop runs `jenkins_config` and `jenkins_script`, and the docs say what is true |
| The tests left thousands of directories | The leak matrix removed none of its copies of the database (about 1,800 of 600 KB for a run) and `jenkins_cli` none of its directories: both clean up now, also on a failure. A run leaves the one template database of the matrix and about ten directories of tests that do not clean up |
| Copilot's review of the pull request: Jenkins drafts held secrets in plain text until an import, a draft edit could store one, a `Debug` printed sealed keys, the installer followed redirects | The draft is made without the secrets the scanner finds (and so are the findings), an edit that has one is refused (`400 possible_secret`), the types that hold a sealed secret (and every generated model with a sealed or hashed column) print `[redacted]`, the installer follows no redirect and bounds each download with `--max-time`. Each has a test that fails without the fix |

Left as it is, on purpose: the token cards and the Jenkins jobs table are not `DataTable`s (the admin token list is paged by the server and
`DataTable` filters only what it holds, which is the very flaw of the page today; the Jenkins table has a selection that spans filters
and pages, which `DataTable` does not have); admin lists and ends of another user's sessions (built since; left then because it was more than 150 lines with the routes, the
audit entries, the guard table and the leak matrix, and the page says what is true); moving `.github/gitleaks.toml` to the root (every
workflow passes `--config`, so discovery gains nothing).

Numbers, measured now: `cargo test --locked --bin flowgrid` 620 passed, 5 ignored; `--test health` 9; `--test jenkins_cli` 5 passed, 1 ignored;
`npm test` 258; 257 repository functions in 20 files in the leak matrix (49 reads, 25 writes, 183 open); the schema has 53 tables, 371
columns, 55 foreign-key columns in 51 constraints, 54 explicit indexes, 11 triggers and one view. The 600,000-row audit test passes alone
(verify of 100,000 chained entries 2.3 s).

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

## Kept files (artifacts): what was verified

On 2026-12-24, one Linux amd64 host, Docker 29.3.1.

| Check | Result |
|---|---|
| Router tests (`server::artifacts_tests`) | Store, download, headers, delete and audit; a wrong length, digest, step or runner leaves nothing; an archive with `../` or an absolute path, or one that unpacks past the limit, is refused; size, project and store limits, the oldest removed and needed ones kept; a step limit above the project's stops the start; one upload a step; a step or run that ends during its upload stores nothing; a row whose file is gone takes it again; who may download and remove; expiry, orphan files; an old runner's run says its files were not kept |
| Archive and script tests (`runner::archive`, `runner::keep`) | Hostile entries (links, devices, `..`, a second gzip member, long names, pax, data another `tar` would read as headers, data after the end, duplicates); the packing script run by the host's `sh` and GNU tar, without the right to read what a mode forbids, against links, `.git`, line breaks and names that look like options |
| A real run (real runner, server and Docker) | A step's directory, cache file and `*.md` downloaded and listed; the digest on the page equals the download's; links out of the workspace left out with a line in the log; too large fails the step; nothing matched is noted; a failed step's files are kept; long names and hard links from the image's BusyBox `tar` accepted; a file of mode 000 left out; a cache path turned into `/bin` not mounted (seen to replace the packing container's `sh` without the check); with a full store the step passes and the run says its files were not kept. `tests/e2e.rs`: `a_step_s_files_are_kept_and_downloaded`, `a_full_store_leaves_the_step_passed_and_says_so` |
| Browser, 1280 and 390 px wide | The run page's Files section and remove dialog, the pipeline view, the step editor with a refused path. No sideways scroll |

**This host cannot create Docker networks**, so for the real runs only, the runner was a temporary
build, never committed, that put step containers on Docker's default bridge. The packing container,
upload and download were the code as it is. The rest of `tests/e2e.rs` was not run.

Not tried: Podman or gVisor, an archive of hundreds of MiB, a slow link, a reverse proxy in front.
The keep container needs `alpine/git`'s `sh`, `find`, `stat`, `readlink` and `tar` (BusyBox).

## Deviations from the design documents

- Kept files were built on their own, before the rest of Phase 4. One archive per step, not one
  per run, so that a step's files have one digest and one row. The server reads through each
  archive to refuse a hostile one, though the design had it opaque: it still writes none out.

- The UI is a React application, not server-rendered pages, at the project owner's request.
- A runner's labels and capacity are fixed at `register`, not set in the service unit.
- `register` does not install the service unit. The runner packages and the install script
  (`/install/runner.sh`) do, and neither enables or starts it before a registration.
- The checkout step also runs `chmod -R a+rwX` on the workspace, and steps run with `umask 000`,
  so that images with a non-root user can write. The volume is private to the run.
- The server speaks **only the current** runner protocol (now 5): upgrade the server, then every
  runner. A version 3 runner is given no work, because it would run a step without its secrets
  and print them unmasked.
- `/github/created` changes state on a GET, because GitHub's redirect is one. A single-use
  `state` protects it. So does `/api/auth/oidc/{id}/callback`, which signs someone in: a
  single-use `state` and a cookie of the browser that started it protect it, and it is in the
  public list of the route test on purpose.
- The `/github` page alone allows `form-action https://github.com`.
- A fork pull request is shown as a `skipped` run, with no status on GitHub.
- A commit without `.flowgrid.yml` creates no run.
- A second direct dependency on the YAML parser (`granit-parser`, already used by
  `serde-saphyr`) refuses anchors, aliases and tags before deserialisation.

## Run conditions: what was verified

`when` (`branch`, `tag`, `trigger`, `paths`) and `[skip ci]`, by the test suite, against the
**fake** GitHub and Bitbucket: the parser and matcher, the warnings, the comparison base (the last
passed run of the branch; the base of a pull request into the default branch), every case where the
changed files are unknown, that a step left out is in no job, the runner's numbering of the steps
that remain, and that a commit is not reported as passed while another run of the same kind on it
has not passed.

- **Not tried** against real GitHub or Bitbucket. The compare and diffstat routes are written from
  their API descriptions.
- **Not run:** a real runner executing a job with a step left out (no free Docker network). The
  runner is unchanged: it gets a shorter list of steps.
- The Jenkins importer does not turn a Jenkins `when` into this one.

## Known weaknesses

- The AI assistant's redaction is a heuristic, and its answers can be wrong
  ([SECURITY.md](SECURITY.md#15-the-ai-assistant-and-the-mcp-server)). Its endpoint cannot be given a
  private CA: use a certificate the system trusts, or plain http. It has no time limit setting: a
  question is given 55 s.
- Step times are whole seconds, and a step's start is when the server heard of it.
- The login limit is in memory and per client address (see SECURITY.md section 6): the
  connection's, or behind `--trusted-proxy` the one the proxy forwarded. Without that flag a proxy's
  one address is one budget for every client, single sign-on included. Password hashing is limited
  to four at a time.
- The session cookie is `Secure`, so over plain HTTP login works only on `localhost`.
- `a_short_budget_starves_no_repository` was flaky at HEAD (1 failure in 8 full runs, none in 20
  alone): the rate-limit wait was counted in whole seconds and could end early. Fixed.
- Every run takes a Docker network. A host with many networks can exhaust the daemon's default
  address pool (about 31), and runs then fail with that error.
- Step containers can reach whatever the runner host can (no egress control).
- The workspace and cache volumes have no size limit. A runner keeps 32 cache volumes of a
  project and removes those unused the longest: a count, not bytes.
- Concurrent runs of one ref on one runner share its cache volumes while they write.
- A cache is one ref's, so a new branch, tag or pull request starts with an empty one.
- A repository without a `.flowgrid.yml` at a commit is silently not built.
- Force-pushing a branch back to a commit it already built creates no run.
- The master key sits beside the database unless `--master-key-file` says otherwise.
- The server's GitHub token is restricted to one repository but can set statuses there.
- **The Bitbucket clone token is long-lived and goes to a runner for every clone.** A workspace
  token with Repository read, stolen from a runner, can read every repository of the workspace
  until it is rotated. A repository token covers one repository, and Flowgrid holds one clone
  token per workspace. With the admin token accepted in its place (an audited, warned-about
  choice) a stolen one can also write and set webhooks.
- The webhook route is open to the internet, and a bad signature costs one HMAC over at most
  1 MiB. No rate limit of its own: put one on that path in the proxy. The Bitbucket polls it
  can cause are limited by a bucket of 700 requests an hour, but only polls draw from it: build
  statuses and the files of a change do not, and 3 requests per poll is an estimate (one page
  each).
- A hook's address is `--external-url` at the time it was registered. If it changes, hooks
  stop arriving and polling goes on slowly: disconnect and connect again.
- A server that crashes between asking the forge for a hook and writing down its number leaves
  one at the forge that nothing calls. Delete it in the repository's settings.
- A renamed Bitbucket repository keeps its old name in Flowgrid's list. Builds follow its UUID.
- Disconnecting turns the project into one added by URL, with its old runs. Its pipeline is empty,
  unless it was added by URL first: then it has the steps it had when it was connected.
- A rate-limit pause is for the whole forge, not per installation or workspace.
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

- Counters (finished runs and steps, the duration histogram, failed logins, polling rounds)
  are in memory and start at zero with the server. The Health page's failed logins and turned-away
  attempts are those counters, so a restart clears them too.
- `/metrics` data directory and log sizes come from a walk every five minutes, and are absent
  until the first one ends. A very large `logs/` directory makes that walk long, on its own thread.
- The Health page counts the week's runs from an index (every run of the week is read, no table
  rows) and times the 5,000 newest. A very busy installation would want an hourly rollup. Runs
  from before migration 0006 are in its charts, dated by their creation, and have no duration.
- A polling round with no repository connected counts as a clean round, so
  `poll_last_success_timestamp_seconds` advances on an installation that polls nothing.
- Readiness writes and removes a small file in the data directory, at most once a second while
  something asks.
- `flowgrid healthcheck` does not verify the certificate of a server with TLS (see
  INTEGRATIONS.md for why), and the image's `HEALTHCHECK` is wrong for a runner started from it.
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

- Name: Flowgrid. Build rather than adopt Woodpecker. Licence: Apache-2.0.
- Language: stable Rust, with mature crates. See [TECH_STACK.md](TECH_STACK.md).
- Shape: one binary for server and runner, SQLite, no in-process plugins, no Jenkinsfile runtime.
- **The server is behind a firewall.** Polling is the main path and the fallback. By default
  nothing connects in. **Exception, decided by the project owner:** a repository may have a
  signed webhook, so the server must then be reachable from the forge (optional for GitHub,
  needed in practice for Bitbucket Cloud because of its request limit). A webhook only
  makes the server fetch sooner.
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

Moved out of v0.1 to make room: OIDC login and Bitbucket fork PRs (v0.2 and v0.3). The webhook
receiver was moved out too and came back into v0.1 at the project owner's request.
Moved out of v0.1 to make room: the webhook receiver, OIDC login, and Bitbucket fork PRs. All
three are in v0.2 or v0.3. OIDC login was then built ahead of its slice, at the owner's request.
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
| How repository and workspace access tokens authenticate to git | **No** (the runner uses `x-token-auth`) |
| Which scope creating a build status needs | **No** (it concerns the admin token only) |
| That a read-only scope set can be chosen for repository, project and workspace tokens, and on which plans | **No** (project and workspace tokens: Premium, as above) |
| That `x-oauth-scopes` is sent for access tokens | **No** (without it the clone token is accepted with "could not verify the scopes") |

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
| 3 | Secrets, roles, fork trust | M2 | Roles, audit and login limit done, project secrets for steps built. Fork approval and environment secrets not started |
| 4 | Deploy to end systems | M3 | Kept files (`artifacts:`) built, 2 of its checks. Deploy not started |
| 5 | Bitbucket Cloud | M4 | Connect, polling, statuses, fork rule, budget-aware interval and webhooks built against a fake. Not tried against Bitbucket Cloud. The git `info/refs` design, measuring 10, 25 and 50 repositories, and the 429 check against the real API are open |
| 6 | v0.1 release | M4 | Not started |
## Security review log

| Date | Commit | Scope | Tools OK / broken / missing | Open High or Critical |
|---|---|---|---|---|
| 2026-12-22 | `c9cdfd8` | Phase 1 diff, with authz. Findings fixed afterwards | OK: semgrep, trivy, gitleaks, osv-scanner, cargo deny, hadolint. Not run: zizmor | 0 |
| 2026-12-22 | `64bf777` | Phase 2 diff, with authz. 1 Medium, 2 Low, all fixed in `5ae9572`, fixes not re-audited | Auditor: OK cargo deny. Broken: semgrep on the host. Missing: gitleaks and others. Run afterwards on the fixed tree as in ci.yml: semgrep 0 findings, gitleaks no leaks | 0 |
| 2026-12-23 | `c669cd6` + the merge (uncommitted) | The merged tree: gate and roles, data layer, runner protocol, tokens, webhooks, SSO, Jenkins import, shipping, notifications, secrets, audit chain, install script, web. 3 Medium and 9 Low fixed with tests, 7 Info left, 7 suspected | OK: gitleaks, trivy, semgrep, cargo deny, npm audit, actionlint, zizmor, shellcheck. Missing: trufflehog, osv-scanner, grype, syft, checkov, hadolint, cargo audit | 0 |

## How to keep this file honest

Update it in the same pull request that changes the state. A phase is "done" only when every
acceptance check in PLAN.md is ticked. Numbers go here only with the method and hardware used.
