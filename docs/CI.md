# CI

What runs on a pull request and on a schedule, how Copilot review is set up, and how to update what is
pinned. The workflows are in `.github/workflows/`. A workflow change is checked by `zizmor` (in `ci.yml`).

## The workflows

| File | When | What it does |
|---|---|---|
| `ci.yml` | pull request, manual; nightly `scan` and `canary`, plus `fuzz` on Sunday | `test` (fmt, clippy, tests, the 600,000-row audit test alone), `web` (type check, UI rules, build, `npm audit`), `scan` (cargo-deny, gitleaks, osv-scanner, Semgrep, Trivy, Hadolint, zizmor), `canary` (each scanner must fail on a planted problem), `packages` (static binary, non-root image, runner `.deb` and `.rpm`, install script in five distributions), `fuzz` (Sunday only) |
| `gitleaks.yml` | pull request, push to `main` | gitleaks on the whole history and on the files as they are, with the release binary (no licence, no third-party action), and a canary |
| `copilot-review.yml` | pull request opened, reopened, ready for review; manual | Asks Copilot for a code review. Advice only: a refusal is a warning, never a red check |

`ci.yml` also scans the history with gitleaks, from the container image. Both use the same version
and the same `.github/gitleaks.toml`, so they agree. `gitleaks.yml` adds the scan of the files as
they are, and a failing check named `gitleaks` that a branch rule can require.

## Copilot code review

### The instruction files

Copilot code review reads these, from the pull request's head branch, and **only the first 4,000
characters of each file**. Every file here is under 3,800 characters, the most important rules first.

| File | For |
|---|---|
| `.github/copilot-instructions.md` | the whole repository: what Flowgrid is, security first, data, UI, tests, what not to nitpick |
| `.github/instructions/rust-server.instructions.md` | `src/server/**/*.rs` |
| `.github/instructions/runner.instructions.md` | `src/runner/**/*.rs` |
| `.github/instructions/database.instructions.md` | `migrations/**/*.sql` and the query modules |
| `.github/instructions/web.instructions.md` | `web/src/**` (`.ts`, `.tsx`, `.css`) |
| `.github/instructions/packaging.instructions.md` | `packaging/**`, `Dockerfile`, workflows, `src/server/install*` |

The names and the `applyTo` front matter follow GitHub's documentation (checked 2026-12-23): a
path-specific file is `NAME.instructions.md` under `.github/instructions/`, and `applyTo` takes
globs separated by commas, with no spaces. The documentation does not show brace globs
(`*.{ts,tsx}`), so the lists are written out. The 4,000-character limit is not in the pages that
were read; it comes from the brief for this work, so it is kept.

The rules in them are copied from `docs/CODING_STANDARDS.md` and `docs/SECURITY.md`, and checked
against the code. When one of those changes, change the instruction file in the same pull request.

### Two settings that only an admin can make

The agent that wrote this could not read or change either one. Each is done once.

**(a) Copilot code review enabled.** An organization owner (or an enterprise admin, where the
policy is set there) enables Copilot code review for the organization, in its Copilot settings, and the
repository must be covered. GitHub's page says that members without a licence are covered only when
this is enabled. Without it every route below fails. The exact menu names change, and were not checked.

**(b) The ruleset that requests a review by itself.** This is the better route, since GitHub does
the work and it can also review each push.

1. Repository, **Settings**.
2. Left sidebar, under "Code, planning, and automation": **Rules**, then **Rulesets** (GitHub's page
   says to click **Rulesets** and then **Rulesets** again, so the label depends on the layout).
3. **New ruleset**, then **New branch ruleset**.
4. Name it, for example `copilot-review`. Set **Enforcement status** to **Active**.
5. **Target branches**: **Add target**, **Include default branch**.
6. Under **Branch rules**, tick **Automatically request Copilot code review**.
7. Optional: **Review new pushes** (a review on each push) and **Review draft pull requests**.
8. **Create**.

For every repository of the organization, do the same at the organization: **Settings**,
**Repository**, **Rulesets**, and choose the target repositories.

### The workflow, and why it is the way it is

`copilot-review.yml` calls GitHub's documented endpoint
`POST /repos/{owner}/{repo}/pulls/{number}/copilot-code-review`. It needs the `pull-requests: write`
permission, and GitHub App installation tokens are listed as supported. It was chosen over
`gh pr edit --add-reviewer @copilot` (documented for a person signed in to the CLI with Copilot
access, not for a workflow) and over `requested_reviewers` (the endpoint page takes user logins and
teams; a search result mentioned the login `copilot-pull-request-reviewer[bot]` there, which was not
confirmed on the endpoint's own page). The dedicated endpoint is the one that GitHub documents for
this, with a permission and an HTTP 409 for "already pending". The workflow has no checkout, no `pull_request_target`, `permissions: {}` at the top and
`pull-requests: write` on the one job. It skips forks, Dependabot and drafts, and a pull request
that already has a pending review (HTTP 409).

**Not verified, because it cannot be tried from here:**

- Whether the workflow's own `GITHUB_TOKEN` is accepted by that endpoint. GitHub's pages do not
  say. If it is refused, the run ends with a warning that names the token, and no review is made.
- Who is billed for a review that is requested by `github-actions[bot]`.
- That the `X-GitHub-Api-Version: 2026-03-10` header, which GitHub's example uses, is accepted.

**If the default token is refused**, make a fine-grained personal access token of a user who has
Copilot access, limited to this repository with **Pull requests: Read and write**, and store it as
the repository secret **`COPILOT_REVIEW_TOKEN`** (Settings, Secrets and variables, Actions). The
workflow uses it when it exists and names which token it used. Rotate it as any token: set an expiry.
If setting (b) is on, the workflow is redundant for new pull requests (it will mostly find a
review already pending). Keep it for **Run workflow** with a pull request number, to ask again.

## gitleaks

The configuration, `.github/gitleaks.toml`, keeps every default rule and adds three narrow
exceptions. They exist because the merged tree holds test fixtures that are shaped like secrets
(21 findings, none a real credential): the Jenkins importer's own secret-scanner vectors and their
golden files, a placeholder token in the web and shipper tests, and the password generator's alphabet.
Each is limited to named files and named rules, and a planted key anywhere else, or of another
rule in the same files, is still found (tested). A new exception needs a reason in its entry.

Run it locally, with a binary from the release page (check its SHA-256 as `gitleaks.yml` does), or
the pinned image of `ci.yml`:

```sh
gitleaks git --config .github/gitleaks.toml --redact --no-banner -v .   # every commit
gitleaks dir --config .github/gitleaks.toml --redact --no-banner -v .   # the files as they are
docker run --rm -v "$PWD:/repo:ro" ghcr.io/gitleaks/gitleaks:v8.30.1@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f git --config /repo/.github/gitleaks.toml --redact --no-banner /repo
```

Always `--redact`. `gitleaks dir` also reads `target/` and `web/node_modules/` in a working copy that
has been built, which is slow and noisy: run it on a clean checkout. **On a finding, the secret is
leaked: revoke it first**, then remove it (history included), and only then think of an exception.

## Pinned versions, and how to update them

One pull request per bump, with the scanners passing. Nothing is pinned by a tag alone.

| What | Where | How |
|---|---|---|
| Actions (`checkout`, `upload-artifact`) | `uses:` lines, with the version in a comment | Take the commit of the new tag from the action's repository (`git ls-remote --tags URL 'vX.Y.Z*'`: take the commit on the `^{}` line when there is one, not the tag object), put it in all files, change the comment |
| gitleaks | `GITLEAKS` and `GITLEAKS_SHA256` in `gitleaks.yml`, and `GITLEAKS` image in `ci.yml` | New release; the tarball's SHA-256 is in the release's `gitleaks_X.Y.Z_checksums.txt`; the image digest from `docker buildx imagetools inspect` |
| Other scanners, nfpm, Node, base images | `env:` of `ci.yml` and the `Dockerfile` | Version and digest together; Node is the same image in both |
| cargo-deny | `CARGO_DENY`, `CARGO_DENY_SHA256` in `ci.yml` | Checksum from the release |
| Rust | `rust-toolchain.toml`, the `Dockerfile` | Both together |

Lint a workflow change before pushing, with `actionlint` (it runs `shellcheck` on `run:` blocks when
that is installed) and `zizmor`. Use release binaries from GitHub and check their checksums. In this
work: actionlint 1.7.12, shellcheck 0.12.0, zizmor 1.33.1 (the version `ci.yml` runs):

```sh
actionlint
zizmor .github/          # add --offline when there is no GH_TOKEN: it then skips the online audits
```

## Left for a person

- Settings (a) and (b) above.
- `COPILOT_REVIEW_TOKEN`, only if the first run of `copilot-review.yml` warns that the token is refused.
- Make `gitleaks` and the `ci` jobs required checks of the `main` branch rule, if they are not.
- Look at the first pull request after this lands: the review request and the scans have only been
  tried against stand-ins, not on GitHub.
