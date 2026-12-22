# Code map

**PLANNED LAYOUT. None of these files exist.** Remove the "planned" mark from a line in the
same pull request that creates the file. If a file moves, this map moves with it.

One Cargo package, one binary. Modules stay single files until one passes roughly 500 lines.

```
millgate/
├── README.md
├── SECURITY.md                 disclosure policy, points to docs/SECURITY.md
├── LICENSE
├── Cargo.toml  Cargo.lock      one package, lockfile committed
├── rust-toolchain.toml         pinned stable toolchain
├── deny.toml                   cargo-deny policy
├── Dockerfile                  multi-stage, static binary on distroless
├── compose.yaml                two-container layout
├── migrations/                 forward-only SQL
├── src/
│   ├── main.rs                 subcommands: server, runner, lint, backup
│   ├── config.rs               flags and environment into one typed Config
│   ├── db.rs                   pool, migrations, transaction helper
│   ├── pipeline.rs          ★  YAML into a typed Pipeline, validation, errors with line numbers
│   ├── secrets.rs           ★  seal and open, key loading, exposure rules
│   ├── mask.rs              ★  log masking, used by runner and server
│   ├── forge/
│   │   └── github.rs        ★  App auth, file at SHA, commit status
│   ├── server/
│   │   ├── mod.rs              router, middleware: limits, headers, origin check
│   │   ├── auth.rs          ★  sessions, local login, OIDC, API tokens, role extractors
│   │   ├── webhook.rs       ★  signature check, dedupe, enqueue
│   │   ├── ui.rs               HTML handlers
│   │   ├── api.rs              /api/v1 JSON handlers
│   │   ├── runner_api.rs    ★  claim, logs and status endpoints for runners
│   │   ├── queue.rs            run state machine and leases
│   │   ├── logs.rs             log files, SSE fan-out, retention pruning
│   │   └── audit.rs            append-only audit events
│   └── runner/
│       ├── mod.rs              poll loop, lease renewal, drain, removal of leftovers
│       ├── docker.rs        ★  network, workspace and cache volumes, step containers, limits
│       └── clone.rs         ★  the fixed, hardened clone step
├── templates/                  HTML templates
├── static/                     htmx (vendored, hash recorded), one stylesheet
├── fuzz/                       fuzz targets: pipeline, webhook, mask
├── tests/                      integration: real containers, role matrix, webhook signatures
├── .github/workflows/          ci, nightly (canary, fuzz, re-scan), release
└── docs/                       these documents (listed below)
```

## Documents

| File | Holds |
|---|---|
| `README.md` | What it is, deploy target, review entry point |
| `docs/STATUS.md` | What exists and what is decided |
| `docs/PLAN.md` | Scope, phases with acceptance checks, open questions |
| `docs/SECURITY.md` | Threat model and controls |
| `docs/ARCHITECTURE.md` | Components, life of a run, what survives what |
| `docs/TECH_STACK.md` | Choices and rejected alternatives |
| `docs/INTEGRATIONS.md` | Built-in integrations by release |
| `docs/JENKINS_REFERENCE.md` | Jenkins features from its source, with a verdict for each |
| `docs/LESSONS.md` | Prior art and our own lessons |
| `docs/CODING_STANDARDS.md` | Rules for code and reviews |
| `docs/CODEMAP.md` | This file |

## ★ Security-critical modules

A change to a starred file needs: a second reviewer, a test for the refusing case (bad
signature, missing role, masked output), and for parsers a fuzz target. It also triggers the
`/security-audit --diff` step in [SECURITY.md](SECURITY.md#11-how-and-when-the-security-review-skill-runs).

## Where things go

| If you are adding | It goes in |
|---|---|
| A new route | `server/ui.rs` or `server/api.rs`, with a role extractor in its signature |
| A second forge | `forge/<name>.rs`. Extract the shared trait then, not before |
| A notification channel (v0.2) | One file under `server/notify/` |
| A database change | A new numbered file in `migrations/`. Never edit an old one |
| A new subcommand | `main.rs`, and ask first whether it is needed |

## Not in the tree on purpose

No `plugins/`, no `common/` or `utils/` grab-bag, no workspace of crates, no frontend build
directory, no generated API client.
