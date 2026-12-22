# Plan

Planning document. Nothing here is built. 

## 1. Goal

A self-hosted CI/CD server and job runner that is easier to run and nicer to use than Jenkins:
fast, small (1 or 2 containers), simple to deploy, secure by default, with integrations that do
not need a plugin system.

**Non-goals:** running Jenkinsfiles, a hosted multi-tenant service, a plugin marketplace,
high availability across regions, replacing a build system (it runs your build, it is not one).

## 2. Why build this

Honest check first: good small CI servers exist. **Woodpecker CI** is the closest (Go, server +
agent, SQLite, container steps, several forges). If the brief were only "small CI on push",
adopting it would be the zero-code answer.

The case for building:

1. **Jenkins is also a job runner.** Teams keep it for parameterised manual jobs and scheduled
   jobs with per-job permissions. Newer CI tools treat these as an afterthought. Here they are
   first-class (v0.2).
2. **Security posture is designed in**, not configured later: fork approval, opt-in secrets,
   no interpolation, no privileged mode, policy on the server and never in the repo file.
3. **One binary, all-in-one start**, with a first-run wizard and no config files.
4. **Ownership** of roadmap and release cadence.

If those four are not worth the effort, adopt Woodpecker. Decided: build.

## 3. Scope

| | In | Out |
|---|---|---|
| **MVP (v0.1)** | One binary (`server`, `runner`, `lint`, `backup`). SQLite. Web UI: projects, runs, live logs, re-run, cancel. YAML pipeline, sequential container steps, `when` filters, per-step timeout. GitHub App: push, pull request and tag triggers, commit status. Manual trigger (no parameters) and API trigger. Shallow clone, dependency cache. Runner capacity and labels. Local users + OIDC login. Four fixed roles. Secrets encrypted at rest, opt-in per step, log masking. Fork PR approval. Audit log. Global retention. Signed image, SBOM, backup and restore. | Everything below |
| **v0.2** | *Job runner:* parameterised manual jobs (typed form from `params:`), cron schedules, several named pipelines per project with a server-side rule for who may trigger each, approval before a protected pipeline starts. *Pipelines:* steps that run on failure or always, `allow_failure`, `retry`, service containers, artifacts, secret files, private registry credentials, submodules and LFS, path filter and `[skip ci]`, a published JSON Schema for editors. *Operations:* notifications (Slack, email, signed generic webhook), polling when webhooks cannot reach the server, cancel superseded runs and concurrency limits, opt-in re-queue of lost runs, pin a run and per-project retention, last-used on secrets, status badge and latest-run link, pause a project or runner, health page, `/metrics`, CLI `run --follow`, local run (`exec`) | |
| **v0.3** | Gitea/Forgejo and GitLab, OIDC tokens for jobs (cloud access without stored keys), GitHub login, parallel steps, PR builds of the merge result, automatic trust for PR authors with write permission, public read-only projects, Jenkins import for the declarative subset with Jenkins-named variable aliases, unprivileged image builds | |
| **Later, only on real demand** | Matrix builds, restart from a failed step, runner re-attach after its own restart, approval pause in the middle of a run, pipeline-to-pipeline triggers, named locks, duration estimates and trends, declarative instance config, Kubernetes executor, S3 storage, JUnit summaries, automatic TLS (ACME), Postgres | |
| **Not planned** | In-process plugin API, Groovy or Jenkinsfile runtime, any expression language, script console, replay of an edited pipeline, shell executor on the server, LDAP and SAML (use an OIDC bridge), custom roles, per-job trigger tokens in URLs, telemetry | |

v0.2 and later items get acceptance checks when they are scheduled, not now. v0.2 is too large
for one release. It ships in slices, ordered by the answer to question 7.

**Checked against Jenkins source.** [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md) lists what
Jenkins does, with a verdict per feature. That pass moved three things into v0.1:

| Moved into v0.1 | Why |
|---|---|
| Dependency cache | Jenkins keeps workspaces between builds, so its second build is warm. A fresh workspace with no cache would make millgate slower where "faster" is the first promise. Phase 3 already tested the cache's fork rule |
| Shallow clone by default | Same reason, and it is one flag |
| Global retention | Jenkins has a build discarder. Without pruning, the log directory grows until the disk is full |

The same pass found behaviour the first plan left undefined. It is now pinned down in the
phase checks below: which commit a PR builds, built-in variables, why a run is waiting, forced
kill on cancel, runner shutdown and leftovers, non-root images.

## 4. Targets (not measured)

These are goals. None has been measured. Phase 4 measures each with a script committed to the
repo and publishes the result in STATUS.md with hardware and method, whether met or not.

| Target | Goal |
|---|---|
| Image size, compressed | ≤ 30 MB |
| Server memory, idle | ≤ 50 MB RSS |
| Cold start to serving requests | ≤ 1 s |
| Webhook received to first step starting (image cached, runner idle) | ≤ 3 s p95 |
| Run list and run page response, 100k runs stored | ≤ 100 ms p95 |
| Step output to browser | ≤ 1 s p95 |
| Clean host to first green run, following the README | ≤ 5 min |

No comparison with Jenkins is claimed. If one is wanted, Phase 4 runs the same job on the same
host on both and reports the numbers.

## 5. Phases

Sizes are relative (S, M, L), not calendar estimates. A phase is done when every box is ticked.

### Phase 0: repository and guardrails (S). No product code.

- [x] Name, build-or-adopt and licence decided.
- [ ] Public repo holds these docs. `main` is protected. Private vulnerability reporting is on.
- [ ] A skeleton binary prints its version. CI runs format, lint, test, `cargo deny`, gitleaks
      over full history, and zizmor. Every GitHub Action is pinned by commit SHA.
- [ ] Canary job: a planted fake key and a pinned vulnerable crate each make their scanner fail.
      This proves the gates fire. An exit code of 0 proves nothing.
- [ ] Static image builds for amd64 and arm64. Size recorded in STATUS.md.
- [ ] `cargo deny check` is green for the dependency set in TECH_STACK.md. YAML crate confirmed.

### Phase 1: walking skeleton (M)

- [ ] `docker compose up` on a clean host, then the setup page accepts the one-time token from
      the logs and creates the admin.
- [ ] Add a public repo by URL, click Run on a fixed two-step pipeline. Both steps run in
      containers, logs stream live, status is right for a passing and a failing step.
- [ ] Kill the runner mid-run: the run becomes `lost` within the lease timeout. Start it again:
      no container, network or volume of the lost run remains.
- [ ] Restart the server mid-run: the run finishes with a complete log.
- [ ] Cancel stops a step that ignores the stop signal, by killing it after the grace period.
- [ ] With no runner online, the run page says why the run is waiting.
- [ ] A step whose image runs as a non-root user can write to the workspace.
- [ ] Integration test inspects a step container: not privileged, all capabilities dropped,
      `no-new-privileges`, no host mounts, no Docker socket.
- [ ] Route-table test: every non-public route answers 401 or 403 without a session.

### Phase 2: pipelines as code + GitHub (M)

- [ ] "Connect GitHub" finishes without editing any file.
- [ ] Push to a connected repo: a run starts, commit status goes pending, then success or failure.
      The run page shows the commit, its author and what triggered it.
- [ ] A pull request run builds the PR's head commit and reports status on that commit.
- [ ] The clone is shallow by default. `clone: { depth: 0 }` fetches full history.
- [ ] The second run of a sample project restores its dependency cache. Both durations recorded.
- [ ] Steps see the documented built-in variables (`CI`, commit, branch, PR number, run number,
      run URL). A test dumps and compares them.
- [ ] A step `timeout:` is enforced and cannot exceed the server's maximum.
- [ ] The forge API answers "rate limited": the server backs off and the run is delayed, not lost.
- [ ] Bad signature: 401, no run, audit entry. Replayed delivery: ignored. Oversized body: 413.
- [ ] Pipeline with an unknown key, an anchor or an oversized file fails with file and line.
      `millgate lint` gives the same error locally.
- [ ] Fuzz targets for the pipeline parser and webhook handler run nightly with no panic.

### Phase 3: secrets, roles, fork trust (L)

- [ ] After creating a secret, `strings` on the database file and on a backup shows no plaintext.
      No UI or API path returns a stored value.
- [ ] A step that prints a secret shows `***` live and in the stored log, in each of these forms:
      plain, base64 at any alignment, URL-encoded, and shell-quoted as `set -x` prints it.
- [ ] A step without a `secrets:` entry has none in its environment (test dumps the environment).
- [ ] A fork PR waits in `awaiting approval`. Once approved it runs with zero secrets, on a runner
      marked untrusted, with a read-only cache. All asserted by test.
- [ ] Role matrix test: viewer, operator, maintainer, admin against every route.
- [ ] OIDC login against a test IdP in CI: state, nonce and PKCE verified, unverified email not linked.
- [ ] Repeated failed logins return 429.
- [ ] `/security-audit --authz` run, no confirmed High or Critical open.

### Phase 4: v0.1 release (M)

- [ ] Two-container layout with rootless Docker documented and tested on a clean VM. gVisor
      runtime option documented.
- [ ] `backup`, then `restore` on a fresh host, reproduces projects, runs and (with the key) secrets.
- [ ] Upgrade test: an older database migrates forward automatically after a backup is taken.
      Stopping a runner with a grace period lets its current run finish. No run is lost.
- [ ] Retention test: with a short age set, old runs and their logs are pruned.
- [ ] Image is signed, has an SBOM and a provenance attestation. The documented verify command passes.
- [ ] `/security-audit --deep --authz` and `/security-audit-dast` against a disposable local
      instance: no confirmed High or Critical open. Summary in STATUS.md.
- [ ] Every target in section 4 measured and published.
- [ ] Someone who has not seen the project gets from README to a green run in 5 minutes (timed once).

## 6. Migrating from Jenkins

Realistic version: **there is no drop-in path.** Jenkinsfiles are Groovy programs that call
plugins. We will not run them.

| Jenkins | millgate | Moves how |
|---|---|---|
| Pipeline job (Jenkinsfile) | `.millgate.yml` | Rewrite. Mostly `sh` steps become `run:` lines |
| Multibranch project | Nothing to create | Every branch, PR and tag of a connected repo runs |
| Agent and label, executors | Runner and label, capacity | Reinstall the runner |
| `agent { docker }` | `image:` on each step | Rewrite |
| `withCredentials`, `credentials()` | `secrets:` on the step | Rewrite |
| `post { always, failure }` | `when: { status: … }` (v0.2) | Rewrite |
| `input` | Approval before the pipeline starts (v0.2) | Split the deploy into its own pipeline |
| `parallel` | Parallel steps (v0.3) | Sequential until then |
| `timeout`, `retry`, build discarder | `timeout:` (v0.1), `retry:` (v0.2), retention (v0.1) | Rewrite |
| `BUILD_NUMBER`, `GIT_COMMIT`, `BRANCH_NAME` | Our own names. Jenkins-named aliases as an option (v0.3) | Edit scripts, or wait for the aliases |
| `tools` | The step's image | Pick an image |
| Credentials | Secrets | Re-enter by hand. Rotate them while you are there |
| Build parameters | `params:` (v0.2) | Rewrite |
| Cron trigger | Schedule (v0.2) | Rewrite |
| Shared libraries, scripted pipelines, plugin steps | None | Replace with a script in the repo or a container step |
| Build history | None | Not migrated. Keep Jenkins read-only for as long as history matters |

Suggested path: run both side by side, move one repository at a time, start with jobs that are
plain shell. v0.3 plans a converter for **declarative** Jenkinsfiles that use only `sh`, `stage`,
`environment` and Docker agents. It will be best effort and will print what it could not convert.

The full feature-by-feature comparison is in [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md).

## 7. Open questions

Decided: the name is **millgate**, we build rather than adopt, and the licence is Apache-2.0.
The rest have defaults and do not block. Question 9 is new, from the Jenkins pass.

| # | Question | Default if no answer |
|---|---|---|
| 4 | Will it run untrusted code, such as fork PRs on public repos? | No. Team repos, fork PRs gated. If yes, stronger isolation moves into v0.1 |
| 5 | Is an OIDC identity provider available, or is GitHub login needed in v0.1? | OIDC + local users in v0.1, GitHub login in v0.3 |
| 6 | Pipeline file in YAML or TOML? | YAML, strict subset (familiar to CI users) |
| 7 | Which Jenkins features are in use today: parameters, cron, shared libraries, which plugins? | Unknown. The answer sets the order of v0.2 |
| 8 | Expected size: repos, concurrent jobs, runners? Are private registries or service containers needed on day one? | ≤ 50 repos, ≤ 20 concurrent jobs, 1 to 5 runners. Both features stay in v0.2 |
| 9 | Can GitHub reach the server to deliver webhooks, or is it behind a firewall? | Reachable. If not, polling moves from v0.2 into v0.1 |
