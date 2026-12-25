# Flowgrid: review instructions

Flowgrid is a CI server in one static Rust binary (server and runner), with the React UI embedded.
State is one SQLite file behind one pooled connection. Runners call the server; nothing connects
in to a runner. It runs code from repositories and holds deploy secrets, so review in this order:
security, correctness, data, UI. Say what breaks and why.

## Security (flag every violation)

1. **One gate.** Every route is in `routes()` with a `Need` (`src/server/mod.rs`, `auth.rs`).
   Handlers take the proof (`ProjectAccess`, `RunAccess`), never an id from the path. A new or
   changed route also changes the role-matrix test and `tokens/declared.rs` (default: no API token).
2. **Scope by the caller's projects, in SQL.** List queries start from the caller's memberships.
   A project the caller cannot see answers like one that does not exist.
3. **Origin check.** State-changing requests pass `guard` and `same_origin`. Only the runner API,
   signed webhooks and bearer-token requests skip it. Never widen that list.
4. **Secrets.** Sealed at rest (AES-256-GCM, `src/secrets.rs`), held in a type that prints
   `[redacted]`, compared in constant time. Never in a log, audit entry (`Changes::secret`),
   error, API answer, URL or test fixture. No crypto of our own.
5. **Outbound calls** (forges, Jenkins, SSO, chat, mail, log shipping): https only, plain http for
   loopback at most; no redirect followed off the address; a timeout and a size cap on every call;
   a third party's body is never shown raw; the address is checked on its parsed parts.
6. **Tokens and sessions.** Opaque random values, hashed at rest, `HttpOnly`, `Secure`,
   `SameSite=Lax`. An API token is accepted only as `Authorization: Bearer` and never judged by a
   cookie. Redirect targets are relative paths.
7. **Audit.** Append-only and hash-chained: no code edits or reorders an entry. A route that
   changes state writes `audit::change` with before and after in the same transaction and is listed
   in `audit/tests/guard.rs`. A new action has a line in `audit/registry.rs`.
8. **Runner.** Outbound only. It refuses plain http except loopback. The server never runs job
   code and never clones. No shell command is built from input: values reach steps as
   environment variables.
9. **Rust hygiene.** No `unsafe` (forbidden), no `unwrap`, `expect` or `panic!` outside tests and
   startup, no new dependency without a stated reason. Every external input has a size limit.

## Data

- Schema names are snake_case. Tables are `STRICT`, with `CHECK` on enums and booleans, an index
  on every foreign key, and an explicit `ON DELETE`. SQL is parameterised: never built from input.
- `migrations/0001_init.sql` is frozen (the first release is out); changes are new, forward-only files.
- Never hold the one database connection across network I/O or slow work. Read in pages.

## UI (`web/`)

No native `<select>` or `<option>` (use `Select`), no `window.confirm`, `alert` or `prompt` (use
`Dialog`), no inline `style=`, no `dangerouslySetInnerHTML`. Lists of records use `DataTable`.
Colour, radius, shadow and spacing come from tokens only. Sentence case, no upper case. Times are
12-hour with AM/PM through `time.ts`. State is a shape and a word, never colour alone.

## Tests

A change on a security path leaves a test that fails when the check is removed (role, scope,
signature, masking, path handling). Parsers of outside input get a fuzz target. A behaviour change
updates `docs/STATUS.md`, a new file `docs/CODEMAP.md`.

## Do not comment on

Formatting (rustfmt, prettier) or anything clippy and `web/test/standards.test.mjs` already
enforce.

Detail: `docs/CODING_STANDARDS.md`, `docs/SECURITY.md`, `docs/DATABASE.md`. Path-specific rules are
in `.github/instructions/`.
