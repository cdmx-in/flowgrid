# Security policy

**Status:** MillGate is pre-release. There is no released version and no supported version yet: only
the `main` branch is looked at, and anything on it can change. It is built and tested, but almost
all of it against local fakes of GitHub, Bitbucket, an OpenID Connect provider and OpenSearch (see
[docs/STATUS.md](docs/STATUS.md)). Do not put it in front of the internet or on a host that holds
anything you cannot lose.

## Reporting a vulnerability

Use GitHub's **private vulnerability reporting** on this repository: the Security tab, then "Report
a vulnerability". Please do not open a public issue, pull request or discussion for a suspected
vulnerability.

Private vulnerability reporting is a repository setting, and **the repository admin has to enable
it** (Settings, Code security). Until it is on, the button is not there. If you cannot see it, open
a public issue that says only that you have a security matter and no private channel to send it
through, with no details, and a maintainer will start one with you.

Please include what you found, how to reproduce it, and the version or commit. Do not include real
secrets or real data in the report.

There is no bug bounty, no promised response time and no fix deadline: this is a pre-release
project, and answers come when a maintainer can give them.

## Design

The threat model, and what each control is meant to stop, is in [docs/SECURITY.md](docs/SECURITY.md).
What is claimed there is a claim: the list below says how far each part has been checked.

## What has and has not been checked

Checked, by automated tests that run in CI and against local fakes of the outside systems
([docs/STATUS.md](docs/STATUS.md) has the detail and the counts):

- One gate decides every route (public, runner, any user, admin, project role). A test calls every
  route as every kind of caller. A token never does more than its user, and a read token never
  writes.
- Passwords (Argon2), sessions, the same-origin check on every state change, the sign-in limit,
  API tokens (only a hash is kept), webhook signatures (HMAC over the raw body, constant-time
  compare), OpenID Connect state, nonce, PKCE and token checks, secrets sealed at rest
  (AES-256-GCM), the hash-chained audit log, and the data layer that limits every query to the
  projects the caller may see.
- The parsers of outside input (the pipeline file, forge answers, ID tokens, Jenkins XML and Groovy)
  have size, depth and count limits. The first three have fuzz targets and a nightly CI job, which
  has not been seen to run yet.
- The scanners named in [docs/STATUS.md](docs/STATUS.md#security-audit-2026-12-23) found no known
  vulnerability in the Rust or npm dependencies and no secret in the tree or the history, and the
  findings of the audit of 2026-12-23 are fixed or listed there.

**Not checked, and do not assume:**

- Nothing has been tested against real GitHub with a real App, real Bitbucket Cloud, a real
  OpenID Connect provider, a real mail server or Chat space, or a real OpenSearch beyond the one
  version named in the status file. A fake can share our misreadings of a documentation.
- The runner packages are **not signed**, and the install script checks them against a checksum
  that comes from the same server: it catches a damaged download, not a hostile server.
- The runner runs as root on the build host, and a step container is only as isolated as Docker
  makes it. gVisor and Kata were not tried. Network egress from a step is open.
- The runner's systemd unit was never started under systemd, and the server's unit is not
  packaged. Real multi-user load was not measured. Behind a reverse proxy every client shares the
  proxy's address, so the per-address limits (sign-in, single sign-on, install downloads) are then
  shared by everyone.
- No independent penetration test and no third-party review has been done. The audits so far are
  by the authors, with scanners and review; a clean scan is not evidence of security.
