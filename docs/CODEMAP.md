# Code map

**Lines marked ✓ exist. Everything else is planned.** Add the mark in the same pull request that
creates the file. If a file moves, this map moves with it.

One Cargo package, one binary. Modules stay single files until one passes roughly 500 lines.

```
millgate/
├── README.md                   ✓
├── SECURITY.md                 ✓ disclosure policy, points to docs/SECURITY.md
├── LICENSE                     ✓
├── Cargo.toml  Cargo.lock      ✓ one package, lockfile committed
├── rust-toolchain.toml         ✓ pinned stable toolchain
├── deny.toml                   ✓ cargo-deny policy
├── Dockerfile                  ✓ multi-stage, static binary on distroless
├── .gitignore  .dockerignore   ✓
├── compose.yaml                server and one container runner, for small installs
├── packaging/
│   ├── millgate-server.service ✓ systemd unit for the server
│   └── millgate-runner.service ✓ systemd unit for a native runner
├── migrations/                 ✓ forward-only SQL
├── .sqlx/                      ✓ checked query data, so builds need no database
├── src/
│   ├── main.rs                 ✓ subcommands: server, runner (register, run), lint and backup (not implemented)
│   ├── protocol.rs             ✓ messages between server and runner, protocol version, size caps
│   ├── pipeline.rs          ★  YAML into a typed Pipeline (steps, deploy), validation, errors with line numbers
│   ├── secrets.rs           ★  seal and open, key loading, exposure rules
│   ├── mask.rs              ★  log masking, used by runner and server
│   ├── archive.rs           ★  pack and safely unpack an artifact, SHA-256
│   ├── forge/
│   │   ├── mod.rs              the forge interface: list repos, refs and PRs, read a file, clone credential, set status
│   │   ├── github.rs        ★  App auth through the browser flow, conditional requests
│   │   └── bitbucket.rs     ★  access token, request budget (Phase 5)
│   ├── server/
│   │   ├── mod.rs              ✓ options, database, router, limits, headers, origin check, route-table test
│   │   ├── auth.rs          ★  ✓ passwords, tokens, sessions, the Admin and Runner extractors
│   │   ├── poll.rs          ★  poll loop, diff against last-seen refs, one run per change, back-off
│   │   ├── ui.rs               ✓ HTML handlers and the log event stream
│   │   ├── api.rs              /api/v1 JSON handlers
│   │   ├── runner_api.rs    ★  ✓ register, claim, heartbeat, logs, status, version check
│   │   ├── queue.rs         ★  ✓ run states, leases, which runner may take which run
│   │   ├── deploy.rs        ★  environments, allowed branches, approvals, deployment records
│   │   ├── artifacts.rs        artifact files and digests
│   │   ├── logs.rs             ✓ log files and their cap
│   │   └── audit.rs            append-only audit events
│   └── runner/
│       ├── mod.rs              ✓ register, claim loop, heartbeat, drain
│       ├── docker.rs        ★  ✓ container executor: network, workspace volume, limits, cleanup
│       ├── shell.rs         ★  shell executor: job user, clean environment, process cleanup
│       └── clone.rs         ★  ✓ the fixed, hardened clone step
├── templates/                  ✓ HTML templates
├── static/                     ✓ one script (live log) and one stylesheet
├── fuzz/                       fuzz targets: pipeline, forge answers, archive, mask
├── tests/                      ✓ e2e.rs: real containers. Planned: role matrix, deploy flow
├── .github/workflows/          ✓ ci (scans, canary, images; also nightly). Planned: fuzz, release
└── docs/                       ✓ these documents (listed below)
```

Not in v0.1: `server/webhook.rs` (v0.2, it will only call into `poll.rs`) and OIDC in
`auth.rs` (v0.2).

## Documents

| File | Holds |
|---|---|
| `README.md` | What it is, deploy target, review entry point |
| `docs/STATUS.md` | What exists and what is decided |
| `docs/PLAN.md` | Scope, four milestones, phases with acceptance checks, open questions |
| `docs/SECURITY.md` | Threat model and controls |
| `docs/ARCHITECTURE.md` | Components, network, runners, life of a run and a deploy, what survives what |
| `docs/TECH_STACK.md` | Choices and rejected alternatives |
| `docs/INTEGRATIONS.md` | Built-in integrations by release, GitHub and Bitbucket compared |
| `docs/JENKINS_REFERENCE.md` | Jenkins features from its source, with a verdict for each |
| `docs/LESSONS.md` | Prior art and our own lessons |
| `docs/CODING_STANDARDS.md` | Rules for code and reviews |
| `docs/CODEMAP.md` | This file |

## ★ Security-critical modules

A change to a starred file needs: a second reviewer, a test for the refusing case (wrong
digest, missing role, untrusted run offered to a shell runner, masked output), and for parsers
a fuzz target. It also triggers the
`/security-audit --diff` step in [SECURITY.md](SECURITY.md#11-how-and-when-the-security-review-skill-runs).

## Where things go

| If you are adding | It goes in |
|---|---|
| A new route | `server/ui.rs` or `server/api.rs`, with a role extractor in its signature |
| A third forge | `forge/<name>.rs`, implementing the interface in `forge/mod.rs`. Do not widen the interface for one forge |
| A third executor | `runner/<name>.rs`. Ask first whether it is needed |
| A notification channel (v0.2) | One file under `server/notify/` |
| A database change | A new numbered file in `migrations/`. Never edit an old one |
| A new subcommand | `main.rs`, and ask first whether it is needed |

## Not in the tree on purpose

No `plugins/`, no `common/` or `utils/` grab-bag, no workspace of crates, no frontend build
directory, no generated API client.
