# millgate

> **Status: planning only.** Nothing is built and nothing is measured. Every feature below is a
> plan, not a claim. See [docs/STATUS.md](docs/STATUS.md).

A small, fast, self-hosted CI/CD server and job runner, written in Rust. It aims at what teams
actually keep Jenkins for (build on push, parameterised manual jobs, scheduled jobs) without the
JVM, the plugin sprawl or the click-ops.

## What it will be

- **One static binary, one image.** `server` and `runner` are subcommands. Deploys as one
  container (all-in-one) or two (server + runner).
- **No external services.** SQLite and a data directory. No separate database, queue or cache.
- **Pipelines as data.** A short YAML file in the repo. Every step runs in a container.
- **Secure by default.** Signed webhooks only, secrets encrypted at rest and opt-in per step,
  fork pull requests wait for approval and never get secrets, no privileged containers, no
  string interpolation into shell commands.
- **Integrations without plugins.** Built in where trust is needed (forge, login,
  notifications). Everything else is a container step or a webhook.

## What it will not be

- A drop-in Jenkins replacement. It will not run Jenkinsfiles. See the migration section in
  [docs/PLAN.md](docs/PLAN.md#6-migrating-from-jenkins) and the feature-by-feature comparison in
  [docs/JENKINS_REFERENCE.md](docs/JENKINS_REFERENCE.md).
- A sandbox for hostile code in v0.1. Containers share the host kernel. See
  [docs/SECURITY.md](docs/SECURITY.md#4-job-isolation).

## Deploy target (not available yet)

Quick start, one container, for evaluation and trusted repositories:

```sh
docker run -d --name millgate -p 8080:8080 \
  -v millgate-data:/data \
  -v /var/run/docker.sock:/var/run/docker.sock \
  ghcr.io/cdmx-in/millgate:<version>
```

**Read before using this form:** mounting the Docker socket gives the server container root on
the host. It is acceptable for a trial on a throwaway machine. For anything else use the
two-container layout in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#deployment-layouts), where
the server never sees the socket.

## Proposed pipeline file (syntax not final)

```yaml
# .millgate.yml
steps:
  - name: test
    image: rust:1-slim            # pin by digest in real use
    run: cargo test --locked

  - name: deploy
    image: alpine:3
    run: ./scripts/deploy.sh
    secrets: [DEPLOY_TOKEN]       # explicit, per step
    when: { branch: main, event: push }
```

## Review this in ten minutes

| Read | To learn | Minutes |
|---|---|---|
| [docs/STATUS.md](docs/STATUS.md) | What exists (nothing), what is decided, what is pending | 1 |
| [docs/PLAN.md](docs/PLAN.md) | Scope, MVP, phases with acceptance checks, open questions | 4 |
| [docs/SECURITY.md](docs/SECURITY.md) | Threat model and the controls each phase must ship | 3 |
| [docs/TECH_STACK.md](docs/TECH_STACK.md) | Each choice, its reason, the rejected alternative | 1 |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Components, life of a run, deployment layouts | 1 |

Coming from Jenkins? [docs/JENKINS_REFERENCE.md](docs/JENKINS_REFERENCE.md) lists Jenkins
features, taken from its source, with what millgate will do about each.

Also: [CODEMAP](docs/CODEMAP.md) · [CODING_STANDARDS](docs/CODING_STANDARDS.md) ·
[INTEGRATIONS](docs/INTEGRATIONS.md) · [LESSONS](docs/LESSONS.md)

## Top risks

1. **Job isolation.** A CI server runs other people's code. Container isolation is not a hard
   boundary, and the easy deployment (Docker socket) is the dangerous one. Mitigations and the
   honest limits are in [docs/SECURITY.md](docs/SECURITY.md#4-job-isolation).
2. **Scope.** A CI server is a large product and good small ones exist (Woodpecker CI is the
   closest). The MVP is deliberately narrow. See [docs/PLAN.md](docs/PLAN.md#2-why-build-this).
3. **Building container images inside jobs** without privileged mode is unsolved in this plan
   until v0.3. See [docs/SECURITY.md](docs/SECURITY.md#4-job-isolation).

## Licence

[Apache-2.0](LICENSE).
