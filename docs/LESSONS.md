# Lessons

Two parts. Part 1 is **prior art**: pain points other CI systems are publicly known for, and
the design decision each one drives here. **It is not our experience.** It comes from public
documentation, advisories and post-mortems, recalled while planning and not re-verified line
by line. Check a source before quoting any row. Part 2 is ours, and it is empty.

## Part 1: prior art (not our experience)

### From Jenkins

| Known pain | Our decision |
|---|---|
| Around two thousand plugins loaded into the server process. Version conflicts, risky upgrades, and most security advisories are plugin advisories | No in-process plugins. A step is a container. Integrations are built in or are webhooks |
| Builds can run on the controller. Jenkins' own guidance is to set its executors to zero | The server never runs job code and never clones a repository |
| The Jenkinsfile is a Groovy program. Sandbox escapes have been a recurring class of advisory | The pipeline file is data. No expressions, no scripting, no interpolation |
| Configuration is spread over XML files and UI clicks. Configuration-as-code arrived later as a plugin | Pipelines live in the repo, instance settings in the environment, state in one file and one directory |
| JVM memory footprint, slow start, GC tuning | One static binary. Size and start-up are targets to be measured, not claims |
| Inbound agent connections and a custom remoting protocol. The CLI had an arbitrary file read (CVE-2024-23897) | Runners connect out over HTTPS and JSON. No custom protocol. The CLI is an ordinary API client |
| Any job could often reach any credential. Masking is easy to defeat | Secrets are opt-in per step and gated by server-side rules. Masking is documented as a courtesy |
| Build output and archived HTML served from the main origin made stored XSS a recurring issue | Logs are escaped, artifacts are downloads, strict CSP |
| Upgrades are feared because of the plugin compatibility matrix | One binary, forward-only migrations, automatic backup before migrating |
| The UI needs many clicks to reach a failing log line. The Blue Ocean redesign stopped receiving features | The run page is the log. From a commit to the failing line in two clicks |
| **What Jenkins gets right:** it is a general job runner with parameters, schedules and per-job permissions | Keep that. It is the v0.2 scope and the main reason to build |

### From other CI systems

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

### From the security-review skill

| Its observation | Our decision |
|---|---|
| Every scanner has a mode where it scans nothing and exits 0 | A nightly canary must be caught, or the pipeline fails |
| A repository can hide its own findings with committed ignore files | No suppression without reason and expiry. Audits re-read each one |
| Ordinary git commands can execute configuration planted in a repository | The clone runs inside the sandbox with hooks and filters off, never on the server |
| A reassuring comment is not a control | Controls are verified by a test that fails when the control is removed |

## Part 2: our own lessons

Nothing has been built, so there is nothing here yet. Add an entry when something surprises us.

| Date | What happened | What we learned | What changed |
|---|---|---|---|
| | | | |

Rules for this section: one row per lesson, written the day it is learned, with a link to the
commit or issue. No blame. If a lesson changes a rule, update CODING_STANDARDS.md in the same
pull request.
