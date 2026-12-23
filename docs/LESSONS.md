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
| 2026-12-22 | The admin Users page was rejected twice: first an inline form above a list of cards (the person wanted a table with filters and an Add user dialog), then a table whose dropdowns were the browser's own, with plain text where buttons belong | Browser-default controls look unfinished, and a page built from parts by hand drifts from the next page. Every dropdown is `Select`, every modal is `Dialog` or `Drawer`, every list of records is `DataTable`, and nothing asks with `window.confirm` | `web/src/select.tsx`, `dialog.tsx`, `datatable.tsx`; `web/test/standards.test.mjs` fails `npm test` on a native `<select>`, a `confirm()`, an inline `style=`, upper case or letter-spacing, a hard-coded radius or shadow, and a button in a form without a `type` |
| 2026-12-22 | The pages had spacing of their own on every screen: a button flush against its text in an empty state, two identical primary buttons side by side, a badge alone on a row | Spacing decided page by page drifts. It comes from one scale of tokens, and the shared components (`Empty`, `Dialog`, `DataTable`, the sidebar) carry it | `--space-*` and the layout gaps in `style.css`; `standards.test.mjs` fails on a margin, padding or gap that is not a token, and on a primary button in an empty state |
| 2026-12-22 | kaniko fails on `chown` in our step containers for almost any base image: dropping all capabilities includes `CAP_CHOWN` | Try a tool under our exact container settings before planning around it | [Image build notes](SECURITY.md#building-images-in-a-step) |
| 2026-12-22 | While reading Google's formatting guide for the Chat message: in a Chat text, `<users/all>` mentions the whole space and `<https://x\|y>` makes a link, so a project or branch name from a repository could do both in a notification | Anything from a repository that reaches a chat or a mail is markup until proven otherwise, and each target has its own markup | Text is cleaned and has its angle brackets replaced before it reaches Chat; HTML is escaped; both have a hostile-name test and a golden file |
| 2026-12-22 | `lettre`'s message builder pulled in a crate under the 0BSD licence, which `deny.toml` does not allow | Look at what a feature switches on before enabling it, and prefer another crate to a looser policy | `lettre` only for the transport, `mail-builder` for the message ([TECH_STACK.md](TECH_STACK.md)) |
| 2026-12-22 | Writing the Jenkins importer: a converter that leaves out a Jenkins `when` or `post` does not fail, it changes behaviour. A deploy stage under `when { branch 'main' }` would run on every build, and a cleanup in `post { always }` would never run. Likewise a generated YAML block scalar can differ from its input in ways no one reads (leading spaces, carriage returns, a line that looks like a key) | A conversion must refuse or flag what it drops, and anything generated for a strict parser needs a read-back check, not a review | `when_condition` and `post_actions` are blockers and the class cannot be better than partial. `draft::render` reads every draft back through the real parser and compares it with its input (`any_script_survives_the_round_trip`, sample `declarative_everything`) |
| 2026-12-22 | The first version of the Jenkins importer called jobs `ready` that ran differently once imported: a poll trigger that would never fire, a schedule dropped, a branch other than the default, a `post` step that deployed, a script that read `BUILD_NUMBER`. Anything the classifier did not recognise defaulted to `info`, which reads as "nothing to do" | A classifier that defaults the unknown to the lowest severity gives false confidence. Unknown must default to `warn` or `blocker`, and the harmless must be an explicit allowlist that someone can read | Unknown job properties, options, publishers and steps are `warn` or `blocker`, a short list of harmless ones stays silent, and `a_job_that_would_run_differently_is_never_ready` keeps a set of such jobs out of `ready`. The one real run was made with the first rules and was not repeated: see [STATUS.md](STATUS.md#jenkins-importer-what-was-verified) |

| 2026-12-22 | Log shipping was written from the OpenSearch documentation and a fake of it. Against a real 2.19.9 container: the first read of an ISM policy is a `404 index_not_found_exception` for a config index, not a missing policy; the policy attaches to a new index a few seconds late; `dynamic: false` is returned as a boolean and `composed_of: []` is added, so a template cannot be compared as it was sent; the permission that bulk needs is in `index`, not in a `bulk` group | A fake shares the author's misreadings: run the one real call of each kind before trusting a comparison or a status code | The comparison normalises both sides, the 404 case is handled, the role is the one that was tried, and `real_opensearch` stays as an ignored test |
| 2026-12-22 | A deterministic `_id` only protects within one index. Taking the index name from the time of sending would put a retry after midnight in another index, and make a duplicate | A guard that is scoped (here, per index) has to be given the same scope on every try | The index comes from the event's own UTC time; tests retry and restart across a day, month and year edge in all three rotations |

| 2026-12-22 | The first shipper skipped any `400` on an item as a mapping conflict. The review found that a shard limit, a closed index, a bad index name or a foreign strict template are `400`s too, and the same for every document: it would have thrown the logs away, one batch after another | "Permanent" has to be decided by the error type, from a list of what is the document's fault, not by the status class | Only `mapper_parsing_exception` and `document_parsing_exception` are skipped. Every other class is retried and shown, and `only_a_refusal_of_the_document_itself_is_skipped` tries fifteen of them |
| 2026-12-23 | Moving the data layer to SeaORM: four token tests hung for ever in a full run and passed alone. A thread-local `tracing` subscriber at TRACE (made to look for secrets in the log) on top of the process-wide one made the first use of a `Tx` after `begin()` never return; at DEBUG, or with the process-wide subscriber installed first, it does not | Log capture in tests is one process-wide subscriber (`captured_logs()`) and a scoped one never goes below DEBUG; when a test hangs only in the full run, look at what the suite shares (subscribers, clocks, the one connection) before the code | [The data layer](STATUS.md#the-data-layer-what-was-verified) |
| 2026-12-23 | The new schema's `CHECK` on `steps.state` did not list `lost`. A run whose runner went silent, or was revoked, ends `lost` and ends its running step `lost` with it, so the update failed: the run stayed `running` for ever and the reaper logged an error every second. Every one of 620 unit tests passed; only the end-to-end tests in CI, which this host cannot run (they need Docker networks), failed | A `CHECK` is a new way for old code to fail. Every value the code can write to a constrained column needs a test that writes it in the state that makes the write interesting (here: a running step), and an end-to-end failure is a real failure, not a CI quirk. Do not call work done before CI has run the tests this host cannot | `steps.state` lists `lost`; a unit test ends a run with a running step through the reaper (it failed on the old schema) |
| 2026-12-23 | A stylesheet of one wizard (`shipping.css`) restyled `label.check`, `fieldset` and `legend` for every page. Checkboxes in the notification dialog, users, tokens and runners forms were 24 px, top-aligned and a few pixels off their text, and nobody could say which page had caused it | Page CSS is global when bundled. A rule that starts with a bare element or a shared class belongs in `style.css`; a page file starts every rule with its own class | The rules are scoped to `.wiz`; the base fieldset rule is in `style.css`; the rule is in CODING_STANDARDS ("Web UI") |
| 2026-12-23 | A metrics test made a file read-only, then wrote it again in the next round. As root, on the build host, that works; as the normal user of GitHub's runners, it fails with "permission denied", and the same test passed here for hours | Tests run as root here and as a normal user in CI. A test that depends on a permission check must not depend on root's exemption either way | The test removes the file before it writes it. CI is the first run as a normal user: read its failures before assuming a fix works |
| 2026-12-23 | `revoke` kept its transaction open while it asked the store for the runner's runs. The store has one pooled connection, so a revoke of a runner id that does not exist waited 30 seconds for the connection its own transaction held, and every other request waited with it | With one connection, a transaction alive across any other store call is a deadlock until the acquire timeout. A scan of every `begin()` found this one place | Not-found is answered before the transaction ends with the request; a regression test has a short budget so that it fails fast |
| 2026-12-23 | The Jenkins importer's drafts contained the secrets it had itself flagged as a blocker, and the limitation was written down as "known". Copilot's review of the pull request rated it high | A limitation we document is still a finding, and writing it down does not make it acceptable. An automatic reviewer on every pull request found in minutes what our own two reviews had left as a note | Drafts are redacted when they are generated, and a draft with a secret is refused on save. The Copilot review workflow stays on |
| 2026-12-23 | Parallel agents left four hung `cargo test` runs (three to eight hours old, holding 1.3 to 2.7 GB each) and seven extra build directories of 8 GB each | A parallel worker gets a scratch directory and a time limit, and the coordinator checks for strays before the disk fills | Strays were stopped and the directories removed; long test runs are started with `timeout` |

Rules for this section: one row per lesson, written the day it is learned, with a link to the
commit or issue. No blame. If a lesson changes a rule, update CODING_STANDARDS.md in the same
pull request.
