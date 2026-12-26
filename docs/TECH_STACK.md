# Tech stack

Choices for v0.1. Not all are in use yet: `Cargo.toml` is the list of what is. Crates are named
without versions on purpose: `Cargo.lock` fixes them when they are added.

Rule for this file: one line of reason, one rejected alternative. If a choice needs a paragraph
to defend it, it is the wrong choice.

| Area | Choice | Why | Rejected |
|---|---|---|---|
| Language | **Rust, stable toolchain**, pinned in `rust-toolchain.toml` | Memory safety without a garbage collector, one static binary, mature server ecosystem | Go (close second: simpler, first-party Docker SDK). Rattle (research preview, unmaintained, not security audited) |
| Packaging | One package, one binary, subcommands `server` / `runner` / `lint` / `migrate` / `backup` | One artifact to build, sign and deploy | Separate server and runner binaries |
| Async runtime | `tokio` | The default. Everything else here builds on it | `async-std`, `smol` |
| HTTP server | `axum` | Small, typed extractors make "no handler without an authorisation check" enforceable | `actix-web` |
| TLS | `rustls`, optional, from certificate files. Otherwise plain HTTP behind your proxy | No OpenSSL, no extra container | A bundled reverse-proxy container. ACME is deferred |
| Storage | **SQLite** (WAL) through `sqlx`, with **SeaORM** 2.0 on the same one pooled connection; forward-only SQL migrations | Zero-ops, one file. SQL lives in one directory (`src/server/db/`) behind typed entities (generated from the migrated schema, private to it) and repositories that take an `Access`, so that a query that can return a project's data applies who is asking itself (see "Data layer" below). Always parameterised | Postgres (an extra container), `rusqlite` (sync, needs its own pooling glue), compile-time-checked `sqlx::query!` everywhere (the previous choice, see below) |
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
| XML reader (Jenkins `config.xml`) | `roxmltree` 0.21.3 | Pure Rust, no `unsafe`, refuses a DOCTYPE unless asked (so no entities, no external references), a node limit, an arena tree that needs no recursion. One dependency, `memchr`, already in the tree | `quick-xml` (an event reader: we would build the limits and the entity handling ourselves), `xml-rs`, a hand-written XML parser, libxml2 (C code from an attacker's file) |
| Wiping a secret from memory | `zeroize` 1.9.2 | Already in the tree through other crates. The Jenkins token is held in a `Zeroizing` string in the client and in the handlers, so a copy is overwritten when it is dropped. The request body buffer that held it is not wiped | A hand-written overwrite (the compiler may remove it) |
| Hiding secrets in logs | `aho-corasick` 1.1.5: every form of every secret in one pass, the same code in the runner and the server | Already in `Cargo.lock`, and finds overlapping matches, so no form hides behind another | One `replace` per form (slow, and order-dependent); a regular expression (the values would have to be escaped) |
| GitHub App JWT | `aws-lc-rs` RS256 and `base64` | Both already in the tree, three fixed claims | `jsonwebtoken` |
| Change detection | Polling each forge over HTTPS, with conditional requests where the forge supports them. Plus an optional signed webhook per repository (HMAC-SHA256 with `aws-lc-rs`, `hmac::verify`) that only makes a poll immediate | Polling needs outbound access only. The webhook saves Bitbucket's 1,000 requests an hour | Webhooks as the only path (needs the forge to reach the server), a payload that creates runs |
| Forges | One small type, `Repo`, with two variants: GitHub (App) and Bitbucket Cloud (access token) | Two real cases justify it | A generic "any git host" abstraction, a trait with boxed futures |
| Container executor | Docker Engine API through `bollard`. Works with Podman's compatible socket | Typed API, no shell-out | Calling the `docker` CLI (argument injection, output parsing). Kubernetes (deferred) |
| Shell executor | Standard library process spawning with a user switch, own process group, cleared environment | No dependency, and no `unsafe` in our code | A PTY library, `su` or `sudo` wrappers |
| Artifacts | One `tar` + gzip archive per upload (`tar`, `flate2`), SHA-256 from `aws-lc-rs`, unpacked only by a runner with per-entry checks | Boring formats, one digest to verify | Unpacking on the server, a custom format, a registry |
| Runner install | The same static binary, served by the server as a `.deb`, an `.rpm` and an archive, with a systemd unit, a credential file and an install script | What GitLab Runner users expect, and the runner always matches the server | Container-only runners |
| Packaging | **nfpm** v2.49.2, one YAML for `.deb` and `.rpm`, run from its image pinned by digest. The archive is `tar` and `gzip -n` | One static Go binary, no distribution tools, reproducible with `SOURCE_DATE_EPOCH` | `fpm` (Ruby, calls `rpmbuild`), `cargo-deb` plus `cargo-generate-rpm` (two tools), one build container per distribution |
| Git checkout | A pinned clone image running `git` inside the job container. On a shell runner, the host's `git` as the job user, with the same hardened settings | Hostile repositories are never parsed by the server or by the runner process | Git in the server or runner process |
| Crypto | `aws-lc-rs` for HMAC, AEAD and random bytes. `argon2` for passwords | Same library `rustls` already links, so no extra crypto dependency. Never hand-written | `ring` (no release since 2025-03), OpenSSL |
| HTTP client | `reqwest` with `rustls` | Forge APIs and notifications | Hand-rolled on `hyper` |
| Email | `lettre` for the SMTP connection (`smtp-transport`, `tokio1-rustls`, `aws-lc-rs`, `rustls-platform-verifier`, no default features) and `mail-builder` for the message | rustls and the platform verifier are already in the tree through `reqwest`. `mail-builder` writes and encodes headers, so none is joined by hand | `lettre`'s own `builder` feature: it needs `quoted_printable`, licensed 0BSD, which `deny.toml` does not allow and we did not loosen. Hand-written MIME. OpenSSL (`native-tls`) |
| Login | Local users in v0.1. OIDC in v0.2, crate open: `openidconnect` fails `cargo deny` (see notes). Opaque server-side sessions | Protocol checks are easy to get wrong by hand. No JWT sessions means no JWT bugs | Hand-rolled OAuth, JWT cookies |
| Login | Local users, and OpenID Connect (Google, AuthBridge, any provider) written on `aws-lc-rs` (RS256 and ES256 checks), `reqwest`, `serde_json` and `base64`, `src/oidc/`, 1140 lines with its tests (`wc -l`). Opaque server-side sessions | The checks are a short, fixed list (SECURITY.md section 6), every one tested against a fake provider, and no crate that passes `cargo deny` does them. No JWT sessions means no JWT bugs | The `openidconnect` crate (see notes), hand-rolled OAuth beyond the code flow, JWT cookies |
| CLI and config | `clap`, flags and environment variables only | Container-friendly, no config-file parser | A config file format |
| Logging | `tracing`, JSON to stdout | Ships to any log system | Custom logging |
| Health and metrics | Hand-written Prometheus text (0.0.4) over atomics in memory and a few queries. `rustix` for free disk space | The format is a few lines, and the metric families are fixed. `std` has no `statvfs`, and our code forbids `unsafe` | The `prometheus` and `metrics` crates (a registry and a dynamic label model we do not need), `sysinfo` (large, reads far more than asked) |
| Log shipping | A task in the server, `reqwest` to OpenSearch's `_bulk`, checkpoints in SQLite, `flate2` (pure Rust backend, `miniz_oxide`) for gzip request bodies, which `reqwest` has no feature for | Reads the files and tables that are already the record, so there is no queue to run | A log agent in the image (Fluent Bit, Vector: still right for the server's own log), a queue, data streams |
| Errors | `thiserror` in modules, `anyhow` at the binary edge | Conventional | String errors |
| Tests | `cargo test`, integration tests against real Docker and rootless Podman, with inbound traffic blocked, `cargo-fuzz` for parsers | Isolation and firewall claims must be checked for real | Mocking the Docker API |
| Dependency policy | `cargo-deny` (advisories, licences, sources, bans), lockfile committed | One tool, runs on every PR | Unpinned or git dependencies |
| Image | Static musl binary on a distroless base, pinned by digest, non-root user | Small, almost nothing to patch | Alpine or Debian base. Fallback if the static build fights back: glibc on distroless `cc` |
| Release | GitHub Actions pinned by SHA. Binary and image signed with cosign (keyless), checksums, SBOM, provenance attestation | Users can verify what they run, on the runner hosts too | Unsigned `latest` tags |
## The ambient background

Every page, in both portals and on the sign-in and setup pages, has a quiet animated background: three very
large soft glows (a warm one in the top corner, like a lit mill window, a cool one rising from the bottom
corner, like light off the river, and a faint one wandering the middle) that drift over one and a quarter to
two minutes, and sixteen specks of flour dust that rise and fade. The admin portal (`data-portal="admin"` on `<html>` or `<body>`, set by the shell) uses a
cooler tint, so people know which side they are on.

- **Where it is.** Static markup in `web/index.html` (`<div class="ambient" aria-hidden="true">`, drawn before
  the app boots), styled by `web/src/ambient.css`, and `web/public/assets/ambient.js`, a head script that sets
  `data-ambient` on `<html>` before the first paint and adds the class `ambient-paused` while the tab is hidden.
  It is `position: fixed; z-index: -1`, so anything that wraps the page must stay transparent.
- **How it is cheap.** Pure CSS, no script after load. Only `transform` and `opacity` are animated, so there is
  no layout and no paint, and every animation moves in whole one-second steps (`steps()`): the glows are
  hundreds of pixels wide and the dust moves about a pixel and a half a second, so the steps cannot be seen,
  but the page is composited once a second instead of sixty times. A test (`web/test/ambient-css.test.mjs`)
  fails if the layer animates anything else, loses the beat, or loses its off switches.
- **How to turn it off.** The switch "Background animation" (`AmbientToggle`, `web/src/ambient-toggle.tsx`, for
  Account > Preferences), or `localStorage["flowgrid.ambient"] = "off"`. `web/src/ambient.ts` has `get`, `set`
  and `subscribe`. With no choice made, it is on, and off if the system asks for reduced motion. If a person
  who asked for reduced motion turns it on, they get the glows, still. It also rests when the tab is
  hidden, and after twenty seconds without input (`data-still`, as for the mill on the sign-in page). Print and
  forced colours hide it.
- **The figures below** (contrast table and cost) were measured on the earlier layer of two glows and ten
  specks. The text contrast was computed again for the present layer and holds; the CPU cost was not measured.
- **Contrast.** The colours are deep and saturated, so the tint is clear while the light they add (dark) or
  take away (light) is small. A glow is at most 0.09 opaque in the dark scheme and 0.06 in the light one, a
  speck at most 0.06 and 0.07, and the two glows sit in opposite corners. Measured on the ambient layer alone
  over the plain page background (screenshots at 320, 1280 and 1920 px, 45 moments each, against the colours of
  the softer theme), the worst pixel leaves every text colour above 4.5:1 and the control outline
  `--line-strong` above 3:1:

  | | Page alone | Worst pixel, dark | Worst pixel, light |
  |---|---|---|---|
  | `--ink` | 14.0 dark, 13.7 light | 11.7 | 12.2 |
  | `--muted` | 7.3, 5.9 | 6.1 | 5.3 |
  | `--accent` (links) | 9.0, 5.2 | 7.6 | 4.6 |
  | `--bad` | 7.2, 6.2 | 6.1 | 5.5 |
  | `--line-strong` (outline, needs 3) | 3.85, 3.45 | 3.22 | 3.06 |

  The worst pixel is rgb(28,32,38) on rgb(11,12,15) in the dark scheme, and rgb(231,231,225) on rgb(245,244,238)
  in the light one. The admin tint measures the same within 0.1. The worst case that can be computed, a speck
  exactly on the peak of the warm glow, still keeps every one above its limit (outline 3.01 dark, 3.12 light;
  link 4.67 light). Cards and panels are opaque, so only text set directly on the page is affected.
- **What it costs** (headless Chromium 149 on the build host, software rendering, so no GPU takes the work; a
  visible page with a mouse nudge every four seconds; percent of one core over 20 s; ambient off against on):
  off 0 to 0.7, on 2.5 to 3.4, so about 2.5 more: 1.3 to 1.7 on the compositor thread (sixty ticks a second)
  and 1.2 to 1.7 for the one frame a second. Smooth animation of the same layers (no beat) cost 35 in the GPU
  process alone. One 8 px dot stepping once a second costs 1.9 on this host, so this is near the floor for any
  running animation. Resting (twenty seconds without input, hidden, or off): 0.1. No layout. Paint and raster
  events per second are the same as with it off. The main thread does about two style recalculations a second
  (about 0.1 percent). 14 compositor layers are added (the fixed wrapper, two glows of 0.85 and 1.0 Mpx, ten specks of 6 to 15 px,
  and one with no size): about 11 MB of layer memory at 4 bytes a pixel. With the main thread throttled four
  times, the cost on top of the throttle's own is 1.4, and script time is unchanged.

## Things we will not add until something forces it

Postgres, Redis, a message broker, gRPC, a plugin runtime, a
workspace of many crates, feature flags, a config file.

## Honest notes

- **The UI brought npm back.** Runtime: `react`, `react-dom`, two font packages. Build only:
  `vite`, `typescript`, two type packages. Vite pulls in `lightningcss` (MPL-2.0), a build
  tool that is not shipped. A plain `cargo build` needs no Node and serves a page saying how
  to build the UI.
- **Data layer (decided 2026-12-23): an ORM after all.** This page used to list an ORM among the
  things we rejected, and queries were checked at compile time with `sqlx::query!` and committed
  `.sqlx/` data. The reasons for the reversal: (1) the access rule ("a member sees only their
  projects") was repeated by hand in about 300 statements and a forgotten `WHERE` was invisible to
  the compiler; it now lives in one type, `db::Access`, applied inside every repository function,
  and a leak matrix runs every function as every kind of caller. (2) Compile-time checking needed
  a database or `.sqlx/` files regenerated with every change, and could not see the statements
  that are assembled (the runs list, the logs); typed entities, the repositories and the schema
  tests (`schema_tests`, entity drift, the plan tests) replace it. (3) Entities are generated from
  `migrations/0001_init.sql`, so the schema stays the one source of truth. What did not change:
  SQLite, WAL, foreign keys, one pooled connection (SeaORM's `DatabaseConnection` is built from the
  same `sqlx` pool, so raw statements and the ORM share it), and the rule that nothing holds the
  connection across slow work. SeaORM 2.0.4 depends on `sqlx` ^0.9, so the lockfile still has one
  `sqlx` (0.9.1). It is used without its default features: no `chrono`, `time`, `uuid` or
  `rust_decimal`, and no TLS, so OpenSSL is not involved.
- **Two C libraries sit under the safe Rust:** SQLite (bundled by `sqlx`) and AWS-LC (under
  `aws-lc-rs`). Our own code forbids `unsafe`. These two are tracked by `cargo deny`.
- **`openidconnect` is not used** (decided 2026-12-22). Its newest release, 4.1.0 (2026-10-31),
  depends on `rsa` ^0.9.2 (RUSTSEC-2023-0071, the Marvin timing attack) and `chrono` ^0.4
  (RUSTSEC-2026-0543, unmaintained, all versions). Checked on crates.io: 4.0.1 and 4.0.0 depend on
  the same two, `oauth2` 5.0.0 is the newest there is, and `rsa` 0.10.0, which fixes the
  advisory, came out on 2026-11-08, after 4.1.0 and not yet used by it. Checked with
  `cargo deny check advisories` on a scratch package that depends only on 4.1.0: both are
  errors. So there is no fixed release, and `deny.toml` stays as it is. The OIDC client is
  `src/oidc/`: RS256 and ES256 through `aws_lc_rs::rsa::PublicKeyComponents` and
  `aws_lc_rs::signature`, which `rustls` links already, so it adds no crate and no C code to the
  lockfile. Revisit if `openidconnect` moves to `rsa` 0.10 and drops `chrono`.
- **Feature sets `cargo deny` passed with:** `sqlx` without defaults (`runtime-tokio`, `sqlite`,
  `macros`, `migrate`: `macros` only for `sqlx::migrate!`, there is no `query!` left),
  `sea-orm` without defaults (`sqlx-sqlite`, `runtime-tokio`, `macros`,
  `sqlite-use-returning-for-3_35`), `reqwest` without defaults (`rustls`, `json`, `system-proxy`).
  SeaORM added 27 packages to `Cargo.lock` (325 to 352; two of them, `sea-schema` and its derive,
  are in the lock but not compiled): `sea-orm`, `sea-orm-macros`, `sea-query`,
  `sea-query-sqlx`, `sea-query-derive`, `sea-bae`, `strum`, `derive_more`, `derive-where`,
  `itertools`, `ordered-float`, `pluralizer`, `regex` with its two parts, `darling`, `heck`
  0.4.1 (the one new duplicate `cargo deny` warns about), `async-stream`, `ident_case`,
  `unicode-xid`, `aho-corasick`. `cargo deny check`: advisories, bans, licences and sources ok.
- **YAML crate confirmed** (2026-12-22): `serde-saphyr` 3.1.0, released 2026-12-13, repository not
  archived. Whether it can enforce the strict subset is for Phase 2.
- **Maintenance check (crates.io, 2026-12-22):** `tokio`, `axum`, `sqlx`, `bollard`,
  `openidconnect`, `rustls`, `aws-lc-rs`, `argon2`, `reqwest`, `clap` and `serde-saphyr` each
  had a release in 2026. `serde_yaml` is marked deprecated by its author.
- **`rustix`** (with `linux-raw-sys`, two new crates, both under MIT or Apache-2.0) is a safe
  wrapper for `statvfs`, used once to say how much disk is free. Latest release 1.1.7 (checked
  with `cargo info`, 2026-12-22). On Linux it makes the system call itself, not through libc. No
  OpenSSL. `cargo deny check` passes with it.
- **Notifications added six crates** (2026-12-22): `lettre` 0.11.26, `mail-builder` 2.0.2 (with
  `encodify`), `email_address`, `nom` 8 and `async-trait`. `cargo deny check`: advisories,
  bans, licences and sources pass. Feature set it passed with: `lettre` with
  `smtp-transport`, `tokio1-rustls`, `aws-lc-rs`, `rustls-platform-verifier`;
  `mail-builder` without defaults. Without `pool` there is one connection per message, which is
  enough for a few messages a minute. `tokio-rustls` is also a dev-dependency (already in the tree), for the
  TLS mail server of the tests.
- **`flate2`** (log shipping): MIT or Apache-2.0, with `default-features = false, features = ["rust_backend"]`: it adds `miniz_oxide`, `adler2`, `crc32fast` and `simd-adler32`, all pure Rust. Needed because `reqwest`'s `gzip` feature only decompresses answers. It was already planned for artifacts. `cargo deny check` passes with it.
- **`maxminddb`** (IP locations, 2026-12-26): ISC. 0.34.1, without features, so no `unsafe` of
  ours and no memory mapping: the database is read whole. It adds `ipnetwork` (MIT or
  Apache-2.0). The GeoLite2 data is the operator's own download, never shipped.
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
- **Groovy is never evaluated.** The importer reads a declarative Jenkinsfile with a small lexer
  and a call tree (`src/jenkins/groovy.rs`): strings, lists, named arguments and `name { block }`.
  Anything that would need Groovy to be understood is a finding that stops the conversion.
  Rejected: embedding a Groovy runtime, and running Jenkins' own converter or a Jenkins.
- **Rust is chosen for safety and deployment shape, not for speed.** A CI server waits on
  containers and the network. No speed claim is made, see the targets in PLAN.md.
