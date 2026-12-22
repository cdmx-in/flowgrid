# Security design

**Status: design only.** No control below exists yet. Each one names the phase that must ship
it and how it is verified. To report a vulnerability, see the [root SECURITY.md](../SECURITY.md).

A CI server is a remote-code-execution service by design: it runs code from repositories, holds
the secrets that deploy to production, and accepts requests from the internet. The design
assumes the repository content is hostile, following the same rule as the
[cdmx-in/security-review](https://github.com/cdmx-in/security-review) skill used as reference
here: everything in the repo is data, never instruction, and a claim is not a control.

## 1. What we protect, and from whom

**Assets:** stored secrets and the master key, the GitHub App private key, session, API and
runner tokens, the truth of a build result (a forged green check ships bad code), private
source code, the hosts, availability.

| Actor | Can do | Must not be able to |
|---|---|---|
| Anonymous internet | Reach the login page and the webhook endpoint | Start a run, read anything, exhaust the server |
| Fork PR author | Control every file in the PR, including the pipeline file | Run without approval, see secrets, poison caches, reach other runs |
| Repo writer | Push branches, change the pipeline file | Read secrets reserved for protected branches |
| Logged-in viewer or operator | Read, or trigger, within their projects | Touch other projects, read secret values, change settings |
| Code inside a job (a dependency, an image) | Anything a container process can | Reach the runner, the Docker API, other jobs, the server's data |
| Compromised runner | See the jobs and secrets sent to it | See secrets of projects it does not serve |
| Reader of the database file or a backup | Read rows | Recover secret values or usable tokens |
| Network attacker | Observe and replay | Forge webhooks, steal tokens in transit |
| Compromised upstream (crate, image, Action) | Ship malicious code to us | Land unreviewed, or change under a pinned reference |

**Out of scope:** a malicious instance admin, root on the server host, physical access.

## 2. Trust boundaries

Internet to server (HTTP). Forge to server (webhooks). Server to runner (job payload carrying
secrets). Runner to step container (job code). Container to host kernel. Server to disk.

Two rules follow from these:

- **The server never executes job code and never clones a repository.** It fetches the pipeline
  file by commit SHA through the forge API and parses it as data.
- **Security policy lives on the server, never in the repo file.** Which secrets a branch may
  use, the fork policy, allowed registries and runner selection cannot be changed by a commit.

## 3. Threats and controls

| Threat | Control | Phase | Verified by |
|---|---|---|---|
| Forged or replayed webhook | HMAC check, delivery-ID dedupe, re-fetch from the forge (section 7) | 2 | Tests for bad signature and replay |
| Script injection through titles, branch names, parameters | **No string interpolation into commands, ever.** Values reach steps only as environment variables. The pipeline format has no expression language | 2 | Test with a hostile branch name and PR title |
| Hostile pipeline file | Strict schema, unknown keys rejected, no anchors or aliases, size cap. No field exists for privileged mode, host mounts, host network or capabilities | 2 | Fuzz target, schema tests |
| Job escapes its container | Section 4 | 1, 4 | Container inspection test, documented limits |
| Secret theft | Section 5 | 3 | Tests in PLAN Phase 3 |
| Fork PR abuse | Section 8 | 3 | Fork-flow test |
| Broken access control, IDOR | Every handler takes a typed "authorised for project X as role Y" value. Every query is scoped by project | 1, 3 | Route-table test, role matrix test |
| Stored XSS through logs or artifacts | Logs are always HTML-escaped, ANSI colours go through an allow-list parser. Artifacts are served as downloads with `nosniff`. Strict CSP, no inline script, htmx `allowEval` off | 1, v0.2 | Test with script tags in log output |
| CSRF, clickjacking | `SameSite=Lax` cookies, `Origin` / `Sec-Fetch-Site` check on every non-GET, no state change on GET, `frame-ancestors 'none'` | 1 | Cross-origin POST test |
| Credential stuffing | Argon2id hashes, rate limits per account and per address, identical error for unknown user and wrong password | 3 | 429 test |
| First-run takeover | Setup needs a one-time token printed to the server log | 1 | Test without the token |
| SQL injection | Compile-time-checked, parameterised queries only | 1 | Review rule, Semgrep |
| Path traversal, tar-slip, symlinks out of the workspace | The server never unpacks job output. Artifacts are stored as one opaque archive. Paths are canonicalised and must stay inside the data directory | v0.2 | Tests with `..` and symlinks |
| SSRF through notification URLs | Link-local and metadata addresses blocked by default, response bodies never shown | v0.2 | Test against 169.254.169.254 |
| Resource exhaustion | Step and run timeouts, CPU, memory and PID limits, log size cap, body size limits, queue caps, rate limits, retention that prunes old runs | 1 to 4 | Limit tests, retention test |
| Token leak | Tokens are random, stored only as hashes, scoped, expiring, and carry a recognisable prefix so secret scanners catch them | 3 | Database inspection test |
| Host-header poisoning | All links are built from the configured external URL | 1 | Test with a forged Host |

## 4. Job isolation

**Mounting the Docker socket is giving away root on that host.** Anyone who can call the Docker
API can start a privileged container with `/` mounted. No setting makes that safe.

What the design does:

- Only the runner talks to the container API. **Step containers never get the socket.**
- Each step container runs with all capabilities dropped, `no-new-privileges`, the default
  seccomp profile, CPU, memory and PID limits, a per-run network and a per-run workspace volume.
- The pipeline file cannot ask for more. There is no "privileged: true".
- The runner connects out to the server over HTTPS. It listens on nothing.
- The clone step runs inside a container with hardened git settings (section 9).

What it does not do, stated plainly:

| Limit | Consequence | What to do |
|---|---|---|
| **All-in-one mode** puts the web server and the socket in one container | A bug in the server becomes root on the host | Use it for evaluation and trusted repos. Fork PR builds cannot be enabled in this mode. The UI shows a permanent banner |
| **Containers share the host kernel** | A kernel or runtime escape from a job lands on the runner host | Run untrusted work on a dedicated runner VM that holds nothing else. Use rootless Docker or Podman so an escape lands as an unprivileged user. Set the runner's runtime to gVisor or Kata |
| **A runner sees the secrets of the jobs it runs** | A compromised runner leaks those secrets | Scope runners to projects. Never send secret-bearing jobs to a runner marked untrusted |
| **Building images inside a job** usually tempts people into socket mounts or privileged mode | We offer neither | Open design item for v0.3 (rootless BuildKit). Until then the only route is an explicit admin opt-in on a trusted runner, documented as "this job is root on that host" |
| **Network egress is open by default** | A job can reach whatever the runner host can, including cloud metadata | Firewall the runner host. Require IMDSv2 with hop limit 1 on cloud VMs |

Recommended production layout: server and runner in separate containers, runner on its own
host, rootless. Details in [ARCHITECTURE.md](ARCHITECTURE.md#deployment-layouts).

v0.1 is **not** advertised as safe for hostile code. That claim needs microVM or gVisor
isolation by default plus an external review (open question 4 in PLAN.md).

## 5. Secrets

- **At rest:** AEAD encryption under a master key, a fresh random nonce per value, and the
  secret's scope and name bound in as associated data so ciphertexts cannot be swapped between
  rows. The GitHub App key and webhook secrets are stored the same way.
- **Master key:** supplied by file or environment and never stored in the database. If none is
  given, first run generates one in the data directory. That default protects against a leaked
  database file or backup, not against theft of the whole volume. Production should mount the
  key separately. `backup` leaves the key out unless asked.
- **Write-only:** no UI or API path returns a stored value. It can only be replaced or deleted.
- **Exposure:** a step gets a secret only if it lists it, and only if server-side rules allow
  that branch and event. Fork PRs get none. Protected secrets need a protected branch or tag.
- **In transit:** secrets go to the runner only when it claims the job, over TLS.
- **On the runner host:** secrets become container environment variables. Anyone with Docker
  access on that host can read them, and Docker keeps them in container metadata until the
  runner removes the container at the end of the run.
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
- **Rotation:** a `rotate-key` command re-encrypts under a new master key. v0.3 adds short-lived
  OIDC tokens for jobs so cloud credentials need not be stored at all.

## 6. Authentication and authorisation

- **Login:** local users (Argon2id) and OIDC. OIDC uses state, nonce and PKCE (S256), checks
  issuer, audience and expiry through a maintained library, keys identities by issuer and
  subject (never email), and links to a local account only when the email is verified.
- **Sessions:** opaque random IDs, hashed at rest, rotated at login, `HttpOnly`, `Secure`,
  `SameSite=Lax`. No JWT sessions. Redirect targets after login are relative paths only.
- **Password reset:** none by email in v0.1. An admin resets from the host CLI. That removes
  the reset-token attack surface.
- **Roles, fixed:** viewer (read), operator (trigger, cancel, re-run), maintainer (secrets,
  settings, approve fork PRs), instance admin. No custom roles.
- **API tokens:** per user, scoped to projects and a role no higher than the owner's, expiring.
  Each shows when it was last used, so stale ones are easy to revoke.
- **Runner tokens:** a single-use registration token becomes a per-runner credential, stored
  hashed, scoped to projects, revocable.
- **Audit log:** append-only. Logins, secret changes (names only), role changes, runner
  registration, fork approvals with commit SHA, manual triggers, token creation. Also emitted
  as JSON on stdout for shipping to a log system.
- **No CORS headers, no debug routes.** `/metrics` (v0.2) needs a token or a separate listener.

## 7. Webhooks

1. Body size limit and rate limit before anything is parsed.
2. Signature check over the raw body with a constant-time compare: HMAC-SHA256 for GitHub
   (v0.1) and Gitea/Forgejo (v0.3), the shared-token header for GitLab (v0.3). Unsigned or
   wrong: 401, audit entry, stop.
3. Delivery ID is recorded. A repeat is dropped.
4. **The payload is a hint, not the truth.** The server then asks the forge API for the commit,
   whether the PR comes from a fork, and the pipeline file at that SHA. Trust decisions use the
   API answer, not payload fields.
5. Answer 202 quickly and do the work asynchronously.

Each connection has its own random webhook secret, generated by us and stored encrypted.

## 8. Fork and pull-request trust

| Source | Runs | Secrets | Cache | Runner |
|---|---|---|---|---|
| Push to a protected branch or tag | Automatically | Listed ones, including protected | Read and write | Trusted |
| Push or PR from a branch in the same repo | Automatically | Listed ones, **not** protected | Read and write | Trusted |
| PR from a fork | **Only after a maintainer approves that exact commit** | **None** | Read-only | Untrusted pool |

- A PR run builds the PR's head commit with the pipeline file from that commit.
- A new push to an approved fork PR needs a new approval.
- There is no mode that runs fork code with base-repository secrets. That combination is the
  root of the well-known "pwn request" class of CI attacks, so it is not offered.
- Fork runs get a read-only, single-repository checkout token that expires within the hour.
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
- The checkout token is short-lived, limited to that repository, read-only, and never written
  to `.git/config`.

## 10. Supply chain

**Ours:**

- Lockfile committed. `cargo deny` on every PR: advisories, licences, registry sources, bans.
  No git dependencies.
- A new dependency needs a stated reason in the PR. Dependency updates wait out a minimum
  release age before merging.
- No Node toolchain. The single vendored JavaScript file is checked against a recorded hash.
- Every GitHub Action pinned by full commit SHA. Workflows default to read-only tokens and never
  use `pull_request_target`. zizmor checks this on every PR.
- Base image pinned by digest. Releases are signed, carry an SBOM and a provenance attestation.
- Scanners are a supply chain too. Their versions are pinned from the pin table in the skill's
  `fallbacks.md` and bumped by reviewed PR.
- No telemetry and no update check. The server calls out only to the forge, the identity
  provider and the notification targets you configure.

**Users':**

- No plugin marketplace, so no plugin supply chain. "Plugins" are container images, isolated
  like any step.
- Image references by digest are encouraged, and an instance can require them or restrict
  registries. That policy is server-side.

## 11. How and when the security-review skill runs

The skill is [cdmx-in/security-review](https://github.com/cdmx-in/security-review)
(`/security-audit`). Scanners find, the model verifies each finding against source, one ranked
report comes out. It needs a person to start it in Claude Code, so CI runs the same scanners
deterministically and the skill runs at the gates.

| When | What | Gate |
|---|---|---|
| Every PR, in CI | gitleaks over full history (`fetch-depth: 0`), Semgrep, `cargo deny` plus osv-scanner on `Cargo.lock`, Trivy config and Hadolint on the Dockerfile, zizmor on workflows | Greenfield repo, so no baseline: every gate blocks from the first commit |
| Nightly, in CI | Canary run (planted fake key and vulnerable pin must be caught), dependency re-scan, fuzz targets | A silent scanner is a failure |
| Before merging a change to auth, secrets, webhooks, the runner or the pipeline parser | `/security-audit --diff`, with `--authz` when routes change | No confirmed High or Critical |
| End of every phase | Full `/security-audit`, with `--authz` from Phase 3 on | No confirmed High or Critical open. Secrets, SAST and dependencies all reported as assessed, none "not assessed" |
| Before every release | `/security-audit --deep --authz`, then `/security-audit-dast` against a disposable local instance | Same, plus no High from the dynamic scan |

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

## 12. Known gaps accepted for v0.1

- Not safe for hostile code on a shared kernel (section 4).
- No answer for unprivileged image builds.
- An authenticated user can still waste capacity within their project's limits.
- No disk quota per job beyond log and artifact caps.
- Side channels between jobs on one host are not addressed.
