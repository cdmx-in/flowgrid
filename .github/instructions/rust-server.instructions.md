---
applyTo: "src/server/**/*.rs"
---
# Server code (`src/server/`)

Review as the code of a service that holds secrets and talks to hostile input.

## Routes and access

- A new or changed route is in `routes()` with the least `Need` that works (`Public` is a decision
  to question). It also appears in `tokens/declared.rs`, and the role-matrix test covers it.
- A handler uses the proof the gate gives it (`ProjectAccess`, `RunAccess`, `Caller`). It does not
  read a project or run id from the path and trust it.
- A query that lists across projects goes through a repository in `src/server/db/` that takes the
  caller's `Access` and applies it in SQL, not after.
  A project the caller may not see must answer exactly like one that does not exist.
- A role is never cached in a session or token: it is read on each request.

## Input and output

- Parse at the edge into typed values. `deny_unknown_fields` on anything a user writes. A size limit
  on every body, file, field and name.
- A webhook is authenticated (HMAC, constant time) before anything is parsed.
- User-facing errors say what the user can act on and keep one shape. Detail goes to the log with
  the request id. Never an upstream message, a path, a SQL error or a secret in a response.
- Paths from outside are canonicalised and must stay under the data directory.

## Data access

- All SQL is in `src/server/db/` and parameterised. Never format input into a query. The assembled
  queries are built with `Sql` from `&'static str` fragments and bound values only. Nothing
  outside `db/` names `sqlx` or `sea_orm` (a test fails on it); a new repository function gets an
  entry in the leak matrix (`db/leak_tests/`).
- The pool has one connection. Never hold it, or a transaction, across a network call, a sleep or
  other slow work. Read in pages, and make the call outside the transaction.
- A change of several rows is one transaction.

## Audit

- A route that changes state calls `audit::change` in the transaction of the change, with the before
  read from the database in that transaction. A secret is `Changes::secret`, never a value.
- The new action has a line in `audit/registry.rs`, and the route is in `audit/tests/guard.rs`.
  Run `UPDATE_GOLDEN=1` and commit `docs/AUDIT_ACTIONS.md`.

## Outbound calls and secrets

- Every call has a timeout, a size cap and no redirect off the address. https only, plain http for
  loopback or an acknowledgement that is stored and audited. A body from a third party is not shown.
- No blocking work on the async runtime. No `unwrap`, `expect` or `panic!` outside tests.
- A secret is held in the secret type, sealed at rest, compared in constant time, never logged.

## Tests

A branch on a security path comes with a test that fails when the check is removed. Tests sit next
to the code (`*_tests.rs`) and use real components or the fakes under `tests/`, not mocks of our own
checks.
