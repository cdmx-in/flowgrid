# Coding standards

Short on purpose. Where a tool can enforce a rule, the tool is the standard and CI fails without it.

## Enforced by CI

| Rule | Tool |
|---|---|
| Formatting | `cargo fmt --check` |
| Lints, warnings are errors | `cargo clippy --all-targets -- -D warnings` |
| No `unsafe` in our code | `#![forbid(unsafe_code)]` at the crate root |
| No `unwrap`, `expect` or `panic!` outside tests and startup | clippy `unwrap_used`, `expect_used`, `panic` |
| Dependencies: advisories, licences, sources | `cargo deny check` |
| No secrets in history | gitleaks, full history |
| Workflow hygiene | zizmor, Actions pinned by commit SHA |
| Tests pass | `cargo test`, including integration tests on real containers |
| Web UI type checks and builds; no known advisories | `tsc --noEmit`, `vite build`, `npm audit`, osv-scanner on `web/package-lock.json` |

## Simplicity

1. **Does it need to exist?** If the need is a guess, do not build it. Say so in one line.
2. Standard library first, then a dependency already in the tree, then new code. A new
   dependency is the last resort.
3. No trait with one implementation, no generic with one caller, no setting for a value that
   never changes, no scaffolding for later.
4. Boring over clever. Fewest files. Deletion is a contribution.
5. A deliberate shortcut gets a comment that names its ceiling and the upgrade path:
   `// ponytail: one writer connection, add a read pool if list pages get slow`.
   `grep -rn "ponytail:"` is the debt list.

## Security rules for code

- **Parse at the edge.** Forge answers, the pipeline file, form input and API input become
  typed values once, at the boundary. Inside, code handles types, not strings.
  `deny_unknown_fields` on anything a user writes.
- **Every external input has a size limit.** Bodies, files, log lines, names.
- **Every route declares its permission in `routes()`** (`Need`). One gate enforces it, and
  handlers take the IDs it proved (`ProjectAccess`, `RunAccess`), not the path. A new or
  changed route also changes the role-matrix test, and names what an API token may do there in
  `tokens/declared.rs` (a test fails for a route that is missing, and the default is nothing).
  Every query that can return a project's data is scoped by who is asking: it is a repository
  function that takes an `Access` (below).
- **SQL is always parameterised.** Never build SQL from strings. All of it is in `src/server/db/`,
  as entities and the query builder, or, for what the builder says badly (joins, aggregates,
  keyset paging, the runs list with eight optional filters, the two logs), as `Sql`: `&'static str`
  fragments and bound values, nothing else, with a test that runs every variant and checks the
  plans. Nothing outside `db/` may name `sqlx` or `sea_orm` (`db/conventions_tests.rs` fails on it).
- **Never build a shell command from input.** Values reach steps as environment variables.
- **Secrets live in a secret type** whose debug and display output is `[redacted]`. Never log
  request bodies, headers or environment wholesale.
- **Compare secrets and signatures in constant time**, using the crypto library's verify call.
- **No crypto of our own.** Only the library calls named in TECH_STACK.md.
- **Paths from outside are canonicalised** and must stay under the data directory.
- **Every outbound call has a timeout.** No blocking work on the async runtime.
- **User-facing errors do not leak internals.** Details go to the log with a request ID.
## Database

Details and the reasons: [DATABASE.md](DATABASE.md). `src/server/schema_tests.rs` fails on a break.
The entities in `src/server/db/entity/` are generated from the migration and a test fails when
one drifts: `UPDATE_ENTITIES=1 cargo test --bin millgate entity_tests` writes them again.

- Names are snake_case. Every table is `STRICT`; the key is `id`; a foreign key is
  `<singular table>_id` and has an index and an explicit `ON DELETE` (`CASCADE` for a pure child,
  `SET NULL` for the user who did it, `RESTRICT` for history).
- A state, kind, role or outcome has a `CHECK (x IN (...))`; a boolean is `INTEGER NOT NULL CHECK (x IN (0, 1))`;
  a time is `<what>_at`, `INTEGER`, UTC seconds. `NOT NULL` wherever the code never stores NULL.
- A list is a table, never a comma-separated or JSON column. The API still shows the text: make it
  in the query (`group_concat(.. ORDER BY ..)`) and unmake it in the repository that writes it (`db/projects.rs`, `db/runners.rs`).
- Where a project's code comes from is one source row of its `source_kind`; read the clone address
  from `project_repo_urls`. Tests make rows with `server/fixtures.rs`, not by hand.
- A column renamed in the database keeps its name in the JSON API (alias it in the query).

### How to add a query

1. **A repository function**, in `src/server/db/<area>.rs`, a free `pub async fn` that takes
   `c: &impl Conn` (a `Db`, or the `Tx` of the change) and `access: &Access`, and returns a plain
   struct of its own (never an entity: those are private to `db/`). A handler calls it with
   `Access::of(&user)` (or `Access::runner(id)`); background work uses `Access::system()`, and the
   file that does is listed with its reason in `SYSTEM_ACCESS` of `db/conventions_tests.rs`.
2. **Apply the rule inside it.** A read of project-owned rows uses `access.condition(Column)` (the
   query builder) or `Sql::within(access, "p.id")` (raw); a project that the access may not see is
   answered exactly like one that does not exist. A write on a project's row uses the role its
   route needs (`within_role`) and returns "nothing changed" for a row it may not touch. An
   admin-only table starts with `access.require_admin()?`. Rows that belong to the caller are
   filtered by `access.user()`. A function that cannot take an `Access` (a lookup before anyone is
   signed in) is listed as `Entry::open` with the reason.
3. **An entry in the leak matrix**, `db/leak_tests/<area>.rs`: `Entry::read` for a read (and seed
   rows for each of the three projects, so that there is something to leak), `Entry::write` for a
   write, `Entry::open` for the rest. A test fails for a `pub async fn` of `db/` that has none.
4. **One transaction, one connection.** A change and its audit entry are one `Tx` (`audit::change(&tx, ..)`).
   Never hold a `Tx`, or the connection, across an `.await` of anything that is not the database.
5. **Single-table CRUD with the entity API; everything else with `Sql`**, whose text is
   `&'static str` and whose values are bound. A list that has a plan worth keeping gets a plan test.

## Audit and event logs

- **Every route that changes state writes an audit entry with before and after, through the
  richer API** (`audit::change`), in the transaction of the change. The before is read from the
  database in that transaction, not taken from the request. A route that writes none is listed in
  `server/audit/tests/guard.rs` with the reason, and a route missing from that list fails the
  build. A state change by a runner is an event (`audit::events`), listed there the same way.
- **A secret is never given to the log**: `Changes::secret("password")` says that it changed and
  holds no value. Never put a password, token, key or client secret in a `note` or a name.
- **A thing the log names is named as it was called**, in `Subject`, so that the entry outlives it.
- **An action or event has a line in `audit/registry.rs`**: title, category, tone, icon,
  sentence. The test of `docs/AUDIT_ACTIONS.md` fails until `UPDATE_GOLDEN=1` has written the
  table again. A sentence is parts rendered as text: no HTML, from the server or in the UI.
- **All SQL of the two logs is in `db/audit/`.** There the lists have filters that come and go,
  so a statement is made of fixed fragments and bound values (`Sql`), checked by the tests.
  Nowhere else touches those tables.
- **Never hold the one connection across slow work**: read in pages.

### For code that calls `audit::record`

`audit::record(db, actor, action, target, detail)` still works and keeps its signature. It writes
an entry with `detail` as its note and no before and after, finds the names of the target and the
role of the actor, turns the first names (`user_created`) into their ids (`user.created`) and shows
a name nobody registered as its id in words (`sso_login` is "Sso login", neutral, a generic icon).
Replace it where the change is a change of something:

```rust
// before
audit::record(&mut tx, audit::by(&user), "user_disabled", audit::user(id), "").await?;
// after: the transaction, the target by name, and what changed
let mut changes = audit::Changes::default();
changes.bool("disabled", Some(old.disabled), Some(disabled)); // no change, no entry
audit::change(
    &mut tx,
    audit::Entry::new("user.disabled", audit::Actor::user(&user))
        .target(audit::Subject::user(id, &old.username))
        .changes(changes),
).await?;
```

`Changes` has `text`, `long_text` (a pipeline: kept as two hashes and a redacted diff, never whole),
`bool`, `number`, `role`, `list`, `csv` and `secret`; a field whose name sounds like a secret
(`password`, `token`, `secret`, `session`, `webhook`, ...) is one whatever you declare, and the
registry test fails when you declare it otherwise. Never ship `before_value` or `after_value` off the box; `Entry` has
`target`, `project`, `outcome(Outcome::Denied, ErrorKind::Forbidden)`, `note` and `changes`. Then
register the id, add the route to `guard.rs`, and run the tests with `UPDATE_GOLDEN=1`. For what
happened rather than what someone did: `audit::events::emit(&app, Event::new("integration.failed")
.target(..).value(..))`, and `events::on_change` to report a change of state once.

## Web UI (`web/`)

- Every dropdown is `Select`, every modal is `Dialog`, every list of records is `DataTable`, and nothing asks with `window.confirm`:
  browser-default controls look unfinished. `web/test/standards.test.mjs` fails `npm test` (and so CI) on a native `<select>`, `confirm()`,
  an inline style, upper case or letter-spacing, a colour, radius or shadow that is not a token, a margin, padding or gap that is not a
  space token, and a `<button>` without a `type`.
- Space comes from tokens only (`--space-0` to `--space-8`, and the layout gaps built from them). An empty state is `Empty`: icon, title, one
  line of text, and its action under a token gap. The action is never a primary button, because the page header already has the primary one.
- An entity (a user, a runner, a project) has a page of its own, with its address in the table row as a real link. A `Drawer` is for a quick
  preview, never for the details of an entity.
- Untrusted text is rendered as React text. No `dangerouslySetInnerHTML`, `innerHTML` or
  `eval`, and no inline script or `style` attribute in `index.html`: the CSP refuses them.
- Nothing is loaded from another host. Assets are our own or permissively licensed, and the
  licence text goes in `web/public/assets/third-party.txt`.
- Motion shows a change of state. Scenery gets the `ambient` class so it rests when idle or
  hidden, and everything stops under `prefers-reduced-motion`.
- A state is a shape and a word, never colour alone. Every control works from the keyboard.
- Every time is 12-hour with AM/PM, in the person's own time zone, and a relative form beside it ("5:52 AM, 16 minutes ago"); the exact
  time with its zone is in the tooltip or the details. Text is sentence case. A machine name (an action such as `auth.signed_in`) is
  shown as words first ("Signed in") and the name beside it.
- Controls are flat and softly filled, never outlined: a filter is a pill that shows only its name until it has a value and then turns
  accent; toolbar buttons are pills; the search field is a filled field. The toolbar, the table and the pager of a list are one card.
  Focus is shown by a line or a ring, never removed. Values and labels are centred on each other.
- The page of one entity (a user, a runner, a project, a token) is built from `web/src/entity-ui.tsx` and the shared `Tabs`:
  a header card, tabs, cards of facts. Do not draw another header, tab strip or label/value list.
- Things are placed once: one home per setting (`docs/ARCHITECTURE.md`, "The web UI map"). A new page is a line in `routes.ts` and
  one in `nav.ts`, and a test fails for an admin page that is in neither.
- A page stylesheet is global once it is bundled. Start every rule of it with a class of its own page, and never style a bare element or a
  shared class such as `label.check` or `fieldset` there: the shipping wizard's did, and every checkbox in the product was
  misaligned (LESSONS, 2026-12-23). Shared elements are styled in `style.css` only.
- Mounting `web/` alone is not enough for a test that reads the server's route table or the docs: those tests read `../../src` and
  `../../docs`, and the CI web job mounts the whole repository.
## `unsafe`, C code and trusted modules

- Our code has no `unsafe`, and the compiler enforces it.
- If it ever becomes unavoidable: its own module, a `// SAFETY:` comment on every block, Miri
  in CI, two reviewers. The review question is the one the security skill asks: does any
  pointer, length or index in the block come from a request, file or network read?
- C code enters only through dependencies (SQLite, AWS-LC). No new C dependency without a
  recorded decision in TECH_STACK.md.
- The starred modules in [CODEMAP.md](CODEMAP.md) are the trusted core. Changes there need a
  second reviewer and a test for the refusing case.

## Tests

- Anything with a branch on a security path leaves a test behind that fails if the check is
  removed: signature, role, masking, fork gating, path handling.
- Parsers that read outside input get a fuzz target.
- Isolation claims are tested on a real container, by inspecting it, not by mocking the API.
- No test suites for trivial code. Test behaviour, not lines.

## Dependencies

The same bar applies to npm packages, with exact versions (`web/.npmrc`).
Adding a crate needs one paragraph in the pull request: what it does, why the standard library
or an existing dependency cannot, when it last released, how many crates it pulls in. No git
dependencies. Updates wait out a minimum release age unless they fix a vulnerability.

## Scanner suppressions

None without a reason and an expiry date on the same line. A suppression is a claim that will
be re-read by hand at every audit.

## Conventions

- UTC everywhere, RFC 3339 in APIs.
- HTTP API under `/api/v1`, JSON, one error shape.
- One init migration (`migrations/0001_init.sql`), edited in place until the first release. From the
  first release on, migrations only go forward: a numbered file that adds, and a released one is
  never edited. No upgrade steps for data that no deployment has. See [DATABASE.md](DATABASE.md).
- Structured logs with a request ID. Log events, not prose.
- Commits: small, one concern, imperative subject, Conventional Commits prefix.

## Documentation is part of the change

- State changed? Update [STATUS.md](STATUS.md) in the same pull request.
- File added or moved? Update [CODEMAP.md](CODEMAP.md).
- Learned something the hard way? One entry in [LESSONS.md](LESSONS.md).
- New dependency or runtime piece? One row in [TECH_STACK.md](TECH_STACK.md).
- No number in any document without how it was measured.
