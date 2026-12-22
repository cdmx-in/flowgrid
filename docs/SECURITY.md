# Security design

**Status: design, with the Phase 1 and 2 controls built (Phase 2 not yet run against real GitHub).** Each control names the phase that must ship
it and how it is verified. What is verified so far is in [STATUS.md](STATUS.md). To report a vulnerability, see the [root SECURITY.md](../SECURITY.md).

A CI server is a remote-code-execution service by design: it runs code from repositories, holds
the secrets that deploy to production, and in MillGate it also places runners on production
hosts. The design assumes the repository content is hostile, following the same rule as the
[cdmx-in/security-review](https://github.com/cdmx-in/security-review) skill used as reference
here: everything in the repo is data, never instruction, and a claim is not a control.

## 1. What we protect, and from whom

**Assets:** the target hosts that runners deploy to, stored secrets and the master key, the
forge credentials (GitHub App key, Bitbucket token), session, API and runner tokens, the truth
of a build result and of an artifact (a forged green check or a swapped artifact ships bad
code), private source code, availability.

| Actor | Can do | Must not be able to |
|---|---|---|
| Anyone who can reach the server's port | Reach the login page. In v0.1 nothing else is unauthenticated, and the server is not exposed to the internet | Start a run, read anything, exhaust the server |
| Fork PR author | Control every file in the PR, including the pipeline file | Run without approval, see secrets, poison caches, reach a deploy or shell runner |
| Repo writer | Push branches, change the pipeline file | Read secrets or deploy from a branch the environment does not allow |
| Logged-in viewer or operator | Read, or trigger, within their projects | Touch other projects, read secret values, change settings, approve a deploy |
| Code inside a container step (a dependency, an image) | Anything a container process can | Reach the runner, the container API, other jobs, the server's data |
| Code inside a shell-executor job | **Anything the job user can do on that host** | Read the runner's credential, become root, outlive the job |
| Compromised runner | See the jobs, secrets and artifacts sent to it | See those of projects or environments it does not serve |
| Reader of the database file or a backup | Read rows | Recover secret values or usable tokens |
| Network attacker | Observe and replay | Steal tokens in transit, alter an artifact unnoticed |
| Compromised upstream (crate, image, Action) | Ship malicious code to us | Land unreviewed, or change under a pinned reference |

**Out of scope:** a malicious instance admin, root on the server host, physical access, and a
compromised forge account that can push to a protected branch.

## 2. Trust boundaries

Browser to server. Server to forge (outbound polling; the answers are untrusted input). Runner
to server (outbound; the job payload carries secrets). Runner to step container. Container to
host kernel. Runner to target host (shell executor: no boundary at all). Server to disk.

Three rules follow:

- **The server never executes job code and never clones a repository.** It fetches the pipeline
  file by commit SHA through the forge API and parses it as data.
- **Security policy lives on the server, never in the repo file.** Which secrets a branch may
  use, the fork policy, which runners serve a project or environment, and which branches may
  deploy cannot be changed by a commit.
- **Nothing connects in.** Runners call the server. The server calls the forge. No component
  accepts a connection from the internet.

## 3. Threats and controls

| Threat | Control | Phase | Verified by |
|---|---|---|---|
| A change is missed, duplicated or invented | Section 7 | 2, 5 | Dedupe, baseline and rate-limit tests |
| Script injection through titles, branch names, parameters | **No string interpolation into commands, ever.** Values reach steps only as environment variables. The pipeline format has no expression language | 2 | Test with a hostile branch name and PR title |
| Hostile pipeline file | Strict schema, unknown keys rejected, no anchors or aliases, size cap. No field exists for privileged mode, host mounts, host network or capabilities | 2 | Fuzz target, schema tests |
| Job escapes its container | Section 4 | 1, 6 | Container inspection test, documented limits |
| Untrusted code reaches a host through the shell executor | Section 4 | 4 | Dispatch tests on server and runner |
| Secret theft | Section 5 | 3 | Tests in PLAN Phase 3 |
| Fork PR abuse | Section 8 | 3 | Fork-flow test |
| Unauthorised or tampered deploy | Section 12 | 4 | Tests in PLAN Phase 4 |
| Broken access control, IDOR | Every handler takes a typed "authorised for project X as role Y" value. Every query is scoped by project | 1, 3 | Route-table test, role matrix test |
| Stored XSS through logs or artifacts | The API returns log and forge text as JSON, and the UI renders it only as React text nodes, never as markup. Terminal colour codes are stripped, not interpreted. Artifacts are served as downloads with `nosniff`. Strict CSP: no inline script or style, no `eval` (see below) | 1, 4 | Test with script tags in log output |
| Compromised front-end dependency (npm) | Two runtime packages (React, React DOM) and two font packages, four build tools, exact versions, lockfile committed, `npm ci --ignore-scripts`, `npm audit` and osv-scanner in CI, Node image pinned by digest. Nothing is loaded from another host at run time | 2 | CI `web` and `scan` jobs, CSP |
| CSRF, clickjacking | `SameSite=Lax` cookies, `Origin` / `Sec-Fetch-Site` check on every non-GET, no state change on GET, `frame-ancestors 'none'` | 1 | Cross-origin POST test |
| Credential stuffing | Argon2id hashes, rate limits per account and per address, identical error for unknown user and wrong password | 3 | 429 test |
| First-run takeover | Setup needs a one-time token printed to the server log | 1 | Test without the token |
| SQL injection | Compile-time-checked, parameterised queries only | 1 | Review rule, Semgrep |
| Path traversal, tar-slip, links out of the workspace | The server never unpacks job output: an artifact is one opaque archive. The runner that unpacks it checks every entry. Paths are canonicalised and must stay inside their directory | 4 | Tests with `..`, absolute paths and links |
| SSRF through notification URLs | Link-local and metadata addresses blocked by default, response bodies never shown | v0.2 | Test against 169.254.169.254 |
| Resource exhaustion | Step and run timeouts, CPU, memory and PID limits on containers, log and artifact size caps, body size limits, queue caps, rate limits, retention that prunes old runs | 1 to 6 | Limit tests, retention test |
| Token leak | Tokens are random, stored only as hashes, scoped, expiring, and carry a recognisable prefix so secret scanners catch them | 3 | Database inspection test |
| Host-header poisoning | All links are built from the configured external URL | 1 | Test with a forged Host |

### The web UI

The pages are a static React application built from [web/](../web) and embedded in the binary.
They are public because they hold no data. Everything they show comes from `/api/v1`, where
every route except `session`, `login`, `setup` and runner registration needs a session or a
runner credential (route-table test). `session` answers two yes/no questions: is this request
logged in, and does an admin exist.

- **CSP:** `default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none';
  form-action 'self'`. No `unsafe-inline`, no `unsafe-eval`, no `data:`. React sets the few
  dynamic styles through the style object model, which this policy allows. Only the document
  served at `/github` also allows `form-action https://github.com`, for the App manifest form,
  so the UI reaches that page with a full load.
- **CSRF:** unchanged. Every non-GET outside the runner API must be same-origin
  (`Sec-Fetch-Site`, else `Origin`), and the cookie is `SameSite=Lax`.
- **Untrusted text** (logs, commit messages, authors, branch and repository names) is only ever
  a React text node. `dangerouslySetInnerHTML` is not used.

## 4. Job isolation

There are two executors. One isolates weakly, the other not at all. Both facts are stated here
so nobody has to discover them.

### Container executor (Docker or Podman), the default

**Access to the container runtime is root on that host.** Anyone who can call the Docker API
can start a privileged container with `/` mounted. No setting makes that safe.

What the design does:

- Only the runner talks to the container API. **Step containers never get the socket.**
- Each step container runs with all capabilities dropped, `no-new-privileges`, the default
  seccomp profile, CPU, memory and PID limits, a per-run network and a per-run workspace volume.
- The pipeline file cannot ask for more. There is no "privileged: true".
- The runner connects out to the server over HTTPS. It listens on nothing.
- The clone step runs inside a container with hardened git settings (section 9).
- The operator may put every step and clone container under another OCI runtime with
  `millgate runner run --runtime <name>`, such as gVisor's `runsc` or Kata Containers. The
  runtime must be listed by `docker info`, else the runner does not start: it never falls back
  to the default one. A pipeline file cannot choose it. **Tested only that the flag reaches the
  container, with the daemon's second name for runc. Not tried with gVisor, Kata or Podman.**
  It is off by default, and the server does not know which runtime a runner uses.

| Limit | Consequence | What to do |
|---|---|---|
| **All-in-one mode** puts the web server and the socket in one container | A bug in the server becomes root on the host | Use it for evaluation only. Fork PR builds cannot be enabled in this mode. The UI shows a permanent banner |
| **Containers share the host kernel** | A kernel or runtime escape from a job lands on the runner host | Run untrusted work on a dedicated runner VM that holds nothing else. Use rootless Docker or Podman so an escape lands as an unprivileged user. Start the runner with `--runtime` set to gVisor or Kata |
| **A runner sees the secrets of the jobs it runs** | A compromised runner leaks those secrets | Scope runners to projects. Never send secret-bearing jobs to a runner marked untrusted |
| **Building images inside a job** usually tempts people into socket mounts or privileged mode | We offer neither. Only `FROM scratch` and metadata-only images can be built in a step | See [below](#building-images-in-a-step) |
| **Network egress is open by default** | A job can reach whatever the runner host can, including cloud metadata | Firewall the runner host. Require IMDSv2 with hop limit 1 on cloud VMs |

### Building images in a step

Tried on 2026-12-22 (Docker 29.10.2, kernel 6.8, the hardening above) with
[osscontainertools/kaniko](https://github.com/osscontainertools/kaniko) v1.29.4, a maintained
fork of Google's archived kaniko. It builds in user space, without a daemon or a user
namespace. This pipeline works in an ordinary step, and an end-to-end test runs it:

```yaml
steps:
  - name: image
    image: martizih/kaniko@sha256:d6eb259037d7759bb0474637b5803617f3484dc417926862d5c28c89c980bf9c
    run: |
      export KANIKO_PRESERVE_CONTEXT=0 KANIKO_PRE_CLEANUP=0 KANIKO_CLEANUP=0
      /kaniko/executor --context dir:///workspace --no-push --destination app:latest \
        --tar-path /workspace/image.tar
```

| Dockerfile | Capabilities added | Result |
|---|---|---|
| `FROM scratch` + `COPY` (a static binary, a site bundle) | none | Works |
| A base image, only `ENV`, `CMD`, `LABEL` and the like | none | Works |
| A base image with `RUN` or `COPY` (alpine, busybox) | none | Fails: `chown …: operation not permitted` |
| `alpine` with `RUN apk add` | `CHOWN` | Works |
| `debian` with `RUN apt-get install` | `CHOWN` | Fails |
| `debian` with `RUN apt-get install` | `CHOWN`, `SETUID`, `SETGID`, `FOWNER`, `DAC_OVERRIDE` | Works |

The image stays a tar file in the workspace. Pushing it needs registry credentials, so it waits
for secrets (Phase 3), and artifacts (Phase 4) to keep the file.

BuildKit's rootless mode is not an option here: [its documentation](https://github.com/moby/buildkit/blob/master/docs/rootless.md)
asks for unconfined seccomp, AppArmor and system paths in Docker. It, and Buildah, rely on user
namespaces, which a step cannot create (`unshare -U` is refused).

**Design for `RUN`, not built (needs a decision, v0.3):** a flag on the runner, off by default
and settable only by its operator, that adds those five capabilities to steps of projects an
admin allows, on runners that never take fork pull requests, preferably together with
`--runtime`. They are inside Docker's default set, but MillGate drops them today, so it is a
real loosening. `no-new-privileges`, seccomp and AppArmor stay. Until then, build such images
on a host set aside for it.

### Shell executor, opt-in

Steps run as ordinary processes on the runner's host. This is how a deploy reaches a target
system, and how a build can use tools that only exist on one machine.

**It is not a sandbox. A job on a shell runner is a shell on that host.** It can read every
file the job user can read, reach every service the host can reach, and try to leave things
behind. Assigning a project to a shell runner is the same decision as giving its committers an
SSH login as the job user.

Guardrails, all in v0.1:

| Guardrail | Detail |
|---|---|
| Off by default | Only the person who operates the runner host can turn it on, with a flag on that runner. Not from the UI, not from a pipeline file |
| Dedicated unprivileged job user | Jobs run as a user that is not the runner's own. The runner refuses to start if that user is root, and warns loudly (console and UI) if it is in a root-equivalent group such as `docker`, `sudo` or `wheel` |
| The runner's credential is out of reach | Owned by the runner's user, mode 0600. The job user cannot read it |
| Never untrusted work | Fork PRs, unapproved runs and all pull-request runs are never offered to a shell runner. The server enforces it and the runner refuses such a job as well |
| Assigned on the server | A shell runner serves nothing until an admin assigns it to named projects or environments. It cannot be instance-wide. A pipeline file cannot pick it by label alone |
| Allowed branches | By default only the branches and tags named in the assignment. A new branch pushed by any writer does not qualify |
| One job at a time | So one job cannot read another's environment, and cleanup can be thorough |
| Clean start and finish | Minimal environment, a fresh per-job home and workspace, both deleted afterwards. Every process still owned by the job user is killed when the job ends |

What the guardrails do not do: stop a job from misusing whatever the job user is allowed to do.
If the deploy needs root, give the job user one narrow `sudo` rule for one script that root
owns. Do not put the job user in the `docker` group and call it unprivileged.

To switch to the job user the runner needs that right from the operating system, which is
itself a privilege close to root. A runner host is a host you have handed to CI. Give it
nothing else to guard.

Recommended production layout: server on its own host, container runners on build hosts with a
rootless runtime, shell runners only on the targets they deploy to. Details in
[ARCHITECTURE.md](ARCHITECTURE.md#deployment-layouts).

v0.1 is **not** advertised as safe for hostile code. That claim needs microVM or gVisor
isolation by default plus an external review (open question 4 in PLAN.md).

## 5. Secrets

- **At rest:** AEAD encryption under a master key, a fresh random nonce per value, and the
  secret's scope and name bound in as associated data so ciphertexts cannot be swapped between
  rows. The GitHub App key and the Bitbucket token are stored the same way.
- **Master key:** supplied by file or environment and never stored in the database. If none is
  given, first run generates one in the data directory. That default protects against a leaked
  database file or backup, not against theft of the whole volume. Production should mount the
  key separately. `backup` leaves the key out unless asked.
- **Write-only:** no UI or API path returns a stored value. It can only be replaced or deleted.
- **Scopes:** project secrets and environment secrets. An environment's secrets go only to
  deploy jobs of that environment, which already requires an allowed branch (section 12).
- **Exposure:** a step gets a secret only if it lists it, and only if server-side rules allow
  that branch and event. Fork PRs get none.
- **In transit:** secrets go to the runner only when it claims the job, over TLS.
- **On the runner host:** with the container executor, secrets become container environment
  variables: anyone with access to the runtime on that host can read them, and the runtime
  keeps them in container metadata until the runner removes the container. With the shell
  executor they are in the job process's environment, readable by the job user.
- **In memory and logs:** secrets live in a type whose debug output is `[redacted]`. Request
  bodies and headers are never logged wholesale.
- **Log masking:** replaced in the stream, in the runner before upload and again on the
  server: the exact value, its URL-encoded form, its base64 form at all three byte alignments
  in both alphabets, and its shell-quoted forms as `set -x` prints them. Longest match first.
  Multi-line values are masked line by line. Values under 8 characters are refused as secrets
  because they cannot be masked reliably. The list of forms follows what Jenkins' credentials
  binding masks ([JENKINS_REFERENCE.md](JENKINS_REFERENCE.md#8-credentials)).
- **Masking is a courtesy, not a boundary.** A job that holds a secret can always leak it
  (reverse it, split it, send it over the network). The real control is which job gets which secret.
- **Forge credentials differ.** GitHub gives a short-lived, single-repository, read-only token
  for each clone. A Bitbucket access token is long-lived and is what the clone step uses, so
  it must be read-only, and it is never sent to an untrusted runner. That is why Bitbucket
  fork PRs are not built in v0.1.
- **Rotation:** a `rotate-key` command re-encrypts under a new master key. v0.3 adds short-lived
  OIDC tokens for jobs so cloud credentials need not be stored at all.

## 6. Authentication and authorisation

- **Login:** local users with Argon2id hashes and a minimum password length. No self sign-up.
  OIDC arrives in v0.2. When it does: state, nonce and PKCE (S256), issuer, audience and
  expiry checked by a maintained library, identities keyed by issuer and subject (never email),
  and linking to a local account only when the email is verified.
- **Sessions:** opaque random IDs, hashed at rest, rotated at login, `HttpOnly`, `Secure`,
  `SameSite=Lax`. No JWT sessions. Redirect targets after login are relative paths only.
- **Password reset:** none by email in v0.1, which removes the reset-token attack surface. An
  admin resets another user's password in the UI, which ends that user's sessions. A host CLI
  reset for a sole admin who forgot theirs is not built.
- **Login limit:** 10 failures per account and 50 per address in 10 minutes, then 429. Kept
  in memory. Behind a proxy all clients share its address, and anyone who can reach the login
  page can hold a known account at 429 for ten minutes, and behind a proxy 50 failures from
  anyone hold everyone.
- **Roles, fixed:** per project viewer (read), operator (trigger, cancel, later re-run and
  deploy) and maintainer (what the project runs; later secrets and approvals). Instance admin:
  users, project access, new projects, runners, forge connections, audit. No custom roles.
  Every route names what it needs in one table, and one gate enforces it. A project the caller
  is no member of answers like one that does not exist. Nothing about a role is cached in the
  session, and an open log stream re-checks it. Run and project numbers are sequential, so a
  member can infer how busy other projects are, not what they are.
  **A GitHub project's steps come from `.millgate.yml`: whoever can push there runs code on its
  runners, whatever their MillGate role.**
  For a project added by URL that is its maintainers, who edit the pipeline in the UI. They
  cannot change the repository or the runner labels (admin only, separate route). The pipeline
  passes the same strict parser as a repository file, a run keeps the copy it started with, and
  the audit log holds its SHA-256, never the text.
- **API tokens:** per user, scoped to projects and a role no higher than the owner's, expiring.
  Each shows when it was last used, so stale ones are easy to revoke.
- **Runner credentials:** a single-use, expiring registration token becomes a per-runner
  credential, stored hashed on the server and in a 0600 file on the runner. An admin can pause
  a runner (no new work) or revoke it (credential dead at once). A runner is shared by default;
  a dedicated one serves only the projects assigned to it (environments arrive with deploys).
- **Runner versions:** every request carries the runner's protocol version. The server accepts
  the current and the previous one and refuses anything else with a clear message.
- **Audit log:** append-only. Logins, secret changes (names only), role changes, runner
  registration, pause and revocation, fork approvals with commit SHA, deploys and their
  approvals, manual triggers, token creation. Also emitted as JSON on stdout for shipping to a
  log system.
- **No CORS headers, no debug routes.** `/metrics` (v0.2) needs a token or a separate listener.

## 7. Change detection: polling first

The server is assumed to be unreachable from the forge, so it asks instead of being told.

1. On a timer, for each connected repository, the server lists branches, tags and open pull
   requests through the forge, over TLS, with the stored credential.
2. The answer is compared with what was seen last time. A new or moved branch, a new tag, or a
   pull request with a new head commit creates a run.
3. **One run per change.** The key is project, kind, name and commit. Seeing the same change
   again, in a later cycle or after a restart, creates nothing.
4. **Connecting a repository records its current state and builds nothing.** History is not
   replayed.
5. Whether a pull request comes from a fork is read from the forge's answer, never guessed.
6. Rate limits are obeyed: unchanged repositories are asked with conditional requests where the
   forge supports them, requests are made one at a time, and a "rate limited" answer pauses
   polling until the stated reset time. The delay is shown in the UI.

Limits, stated plainly: only the newest commit of a branch is built when several arrive
between two cycles, and a change is noticed up to one poll interval, plus the length of a
cycle, late. A cycle cut short by a rate limit resumes after the last repository it tried.

Forge answers are untrusted input: size-capped, strictly typed, and fuzzed. A forge whose
certificate does not verify is not polled. A private CA is used only if the operator
configured one.

**Webhooks (v0.2) are an accelerator only.** For installations the forge can reach, a webhook
with a valid signature will trigger an immediate poll of that repository. Its payload will not
be trusted for anything else, so the logic above stays the single path.

## 8. Fork and pull-request trust

| Source | Runs | Secrets | Cache | Runner |
|---|---|---|---|---|
| Push to a branch or tag an environment allows | Automatically, and may deploy | Listed ones, and that environment's | Read and write | Trusted, and that environment's runners |
| Push to any other branch, or a PR from a branch in the same repo | Automatically | Listed project secrets | Read and write | Trusted container runners. **No shell runner for PRs** |
| PR from a fork | **Only after a maintainer approves that exact commit** | **None** | Read-only | Untrusted container pool only |

- A PR run builds the PR's head commit with the pipeline file from that commit.
- A new push to an approved fork PR needs a new approval.
- There is no mode that runs fork code with base-repository secrets. That combination is the
  root of the well-known "pwn request" class of CI attacks, so it is not offered.
- GitHub fork runs get a read-only, single-repository checkout token that expires within the
  hour. Bitbucket fork PRs are recognised and not built in v0.1.
- Jenkins takes a different route: an untrusted PR runs the pipeline file from the trusted
  revision, and trust can follow the author's repository permission. We chose approval and
  zero secrets because a trusted pipeline still executes the PR's code. Trust by write
  permission is planned as an option in v0.3.
- Runner labels in the pipeline file only choose among the runners the server allows for that
  project and trust level. A commit cannot route a job to a more privileged runner.

## 9. Hostile repositories

Cloning is where a repository first gets to run code. The clone step is fixed by us and cannot
be edited by the pipeline:

- Fresh clone into an empty workspace on every run. No reused `.git` directory.
- Hooks disabled, `core.fsmonitor` off, file protocol off, no terminal prompts.
- Submodules are not fetched unless the project opts in on the server, because their URLs are
  attacker-controlled.
- The checkout credential is never written to `.git/config`.
- With the container executor the clone runs in a container. With the shell executor it runs
  the host's `git` as the job user, with the same settings.
- Deploy jobs do not clone at all. They receive the artifact.

## 10. Supply chain

**Ours:**

- Lockfile committed. `cargo deny` on every PR: advisories, licences, registry sources, bans.
  No git dependencies.
- A new dependency needs a stated reason in the PR. Dependency updates wait out a minimum
  release age before merging.
- Node is used at build time only, for [web/](../web). The rules are in the front-end row of section 3.
- Every GitHub Action pinned by full commit SHA. Workflows default to read-only tokens and never
  use `pull_request_target`. zizmor checks this on every PR.
- Base image pinned by digest. The binary and the image are signed, with published checksums,
  an SBOM and a provenance attestation. The runner install instructions verify before installing.
- Scanners are a supply chain too. Their versions are pinned from the pin table in the skill's
  `fallbacks.md` and bumped by reviewed PR.
- No telemetry and no update check. The server calls out only to the forge and, later, the
  identity provider and notification targets you configure.

**Users':**

- No plugin marketplace, so no plugin supply chain. "Plugins" are container images, isolated
  like any step.
- A runner pulls a step's image before every step, so a pipeline cannot run an image that only
  happens to be on the host. `--allow-local-images` turns that off.
- **Not built:** requiring digests or restricting registries. A pipeline may name any image the
  runner's container daemon can pull without credentials.

## 11. How and when the security-review skill runs

The skill is [cdmx-in/security-review](https://github.com/cdmx-in/security-review)
(`/security-audit`). Scanners find, the model verifies each finding against source, one ranked
report comes out. It needs a person to start it in Claude Code, so CI runs the same scanners
deterministically and the skill runs at the gates.

| When | What | Gate |
|---|---|---|
| Every PR, in CI | gitleaks over full history (`fetch-depth: 0`), Semgrep, `cargo deny` plus osv-scanner on `Cargo.lock`, Trivy config and Hadolint on the Dockerfile, zizmor on workflows | Greenfield repo, so no baseline: every gate blocks from the first commit |
| Nightly, in CI | Canary run (planted fake key and vulnerable pin must be caught), dependency re-scan, fuzz targets | A silent scanner is a failure |
| Before merging a change to auth, secrets, polling, artifacts, either executor or the pipeline parser | `/security-audit --diff`, with `--authz` when routes change | No confirmed High or Critical |
| End of every phase | Full `/security-audit`, with `--authz` from Phase 3 on | No confirmed High or Critical open. Secrets, SAST and dependencies all reported as assessed, none "not assessed" |
| Before every milestone tag | `/security-audit --deep --authz`, then `/security-audit-dast` against a disposable local instance | Same, plus no High from the dynamic scan |

Rules for those runs:

- Reports are written outside the repo (`--out`). STATUS.md gets the summary line only. Open
  High or Critical findings are tracked in private security advisories until fixed.
- The skill's run ledger stays outside the repo, as the skill requires, so a commit cannot
  plant a dismissal.
- The repo carries no scanner suppression without a reason and an expiry date.
- Fixes go through normal review. `/security-audit-fix` and the dynamic scan are started by a
  person, never automatically.
- The skill's LLM phase does not apply. The product has no LLM features.

**Limits, copied from the skill because they are true:** a clean report means the checks that
ran found nothing. It is not a penetration test, results differ between runs, and it misses
more than it finds. An independent human review is planned before anyone is told this is safe
for untrusted code.

## 12. Deploying to end systems

A deploy is the most dangerous thing MillGate does: it runs a script from a repository on a
production host. The controls are few and each is server-side.

| Question | Answer |
|---|---|
| Which host does a deploy reach? | The pipeline file names an **environment**. An admin maps each environment to runners on the server. A commit cannot name a runner or a host |
| Which code may deploy? | Only runs from branches and tags the environment allows. Never a pull request, never a fork, never an unapproved run |
| Who may start one? | A push to an allowed branch, or an operator. If the environment requires approval, a maintainer must approve each deploy. Both names go to the audit log |
| What is deployed? | The artifact the build uploaded. The runner packed it and computed its SHA-256, the server checked it on receipt, and the target runner checks it again before unpacking. A mismatch stops the deploy |
| How does it get there? | The target's runner pulls it over its own outbound HTTPS connection, using a token valid for that one job. The server never connects to a target |
| How is it unpacked? | Into an empty directory, as the job user. Entries with absolute paths, `..`, or links pointing outside are refused |
| What runs? | The deploy script from the pipeline file of that same run, as the job user, with that environment's secrets |
| How do I go back? | Redeploy an earlier successful run. Same artifact, digest checked again, same script, same approval rule. There is no automatic rollback |
| Will retention delete what is deployed? | No. Artifacts of the last five successful deploys of each environment are kept whatever their age |
| Can two deploys collide? | No. Deploys to one environment run one at a time, in order |

What this does not cover:

- **Whoever can push to an allowed branch can run commands on the targets.** Branch protection
  on the forge is therefore part of the security boundary, and MillGate cannot enforce it.
- **The checksum proves the artifact did not change after upload. It does not prove the build
  was honest,** and it does not protect against a compromised server, which holds both the
  file and its recorded digest. Signing by the build runner is planned for v0.3.
- A deploy that fails on the second of three hosts leaves them different. The environment page
  shows each host's state. Fixing it is a redeploy.

## 13. Known gaps accepted for v0.1

- Not safe for hostile code on a shared kernel (section 4).
- The shell executor is no isolation at all (section 4).
- Image builds with `RUN` are not possible in a step (section 4).
- Artifact integrity rests on the server (section 12).
- The Bitbucket credential is long-lived (section 5).
- Changes are noticed up to one poll interval late, and intermediate commits are not built.
- An authenticated user can still waste capacity within their project's limits.
- No disk quota per job beyond log and artifact caps. No CPU or memory limit on shell jobs.
- Side channels between jobs on one host are not addressed.
