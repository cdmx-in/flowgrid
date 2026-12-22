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
│   │   ├── logs.rs             log files and SSE fan-out
│   │   └── audit.rs            append-only audit events
│   └── runner/
│       ├── mod.rs              poll loop, lease renewal
│       ├── docker.rs        ★  network, volume, step containers, limits
│       └── clone.rs         ★  the fixed, hardened clone step
├── templates/                  HTML templates
├── static/                     htmx (vendored, hash recorded), one stylesheet
├── fuzz/                       fuzz targets: pipeline, webhook, mask
├── tests/                      integration: real containers, role matrix, webhook signatures
├── .github/workflows/          ci, nightly (canary, fuzz, re-scan), release
└── docs/                       these documents
```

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
