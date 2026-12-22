# millgate

> **Status: planning only.** Nothing is built and nothing is measured. Every feature below is a
> plan, not a claim. See [docs/STATUS.md](docs/STATUS.md).

A small, fast, self-hosted CI/CD server and job runner, written in Rust. It aims at what teams
actually keep Jenkins for (build on push, deploy to their own hosts, manual and scheduled
jobs) without the JVM, the plugin sprawl or the click-ops.

## What it will be

- **One static binary.** `server` and `runner` are subcommands. Run it under systemd or as a
  container.
- **Works behind a firewall.** Nothing connects in. The server polls GitHub and Bitbucket
  Cloud, and runners call the server.
- **Runners you install like GitLab Runner.** Copy the binary to a host, register it with a
  token, enable the service.
- **Build, then deploy to your own hosts.** A runner on the target pulls the artifact,
  verifies its checksum and runs the deploy, gated by environment, branch and approval.
- **No external services.** SQLite and a data directory. No separate database, queue or cache.
- **Pipelines as data.** A short YAML file in the repo. Build steps run in containers.
- **Secure by default.** Secrets encrypted at rest and opt-in per step, fork pull requests
  wait for approval and never get secrets, no privileged containers, no string interpolation
  into shell commands.
- **Integrations without plugins.** Built in where trust is needed (forge, login,
  notifications). Everything else is a container step or a webhook.

## What it will not be

- A drop-in Jenkins replacement. It will not run Jenkinsfiles. See the migration section in
  [docs/PLAN.md](docs/PLAN.md#6-migrating-from-jenkins) and the feature-by-feature comparison in
  [docs/JENKINS_REFERENCE.md](docs/JENKINS_REFERENCE.md).
- A sandbox for hostile code in v0.1. Containers share the host kernel. See
  [docs/SECURITY.md](docs/SECURITY.md#4-job-isolation).

## Deploy target (not available yet)

Trial, one container, on a throwaway machine:

```sh
docker run -d --name millgate -p 8080:8080 \
  -v millgate-data:/data \
  -v /var/run/docker.sock:/var/run/docker.sock \
  ghcr.io/cdmx-in/millgate:<version>
```

**Read before using this form:** mounting the Docker socket gives the server container root on
the host. It is for evaluation only.

Real use: the server on one host, and a runner on each build or target host. No inbound port
is needed on any of them from the internet, and none at all on a runner.

```sh
# on each runner host, after verifying the download's checksum
sudo install -m 0755 millgate /usr/local/bin/millgate
sudo millgate runner register --server https://millgate.example.internal --token <token>
sudo systemctl enable --now millgate-runner   # register also installs the service unit
```

Layouts and their risks are in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#deployment-layouts).

## Proposed pipeline file (syntax not final)

```yaml
# .millgate.yml
steps:
  - name: test
    image: rust:1-slim            # pin by digest in real use
    run: cargo test --locked

  - name: build
    image: rust:1-slim
    run: cargo build --release --locked
    secrets: [REGISTRY_TOKEN]     # explicit, per step
    artifacts: [target/release/app, deploy/]

deploy:
  - environment: staging          # which hosts, branches and approvals: set on the server
    run: ./deploy/install.sh      # runs on the target host, in the unpacked artifact
  - environment: production
    run: ./deploy/install.sh
```

## Review this in ten minutes

| Read | To learn | Minutes |
|---|---|---|
| [docs/STATUS.md](docs/STATUS.md) | What exists (nothing), what is decided, what is pending | 1 |
| [docs/PLAN.md](docs/PLAN.md) | Scope, four milestones, phases with acceptance checks, open questions | 4 |
| [docs/SECURITY.md](docs/SECURITY.md) | Threat model and the controls each phase must ship | 3 |
| [docs/TECH_STACK.md](docs/TECH_STACK.md) | Each choice, its reason, the rejected alternative | 1 |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Components, network, runners, life of a run and a deploy | 1 |

Coming from Jenkins? [docs/JENKINS_REFERENCE.md](docs/JENKINS_REFERENCE.md) lists Jenkins
features, taken from its source, with what millgate will do about each.

Also: [CODEMAP](docs/CODEMAP.md) · [CODING_STANDARDS](docs/CODING_STANDARDS.md) ·
[INTEGRATIONS](docs/INTEGRATIONS.md) · [LESSONS](docs/LESSONS.md)

## Top risks

1. **Job isolation.** A CI server runs other people's code. Container isolation is not a hard
   boundary, and the shell executor used for deploys is no boundary at all: a deploy job is a
   shell on that host. Guardrails and honest limits are in
   [docs/SECURITY.md](docs/SECURITY.md#4-job-isolation).
2. **Scope.** v0.1 is about twice the size of the first plan, so it ships as four milestones.
   Good small CI servers exist (Woodpecker CI is the closest). See
   [docs/PLAN.md](docs/PLAN.md#3-scope).
3. **Polling has limits.** Changes are noticed up to a poll interval late, and Bitbucket Cloud
   allows 1,000 API requests an hour, which bounds how fast many repositories can be watched.
4. **Building container images inside jobs** without privileged mode is unsolved in this plan
   until v0.3.

## Licence

[Apache-2.0](LICENSE).
