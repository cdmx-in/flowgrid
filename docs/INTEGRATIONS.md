# Integrations

**Planned.** None exists yet. Versions refer to the scope table in [PLAN.md](PLAN.md#3-scope).

## How integrations work without plugins

Three mechanisms cover everything. None of them loads third-party code into the server.

| Mechanism | For | Example |
|---|---|---|
| **Built in** | Things that need the server's trust: source access, login, secrets, status reporting | GitHub App, OIDC login, Slack notification |
| **A container step** | Any tool that has an image | Trivy, Terraform, kubectl, Helm, AWS CLI, Ansible, k6 |
| **API and webhooks** | Anything else, in either direction | Trigger a run with `curl`. Receive a signed event on every state change |

The rule for adding a built-in: only when it must hold a credential or make a trust decision on
the server. Otherwise it is a container step and we maintain nothing.

## Built-in integrations by release

| Area | Integration | When | Notes |
|---|---|---|---|
| **Source** | GitHub (App, one-click setup, push and PR triggers, commit status) | v0.1 | Short-lived tokens, no personal access token stored |
| | Gitea / Forgejo | v0.3 | |
| | GitLab | v0.3 | |
| | Bitbucket | Later | |
| | Any git host, triggered through the API | v0.1 | Public repos first, credentials with v0.2 |
| **Login** | Local users | v0.1 | |
| | OIDC: Keycloak, Authentik, Entra ID, Google, Okta, GitLab and others | v0.1 | One generic implementation |
| | GitHub login | v0.3 | |
| | LDAP, SAML | Not planned | Put an OIDC bridge in front |
| **Triggers** | Push, pull request, tag, manual, API | v0.1 | |
| | Manual with typed parameters, cron | v0.2 | |
| | Polling the forge when webhooks cannot reach the server | v0.2 | v0.1 if PLAN question 9 says so |
| **Notifications** | Commit status on the forge | v0.1 | |
| | Slack, email (SMTP), signed generic webhook | v0.2 | The generic webhook also covers Mattermost, Discord, Teams and chat tools with compatible hooks |
| **Secrets** | Built-in encrypted store | v0.1 | |
| | Short-lived OIDC tokens for jobs: AWS, GCP, Azure, Vault | v0.3 | The job fetches cloud or vault secrets itself, so no per-vendor code on the server |
| **Execution** | Docker, and Podman through its compatible API | v0.1 | |
| | gVisor or Kata, through the runner's runtime setting | v0.1 | Documented option, not the default |
| | Private registries | v0.2 | |
| | Kubernetes | Later | |
| | Shell or SSH executor | Not planned | No isolation |
| **Storage** | Local disk | v0.1 | |
| | S3-compatible | Later | |
| **Observability** | Health endpoint, JSON logs, audit events on stdout | v0.1 | Ready for any log shipper or SIEM |
| | Prometheus `/metrics` | v0.2 | |
| | OpenTelemetry traces | Later | |
| **Interfaces** | REST API with scoped tokens, `lint` command | v0.1 | |
| | CLI for run, logs and local `exec` | v0.2 | |
| **Jenkins** | Side-by-side operation, converter for declarative Jenkinsfiles, Jenkins-named variable aliases | v0.3 | Best effort. See [PLAN.md](PLAN.md#6-migrating-from-jenkins) and the feature comparison in [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md) |

## Things people expect that are container steps, not integrations

Security scanners, SARIF upload, test reporting, deploy tools, cloud CLIs, code-quality
services, package publishing. Each is an image and a few lines of pipeline. We will publish
example pipelines rather than wrappers.

## Security rules every integration follows

- Inbound requests are authenticated before parsing: signature or token, constant-time compare.
- Outbound webhooks are signed, time out, and never show the response body to users.
- Credentials for an integration are stored encrypted, like any secret, and are write-only.
- Prefer short-lived tokens over stored keys wherever the other side supports them.
- An integration never widens what a fork pull request can reach.

Detail in [SECURITY.md](SECURITY.md).
