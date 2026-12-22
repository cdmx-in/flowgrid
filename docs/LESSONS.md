# Lessons

Two parts. Part 1 is **prior art**: pain points other CI systems are publicly known for, and
the design decision each one drives here. **It is not our experience.** Part 2 is ours, and it
is empty.

How far to trust Part 1: the Jenkins rows marked **source** were checked against Jenkins source
on 2026-12-22 (what was read is listed in [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md)). Rows
marked **recalled** come from public documentation, advisories and post-mortems as remembered
while planning. Check a source before quoting those.

## Part 1: prior art (not our experience)

### From Jenkins

Paths are relative to the upstream `jenkinsci` repositories.

| Known pain | Checked | Our decision |
|---|---|---|
| Plugins load into the server process (`jenkins/core/…/hudson/PluginManager.java`). The often-quoted count of about two thousand, and the claim that most advisories are plugin advisories, were not checked | source / recalled | No in-process plugins. A step is a container. Integrations are built in or are webhooks |
| The controller runs builds itself by default: two executors. An admin monitor says to set that to 0 because it "can be a security issue" (`jenkins/core/…/jenkins/model/Jenkins.java`, `…/jenkins/diagnostics/ControllerExecutorsAgents.java`) | source | The server never runs job code and never clones a repository |
| The Jenkinsfile is a Groovy program with a sandbox switch (`workflow-cps-plugin/…/CpsFlowDefinition.java`). That sandbox escapes are a recurring advisory class was not checked, the sandbox plugin was not read | source / recalled | The pipeline file is data. No expressions, no scripting, no interpolation |
| A warning had to be added for secrets interpolated into Groovy strings (`workflow-cps-plugin/…/view/InterpolatedSecretsAction.java`) | source | Nothing is interpolated. Values reach steps as environment variables |
| State is XML files on disk (`jenkins/core/…/hudson/XmlFile.java`). Configuration as code is a separate plugin | source | Pipelines live in the repo, instance settings in the environment, state in one file and one directory |
| Controller and agents share a two-way channel carrying serialised Java objects. Core needs a class filter and agent-to-controller rules to contain it (`jenkins/core/…/jenkins/security/ClassFilterImpl.java`, `…/security/s2m/`) | source | Runners poll over HTTPS and JSON. A runner cannot call into the server |
| The CLI expanded `@file` arguments, which allowed an arbitrary file read (CVE-2024-23897, from the advisory). In source it is now off by default (`jenkins/core/…/hudson/cli/CLICommand.java`) | source / recalled | The CLI is an ordinary API client |
| Global credentials are meant for jobs and reach every job under their store (`credentials-plugin/…/CredentialsScope.java`). Masking covers a fixed list of encodings (`credentials-binding-plugin/…/masking/`) | source | Secrets are opt-in per step and gated by server-side rules. Masking is documented as a courtesy |
| Secrets at rest use AES in CBC mode with a 128-bit key and no integrity tag. The master key sits in the home directory by default (`jenkins/core/…/jenkins/security/CryptoConfidentialKey.java`, `…/DefaultConfidentialStore.java`) | source | Authenticated encryption with the secret's scope and name bound in. The key can live outside the data directory and is left out of backups |
| Core authorisation is all-or-nothing: logged-in users can do anything. Per-project permissions need a plugin (`jenkins/core/…/hudson/security/FullControlOnceLoggedInAuthorizationStrategy.java`) | source | Per-project roles are built in |
| Docker steps drive the `docker` command on the agent with the workspace bind-mounted (`docker-workflow-plugin/…/client/DockerClient.java`), so the agent's jobs have Docker access | source | Container steps never get the container API. Only the runner does |
| User content needs its own CSP and a separate domain (`jenkins/core/…/hudson/model/DirectoryBrowserSupport.java`, `…/jenkins/security/ResourceDomainConfiguration.java`). That stored XSS was a recurring issue was not checked | source / recalled | Logs are escaped, artifacts are downloads, strict CSP |
| Usage statistics are collected unless switched off (`jenkins/core/…/jenkins/model/Jenkins.java`) | source | No telemetry, no update check |
| JVM memory footprint, slow start, GC tuning | recalled | One static binary. Size and start-up are targets to be measured, not claims |
| Upgrades are feared because of the plugin compatibility matrix | recalled | One binary, forward-only migrations, automatic backup before migrating |
| The UI needs many clicks to reach a failing log line. The Blue Ocean redesign stopped receiving features | recalled | The run page is the log. From a commit to the failing line in two clicks |

**Correction.** The first draft blamed "inbound agent connections". The source does not
support that: on new installs the TCP agent port is disabled, WebSocket is offered, and the
setup wizard turns on CSRF protection and turns off anonymous read
(`jenkins/core/…/jenkins/install/SetupWizard.java`). The real issue is the channel in the row
above.

**What Jenkins gets right, and we keep** (all from source):

| Jenkins strength | What we do |
|---|---|
| It is a general job runner: typed parameters, schedules, per-job permissions | The v0.2 scope and the main reason to build |
| Workspaces persist, so the second build is warm | Dependency cache and shallow clone in v0.1 |
| The shell step outlives controller and agent restarts, and pipelines resume | v0.1 survives server restarts and says plainly that a runner restart loses its runs |
| Masking covers shell-quoted forms and base64 at every alignment | Adopted the same list |
| Fork pull requests have explicit trust levels | Approval in v0.1, trust by write permission in v0.3 |
| A build discarder prunes old builds | Global retention in v0.1 |
| SCM polling needs no inbound access (`jenkins/core/…/hudson/triggers/SCMTrigger.java`) | Polling is the v0.1 path |
| An agent on a host runs steps there, which is how Jenkins deploys | Shell executor in v0.1: opt-in, separate job user, never untrusted runs, cleanup after each job |

### From other CI systems

Every row here is **recalled**, not checked against a source.

| Known pain | Our decision |
|---|---|
| GitHub Actions: `pull_request_target` runs fork code with base-repository secrets ("pwn requests") | That combination does not exist here. Fork PRs need approval and get no secrets |
| GitHub Actions: `${{ }}` values pasted into shell scripts allow script injection | No interpolation. Values arrive as environment variables only |
| Mutable action tags were repointed to malicious code (tj-actions/changed-files, CVE-2025-30066). The security skill's references record a similar 2026 incident affecting a scanner's own action | Pin by SHA and digest in our pipeline. Encourage, and allow instances to require, image digests |
| Travis CI exposed secrets to fork pull-request builds in 2021 (CVE-2021-41077) | Fork gating is enforced on the server and covered by a test that fails if it regresses |
| The CircleCI incident of January 2023 had customers rotating every stored secret. The Codecov uploader was tampered with in 2021 and read CI environment variables | Store as few long-lived secrets as possible. v0.3 adds short-lived OIDC tokens. Audit log from v0.1 |
| Runners commonly given the Docker socket or privileged mode so jobs can build images | Neither is offered to steps. The cost is stated in SECURITY.md, and image builds are an open item |
| YAML surprises: values silently changing type, anchors, deep nesting | Strict subset, schema-checked, errors with line numbers, a local `lint` command |
| "It only fails in CI" because the pipeline cannot run locally | The runner is the same binary. A local `exec` command is planned for v0.2 |
| Drone changed its licence and the community forked the last permissive version as Woodpecker | Apache-2.0 from the first commit, and keep it |
| Poisoned caches: an untrusted run writes a cache a trusted run later reads | Untrusted runs get the cache read-only |
| GitLab Runner's shell executor runs jobs as a plain user on the host, with whatever that user can reach, and leftovers from one job can affect the next | Ours is opt-in, uses a dedicated job user, never takes untrusted runs, runs one job at a time and cleans up processes, home and workspace after each |
| Deploy tools that push to targets need inbound access and stored credentials for every host | The target's runner pulls. The server holds no host credentials and connects to nothing |

### From the security-review skill

| Its observation | Our decision |
|---|---|
| Every scanner has a mode where it scans nothing and exits 0 | A nightly canary must be caught, or the pipeline fails |
| A repository can hide its own findings with committed ignore files | No suppression without reason and expiry. Audits re-read each one |
| Ordinary git commands can execute configuration planted in a repository | The clone runs inside the sandbox with hooks and filters off, never on the server |
| A reassuring comment is not a control | Controls are verified by a test that fails when the control is removed |

## Part 2: our own lessons

Add an entry when something surprises us.

| Date | What happened | What we learned | What changed |
|---|---|---|---|
| 2026-12-22 | A round of polling restarted at the first repository after every rate-limit pause, so under a tight limit the later ones were never polled. No test had a limit that ran out mid-round | Test limits that run out part way, not only "everything is refused" | A cut-off repository goes first next time, unless it already did (`a_short_budget_starves_no_repository`, `a_busy_repository_does_not_starve_the_next`; the security review found the first fix partial) |
| 2026-12-22 | kaniko fails on `chown` in our step containers for almost any base image: dropping all capabilities includes `CAP_CHOWN` | Try a tool under our exact container settings before planning around it | [Image build notes](SECURITY.md#building-images-in-a-step) |

Rules for this section: one row per lesson, written the day it is learned, with a link to the
commit or issue. No blame. If a lesson changes a rule, update CODING_STANDARDS.md in the same
pull request.
