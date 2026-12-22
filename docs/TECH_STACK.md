# Tech stack

Planned choices. Nothing is built. Crates are named without versions on purpose: versions are
fixed in `Cargo.lock` at Phase 0 after `cargo deny check` passes.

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
| Web UI | Server-rendered HTML with `askama`, plus htmx (one vendored file) and SSE for live logs | Auto-escaping by default, no Node toolchain, no npm supply chain | React or Svelte single-page app |
| Static assets | Compiled in with `include_bytes!` | Standard library, a handful of files | An asset-embedding crate |
| Pipeline format | YAML, strict subset: no anchors, aliases, tags or duplicate keys, size-capped, unknown keys rejected | What CI users already know | TOML (better crate story, unfamiliar for CI). Open question 6 |
| YAML parser | `serde-saphyr` (to be confirmed in Phase 0) | Maintained, pure Rust | `serde_yaml` (deprecated upstream), `serde_yml` |
| Container runtime | Docker Engine API through `bollard`. Works with Podman's compatible socket | Typed API, no shell-out | Calling the `docker` CLI (argument injection, output parsing). Kubernetes (deferred) |
| Git checkout | A pinned clone image running `git` inside the job sandbox | Hostile repositories are parsed inside the sandbox, not in the runner | Git in the server or runner process |
| Crypto | `aws-lc-rs` for HMAC, AEAD and random bytes. `argon2` for passwords | Same library `rustls` already links, so no extra crypto dependency. Never hand-written | `ring` (no release since 2025-03), OpenSSL |
| HTTP client | `reqwest` with `rustls` | Forge APIs and notifications | Hand-rolled on `hyper` |
| Login | `openidconnect` crate for OIDC. Opaque server-side sessions | Protocol checks are easy to get wrong by hand. No JWT sessions means no JWT bugs | Hand-rolled OAuth, JWT cookies |
| CLI and config | `clap`, flags and environment variables only | Container-friendly, no config-file parser | A config file format |
| Logging | `tracing`, JSON to stdout | Ships to any log system | Custom logging |
| Errors | `thiserror` in modules, `anyhow` at the binary edge | Conventional | String errors |
| Tests | `cargo test`, integration tests against a real Docker daemon, `cargo-fuzz` for parsers | Isolation claims must be checked on real containers | Mocking the Docker API |
| Dependency policy | `cargo-deny` (advisories, licences, sources, bans), lockfile committed | One tool, runs on every PR | Unpinned or git dependencies |
| Image | Static musl binary on a distroless base, pinned by digest, non-root user | Small, almost nothing to patch | Alpine or Debian base. Fallback if the static build fights back: glibc on distroless `cc` |
| Release | GitHub Actions pinned by SHA, image signed with cosign (keyless), SBOM, provenance attestation | Users can verify what they run | Unsigned `latest` tags |

## Things we will not add until something forces it

Postgres, Redis, a message broker, a single-page-app framework, gRPC, a plugin runtime, a
workspace of many crates, feature flags, a config file.

## Honest notes

- **Two C libraries sit under the safe Rust:** SQLite (bundled by `sqlx`) and AWS-LC (under
  `aws-lc-rs`). Our own code forbids `unsafe`. These two are tracked by `cargo deny`.
- **Maintenance check (crates.io, 2026-12-22):** `tokio`, `axum`, `sqlx`, `bollard`, `askama`,
  `openidconnect`, `rustls`, `aws-lc-rs`, `argon2`, `reqwest`, `clap` and `serde-saphyr` each
  had a release in 2026. `serde_yaml` is marked deprecated by its author. Not checked: RustSec
  advisories, licences, transitive dependency count. Phase 0 checks those before anything is final.
- **SQLite has one writer.** That is fine at the size assumed in PLAN.md (question 8). Postgres
  is the answer only if a real installation outgrows it.
- **Rust is chosen for safety and deployment shape, not for speed.** A CI server waits on
  containers and the network. No speed claim is made, see the targets in PLAN.md.
