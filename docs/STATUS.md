# Status

Last updated: 2026-12-22

## One line

**Planning only. No code, no release, no measurements.**

## What exists

| Item | State |
|---|---|
| Planning documents (this folder) | Drafted, awaiting review. Second pass done against Jenkins source |
| Jenkins feature inventory | [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md), from source, with a verdict per feature |
| Product name | millgate |
| Public repository | [cdmx-in/millgate](https://github.com/cdmx-in/millgate) |
| Source code | None |
| Builds, images, releases | None |
| Tests | None |
| Performance numbers | None. Everything in [PLAN.md](PLAN.md#4-targets-not-measured) is a target |
| Security review of the product | Not possible yet, there is nothing to scan |

## Decided

- Name: millgate. Build rather than adopt Woodpecker. Licence: Apache-2.0.
- Language: stable Rust, with mature crates. See [TECH_STACK.md](TECH_STACK.md).
- Shape: one binary, one image, SQLite, container steps, 1 or 2 long-running containers.
- No in-process plugin system. No Jenkinsfile runtime.
- Security controls are designed in per phase, see [SECURITY.md](SECURITY.md).

## Pending the user

Questions 4 to 9 in [PLAN.md](PLAN.md#7-open-questions). Each has a default and none blocks.
Question 9 is new: can the forge reach the server with webhooks?

## What was actually checked while planning

- **Name collisions (2026-12-22):** crates.io and npm exact-name lookups, a GitHub repository
  name search sorted by stars, and one web search per group of names for a CI product of that
  name. Not checked: trademarks, domains, PyPI, Homebrew. Docker Hub lookups were inconclusive.
- **Crate maintenance (2026-12-22):** latest release date on crates.io for the main crates
  named in TECH_STACK.md. Not checked: RustSec advisories, licences, transitive dependency
  counts. Phase 0 does that with `cargo deny`.
- **Security skill:** [cdmx-in/security-review](https://github.com/cdmx-in/security-review)
  was read as design reference. It has **not been run** against this project.
- **Jenkins source (2026-12-22):** shallow clones of Jenkins core and 12 plugins were read by
  directory listing, class documentation, field and endpoint names and targeted searches.
  Not whole files, not tests, not UI templates. Nothing was built or run. The plugin
  ecosystem is far larger: the steps `timeout`, `retry`, `stash`, `input`, `checkout`, the
  Groovy sandbox, folders, shared libraries, JUnit, mail and every login plugin were **not
  read**. Commits and the full list are in [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md).

## What the Jenkins pass changed

- **Moved into v0.1:** dependency cache, shallow clone, global retention. Reasons in
  [PLAN.md](PLAN.md#3-scope).
- **Defined for v0.1, previously unspecified:** a PR builds its head commit, built-in
  variables, the reason a run is waiting, forced kill on cancel, runner drain and removal of
  leftovers, non-root images writing to the workspace, per-step timeout, runner capacity and
  labels, API back-off, the full list of masked secret forms.
- **Added to v0.2:** steps on failure or always, approval before a protected pipeline,
  several pipelines per project, secret files, polling, and smaller items in the scope table.
- **Added to v0.3:** parallel steps (was "later"), PR merge builds, trust by write permission.
- **Corrected in LESSONS.md:** the agent-connection claim, and each Jenkins row is now marked
  as checked against source or only recalled.
- **Honest effect on size:** v0.1 grew by three small features and about ten acceptance
  checks. v0.2 is now too large for one release and will ship in slices.

## Top risks right now

1. Job isolation and the Docker socket ([SECURITY.md](SECURITY.md#4-job-isolation)).
2. Scope creep past the MVP ([PLAN.md](PLAN.md#3-scope)). The Jenkins pass added to every
   release, which makes this risk larger, not smaller.
3. No answer yet for building container images inside unprivileged jobs.

## Phase tracker

| Phase | Name | State |
|---|---|---|
| 0 | Repository and guardrails | In progress: docs published; skeleton and CI not started |
| 1 | Walking skeleton | Not started |
| 2 | Pipelines as code + GitHub | Not started |
| 3 | Secrets, roles, fork trust | Not started |
| 4 | v0.1 release | Not started |

## Security review log

| Date | Commit | Scope | Tools OK / broken / missing | Open High or Critical |
|---|---|---|---|---|
| none yet | | | | |

## How to keep this file honest

Update it in the same pull request that changes the state. A phase is "done" only when every
acceptance check in PLAN.md is ticked. Numbers go here only with the method and hardware used.
