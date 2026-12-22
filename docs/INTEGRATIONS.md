# Integrations

**Planned.** None exists yet. Versions refer to the scope table in [PLAN.md](PLAN.md#3-scope).

## How integrations work without plugins

Three mechanisms cover everything. None of them loads third-party code into the server.

| Mechanism | For | Example |
|---|---|---|
| **Built in** | Things that need the server's trust: source access, login, secrets, status reporting, deploys | GitHub App, Bitbucket token, environments |
| **A container step** | Any tool that has an image | Trivy, Terraform, kubectl, Helm, AWS CLI, Ansible, k6 |
| **API and webhooks** | Anything else, in either direction | Trigger a run with `curl`. Receive a signed event on every state change |

The rule for adding a built-in: only when it must hold a credential or make a trust decision on
the server. Otherwise it is a container step and we maintain nothing.

## Built-in integrations by release

| Area | Integration | When | Notes |
|---|---|---|---|
| **Source** | GitHub: App set up through the browser, polling for push, PR and tag, commit status | v0.1 (M1) | Short-lived tokens, no personal access token stored. The App has no webhook |
| | Bitbucket Cloud: access token, polling for push, same-repository PR and tag, commit build status | v0.1 (M4) | See the comparison below |
| | Bitbucket Cloud pull requests from forks | v0.3 | Needs short-lived tokens |
| | Gitea / Forgejo, GitLab | v0.3 | |
| | Bitbucket Data Center | Later | Different API and authentication |
| | Any git host, triggered through the API | v0.1 | Public repos first, credentials with v0.2 |
| **Change detection** | Polling, outbound only | v0.1 | The default and the only path in v0.1 |
| | Webhooks from GitHub and Bitbucket | v0.2 | Optional. A valid webhook only triggers an immediate poll |
| **Login** | Local users | v0.1 | |
| | OIDC: Keycloak, Authentik, Entra ID, Google, Okta, GitLab and others | v0.2 | One generic implementation |
| | GitHub login | v0.3 | |
| | LDAP, SAML | Not planned | Put an OIDC bridge in front |
| **Triggers** | Push, pull request, tag, manual, API | v0.1 | |
| | Manual with typed parameters, cron | v0.2 | |
| **Runners** | Native Linux binary as a systemd service, or the container image | v0.1 | amd64 and arm64. Outbound only, proxy and private CA supported |
| | `.deb` and `.rpm` packages | v0.2 | |
| | Windows and macOS | Later | Open question 10 |
| **Execution** | Docker, and Podman through its compatible API | v0.1 | Tested against both |
| | Shell on the runner host | v0.1, opt-in | For deploys and host-bound builds. No isolation, see [SECURITY.md](SECURITY.md#4-job-isolation) |
| | gVisor or Kata, through the runner's runtime setting | v0.1 | `--runtime`, built, not the default, untried with either sandbox |
| | Private registries | v0.2 | |
| | Kubernetes | Later | |
| | SSH executor, shell executor on the server | Not planned | The runner goes to the host, not the other way round |
| **Deploy** | Artifacts with SHA-256, environments mapped to runners, allowed branches, approval, redeploy | v0.1 (M3) | The target's runner pulls. Nothing connects to the target |
| | Parallel deploy to several hosts, approver must differ from author | v0.2 | |
| | Signed artifacts | v0.3 | |
| **Notifications** | Commit status on the forge | v0.1 | |
| | Slack, email (SMTP), signed generic webhook | v0.2 | The generic webhook also covers Mattermost, Discord, Teams and chat tools with compatible hooks |
| **Secrets** | Built-in encrypted store, project and environment scope | v0.1 | |
| | Short-lived OIDC tokens for jobs: AWS, GCP, Azure, Vault | v0.3 | The job fetches cloud or vault secrets itself, so no per-vendor code on the server |
| **Storage** | Local disk for logs and artifacts | v0.1 | |
| | S3-compatible | Later | |
| **Observability** | Health endpoint, JSON logs, audit events on stdout | v0.1 | Ready for any log shipper or SIEM |
| | Prometheus `/metrics` | v0.2 | |
| | OpenTelemetry traces | Later | |
| **Interfaces** | REST API with scoped tokens, `lint` command | v0.1 | |
| | CLI for run, logs and local `exec` | v0.2 | |
| **Jenkins** | Side-by-side operation, converter for declarative Jenkinsfiles, Jenkins-named variable aliases | v0.3 | Best effort. See [PLAN.md](PLAN.md#6-migrating-from-jenkins) and the feature comparison in [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md) |

## GitHub and Bitbucket Cloud side by side

Both work with outbound access only. What differs, and what is still unverified, is in
[STATUS.md](STATUS.md#what-was-actually-checked-while-planning).

| | GitHub | Bitbucket Cloud |
|---|---|---|
| Connect | Create an App from the setup page. Browser redirects and one outbound call | Paste an access token and name the workspace |
| Credential held by the server | App private key. It mints one-hour tokens | The token itself, long-lived. Use a read-only one and rotate it |
| Which credential | GitHub App | Workspace access token (Premium), repository access token, or a service account's API token. App passwords are being retired and are not supported |
| Clone credential given to a job | One repository, read-only, one hour | The connection token |
| Find changes | List branches, tags and open PRs. Unchanged answers are free (conditional requests) | Same lists. Every request counts |
| Request budget | About 5,000 an hour per installation (recalled, not re-checked) | 1,000 an hour, rolling. More only on large paid workspaces |
| Fork detection | From the pull request's head repository | Source repository differs from destination |
| Fork PRs built | After approval | Not in v0.1 |
| Build status | Commit status: pending, success, failure, error | Build status: in progress, successful, failed, stopped |
| Read the pipeline file | Contents API at the commit | Source API at the commit |

The forge interface is exactly those rows: connect, list repositories, list refs and pull
requests, read a file at a commit, clone credential, set status.

## Things people expect that are container steps, not integrations

Security scanners, SARIF upload, test reporting, deploy tools, cloud CLIs, code-quality
services, package publishing. Each is an image and a few lines of pipeline. We will publish
example pipelines rather than wrappers.

## Security rules every integration follows

- The server reaches out, nothing reaches in. If an inbound integration is added later, it is
  authenticated before parsing: signature or token, constant-time compare.
- Outbound webhooks are signed, time out, and never show the response body to users.
- Credentials for an integration are stored encrypted, like any secret, and are write-only.
- Prefer short-lived tokens over stored keys wherever the other side supports them.
- An integration never widens what a fork pull request can reach.

Detail in [SECURITY.md](SECURITY.md).
