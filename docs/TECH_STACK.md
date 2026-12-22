# Tech stack

Choices for v0.1. Not all are in use yet: `Cargo.toml` is the list of what is. Crates are named
without versions on purpose: `Cargo.lock` fixes them when they are added.

Rule for this file: one line of reason, one rejected alternative. If a choice needs a paragraph
to defend it, it is the wrong choice.

| Area | Choice | Why | Rejected |
|---|---|---|---|
| Language | **Rust, stable toolchain**, pinned in `rust-toolchain.toml` | Memory safety without a garbage collector, one static binary, mature server ecosystem | Go (close second: simpler, first-party Docker SDK). Rattle (research preview, unmaintained, not security audited) |
| Packaging | One package, one binary, subcommands `server` / `runner` / `lint` / `backup` | One artifact to build, sign and deploy | Separate server and runner binaries |
| Async runtime | `tokio` | The default. Everything else here builds on it | `async-std`, `smol` |
| HTTP server | `axum` | Small, typed extractors make "no handler without an authorisation check" enforceable | `actix-web` |
| TLS | `rustls`, optional, from certificate files. Otherwise plain HTTP behind your proxy | No OpenSSL, no extra container | A bundled reverse-proxy container. ACME is deferred |
| Storage | **SQLite** (WAL) through `sqlx`, forward-only SQL migrations | Zero-ops, one file, queries checked at compile time and always parameterised | Postgres (an extra container), `rusqlite` (sync, needs its own pooling glue), an ORM |
| Queue | A table in the same SQLite file, with leases | No broker to run | Redis, NATS, RabbitMQ |
| Logs and artifacts | Append-only files under the data directory | Logs are large and sequential, they do not belong in SQLite | Rows in the database, S3 (deferred) |
| Web UI | **React** and TypeScript, built by **Vite**, over a small JSON API, with SSE for live logs. Asked for by the project owner for a richer, animated interface | React renders all text escaped, and the CSP stays strict | The earlier server-rendered `askama` pages (replaced). Svelte |
| UI motion and art | CSS animations, the View Transitions API, and a canvas for the watermill on the sign-in page | No animation library, so no `unsafe-inline` styles. Only the mill is drawn by script each frame, and it rests when idle | Framer Motion, GSAP, Lottie, video |
| Pipeline editor | A `textarea` with a line-number column; errors come from the server's parser | No dependency, and nothing that needs a looser content security policy | CodeMirror, Monaco |
| UI routing and state | The History API and React hooks, about fifty lines | A handful of pages | React Router, a state or query library |
| Fonts | IBM Plex Sans and Mono (OFL-1.1), from `@fontsource`, served by the binary | No third-party requests | Google Fonts CDN, system fonts |
| Static assets | `build.rs` lists `web/dist` into `include_bytes!` calls | Standard library, about thirty lines | An asset-embedding crate, committing built files |
| Pipeline format | YAML, strict subset: no anchors, aliases, tags or duplicate keys, size-capped, unknown keys rejected | What CI users already know | TOML (better crate story, unfamiliar for CI). Open question 6 |
| YAML parser | `serde-saphyr`, with its event parser `granit-parser` to refuse anchors, aliases and tags | Maintained, pure Rust, errors carry a line | `serde_yaml` (deprecated upstream), `serde_yml` |
| GitHub App JWT | `aws-lc-rs` RS256 and `base64` | Both already in the tree, three fixed claims | `jsonwebtoken` |
| Change detection | Polling each forge over HTTPS, with conditional requests where the forge supports them | Needs outbound access only | Webhooks as the only path (needs the forge to reach the server) |
| Forges | One small interface, two implementations: GitHub (App) and Bitbucket Cloud (access token) | Two real cases justify the interface | A generic "any git host" abstraction |
| Container executor | Docker Engine API through `bollard`. Works with Podman's compatible socket | Typed API, no shell-out | Calling the `docker` CLI (argument injection, output parsing). Kubernetes (deferred) |
| Shell executor | Standard library process spawning with a user switch, own process group, cleared environment | No dependency, and no `unsafe` in our code | A PTY library, `su` or `sudo` wrappers |
| Artifacts | One `tar` + gzip archive per upload (`tar`, `flate2`), SHA-256 from `aws-lc-rs`, unpacked only by a runner with per-entry checks | Boring formats, one digest to verify | Unpacking on the server, a custom format, a registry |
| Runner install | The same static binary, a shipped systemd unit, a credential file | What GitLab Runner users expect | Container-only runners. Packages come later |
| Git checkout | A pinned clone image running `git` inside the job container. On a shell runner, the host's `git` as the job user, with the same hardened settings | Hostile repositories are never parsed by the server or by the runner process | Git in the server or runner process |
| Crypto | `aws-lc-rs` for HMAC, AEAD and random bytes. `argon2` for passwords | Same library `rustls` already links, so no extra crypto dependency. Never hand-written | `ring` (no release since 2025-03), OpenSSL |
| HTTP client | `reqwest` with `rustls` | Forge APIs and notifications | Hand-rolled on `hyper` |
| Login | Local users in v0.1. OIDC in v0.2, crate open: `openidconnect` fails `cargo deny` (see notes). Opaque server-side sessions | Protocol checks are easy to get wrong by hand. No JWT sessions means no JWT bugs | Hand-rolled OAuth, JWT cookies |
| CLI and config | `clap`, flags and environment variables only | Container-friendly, no config-file parser | A config file format |
| Logging | `tracing`, JSON to stdout | Ships to any log system | Custom logging |
| Errors | `thiserror` in modules, `anyhow` at the binary edge | Conventional | String errors |
| Tests | `cargo test`, integration tests against real Docker and rootless Podman, with inbound traffic blocked, `cargo-fuzz` for parsers | Isolation and firewall claims must be checked for real | Mocking the Docker API |
| Dependency policy | `cargo-deny` (advisories, licences, sources, bans), lockfile committed | One tool, runs on every PR | Unpinned or git dependencies |
| Image | Static musl binary on a distroless base, pinned by digest, non-root user | Small, almost nothing to patch | Alpine or Debian base. Fallback if the static build fights back: glibc on distroless `cc` |
| Release | GitHub Actions pinned by SHA. Binary and image signed with cosign (keyless), checksums, SBOM, provenance attestation | Users can verify what they run, on the runner hosts too | Unsigned `latest` tags |

## Things we will not add until something forces it

Postgres, Redis, a message broker, gRPC, a plugin runtime, a
workspace of many crates, feature flags, a config file.

## Honest notes

- **The UI brought npm back.** Runtime: `react`, `react-dom`, two font packages. Build only:
  `vite`, `typescript`, two type packages. Vite pulls in `lightningcss` (MPL-2.0), a build
  tool that is not shipped. A plain `cargo build` needs no Node and serves a page saying how
  to build the UI.
- **Two C libraries sit under the safe Rust:** SQLite (bundled by `sqlx`) and AWS-LC (under
  `aws-lc-rs`). Our own code forbids `unsafe`. These two are tracked by `cargo deny`.
- **`openidconnect` 4.1.0 is blocked** (2026-12-22): `rsa` 0.9 (RUSTSEC-2023-0071) and unmaintained
  `chrono` (RUSTSEC-2026-0543). Decide before OIDC work: a fixed release, or another crate.
- **Feature sets `cargo deny` passed with:** `sqlx` without defaults (`runtime-tokio`, `sqlite`,
  `macros`, `migrate`), `reqwest` without defaults (`rustls`, `json`, `system-proxy`).
- **YAML crate confirmed** (2026-12-22): `serde-saphyr` 3.1.0, released 2026-12-13, repository not
  archived. Whether it can enforce the strict subset is for Phase 2.
- **Maintenance check (crates.io, 2026-12-22):** `tokio`, `axum`, `sqlx`, `bollard`,
  `openidconnect`, `rustls`, `aws-lc-rs`, `argon2`, `reqwest`, `clap` and `serde-saphyr` each
  had a release in 2026. `serde_yaml` is marked deprecated by its author.
- **`axum-server`** serves HTTP and, with `tls-rustls`, TLS. Rejected: our own accept loop.
- **`bollard`, `futures-util`, `tower` (tests) and `rcgen` (tests)** are the other additions of
  Phase 1. `rcgen` makes the private CA the runner test needs.
- **SQLite has one writer.** That is fine at the size assumed in PLAN.md (question 8). Postgres
  is the answer only if a real installation outgrows it.
- **Bitbucket polling may need the git endpoint.** Bitbucket Cloud allows 1,000 API requests
  an hour for repository data and 60,000 for git operations (Atlassian's limits page, read
  2026-12-22). Listing refs through the git HTTPS endpoint would cost one git request per
  repository and leave the API budget for pull requests and statuses. That needs a small
  protocol parser, so Phase 5 measures first and adds it only if the API alone is too slow.
- **Rust is chosen for safety and deployment shape, not for speed.** A CI server waits on
  containers and the network. No speed claim is made, see the targets in PLAN.md.
