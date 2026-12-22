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
├── build.rs                    ✓ embeds web/dist, or a placeholder page when it was not built
├── Dockerfile                  ✓ UI (Node), then static binary on distroless
├── .gitignore  .dockerignore   ✓
├── compose.yaml                server and one container runner, for small installs
├── packaging/
│   ├── millgate-server.service ✓ systemd unit for the server
│   └── millgate-runner.service ✓ systemd unit for a native runner
├── migrations/                 ✓ forward-only SQL
├── .sqlx/                      ✓ checked query data, so builds need no database
├── src/
│   ├── main.rs                 ✓ subcommands: server, runner (register, run), lint; backup (not implemented)
│   ├── protocol.rs             ✓ messages between server and runner, protocol version, size caps
│   ├── pipeline.rs          ★  ✓ YAML into a typed Pipeline, strict subset, errors with line numbers
│   ├── secrets.rs           ★  ✓ seal and open, key loading. Exposure rules later
│   ├── mask.rs              ★  log masking, used by runner and server
│   ├── archive.rs           ★  pack and safely unpack an artifact, SHA-256
│   ├── forge/
│   │   ├── mod.rs              ✓ module list. The forge interface comes with Bitbucket (Phase 5)
│   │   ├── answers.rs       ★  ✓ what GitHub answers, into checked types
│   │   ├── github.rs        ★  ✓ app JWT, installation tokens, conditional requests, rate limits
│   │   └── bitbucket.rs     ★  access token, request budget (Phase 5)
│   ├── server/
│   │   ├── mod.rs              ✓ options, database, router, limits, headers, origin check, route-table test
│   │   ├── auth.rs          ★  ✓ passwords, sessions, roles, the permission gate, the login limit
│   │   ├── users.rs         ★  ✓ users, project access, own password, audit view
│   │   ├── audit.rs         ★  ✓ the append-only record of changes
│   │   ├── access_tests.rs     ✓ role matrix, non-members, revocation
│   │   ├── poll.rs          ★  ✓ poll loop, diff against last-seen refs, one run per change, commit statuses
│   │   ├── poll_tests.rs       ✓ polling and the connect flow against the fake API
│   │   ├── github_ui.rs     ★  ✓ manifest flow, repository picker
│   │   ├── api.rs              ✓ /api/v1 JSON handlers and the log event stream
│   │   ├── projects.rs      ★  ✓ projects added by URL: validation, settings, pipeline save
│   │   ├── projects_tests.rs   ✓ who may edit what, and the 0005 migration
│   │   ├── web.rs              ✓ serves the embedded UI and its content security policies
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
├── web/                        ✓ the React UI (TypeScript, Vite). Node at build time only
│   ├── package.json  package-lock.json  .npmrc   ✓ exact versions, no install scripts
│   ├── public/assets/          ✓ logo, third-party licences
│   └── src/                    ✓ main.tsx (session, frame, theme), pages.tsx, run.tsx (millrace,
│                                 log viewer), log.ts (log blocks), art.tsx (own SVG), ui.tsx, api.ts,
│                                 wizard.tsx, editor.ts (tested by web/test/), starter.yml
├── fuzz/                       ✓ fuzz targets and seeds: pipeline, forge answers. Planned: archive, mask
├── clippy.toml                 ✓ tests may unwrap
├── tests/                      ✓ e2e.rs: real containers. fake_github/: the fake API. Planned: deploy flow
├── .github/workflows/          ✓ ci (scans, canary, images; nightly also fuzz). Planned: release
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
| A new route | `server/api.rs` or `projects.rs`, listed in `routes()` with its `Need`, and in the role-matrix test |
| A new page | `web/src/`, and a `web::shell` route so that it loads directly |
| A third forge | `forge/<name>.rs`, implementing the interface in `forge/mod.rs`. Do not widen the interface for one forge |
| A third executor | `runner/<name>.rs`. Ask first whether it is needed |
| A notification channel (v0.2) | One file under `server/notify/` |
| A database change | A new numbered file in `migrations/`. Never edit an old one |
| A new subcommand | `main.rs`, and ask first whether it is needed |

## Not in the tree on purpose

No `plugins/`, no `common/` or `utils/` grab-bag, no workspace of crates, no router, state or
animation library in the UI, no generated API client.
