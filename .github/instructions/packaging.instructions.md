---
applyTo: "packaging/**,Dockerfile,.dockerignore,.github/workflows/**,src/server/install*"
---
# Packaging, install script, image and CI

The server serves the runner to hosts that have none, so a flaw here reaches production hosts.
Threat model: `docs/SECURITY.md`, "Runner install files and packages".

## Workflows (`.github/workflows/`)

- `permissions` is least privilege: `contents: read` or `{}` at the top, wider only on the job
  that needs it. No `pull_request_target` that checks out or runs pull request code.
- Every `uses:` is pinned by full commit SHA with the version in a comment. Every container image
  and tool download is pinned by digest or checked against a recorded SHA-256.
- `persist-credentials: false` on checkout. No secret is echoed or written to a log or artifact.
- Untrusted values (branch names, titles, inputs) reach a script through `env:`, never by
  `${{ }}` inside `run:`.
- A new scanner gets a canary job, as in `ci.yml`, that proves it fails on a planted problem.
  A suppression has a reason and an expiry on the same line. zizmor must pass.

## Image (`Dockerfile`)

- Base images pinned by digest. The final image is static, has no shell, and runs as `65532`.
- Nothing that builds from the network without a lockfile (`--locked`, `npm ci --ignore-scripts`).
- Builds are reproducible: timestamps come from `SOURCE_DATE_EPOCH`.

## Install script and packages

- `install_runner.sh`: every command is inside a function and the last line calls them, so a
  cut-off download runs nothing. It is POSIX `sh`, and shellcheck passes with `-S style`.
- Downloads are https only (loopback http for a trial), with `curl -q`, and their SHA-256 is checked
  before anything is installed. No `wget` fallback. An older package never replaces a newer one.
- The server address comes only from `MILLGATE_EXTERNAL_URL` and passes the character-set check.
  Never from `Host`, and never spliced into the script unchecked.
- The registration token goes in the environment, not a command line. No `sudo -E`.
- A package never starts or enables the service, has no hard dependency on a container runtime, and
  never contains `runner.json` or any credential.
- Packages are unsigned and say so. Do not claim integrity beyond the connection to the server.

## Tests

The install script is tested in Ubuntu, Debian, Rocky, Alma and Alpine (`tests/install/`) and
against a fake server. A change to the script updates those scenarios.
