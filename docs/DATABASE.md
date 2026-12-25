# Database

SQLite in WAL mode through `sqlx` and SeaORM (on the same pooled connection), foreign keys on, one
connection (so nothing holds a transaction across slow work). The schema begins as
[`migrations/0001_init.sql`](../migrations/0001_init.sql), commented by section and frozen; every later change is a numbered
file beside it. This page is what the schema promises, and how to change it.
`src/server/schema_tests.rs` turns every rule below into a test.

## Conventions

| Rule | Why |
|---|---|
| Names are snake_case, `^[a-z][a-z0-9]*(_[a-z0-9]+)*$`: tables, columns, indexes, triggers | One spelling, no quoting anywhere |
| Every table is `STRICT` (SQLite refuses a text in an integer column) | Types are real |
| Tables are plural nouns. A table with exactly one row is named for the thing (`github_app`, `bitbucket_workspace`, `audit_chain`) or is `*_settings`, and its `id` is 1 by `CHECK` | Reads like the data |
| The primary key is `id INTEGER PRIMARY KEY`. Exceptions: a join or list table (the key is its columns), a table keyed by a hash that is looked up (`sessions`, `registration_tokens`), `event_states` (its key), and the one-to-one extensions of a project (`project_polls`, `project_hooks`, `project_former_url_sources`: the key is the project's) or of a user (`user_avatars`) | |
| A foreign key is `<singular of the table it points at>_id` (`runner_id`, `sso_provider_id`), with a role in front where the role matters (`created_by_user_id`, `started_by_user_id`) | A name says what it points at; a test checks it |
| Every foreign key has an index that starts with its columns, and an explicit `ON DELETE` (`CASCADE`, `SET NULL` or `RESTRICT`, never SQLite's default) | Deletes are decisions; joins are fast |
| Every point in time is `<what>_at`, `INTEGER`, seconds since the epoch, UTC. NULL until it happens; where the code has no time to give, a documented `0` says "never" (`runners.last_seen_at`, `runs.lease_expires_at`, `runs.available_at`, `project_hooks.last_delivery_at`, `bitbucket_workspace.clone_fallback_at`, `notify_outbox.next_attempt_at`) | One clock, one format; APIs turn it into RFC 3339 |
| A boolean is `INTEGER NOT NULL CHECK (x IN (0, 1))`. A state, kind, role, outcome, status or category is `TEXT NOT NULL CHECK (x IN (...))` with every value the code writes. `NOT NULL` unless the code stores NULL | Bad data cannot be written, by a bug or by hand |
| A list is a table: one row per item, `UNIQUE` per owner, a `position` where the order is shown. No comma-separated, space-separated or JSON-array column | One value per column |
| A `BLOB` is a secret sealed under the master key, never returned by an API; the one exception is `user_avatars.image`, a picture. A hash is `TEXT` (hex) | |
| Where a column holds structure on purpose, it is a snapshot or a document, and says so: `runs.job` (what was resolved when the run was made), `notify_outbox.event` (the message as it will be sent), `project_url_sources.pipeline` (the file the user edits, hashed as text), `jenkins_jobs.draft` | |
| The audit and event tables name their subjects (user, project, runner, run) with a plain id and the name as it was, **with no foreign key**, on purpose: a row stays true after its subject is renamed or gone | |

A rule that does not fit gets its exception written here and in the test, not silently.

### ON DELETE policy

| Policy | Used for |
|---|---|
| `CASCADE` | A pure child: it means nothing without its parent. A user's picture, members, sessions, API tokens and their project list, identities, labels, the rows of a project's source, polls, hooks and refs, steps, a step's kept files and log offsets, notification recipients, subscriptions and outbox rows, everything a Jenkins scan found, a provider's scopes and domains |
| `SET NULL` | A user who did something: `created_by_user_id`, `started_by_user_id`, `plain_http_acknowledged_by_user_id` of a Jenkins connection, and the project a Jenkins job became. The thing outlives him; the audit log keeps who |
| `RESTRICT` | History: a project or a runner that has runs cannot be deleted (`runs.project_id`, `runs.runner_id`), and an audit entry that has changes. Users, projects and runners are disabled, paused or revoked, never deleted by the application |

## Overview

```mermaid
erDiagram
  users ||--o{ sessions : "signs in"
  users ||--o| user_avatars : "looks like"
  users ||--o{ api_tokens : owns
  users ||--o{ members : "belongs to"
  users ||--o{ user_identities : "is known as"
  sso_providers ||--o{ user_identities : issues
  sso_providers ||--o{ sessions : "ended with"
  sso_providers ||--o{ sso_provider_scopes : asks
  sso_providers ||--o{ sso_provider_domains : admits
  sso_providers ||--o{ sso_provider_groups : "lets in"

  projects ||--o{ members : has
  projects ||--o{ project_labels : "needs labels"
  projects ||--o| project_url_sources : "by url"
  projects ||--o| project_github_sources : "on github"
  projects ||--o| project_bitbucket_sources : "on bitbucket"
  projects ||--o| project_former_url_sources : "was by url"
  projects ||--o| project_polls : "is polled"
  projects ||--o| project_hooks : "has a webhook"
  projects ||--o{ project_refs : "last seen"
  projects ||--o{ project_secrets : holds
  project_secrets ||--o{ project_secret_refs : "limited to"
  projects ||--o{ registry_grants : "may pull with"
  registry_logins ||--o{ registry_grants : "granted as"
  projects ||--o{ runs : builds
  projects ||--o{ findings : "has had"
  runs ||--o{ run_findings : "reported"
  findings ||--o{ run_findings : "seen in"
  projects ||--o{ runner_projects : "served by"
  projects ||--o{ api_token_projects : "limits"
  projects ||--o{ notify_subscriptions : "reports to"
  projects ||--o{ jenkins_jobs : "came from"

  runners ||--o{ runner_labels : offers
  runners ||--o{ runner_projects : serves
  runners ||--o{ runs : takes
  runs ||--o{ steps : has
  steps ||--o| artifacts : keeps
  steps ||--o{ log_shipping_step_offsets : "shipped to"
  runs ||--o{ notify_outbox : "is reported by"

  api_tokens ||--o{ api_token_projects : "limited to"

  notify_channels ||--o{ notify_channel_recipients : "mails or messages"
  notify_channels ||--o{ notify_channel_projects : "open to"
  notify_channels ||--o{ notify_subscriptions : "receives"
  notify_channels ||--o{ notify_outbox : "waits in"
  notify_outbox ||--o{ notify_outbox_deliveries : "was sent to"

  jenkins_connections ||--o{ jenkins_scans : "scanned by"
  jenkins_connections ||--o{ jenkins_jobs : lists
  jenkins_connections ||--o{ jenkins_plugins : lists
  jenkins_connections ||--o{ jenkins_nodes : lists
  jenkins_scans ||--o{ jenkins_scan_notes : notes
  jenkins_jobs ||--o{ jenkins_job_findings : finds
  jenkins_jobs ||--o{ jenkins_job_facts : shows
  jenkins_jobs ||--o{ jenkins_job_labels : asks
  jenkins_jobs ||--o{ jenkins_job_plugins : uses
  jenkins_nodes ||--o{ jenkins_node_labels : has

  log_shipping_destinations ||--o{ log_shipping_step_offsets : tracks
  log_shipping_destinations ||--o{ log_shipping_streams : tracks

  audit_entries ||--o{ audit_changes : changes
  bitbucket_workspace ||--o{ bitbucket_clone_scopes : "reported"
```

The audit and event tables (`audit_entries`, `audit_changes`, `audit_chain`, `events`,
`event_states`, `log_settings`) point at nothing else: see the last rule above.

## Where a project's code comes from

`projects` holds what every project has: `id`, `name`, and `source_kind` (`url`, `github` or
`bitbucket`). What differs by kind is one row in one table of its own, and the composite key
`(project_id, source_kind)` into `projects (id, source_kind)` lets a source row exist only for a
project of its own kind, and once:

| Kind | Table | Holds |
|---|---|---|
| `url` | `project_url_sources` | `repo_url` (what runners clone; `''` for a job imported without one) and `pipeline` (the `.flowgrid.yml` text) |
| `github` | `project_github_sources` | `github_repo_id` (survives a rename), `github_installation_id`, `full_name` |
| `bitbucket` | `project_bitbucket_sources` | `bitbucket_repo_uuid` (survives a rename), `full_name` |

The clone address of a forge project is derived (`https://github.com/<full_name>`), so a rename
changes one column. The view `project_repo_urls (project_id, repo_url)` is the one place that
knows how to make it, for any kind.

What the database guarantees: a `url` project always has its row (a trigger makes it, empty), a
forge project gets its `project_polls` row from a trigger, a project of one forge never becomes
one of another by `UPDATE` (a trigger), and a forge source row cannot sit under a project of
another kind.
What it cannot (SQLite has no deferred cross-table check): that a *new* forge project has its
source row. The code inserts the project and its row in one transaction, and
`a_project_has_exactly_the_source_of_its_kind` runs the check query on a realistic database.

Disconnecting a forge project is one transaction: delete its `project_polls`, `project_hooks`,
`project_refs` and source row, set `source_kind` back to `url` (the trigger makes the url row),
and write the old clone address into it. The project and its runs stay.

Connecting a `url` project is the mirror of it, also one transaction (`db/connect.rs`): keep its
pipeline in `project_former_url_sources`, delete the url row and anything left of an earlier
repository, set `source_kind`, switch the security check off, clear `runs.on_default_at` and
insert the source row (the trigger makes the poll row, so the first poll builds nothing).
Disconnecting puts the kept pipeline back. The kept row stays for as long as the project does:
it is also what gives a connected-in-place project build caches of its own for each repository.

## Tables

Sections follow the file. "Delete" is the policy of the foreign keys in the table.

### People and sessions

| Table | Purpose | Delete |
|---|---|---|
| `users` | Someone who can sign in: email (what they sign in with, lower case, unique in any case), `name` (shown to others, at most 100 characters, `''` for none), password hash (`!` for SSO only), `is_admin`, `disabled`. Disabled, never deleted | |
| `user_avatars` | A user's picture from their provider: `mime` (PNG, JPEG, GIF or WebP, by `CHECK`), the bytes (at most 1 MiB) and their SHA-256. Keyed by the user | CASCADE |
| `sso_providers` | An OpenID Connect provider; the client secret is sealed | |
| `sso_provider_scopes` | The scopes asked of it, in the typed order (`position`) | CASCADE |
| `sso_provider_domains` | The email domains admitted; no rows means any | CASCADE |
| `sso_provider_groups` | The names in the provider's `groups` claim that may sign in (`role` `allowed`) or make an admin (`admin`), in the typed order; no rows of a role means no rule of that kind | CASCADE |
| `signin_settings` | One row: whether an admin left password sign-in on (`password_login`). What is offered also depends on the server's `--force-password-login` and on whether a provider can be used | |
| `user_identities` | Who a provider's `sub` is here (never keyed by email) | CASCADE from user and provider |
| `sessions` | A sign-in: token hash, random `public_id`, times, client, and for SSO the provider and the sealed ID token. Defaults make the id and the times | CASCADE from user and provider |

### Forges and projects

| Table | Purpose | Delete |
|---|---|---|
| `github_app`, `bitbucket_workspace` | The one GitHub App and the one Bitbucket workspace, with sealed keys and tokens | |
| `bitbucket_clone_scopes` | The scopes Bitbucket reported for the clone token, as it listed them | CASCADE |
| `projects` | What is built (see above). `ai_allowed` (default yes) is an admin's switch for the AI assistant, `security_gate` (default no) for the security check. `default_branch` is the forge's, as the poller last saw it (`''`: not known) | RESTRICT while it has runs |
| `project_labels` | The labels a runner must all have to take its runs; none means any runner | CASCADE |
| `project_url_sources`, `project_github_sources`, `project_bitbucket_sources` | Where the code comes from, one table per kind | CASCADE |
| `project_former_url_sources` | A project that was connected after it was added by URL: the `pipeline` it had then | CASCADE |
| `project_polls` | `baselined`, the last poll error and the last webhook error of a forge project | CASCADE |
| `project_hooks` | The webhook: key (in its URL), sealed secret, the forge's id for it, time of the last signed delivery. No row, no hook | CASCADE |
| `project_refs` | The last state seen of each branch, tag and pull request (`branch`, `tag`, `pr`) | CASCADE |
| `project_secrets` | A value a build step is given by name: `name`, the sealed `value` (purpose `project-secret:<project_id>:<name>`, so it opens under no other project or name), when and by whom it was set. No route returns the value | project: cascade; user: set null |
| `project_secret_refs` | The branches and tags a secret is limited to (`kind`, `pattern`, `*` any text). No rows: every branch, tag and pull request of the repository itself | secret: cascade |
| `registry_logins` | A login to a container registry: `registry` (the host an image names, `docker.io` for Docker Hub), `username`, the sealed `password` (purpose `registry-login:<registry>:<username>`), when and by whom it was set | user: set null |
| `registry_grants` | A project that may pull with a login, and the repositories (`pull`, `*` any text). One login a project and registry: the key is `(project_id, registry)`, and the foreign key on `(registry_login_id, registry)` keeps the two the same | CASCADE from both |
| `members` | A user's role on a project (`viewer`, `operator`, `maintainer`) | CASCADE from both |

### Runners and runs

| Table | Purpose | Delete |
|---|---|---|
| `runners` | A machine that takes runs: capacity, credential hash, protocol version, `paused`, `revoked`, `restricted`, `pool` (`build` or `security`: which runs it takes), `last_seen_at`. Revoked, never deleted | |
| `runner_labels` | What a runner offers. A run goes to a runner that has every label of its project, whole words, so `linux2` does not satisfy `linux` | CASCADE |
| `runner_projects` | The projects a restricted runner serves | CASCADE from both |
| `registration_tokens` | What a new runner shows to register, once; carries `restricted` and `pool` over | |
| `runs` | One build: project, number, `state` (`queued`, `awaiting_approval`, `running`, `success`, `failure`, `timed_out`, `cancelled`, `lost`, `skipped`), `kind` (`manual`, `branch`, `tag`, `pr`), what it builds, the resolved `job` (a snapshot), runner, lease, `started_at` (NULL again when given back), `finished_at`, and `waited`: why it was still queued, as last seen | RESTRICT on project and runner |
| `steps` | The steps of a run; step 0 is the checkout. `started_at` and `finished_at` are the server's clock when the runner said so, NULL where nothing was measured. `reported_at`: when a scanner step's report was taken, and `unscanned`: how many files that report says were not scanned to the end. `skip_reason`: why the step's `when` left it out of this run, empty for a step of the job; the runner counts only those | CASCADE |
| `artifacts` | The archive a step kept: run, step, the step's `name`, `sha256`, `size`, `created_at`. The bytes are `artifacts/<id>.tar.gz` in the data directory, and an id is never used twice. Removed by a maintainer, by age, or when its project keeps too much, which removes the file too | CASCADE from steps |
| `findings` | One thing a scanner has found in a project, told apart by a keyed hash (`fingerprint`): tool, rule, severity, path, title, the exception a maintainer made (`excepted_until_at`, NULL if there never was one and 0 if it was taken away; `excepted_by_user_id`, `excepted_reason`), and what a model made of it (`ai_verdict`, `ai_fixable`, `ai_reason`, `ai_fix`, `ai_line`, `ai_model`, `ai_at`, `ai_from_default`) with a maintainer's answer (`ai_rating`, `ai_rated_by_user_id`). No source text and no secret; the model's words are redacted like a question | CASCADE from project |
| `run_findings` | That a security run saw a finding: the line, how many places, and whether it was new against the default branch when the run was judged (`is_new`) | CASCADE from both |

A security run is a row of `runs` with `gate = 'security'`: `pool` says which runners may take it,
`judged_at` when the server gave its verdict (NULL: it gave none), `on_default_at` when its commit was
last seen as the head of the default branch, `by_hand` that a person asked for it to be run again.

Indexes of `runs` worth knowing: `runs_number` is `UNIQUE (project_id, number)`, so two runs of a
project never share a number (a database guarantee, not only a consequence of the one connection) and
`MAX(number)` for the next run is one seek. `runs_runner_state (runner_id, state)` serves the count of
what a runner holds, asked at every claim. `runs_once` (one build per change) covers only `gate = ''`;
`runs_gate_once (project_id, sha, gate)` allows one check of each kind per commit, and
`runs_gate_started (project_id, started_at)` says when a project last had a check taken, which is
whose turn it is. `runs_project (project_id)` and `runs_runner_id (runner_id)`
stay because they give the lists of one project or runner their order by id without a sort: the unique
and the composite indexes cannot.

### AI assistant

| Table | Purpose | Delete |
|---|---|---|
| `ai_settings` | At most one row: the OpenAI-compatible endpoint, its sealed key, the model, whether it is on and whether plain http was accepted. **No row means off**, so the migration seeds none. Questions and answers are not stored; `ai.asked` in the audit log records that one was asked | |

### API tokens

| Table | Purpose | Delete |
|---|---|---|
| `api_tokens` | A user's token for scripts: public id, hash of the secret, `scope` (`read`, `write`), `all_projects`, expiry | CASCADE from user |
| `api_token_projects` | The projects a token is limited to (only read when `all_projects = 0`) | CASCADE from both |
| `api_settings` | One row: whether a token may never expire | |

### Notifications

| Table | Purpose | Delete |
|---|---|---|
| `notify_channels` | A Chat space, a mail account or a WhatsApp sending number (`kind` is `chat`, `email` or `whatsapp`). Columns of the other kinds are NULL, and a table `CHECK` says exactly which are set. The secret (the webhook address, the SMTP password or the WhatsApp token) is sealed with the channel id and target bound in | |
| `notify_channel_recipients` | The addresses of a mail channel, or the phone numbers (E.164, with the plus) of a WhatsApp channel, in typed order, once each whatever the case | CASCADE |
| `notify_channel_projects` | The projects a maintainer may connect to a channel | CASCADE from both |
| `notify_subscriptions` | Which channels a project reports to, and the rule (`all`, `failures`, `recovery`) | CASCADE from both |
| `notify_outbox` | One row per run and channel, made in the transaction that ends the run; `event` is the message as it will be sent | CASCADE from both |
| `notify_outbox_deliveries` | Who a queued message was already sent to, for WhatsApp, which sends one message per number: a retry skips them (Meta bills each message). Holds the SHA-256 of the number, not the number | CASCADE |

### Moving from Jenkins

`jenkins_connections`, `jenkins_scans`, `jenkins_scan_notes`, `jenkins_jobs`, `jenkins_job_findings`,
`jenkins_job_facts`, `jenkins_job_labels`, `jenkins_job_plugins`, `jenkins_plugins`, `jenkins_nodes`,
`jenkins_node_labels`: a connection, what a scan of it found, and what became a project. Everything
under a connection is `CASCADE`; the two user columns of a connection (who made it, who changed it) and the scan's starter are
`SET NULL`; a job's project is `SET NULL` (the project record may go, the finding stays). The raw
`config.xml` is never stored.

### Log shipping

| Table | Purpose | Delete |
|---|---|---|
| `log_shipping_destinations` | Where logs go (one row today): URL, auth, rotation, what is shipped, batching, retention, progress counters | |
| `log_shipping_step_offsets` | How far each step's log file has been shipped | CASCADE from destination and step |
| `log_shipping_streams` | The highest id shipped of `audit_events` and `run_events` (the run events are the `run.*` rows of `events`) | CASCADE |

### Audit and events

| Table | Purpose | Delete |
|---|---|---|
| `audit_entries` | Who changed what: append-only (triggers), hash-chained, kept until an admin sets a retention | |
| `audit_changes` | One row per changed field, covered by its entry's hash | RESTRICT |
| `audit_chain` | Where the chain stands, how far it was verified, what was pruned and exported (one row) | |
| `events` | What happened: state transitions, prunable by age and count | |
| `event_states` | What each transition detector saw last, so a change is reported once | |
| `log_settings` | How long each log is kept (one row) | |

## Reading a list column

The API and the audit log show a list as one text. The text is made where it is read, never stored:

```sql
COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels
          WHERE project_id = p.id), '') AS labels
```

and unmade where it is written (`db/projects.rs` for a project's labels, `db/runners.rs` for a runner's).
The tables' own `CHECK` allows only what `protocol::labels` allows: `a-z 0-9 - _ .`, 1 to 32 bytes.

## Changing the schema

1. **`migrations/0001_init.sql` is never edited again**, not even a comment. sqlx records its
   checksum in every database and will not start on one that recorded another file; a test pins it.
2. Every change is the next numbered file (`0002_<what>.sql`), forward-only: it only adds, and a
   column or table that must go is first unused for a release. A migration that rewrites data says
   what it does to existing rows. A merged one is never edited either. The server applies what is
   new when it starts; `/readyz` is not ready while the database is behind the build.
3. Run `cargo test schema_tests`. It fails with the name of what broke a convention. A new column
   that is a state, kind or flag gets its `CHECK`; a new foreign key gets its index and `ON DELETE`;
   a new boolean goes in the list of flags in `schema_tests.rs`; `schema_seed.sql` gets a row for a
   new table (the test that every table has one fails until it does).
4. Regenerate the entities and commit them with the change:
   `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`. Without it the same tests fail when
   an entity file differs from what the migration says, or when the compiled entity differs from
   the table in a column, a type, nullability or a key. Nothing needs a database at build time.
   Then change the repository functions that read or write the column (and their leak-matrix
   entries, see below). A statement written as text (`Sql`) is not checked by the compiler: the
   tests that run it are.
5. A column that is renamed in the database keeps its name in the JSON API: alias it in the query
   (`last_seen_at AS last_seen`) or with serde. The API is a contract, the schema is not.

`cargo test schema_tests` also upgrades a database of the first release, with a row in every table
(`src/server/testdata/first_release_seed.sql`, frozen), through every migration and compares each
row and value. A migration that means to change one says so in that test.

### Rebuilding a table

SQLite cannot change a `CHECK`, a column's type or a foreign key in place, so a new state or kind
means making the table again. **Do it exactly so.** Foreign keys are on and sqlx runs a migration
in a transaction, where they cannot be switched off: dropping a table there deletes, or empties,
every row that refers to it, without an error. The first line is what tells sqlx to open no
transaction; nothing may stand before it. Here for `runs`:

```sql
-- no-transaction
PRAGMA foreign_keys = OFF;
BEGIN;
-- 1. DROP VIEW and DROP TRIGGER for every view and trigger that names runs, its own included.
-- 2. CREATE TABLE runs_new (...) STRICT;
-- Columns by name: the script then also bears a second run (see below).
INSERT INTO runs_new (<columns>) SELECT <columns> FROM runs;
-- An id that AUTOINCREMENT has given is not given again, though its row is gone.
CREATE TEMP TABLE given AS SELECT seq FROM sqlite_sequence WHERE name = 'runs';
DROP TABLE runs;
ALTER TABLE runs_new RENAME TO runs;
DELETE FROM sqlite_sequence WHERE name = 'runs' AND EXISTS (SELECT 1 FROM given);
INSERT INTO sqlite_sequence (name, seq) SELECT 'runs', seq FROM given;
DROP TABLE given;
-- 3. CREATE INDEX for each index of runs, then the views and triggers of step 1.
-- A broken reference stops the migration here, with nothing committed.
CREATE TEMP TABLE broken (n INTEGER CHECK (n = 0));
INSERT INTO broken SELECT COUNT(*) FROM pragma_foreign_key_check;
DROP TABLE broken;
COMMIT;
PRAGMA foreign_keys = ON;
```

sqlx records such a migration after it ran, not with it: a server killed in between runs the
script again at its next start.

### Upgrading and going back

A database of the first release (2026-12-25) or later is upgraded by starting the newer build.
**A database made before it, by `v0.1.0-alpha.1` or any build up to then whose `0001_init.sql`
differs, cannot be upgraded automatically**: the server refuses to start on it and says so. Start
such an install with an empty data directory. There is no downgrade: an older build refuses a
database that has a newer migration, so going back means restoring the backup taken before the
upgrade.

## The data layer

All SQL is in `src/server/db/`. Nothing outside it names `sqlx` or `sea_orm`; code asks a
repository function, which takes an `Access`.

```text
handler / background job  ->  db::<area>::function(&Db or &Tx, &Access, ..)  ->  entities / Sql  ->  SQLite
```

* **`Db`** is the one pooled connection (the `sqlx` pool, `max_connections(1)`, WAL, foreign keys,
  the busy timeout of `sqlx`), seen through SeaORM's `DatabaseConnection` built from that same pool, so
  raw and ORM statements share the connection. **`Tx`** is a transaction on it (rolled back when
  dropped). A change and the audit entry that describes it are one `Tx`. Never hold either across
  slow work.
* **Entities** (`db/entity/`, 64, one per table) are generated from the migrated schema and are
  private to `db/`: types come from the table (`INTEGER` `i64`, a `CHECK (x IN (0, 1))` flag
  `bool`, `TEXT` `String`, `BLOB` `Vec<u8>`, nullable `Option`). `entity_tests` fails when a file
  differs from what the schema generates, and when a compiled entity differs from its table (columns,
  types, nullability, primary key); `UPDATE_ENTITIES=1` writes them again.
* **`Sql`** is for what the builder says badly: fixed `&'static str` fragments and bound values.
* **`Access`** is who is asking, and it is the emulation of row-level security (SQLite has none):

| Access | Sees | Acts with |
|---|---|---|
| `Admin` (session) | every project | admin |
| `Member` (session) | the projects of their memberships | the role of the membership |
| `Token` | the projects of its list (all of its user's when it has none), and for a user who is not an admin only those they are a member of too | the role, capped by the token's scope (`read` is viewer, `write` is operator) |
| `Runner` | the projects it serves: all, or `runner_projects` when it is restricted | no role: only what a runner does (claim, heartbeat, steps, logs) |
| `System` | every project | admin. Work no request started: expiry, poller, notifier, shipper, log upkeep, scans, start-up |

* **The rule is inside the function**, never in the handler: a read applies `Access::condition` or
  `Sql::within`, a write `within_role`; a project the access may not see answers like one that does
  not exist. Admin-only tables call `require_admin()`.
* **The leak matrix** (`db/leak_tests/`) is the proof. One fixture: three projects (A, B, C), five
  users (an admin; a maintainer of A; a viewer of B; an operator of A and viewer of B; nobody), two
  runners (one restricted to A, one not), four tokens (all projects and A-only, of the member of A and B
  and of the admin), and rows of every project-owned table in each project. Every `pub async fn`
  of `db/` has an entry: a read is run as each of the twelve accesses and must return exactly the rows of the projects
  that access may see; a write is tried by each access on each project and on one that does not
  exist, on a fresh copy of the database, and must change something only for an access that sees the
  project with at least the role; the rest are listed as open with the reason. A test fails for a
  function without an entry, and the harness is tested against functions that forget the rule.

### What may still talk to the database from outside `db/`

`db/conventions_tests.rs` reads the production source (test code excluded, see below) and fails
for `sqlx`, `sea_orm`, a raw statement, an entity or `Sql::new` outside `db/`.

| File | Why it is allowed |
|---|---|
| (none) | The allow-list is empty: every query of the server is in `db/`. A file is added here only with a reason, in `ALLOWED` of that test |

Two kinds of code are exempt, on purpose: `#[cfg(test)]` modules and test files (they seed and
inspect rows with plain SQL through `app.db`, the test-only handle to the same connection, so that a
test does not trust the repository it is checking), and `db/` itself (including the one
`sqlx::migrate!()` that applies the init file).

`Access::system()` is only for work no request started. The files that make one are listed with
their reasons in `SYSTEM_ACCESS` of the same test, and a test fails for a file that is not listed:

| File | Why |
|---|---|
| `src/server/poll.rs` | the poller and the commit-status sender are background loops: they watch every connected repository and report on every run of one, no request started them |
| `src/server/hooks.rs` | the hourly upkeep registers the webhooks that are missing, for every connected repository, with no request |
| `src/server/queue.rs` | the queue's own upkeep (lease expiry and renewal) runs with no request, and a run's end, a give-back and a run made by the poller or a test are on the queue's behalf after the route or the runner's lease said who may |
| `src/server/health.rs` | the health page is one cached answer for every admin, and the readiness probe has no caller: whole-server counts, no request's own view |
| `src/server/metrics.rs` | a scrape is judged by the metrics token, not by a user: whole-server counts for the operator |
| `src/server/audit/events.rs` | the event log writes itself: what a sign-in, a refusal, a run or a detector reports is looked up (names, facts, how often it happened lately) whoever the request was for, and the refused project is named although the caller may not see it |
| `src/server/audit/maintain.rs` | the upkeep of the logs: the background task checks the chain and prunes by retention, no request started it |
| `src/server/audit/mod.rs` | an entry names what it points at (a project, a run) as the writer of the log, not as the caller |
| `src/server/jenkins.rs` | a scan outlives the request that started it: its progress, result and failure are written as the system, and start-up fails the scans a stopped server left running |
| `src/server/notify/mod.rs` | the notification worker sends what the outbox holds for every channel, and records how it went: no request started it |
| `src/server/shipper/deliver.rs` | the shipper task: reads what is new and moves the checkpoints for the whole server, no request started it |
