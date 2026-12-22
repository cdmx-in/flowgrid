# Status

Last updated: 2026-12-22

## One line

**Planning only. No code, no release, no measurements.**

## What exists

| Item | State |
|---|---|
| Planning documents (this folder) | Drafted, awaiting review |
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

Questions 4 to 8 in [PLAN.md](PLAN.md#7-open-questions). Each has a default and none blocks.

## What was actually checked while planning

- **Name collisions (2026-12-22):** crates.io and npm exact-name lookups, a GitHub repository
  name search sorted by stars, and one web search per group of names for a CI product of that
  name. Not checked: trademarks, domains, PyPI, Homebrew. Docker Hub lookups were inconclusive.
- **Crate maintenance (2026-12-22):** latest release date on crates.io for the main crates
  named in TECH_STACK.md. Not checked: RustSec advisories, licences, transitive dependency
  counts. Phase 0 does that with `cargo deny`.
- **Security skill:** [cdmx-in/security-review](https://github.com/cdmx-in/security-review)
  was read as design reference. It has **not been run** against this project.

## Top risks right now

1. Job isolation and the Docker socket ([SECURITY.md](SECURITY.md#4-job-isolation)).
2. Scope creep past the MVP ([PLAN.md](PLAN.md#3-scope)).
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
