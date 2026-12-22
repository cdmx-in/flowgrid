# Status

Last updated: 2026-12-22

## One line

**Phase 1 mostly done: a server and a native container runner that run a fixed two-step job. Three
checks need a second host or systemd and are not verified. No release.**

## What exists

| Item | State |
|---|---|
| Server | First-run setup, login and logout, projects (public `https` repo URL, one image, two shell steps, labels), Run, run page with live logs and cancel, runners page (registration token, pause, revoke), optional TLS |
| Runner | `register` and `run`, Docker (or a compatible socket), checkout and two steps in containers, labels, capacity, drain, cancel, cleanup of leftovers, HTTP proxy, private CA |
| Not built | Pipeline file, forge connection, polling (Phase 2). Secrets, roles, audit log, login rate limit (Phase 3). Shell executor, artifacts, deploy (Phase 4). `lint` and `backup` exit 1. Runners are not yet assigned to projects: any runner with the labels takes any run |
| Service units | [packaging/](../packaging): pass `systemd-analyze verify` apart from the binary not being installed. **Never started under systemd** |
| Tests | 12 unit and 7 integration tests. The integration tests run the built binary against the real Docker daemon and clone `github.com/octocat/Hello-World` |
| CI | [ci.yml](../.github/workflows/ci.yml). Passed on GitHub for Phase 0. **Not yet run there for Phase 1** |
| Performance numbers | None. Everything in [PLAN.md](PLAN.md#4-targets-not-measured) is a target |
| Security review of the product | Diff audit of Phase 1 done, see the log below. The full end-of-phase `/security-audit` is still due |
| Public repository | [cdmx-in/millgate](https://github.com/cdmx-in/millgate) |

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

- `askama` pages use a small script of our own for live logs. htmx is not vendored.
- A runner's labels and capacity are fixed at `register`, not set in the service unit.
- `register` does not install the service unit. Copy it from `packaging/`.
- The checkout step also runs `chmod -R a+rwX` on the workspace, and steps run with `umask 000`,
  so that images with a non-root user can write. The volume is private to the run.

## Known weaknesses

- No login rate limit (Phase 3). Password hashing is limited to four at a time.
- The session cookie is `Secure`, so over plain HTTP login works only on `localhost`.
- Every run takes a Docker network. A host with many networks can exhaust the daemon's default
  address pool (about 31), and runs then fail with that error.
- Step containers can reach whatever the runner host can (no egress control).
- The workspace volume has no size limit.
- A run whose claim reply is lost on the way ends as `lost`.
- The extra CA file is used for the server only, not for cloning from a forge with a private CA.
- Images are never pulled again once present, and private registries are not supported.
- One database connection, and each open run page polls every 300 ms.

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

- Name: millgate. Build rather than adopt Woodpecker. Licence: Apache-2.0.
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
2. **Size.** v0.1 doubled. The milestones are the mitigation, and M1 alone is useful.
3. Job isolation for container steps, and the runtime socket.
4. Bitbucket's API limit may make polling slow for many repositories. Unmeasured.
5. No answer yet for building container images inside unprivileged jobs.

## Phase tracker

| Phase | Name | Milestone | State |
|---|---|---|---|
| 0 | Repository and guardrails | M1 | **Done** 2026-12-22 |
| 1 | Server and native runner | M1 | In progress: 11 of 14 checks, see above |
| 2 | Pipelines as code + GitHub by polling | M1 | Not started |
| 3 | Secrets, roles, fork trust | M2 | Not started |
| 4 | Deploy to end systems | M3 | Not started |
| 5 | Bitbucket Cloud | M4 | Not started |
| 6 | v0.1 release | M4 | Not started |

## Security review log

| Date | Commit | Scope | Tools OK / broken / missing | Open High or Critical |
|---|---|---|---|---|
| 2026-12-22 | `c9cdfd8` | Phase 1 diff, with authz. Findings fixed afterwards | OK: semgrep, trivy, gitleaks, osv-scanner, cargo deny, hadolint. Not run: zizmor | 0 |

## How to keep this file honest

Update it in the same pull request that changes the state. A phase is "done" only when every
acceptance check in PLAN.md is ticked. Numbers go here only with the method and hardware used.
