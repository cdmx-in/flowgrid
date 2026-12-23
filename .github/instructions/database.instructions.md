---
applyTo: "migrations/**/*.sql,src/server/db/**/*.rs,src/server/runs_list.rs"
---
# Database: schema and queries

SQLite in WAL mode, foreign keys on, one pooled connection. Detail: `docs/DATABASE.md`.

## Schema

- Names are snake_case: tables, columns, indexes, triggers (`^[a-z][a-z0-9]*(_[a-z0-9]+)*$`).
  A test fails otherwise.
- Every table is `STRICT`. An enum is a `TEXT` with a `CHECK (col IN (...))`, a boolean is `INTEGER`
  with `CHECK (col IN (0, 1))`. A text that takes outside input has a limit on its length: a `CHECK`
  where the length is part of what the column means (names, labels, tokens), and otherwise the cap of
  the code that writes it. Not every bounded text has a `CHECK` yet, so do not rely on the schema
  alone for a size: find the writer's cap.
- Every foreign key has an index on its column and an explicit `ON DELETE` (`CASCADE`, `SET NULL`
  or `RESTRICT`, chosen on purpose). Say why in a comment when it is not obvious.
- One value per column. No lists in a text column (a list is a child table), no repeated columns.
- Timestamps are UTC and named with an `_at` suffix (`created_at`, `expires_at`, `last_seen_at`).
- Secrets and tokens are stored hashed or sealed, never in the clear. The audit tables hold no
  foreign key to a user, project or runner, so an entry outlives its subject.

## Migrations

- Until the first release there is one init migration, edited in place. After it, migrations only
  go forward and a merged one is never edited. Never add legacy upgrade steps for data that no
  deployment has.
- A migration that rewrites data says what it does to existing rows and is tested on a database
  with rows in it.

## Queries

- All SQL is in `src/server/db/` (SeaORM entities, generated, private to it; `Sql` for what the
  query builder says badly). A repository function takes an `&Access` and applies the visibility
  rule itself; each one has an entry in the leak matrix (`db/leak_tests/`). Never build SQL from
  input: `Sql` takes `&'static str` fragments and bound values only, and a test runs every
  variant and checks the plans.
- Every list query is scoped by the caller's access in SQL, with a limit and a stable order.
  Page in bounded pages, never load a growing table whole.
- A query that filters or joins on a column has an index for it. The assembled list queries have a
  test that checks their plans: keep it passing and extend it for a new filter.
- The one connection serialises everything: no query that scans a growing table inside a request
  without an index, and never hold the connection (or a transaction) across a network call.
- Anything a user typed is a bound value. In a `LIKE` pattern, escape `%`, `_` and `\` and use `ESCAPE '\'`.
