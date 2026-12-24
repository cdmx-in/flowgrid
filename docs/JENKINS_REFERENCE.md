# Jenkins reference

A feature inventory taken from Jenkins source, with a verdict for each feature. Its purpose is
to stop Flowgrid from missing something Jenkins users rely on, and to make every "no" a
decision instead of an accident.

Nothing was built or run, and no code was copied. Flowgrid still does not exist: every verdict
is a plan.

## What was read, and what was not

**Read (2026-12-22):** shallow clones of Jenkins core and 12 plugins, at their latest commit.

| Upstream repository (`jenkinsci/…`) | Commit | Dated |
|---|---|---|
| `jenkins` (core) | `5254f3c` | 2026-12-21 |
| `workflow-cps-plugin` (Pipeline engine) | `ea33348` | 2026-12-19 |
| `workflow-job-plugin` | `e973eb3` | 2026-11-08 |
| `workflow-durable-task-step-plugin` (`sh`, `node`) | `9779541` | 2026-11-04 |
| `workflow-multibranch-plugin` | `c78701c` | 2026-11-02 |
| `pipeline-model-definition-plugin` (Declarative) | `df475b6` | 2026-12-14 |
| `docker-workflow-plugin` | `9a769b0` | 2026-12-21 |
| `git-plugin` | `9251ae3` | 2026-12-14 |
| `github-branch-source-plugin` | `8b98bd4` | 2026-12-01 |
| `credentials-plugin` | `40935bb` | 2026-12-19 |
| `credentials-binding-plugin` | `eea343b` | 2026-11-02 |
| `matrix-auth-plugin` | `b5a504f` | 2026-12-21 |
| `configuration-as-code-plugin` | `65ac57d` | 2026-12-17 |

**How:** directory listings, class documentation, field declarations, endpoint names and
targeted searches. Not whole files, not tests, not UI templates.

**Not read.** The plugin ecosystem is far larger than these clones. In particular, none of
these was read, and anything said about them below is marked "not read":
`workflow-basic-steps` (`timeout`, `retry`, `stash`), `workflow-api`, `workflow-scm-step`
(`checkout`), `pipeline-input-step`, `pipeline-build-step`, `pipeline-stage-step`,
`script-security` (the Groovy sandbox), `branch-api`, `scm-api`, `cloudbees-folder`, shared
libraries, `plain-credentials` and `ssh-credentials`, `junit`, `mailer` and `email-ext`,
`lockable-resources`, `timestamper`, `ssh-agents`, `bitbucket-branch-source`, `copyartifact`, the Kubernetes and Docker cloud plugins,
`role-strategy`, the LDAP, SAML, OIDC and GitHub login plugins, `job-dsl`, Blue Ocean, and the
pipeline graph and REST API plugins.

## How to read the tables

**Source** is a path in the upstream repository, shortened with these prefixes:

| Prefix | Stands for |
|---|---|
| `core:` | `jenkins/core/src/main/java/` |
| `cps:` | `workflow-cps-plugin/plugin/src/main/java/org/jenkinsci/plugins/workflow/cps/` |
| `job:` | `workflow-job-plugin/src/main/java/org/jenkinsci/plugins/workflow/job/` |
| `durable:` | `workflow-durable-task-step-plugin/src/main/java/org/jenkinsci/plugins/workflow/` |
| `mb:` | `workflow-multibranch-plugin/src/main/java/org/jenkinsci/plugins/workflow/multibranch/` |
| `decl:` | `pipeline-model-definition-plugin/pipeline-model-definition/src/main/java/org/jenkinsci/plugins/pipeline/modeldefinition/` |
| `ast:` | `pipeline-model-definition-plugin/pipeline-model-api/src/main/java/org/jenkinsci/plugins/pipeline/modeldefinition/ast/` |
| `docker:` | `docker-workflow-plugin/src/main/java/org/jenkinsci/plugins/docker/workflow/` |
| `git:` | `git-plugin/src/main/java/` |
| `ghbs:` | `github-branch-source-plugin/src/main/java/org/jenkinsci/plugins/github_branch_source/` |
| `creds:` | `credentials-plugin/src/main/java/com/cloudbees/plugins/credentials/` |
| `bind:` | `credentials-binding-plugin/src/main/java/org/jenkinsci/plugins/credentialsbinding/` |
| `mauth:` | `matrix-auth-plugin/src/main/java/` |
| `casc:` | `configuration-as-code-plugin/plugin/src/main/java/io/jenkins/plugins/casc/` |

**Verdict:** `v0.1`, `v0.2`, `v0.3`, `Later` (only on real demand), or `No`
(deliberately not, with the reason).

## 1. Job types and organisation

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Freestyle project: ordered shell steps, wrappers, publishers | `core: hudson/model/FreeStyleProject.java`, `hudson/tasks/Shell.java` | v0.1 | A pipeline file with `run:` steps covers it |
| Pipeline job, script typed into the job or loaded from SCM | `job: WorkflowJob.java`, `cps: CpsFlowDefinition.java`, `CpsScmFlowDefinition.java` | v0.1, from the repo only | No pipeline text stored in the UI. Config lives with the code |
| Multibranch project: a job per branch and PR that has a Jenkinsfile | `mb: WorkflowMultiBranchProject.java`, `WorkflowBranchProjectFactory.java` | v0.1, implicit | Every branch, PR and tag of a connected repo runs. No per-branch job objects to manage |
| Organisation folder: scan an org for repos | `ghbs: GitHubSCMNavigator.java` | v0.3 | v0.1 picks repos from the GitHub App installation |
| Several jobs built from one repository | inherent, jobs are independent of repos | v0.2 | Multiple named pipelines per project. This is what makes the job-runner use case work |
| Matrix (multi-configuration) and Maven job types | not read (plugins). Core keeps `core: hudson/tasks/Maven.java` | Later / No | Matrix later. Maven job type: use an image |
| Views, My Views, list columns (status, weather, last success, last failure, duration) | `core: hudson/model/ListView.java`, `MyView.java`, `hudson/views/` | v0.1 flat list with filter | Grouping: Later. Custom views: No |
| Folders | not read (`cloudbees-folder`) | No | Projects mirror repositories |
| Disable a job, copy a job | `core: hudson/model/AbstractItem.java`, `hudson/cli/CopyJobCommand.java` | v0.2 pause / No | Copy is a file copy in the repo |
| Trigger other jobs, upstream and downstream links | `core: hudson/tasks/BuildTrigger.java`, `jenkins/triggers/ReverseBuildTrigger.java` | Later | Until then a step can call the API |

## 2. Declarative Pipeline directives

| Directive | Source | Verdict | Note |
|---|---|---|---|
| `pipeline`, `stages`, `stage`, `steps` | `ast: ModelASTPipelineDef.java`, `ModelASTStage.java` | v0.1 | One flat list of named steps. No nested stages |
| `agent` any, none, label | `decl: agent/impl/` | v0.1 | Runner labels, plain match |
| `agent` docker or dockerfile (image, args, registry, `reuseNode`, `alwaysPull`) | `docker: declarative/DockerPipeline.java`, `DockerPipelineFromDockerfile.java` | v0.1 image / v0.3 Dockerfile | Every step is a container. Free-form `args`: No, it is how privileged flags get in |
| `environment`, with the `credentials()` helper | `ast: ModelASTEnvironment.java`, `pipeline-model-definition-plugin/pipeline-model-extensions/.../model/CredentialsBindingHandler.java` | v0.1 | `env:` and `secrets:` per step |
| `options`: skip default checkout, checkout to subdirectory, quiet period, fail-fast parallels, skip stages after unstable, disable restart from stage, preserve stashes | `decl: options/impl/`, `decl: properties/PreserveStashesJobProperty.java` | mixed | Skipping the clone: Later. The rest do not apply |
| Job properties: no concurrent builds (optionally abort the previous), disable resume, durability hint, build discarder | `job: properties/`, `core: jenkins/model/BuildDiscarderProperty.java` | v0.2 / v0.1 | Concurrency v0.2. Retention v0.1 (global) |
| `parameters` | `ast: ModelASTBuildParameters.java` | v0.2 | Section 5 |
| `triggers`: `cron`, `pollSCM`, `upstream` | `ast: ModelASTTriggers.java`, `job: properties/PipelineTriggersJobProperty.java` | v0.1 polling / v0.2 cron | Polling is built in and always on. Schedules are read from the default branch only |
| `tools` (auto-installed JDK, Maven and so on) | `ast: ModelASTTools.java`, `core: hudson/tools/ToolInstallation.java` | No | The image is the toolchain |
| `libraries` (shared Groovy libraries) | `ast: ModelASTLibraries.java` | No | No scripting. Share a script or an image |
| `when`: branch, tag, building tag, change request, changeset, changelog, environment, equals, triggered by, restarted run, all/any/not | `decl: when/impl/` | v0.1 subset | `when`: branch, tag, trigger, paths. The importer does not convert `when` yet |
| `when { expression }` and `script` blocks | `decl: when/impl/ExpressionConditional.java` | No | No expression language, by design |
| `post`: always, success, failure, unstable, unsuccessful, changed, fixed, regression, aborted, cleanup, not built | `decl` module, `src/main/groovy/.../model/conditions/` | v0.2 | `when: { status: failure }` or `always`. **Missing from the first plan** |
| `parallel` stages and `failFast` | `cps: steps/ParallelStep.java`, `ast: ModelASTParallel.java` | v0.3 | Moved up from "later". Same runner, shared workspace |
| `matrix` with axes and excludes | `ast: ModelASTMatrix.java` | Later | |
| `input`: message, button text, allowed submitters, parameters | `ast: ModelASTStageInput.java` | v0.1 for deploys | Approval on an environment, before the deploy starts, holding no runner. Approval for pipelines that do not deploy, and a pause inside a build: Later |
| Restart from a stage | `decl: actions/RestartDeclarativePipelineAction.java` | Later | Needs a preserved workspace |
| Linter, as CLI command and as a step | `decl: cli/DeclarativeLinterCommand.java` | v0.1 | `flowgrid lint` |
| Directive and snippet generators | `decl: generator/`, `cps: Snippetizer.java` | v0.2 | A published JSON Schema gives editor completion |

## 3. Steps

Defined in the clones:

| Step | Source | Verdict | Note |
|---|---|---|---|
| `sh`, `bat`, `powershell`, `pwsh` (return stdout or status, label) | `durable: steps/durable_task/` | v0.1 `run:` | In a container, or on the host with the shell executor. Linux only in v0.1 (PLAN question 10). Capturing output into a variable: No, there are no variables |
| `node`, `ws`, `dir` | `durable: support/steps/` | v0.1 | Labels pick the runner. One workspace per run. For `dir`, use `cd` in the script |
| `git`, `checkout` (not read) | `git: jenkins/plugins/git/GitStep.java` | v0.1 | The clone is automatic and fixed |
| `withCredentials` | `bind: impl/BindingStep.java` | v0.1 | `secrets:` on the step |
| `parallel`, `load` | `cps: steps/` | v0.3 / No | |
| `properties`, `readTrusted`, `resolveScm` | `mb:` | No | Policy is on the server, section 10 |
| `docker.image().inside`, `withRun`, `build`, `push`, `withRegistry` | `docker: WithContainerStep.java`, `docker-workflow-plugin/src/main/resources/.../Docker.groovy` | v0.1 / v0.2 / v0.3 | Step image v0.1. Sidecar services and registry login v0.2. Build and push v0.3 |
| `archiveArtifacts`, `fingerprint` | `core: hudson/tasks/ArtifactArchiver.java`, `Fingerprinter.java` | v0.1 | `artifacts:` with a SHA-256. Section 11 |

Not read, listed because users will ask: `timeout` (v0.1, per step), `retry` (v0.2), `stash`
and `unstash` (`artifacts:` carries files from the build to the deploy host), `input` (v0.1 for
deploys), `build` (Later), `lock` and
`milestone` (Later), `junit` (Later), `catchError` and `unstable` (v0.2 as `allow_failure`),
`withEnv` (v0.1 `env:`), mail and chat steps (v0.2 notifications), `timestamps` (v0.1, always on).

## 4. Triggers

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Push and pull-request events from GitHub | `ghbs: PushGHEventSubscriber.java`, `PullRequestGHEventSubscriber.java` | v0.1 by polling | The same events are found by polling. Receiving them as webhooks: v0.2 |
| Push notification endpoint, token required | `git: hudson/plugins/git/GitStatus.java` | v0.2 | Signed webhooks, optional, for installs the forge can reach |
| SCM polling | `core: hudson/triggers/SCMTrigger.java` | v0.1 | **The main path.** The server is behind a firewall, so it asks the forge. The first plan had this in v0.2 |
| Timer: cron syntax, `H` hash spreading, `@daily` aliases, `TZ=` line | `core: hudson/triggers/TimerTrigger.java`, `hudson/scheduler/CronTab.java`, `CronTabList.java`, `Hash.java` | v0.2 | Standard cron and a timezone. `H`: No, at this size spreading is not needed |
| "Build Now" and remote trigger | `core: jenkins/model/ParameterizedJobMixIn.java` | v0.1 | The API returns the run ID directly, with no queue item to chase |
| Per-job trigger token in the URL | `core: hudson/model/BuildAuthorizationToken.java` | No | Scoped API tokens instead |
| Cause recorded: user, timer, SCM, upstream, remote | `core: hudson/model/Cause.java` | v0.1 | Shown on the run and written to the audit log |
| Quiet period (default 5 s) and folding of duplicate queue items | `core: hudson/model/Queue.java`, `jenkins/model/Jenkins.java` | v0.2 | As "cancel superseded runs on the same branch". No quiet period |
| Skip by commit message, path or author | `git: hudson/plugins/git/extensions/impl/MessageExclusion.java`, `PathRestriction.java`, `UserExclusion.java` | v0.1 | `[skip ci]` and `when: { paths: … }` |
| Tags | `ghbs: TagDiscoveryTrait.java`, `decl: when/impl/BuildingTagConditional.java` | v0.1 | `when: { tag: "v*" }`, or `when: { trigger: tag }` |

## 5. Parameters

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| String, text (multi-line), boolean, choice | `core: hudson/model/StringParameterDefinition.java` and siblings | v0.2 | Typed, validated on the server, passed as environment variables only |
| Password | `core: hudson/model/PasswordParameterDefinition.java` | v0.2 | Masked, and kept out of the audit log |
| File upload, run selector, credentials selector | `core: hudson/model/FileParameterDefinition.java`, `RunParameterDefinition.java`, `creds: CredentialsParameterDefinition.java` | No | |
| Defaults used when the trigger is automatic | `core: hudson/model/ParametersDefinitionProperty.java` | v0.2 | |
| `buildWithParameters` over HTTP | `core: jenkins/model/ParameterizedJobMixIn.java` | v0.2 | Same API as the form |

## 6. Agents and executors

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Executors on the controller itself (default 2), with an admin warning to set them to 0 | `core: jenkins/model/Jenkins.java`, `jenkins/diagnostics/ControllerExecutorsAgents.java` | No | The server never runs job code. Our all-in-one mode is the same risk and carries the same warning |
| Agents that connect in over a TCP port (off by default on new installs) or WebSocket | `core: hudson/TcpSlaveAgentListener.java`, `jenkins/agents/WebSocketAgents.java`, `jenkins/install/SetupWizard.java` | v0.1 | A natively installed runner service that calls the server over HTTPS |
| Remoting channel carrying serialised objects both ways, with an agent-to-controller filter | `core: jenkins/security/s2m/`, `jenkins/security/ClassFilterImpl.java` | No | JSON over HTTPS. The runner cannot call into the server |
| An agent runs build steps directly on its host, as the agent's user | `core: hudson/model/Slave.java`, `durable: steps/durable_task/ShellStep.java` | v0.1, opt-in | The shell executor. With guardrails Jenkins does not have: a separate job user, never untrusted runs, one job at a time, cleanup after each |
| Executors per node | `core: hudson/model/Executor.java` | v0.1 | Runner capacity: how many runs at once |
| Labels, label expressions (`a && !b`), exclusive mode | `core: hudson/model/Label.java`, `hudson/model/labels/`, `hudson/model/Node.java` | v0.1 labels | All listed labels must match. Expressions: No. Which runners a project may use is set on the server |
| Clouds, provisioning, retention strategies | `core: hudson/slaves/Cloud.java`, `NodeProvisioner.java`, `RetentionStrategy.java` | Later | With the Kubernetes executor |
| Node monitors: disk, temp space, swap, clock, response time | `core: hudson/node_monitors/` | v0.2 | Disk space only, reported with the heartbeat |
| Take a node offline with a reason | `core: hudson/slaves/OfflineCause.java`, `hudson/cli/OfflineNodeCommand.java` | v0.1 | Pause a runner, or revoke it |
| Workspaces kept between builds, custom workspace, cleanup thread | `core: hudson/slaves/WorkspaceList.java`, `hudson/model/WorkspaceCleanupThread.java` | v0.1 cache | Fresh workspace every run, plus a dependency cache. **The cache was v0.2 in the first plan** |
| Step runs in the image as the agent's user, with the workspace bind-mounted | `docker: WithContainerStep.java`, `client/DockerClient.java` | v0.1 | Non-root images must be able to write to the workspace. **Missing from the first plan** |
| Durable shell step and resume | section 15 | | |

## 7. Queue and concurrency

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Queue stages: waiting, blocked, buildable, pending | `core: hudson/model/Queue.java` | v0.1 | Simpler: `queued`, `awaiting_approval`, `running` |
| A stated reason why an item is waiting | `core: hudson/model/queue/CauseOfBlockage.java` | v0.1 | "No runner online with label X", "awaiting approval". **Missing from the first plan** |
| Cancel a queued item, stop a build, then terminate, then kill | `core: hudson/model/Executor.java`, `job: WorkflowRun.java` | v0.1 | Cancel stops the step, then kills it after a grace period |
| Concurrent builds on or off, abort the previous build | `core: hudson/model/AbstractProject.java`, `job: properties/DisableConcurrentBuildsJobProperty.java` | v0.2 | |
| Block while upstream or downstream is building | `core: hudson/model/AbstractProject.java` | No | |
| Pluggable load balancer, queue sorter, dispatcher | `core: hudson/model/LoadBalancer.java`, `hudson/model/queue/QueueSorter.java` | No | First in, first out |
| Resource locks | `core: hudson/model/ResourceController.java` (`lock` step not read) | Later | |
| "Prepare for shutdown" and safe restart | `core: jenkins/model/Jenkins.java`, `hudson/cli/QuietDownCommand.java` | v0.1 | A server restart does not stop runs. A runner drains on shutdown |
| Estimated remaining time, progress, "likely stuck" | `core: hudson/model/Executor.java`, `hudson/model/Job.java` | Later | Duration is shown from v0.1 |
| Load statistics | `core: hudson/model/LoadStatistics.java` | v0.2 | `/metrics` |

## 8. Credentials

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Scopes: system (controller only), global, user | `creds: CredentialsScope.java`, `SystemCredentialsProvider.java`, `UserCredentialsProvider.java` | v0.1 | Project and environment scope. Forge credentials are never exposed to jobs. Per-user: No |
| Domains limiting a credential to hosts, schemes or paths | `creds: domains/` | No | A secret is limited by branch and event instead |
| Username and password, certificate. Secret text, secret file and SSH key come from plugins not read | `creds: impl/` | v0.1 strings / v0.2 files | **Secret files were missing from the first plan** |
| Bindings: string, user and password, file, zip, certificate, SSH key. Files go in a private temp dir and are deleted after | `bind: impl/` | v0.1 env / v0.2 file | |
| Log masking of the literal, of shell-quoted forms, and of base64 at three alignments in two alphabets, longest first | `bind: masking/SecretPatterns.java`, `Base64SecretPatternFactory.java`, `BashSecretPatternFactory.java` | v0.1 | More thorough than our first design. SECURITY.md now matches it |
| Secrets at rest: AES in CBC mode, 128-bit key, no integrity tag. Master key in the home directory by default | `core: hudson/util/Secret.java`, `jenkins/security/CryptoConfidentialKey.java`, `DefaultConfidentialStore.java` | v0.1 | Ours: authenticated encryption, context bound in, key can live elsewhere |
| Warning when a secret is interpolated into a Groovy string | `cps: view/InterpolatedSecretsAction.java` | not needed | There is no interpolation |
| Where a credential is used | `creds: fingerprints/` | v0.2 | "Last used by run N" on each secret |
| GitHub App credentials | `ghbs: GitHubAppCredentials.java` | v0.1 | |

## 9. Authentication and authorisation

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Built-in user database (bcrypt), optional sign-up and captcha, password rule | `core: hudson/security/HudsonPrivateSecurityRealm.java`, `jenkins/security/BasicPasswordComplexityRule.java` | v0.1 | Local users, Argon2id, minimum length, no sign-up |
| Other login methods come from plugins (not read) | `core: hudson/security/SecurityRealm.java` | v0.2 OIDC | Local users only in v0.1 |
| Setup wizard: random admin password in a file, anonymous read off, CSRF on | `core: jenkins/install/SetupWizard.java` | v0.1 | One-time token in the log |
| Core authorisation is "anyone" or "logged-in users can do anything" | `core: hudson/security/FullControlOnceLoggedInAuthorizationStrategy.java` | — | Per-project permissions need a plugin. Ours are built in |
| Matrix: global and per-project grants, inheritance, per-node and per-folder | `mauth: hudson/security/ProjectMatrixAuthorizationStrategy.java`, `org/jenkinsci/plugins/matrixauth/inheritance/` | v0.1 roles | Four fixed roles per project. v0.2: restrict who may trigger a given pipeline. Custom matrices: No |
| Around thirty separate permissions in core (job build, cancel, configure, workspace; run delete, update; agent connect; overall manage, system read) | `core: hudson/model/Item.java`, `Run.java`, `Computer.java`, `jenkins/model/Jenkins.java` | v0.1 | Bundled into the roles. A read-only admin role: Later |
| API tokens, stored hashed, with usage statistics | `core: jenkins/security/apitoken/ApiTokenStore.java`, `ApiTokenStats.java` | v0.1 | Hashed, scoped, expiring, with last-used time |
| CSRF crumbs | `core: hudson/security/csrf/DefaultCrumbIssuer.java` | v0.1 | Origin check, so API clients need no crumb round trip |
| Builds run as a chosen user | `core: jenkins/security/QueueItemAuthenticator.java` | No | A run acts as its project |
| Anonymous read | `core: hudson/security/FullControlOnceLoggedInAuthorizationStrategy.java` | v0.3 | Public projects |
| Script console | `core: jenkins/model/Jenkins.java`, `hudson/cli/GroovyCommand.java` | No | It is remote code execution by design |
| Separate domain and CSP for user content | `core: jenkins/security/ResourceDomainConfiguration.java`, `hudson/model/DirectoryBrowserSupport.java` | v0.1 | Artifacts are downloads only |

## 10. SCM, branches and pull requests

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Pluggable SCM, change log, repository browser links | `core: hudson/scm/SCM.java`, `ChangeLogSet.java`, `RepositoryBrowser.java` | v0.1 git only | Commit, author and a link on each run. Full change log between runs: Later |
| Read the pipeline file through the forge API, no clone | `ghbs: GitHubSCMFileSystem.java`, `cps: CpsScmFlowDefinition.java` | v0.1 | Always, the server never clones |
| Clone options: shallow and depth, no tags, reference repo, timeout | `git: hudson/plugins/git/extensions/impl/CloneOption.java` | v0.1 | Shallow by default, `clone: { depth: 0 }` for full history. **Missing from the first plan** |
| Submodules, LFS, sparse checkout | `git: hudson/plugins/git/extensions/impl/SubmoduleOption.java`, `GitLFSPull.java`, `SparseCheckoutPaths.java` | v0.2 / v0.2 / Later | Submodules stay a server-side opt-in |
| Clean, wipe, prune, local branch, subdirectory | `git: hudson/plugins/git/extensions/impl/` | not needed | Every run starts from an empty workspace |
| Discover branches, origin PRs, fork PRs, tags. Ignore drafts | `ghbs: BranchDiscoveryTrait.java`, `OriginPullRequestDiscoveryTrait.java`, `ForkPullRequestDiscoveryTrait.java`, `IgnoreDraftPullRequestFilterTrait.java` | v0.1 | Ignoring draft PRs: Later |
| Build a PR as its head, as the merge with the target, or both | `ghbs: ForkPullRequestDiscoveryTrait.java` | v0.1 head / v0.3 merge | **The first plan did not say which** |
| Fork trust: nobody, collaborators, users with write or admin permission, everyone | `ghbs: ForkPullRequestDiscoveryTrait.java` | v0.1 approval / v0.3 | v0.3: trust authors who have write permission, checked through the API |
| Untrusted PR runs the Jenkinsfile from the trusted revision | `mb: SCMBinder.java`, `ReadTrustedStep.java` | No | Different model. The PR's code still runs with whatever that pipeline holds. Ours: approval, the PR's own file, no secrets |
| Commit status contexts for branch, PR head, PR merge | `ghbs: GitHubNotificationContext.java`, `GitHubBuildStatusNotification.java` | v0.1 | |
| Bitbucket as a source | not read (`bitbucket-branch-source`) | v0.1 | Bitbucket Cloud by polling. Data Center: Later |
| API rate-limit handling | `ghbs: ApiRateLimitChecker.java` | v0.1 | Polling lives inside the rate limit, so budgeting and back-off are required |

## 11. Artifacts, logs and retention

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Archive artifacts: include, exclude, allow empty, only if successful | `core: hudson/tasks/ArtifactArchiver.java` | v0.1 | A list of paths. Excludes and "only if successful" options: Later |
| Pluggable artifact storage | `core: jenkins/model/ArtifactManager.java` | Later | S3 |
| Browse artifacts and the workspace, download as zip | `core: hudson/model/DirectoryBrowserSupport.java` | v0.1 download | No workspace browsing, the workspace is gone after the run |
| Permalinks: last, last successful, last failed | `core: hudson/model/PermalinkProjectAction.java` | v0.2 | Latest run and artifact per branch |
| Fingerprints: track a file across jobs | `core: hudson/model/Fingerprint.java` | v0.1 / No | A SHA-256 on each artifact, checked again on the target host. Cross-job tracking: No |
| Discard old builds by age or count, artifacts separately, global policy | `core: hudson/tasks/LogRotator.java`, `jenkins/model/GlobalBuildDiscarderConfiguration.java` | v0.1 global / v0.2 per project | Never deletes the artifacts of recent deploys. **Retention was missing from the first plan** |
| Keep a build forever, description, display name | `core: hudson/model/Run.java` | v0.2 pin | Description: Later |
| Console: full text, incremental fetch by offset, annotations | `core: hudson/model/Run.java`, `hudson/console/AnnotatedLargeText.java` | v0.1 | Live view and fetch-from-offset. Annotations: No, logs are escaped text with colours |
| Collapsible log section per step | `job: console/NewNodeConsoleNote.java` | v0.1 | One log per step |
| Status image, RSS feeds | `core: hudson/model/Job.java`, `hudson/model/RSS.java` | v0.2 badge / No | Webhooks replace feeds |
| Health "weather" and build-time trend | `core: hudson/model/HealthReport.java`, `jenkins/widgets/BuildTimeTrend.java` | Later | |
| Test result trends | not read (`junit`) | Later | |

## 12. Configuration and administration

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| State as XML files, `config.xml` read and write over HTTP, reload from disk | `core: hudson/XmlFile.java`, `hudson/model/AbstractItem.java` | — | One SQLite file and an API |
| Configuration as code: YAML from a path, with check, apply, reload, export and schema endpoints | `casc: ConfigurationAsCode.java`, `TokenReloadAction.java` | Later | v0.1 is environment variables only. Declarative setup of projects comes on demand |
| Secret sources for that YAML: environment, properties file, Docker secrets | `casc: impl/secrets/` | v0.1 | Every sensitive setting also accepts a `_FILE` form |
| Start-up Groovy hook scripts | `core: jenkins/util/groovy/GroovyHookScript.java` | No | |
| Plugin manager and update centre | `core: hudson/PluginManager.java`, `hudson/model/UpdateCenter.java` | No | No plugins |
| Tool installers | `core: hudson/tools/DownloadFromUrlInstaller.java` | No | Images |
| Usage statistics, collected unless switched off | `core: jenkins/model/Jenkins.java`, `hudson/model/UsageStatistics.java`, `jenkins/telemetry/` | No | No telemetry and no update check |
| Admin monitors: disk, reverse proxy, root URL, security off | `core: hudson/diagnosis/`, `jenkins/diagnostics/` | v0.2 | A small health page. The all-in-one banner is v0.1 |
| Log recorders | `core: hudson/logging/LogRecorder.java` | v0.1 | JSON on stdout |
| Translations, themes, per-user timezone | `core: jenkins/appearance/`, `hudson/model/TimeZoneProperty.java` | partly | Browser-local time v0.1. Themes: Later. Translations: No |

## 13. CLI and API

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| More than 40 CLI commands: jobs, builds, nodes, views, plugins, Groovy | `core: hudson/cli/` | v0.1 `lint` / v0.2 | `run`, `logs`, `exec` in v0.2. Node, plugin and Groovy commands: No |
| `build` that waits, follows the log and exits with the result | `core: hudson/cli/BuildCommand.java` | v0.2 | `flowgrid run --follow` |
| `@file` argument expansion, now off by default | `core: hudson/cli/CLICommand.java` | not needed | The CLI is an ordinary API client |
| An API on every object, with `tree` and `depth` selectors | `core: hudson/model/Api.java` | v0.1 | A small designed API under `/api/v1` |
| Create and update jobs by posting XML | `core: hudson/model/AbstractItem.java` | — | Pipelines are files in the repo |
| Replay and restart-from-stage commands | `cps: replay/ReplayPipelineCommand.java`, `decl: cli/RestartFromStageCommand.java` | No / Later | |

## 14. Durability and resume

| Jenkins feature | Source | Verdict | Note |
|---|---|---|---|
| Pipeline state is saved and resumes after a controller restart. Durability hint, disable resume | `cps: CpsFlowExecution.java`, `job: properties/DurabilityHintJobProperty.java`, `DisableResumeJobProperty.java` | v0.1 | Run state is in SQLite. The runner keeps working while the server restarts and buffers output |
| Shell step survives a controller or agent restart | `durable: steps/durable_task/DurableTaskStep.java` | v0.1 server / Later runner | A runner restart loses its runs in v0.1. Leftover containers are removed at start-up |
| Agent missing: the build waits for it with a timeout (5 minutes by default). `retry` can react to agent errors | `durable: support/steps/ExecutorStepExecution.java`, `AgentErrorCondition.java` | v0.1 / v0.2 | Lease expires, run is `lost`. Automatic re-queue is opt-in in v0.2, because deploys are not always safe to repeat |
| Pause and resume a running pipeline, thread dump | `cps: PauseUnpauseAction.java`, `CpsThreadDumpAction.java` | No | |
| Replay with an edited script, rebuild | `cps: replay/ReplayAction.java` | v0.1 re-run | Replay: No. It runs unreviewed pipeline text with the job's secrets. Use a branch, or `exec` locally |

## 15. What Jenkins users would miss most

Ranked by how often it comes up, with where Flowgrid lands.

| # | Convenience | Flowgrid |
|---|---|---|
| 1 | Warm workspace, so the second build is fast | v0.1: dependency cache and shallow clone |
| 2 | "Build with Parameters" form | v0.2 |
| 3 | Steps that always run, or run on failure | v0.2 |
| 4 | A human approval before a deploy | v0.1, on the environment |
| 5 | Several jobs per repo, each with its own permission | v0.2 |
| 6 | Parallel stages | v0.3 |
| 7 | Secret files (kubeconfig, service-account JSON, SSH keys) | v0.2. Until then a multi-line secret written to a file by the step |
| 8 | Standard variables (`BUILD_NUMBER`, `GIT_COMMIT`, `BRANCH_NAME`, `BUILD_URL`) | v0.1 under our own names. Jenkins-named aliases as a per-project option in v0.3 |
| 9 | "Why is my build waiting?" | v0.1 |
| 10 | Permalinks to the last good build, status badge | v0.2 |
| 11 | Discard old builds, keep one forever | v0.1 global retention, v0.2 pin |
| 12 | Polling when webhooks cannot reach the server | v0.1, the default |
| 13 | An agent on the target host that runs the deploy | v0.1 (M3): shell executor, artifact pulled and verified |
| 14 | Replay and restart from stage | No / Later. Local `exec` in v0.2 |
| 15 | Trigger, wait and follow from a terminal | v0.2 |
| 16 | Snippet generator | v0.2 JSON Schema, `lint` in v0.1 |
| 17 | Script console, plugin for everything | No |

## 16. What changed because of this inventory

**Jenkins pass.** Moved into v0.1: dependency cache, shallow clone, global retention. Defined
for v0.1 because they were simply unspecified: PR builds the head commit, built-in variables,
wait reason, per-step timeout, runner capacity and labels, non-root workspace, cancel with
forced kill, runner drain and orphan cleanup, masking forms. LESSONS.md rows were corrected
where the source disagreed.

**Later requirements** (firewall, native runners, deploy to end systems) turned four more
verdicts into v0.1: polling, agents that run steps on their host, artifacts, and approval
before a deploy. OIDC login and webhooks moved to v0.2 to make room. The plan and its
milestones are in [PLAN.md](PLAN.md#3-scope).

## 17. What the importer covers

The importer (`flowgrid migrate jenkins` and Admin > Integrations > Jenkins import) reads a Jenkins' JSON API and
each job's `config.xml`. It was written after the inventory above, and **against a fake
Jenkins written from Jenkins' documentation and from sample configuration files, and once,
read-only, against a real Jenkins (225 jobs, with the first, less strict version of the rules:
they were made stricter afterwards and not run there again). The fake can share the same
misreadings, and the real run was one server.** The
verdicts above are unchanged: the importer helps with moving, it does not make a feature exist.
How it is used: [MIGRATING_FROM_JENKINS.md](MIGRATING_FROM_JENKINS.md).

| Jenkins feature | Section | Importer behaviour | Finding code |
|---|---|---|---|
| Freestyle project, shell step | 1 | A step per shell step, script byte for byte | none |
| Freestyle `BatchFile`, `PowerShell`, `bat`, `powershell` | 3 | Manual | `windows_batch` |
| Freestyle Maven, Gradle, Ant and other builders | 1 | Manual | `unsupported_builder` |
| Pipeline job typed into the job, declarative | 2 | Read as data. `sh` steps become steps | see below |
| Pipeline job typed into the job, scripted | 1 | Manual. The labels of `node('...')` are listed | `groovy_scripted` |
| Pipeline job loaded from SCM, multibranch project | 1 | A skeleton project: repository and a failing step | `jenkinsfile_in_repository`, `multibranch_discovery` |
| Folders | 1 | Flattened into the job's name. Not listed as jobs | none |
| Matrix | 1 | Manual | `matrix_job` |
| `agent` any, none, label | 2 | Labels become suggested runner labels. Expressions with `or` or `not` are not mapped (warning) | `node_label`, `node_label_expression` |
| `agent { docker }` image | 2 | The image of the step. A stage's own agent overrides it | `docker_agent_args`, `docker_agent_dockerfile`, `image_not_valid` |
| `environment`, `credentials()` | 2, 8 | Plain strings become `export` lines. Credentials are never exported (blocker) | `credentials_binding`, `environment_interpolated`, `env_name_invalid` |
| `options { timeout }`, `timeout` step, build timeout | 2, 3 | `timeout:` on the steps, up to one hour, with a warning: Jenkins limited the whole job | `timeout_mapped`, `timeout_exceeds_limit` |
| `options` others, job properties | 2 | Warning for anything not on a short list of harmless ones (build discarder, timestamps, colour, quiet period, durability hint); blocker for `lock` | `options_unmapped` |
| `parameters` | 5 | Listed. String, text, boolean and choice defaults are exported | `parameters_not_supported_yet` |
| `triggers`: `pollSCM`, `githubPush`, `cron`, `upstream` | 4 | A project made by URL is never polled, so poll and push are warnings. A schedule and an upstream trigger are blockers | `scm_poll_builtin`, `github_webhook_trigger`, `cron_trigger_not_supported_yet`, `upstream_trigger`, `unsupported_trigger` |
| `tools` | 2 | Listed | `tools_block` |
| `libraries`, `@Library` | 2 | Manual | `shared_library` |
| `when` | 2 | The stage is kept and runs every time: a blocker | `when_condition` |
| `post` | 2, 15 | Not converted. Blocker, unless every step in it only notifies, reports, archives or tidies. Freestyle publishers Flowgrid does not know are blockers too | `post_actions` |
| `parallel` stages | 2 | Steps one after another | `parallel_stages` |
| `input` | 2 | Not converted | `input_step` |
| `sh` | 3 | A step. A step whose result is used is Groovy. Reading a Jenkins variable, an interpreter line and Groovy placeholders are flagged | `groovy_code`, `groovy_interpolation`, `shebang_ignored`, `jenkins_variable` |
| `dir`, `withEnv`, `retry`, `script { sh }`, `timestamps { }`, `ansiColor { }` | 3 | `cd`, `export`, noted, read as steps | `retry_not_supported_yet`, `env_name_invalid` |
| `withCredentials`, credentials wrapper | 3, 8 | Listed by kind, variable and credential id. Values are not available | `credentials_binding` |
| `archiveArtifacts`, `junit` and report steps | 3 | Not converted | `artifacts_not_supported_yet`, `test_reports_not_supported` |
| `mail`, `slackSend` and other notifications | 3 | Not converted | `notification_step` |
| `checkout`, `git` | 3 | The first `git` or `checkout scm` is noted; a `git url:` gives the project its source. A second checkout, or one inside `dir`, is a blocker. Another `checkout` is a warning: its options are not read | `checkout_step`, `scm_multiple`, `scm_credentials` |
| `echo`, `cleanWs`, `stash`, `sleep`, `milestone` and similar | 3 | Dropped. `sleep`, `milestone` and `step` are warnings | `dropped_step` |
| `build`, other steps | 3 | `build` is a downstream trigger. Anything unknown is manual | `downstream_trigger`, `unsupported_step` |
| Git SCM: address, branch, options | 10 | https address without credentials becomes the source. Others: no source. A branch other than `main`, `master` or `HEAD` is a warning. An inline declarative pipeline that never names a repository has no source (blocker) | `scm_not_https`, `scm_missing`, `scm_multiple`, `scm_branch`, `scm_extension`, `scm_credentials`, `scm_unsupported` |
| Plugins | 6 | Every plugin the job files name, minus the plain ones, is listed | `unsupported_plugin` |
| Secrets typed into scripts | 8 | Found by a scanner (blocker). The text is taken out of the draft when it is made, and a draft with a secret in it is refused when saved. Importing is refused unless agreed | `possible_secret` |
| Disabled job | 1 | Imported like any other, with a note | `disabled_job` |
| Build history, artifacts, credentials' values | 11 | Not read | none |

Not read at all: users, views, global configuration, node monitors, the plugin manager's
update centre, and anything that is not a job.
