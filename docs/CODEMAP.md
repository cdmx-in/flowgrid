# Code map

**Lines marked ✓ exist. Everything else is planned.** Add the mark in the same pull request that
creates the file. If a file moves, this map moves with it.

One Cargo package, one binary. Modules stay single files until one passes roughly 500 lines.

```
flowgrid/
├── README.md                   ✓
├── SECURITY.md                 ✓ disclosure policy, points to docs/SECURITY.md
├── LICENSE                     ✓
├── Cargo.toml  Cargo.lock      ✓ one package, lockfile committed
├── rust-toolchain.toml         ✓ pinned stable toolchain
├── deny.toml                   ✓ cargo-deny policy
├── build.rs                    ✓ embeds web/dist, or a placeholder page when it was not built
├── Dockerfile                  ✓ UI (Node), then the static binary, then the runner packages (nfpm), on distroless; HEALTHCHECK
├── .gitignore  .dockerignore   ✓
├── compose.yaml                server and one container runner, for small installs
├── packaging/                  ✓ see packaging/README.md
│   ├── nfpm.yaml  build.sh     ✓ the runner .deb and .rpm from one description (nfpm), and the archive and SHA256SUMS
│   ├── scripts/                ✓ dpkg maintainer scripts and RPM scriptlets
│   ├── runner.env  runner-README.txt  ✓ the settings file and the readme the packages install
│   ├── flowgrid-server.service ✓ systemd unit for the server
│   └── flowgrid-runner.service ✓ systemd unit for a native runner (/usr/bin/flowgrid)
├── migrations/                 ✓ `0001_init.sql`: the schema of the first release, commented by section and frozen; later changes are numbered files, forward-only. See [DATABASE.md](DATABASE.md)
├── src/
│   ├── main.rs                 ✓ subcommands: server, runner (register, run), healthcheck, lint, migrate jenkins; backup (not implemented)
│   ├── healthcheck.rs          ✓ `flowgrid healthcheck`: asks this host's /readyz, for a container HEALTHCHECK
│   ├── hash.rs                 ✓ hex and SHA-256 text: the one spelling used by tokens, the audit chain, the installer and the importer
│   ├── net.rs                  ✓ what "loopback" and "a public address" mean, once
│   ├── protocol.rs             ✓ messages between server and runner, protocol version, size caps
│   ├── pipeline.rs          ★  ✓ YAML into a typed Pipeline, strict subset, errors with line numbers
│   ├── checks.rs               ✓ what the editor and lint say beyond the parser: step lines, the field of an error, warnings
│   ├── secrets.rs           ★  ✓ seal and open, key loading. Who gets a step secret is `server/step_secrets.rs`
│   ├── oidc/                   ✓ the OpenID Connect client
│   │   ├── mod.rs           ★  ✓ discovery, keys, signatures, claim checks, PKCE, token request, userinfo
│   │   ├── picture.rs       ★  ✓ fetching a person's picture: public addresses only, size cap, type by magic bytes
│   │   └── token.rs         ★  ✓ a JWT read as data (fuzzed). `fixtures/` hold real discovery and key documents
│   ├── mask.rs              ★  ✓ log masking, used by runner and server (fuzzed)
│   ├── forge/
│   │   ├── mod.rs           ★  ✓ what both forges share: one request at a time, rate-limit pause, answer cap
│   │   ├── answers.rs       ★  ✓ what GitHub and Bitbucket answer, into checked types
│   │   ├── github.rs        ★  ✓ app JWT, installation tokens, conditional requests, hooks
│   │   └── bitbucket.rs     ★  ✓ workspace token, lists by UUID, build status, hooks
│   ├── jenkins/                   the Jenkins importer: never runs Groovy, never writes to Jenkins
│   │   ├── mod.rs                  ✓ module list
│   │   ├── client.rs            ★  ✓ read-only client: GET only, https, caps, redirects stay on the host, the token type
│   │   ├── xml.rs               ★  ✓ the only door to `config.xml`: no DOCTYPE, size, node and depth limits
│   │   ├── groovy.rs            ★  ✓ reads declarative Jenkinsfiles as data: lexer and call tree, no evaluation
│   │   ├── declarative.rs       ★  ✓ a declarative pipeline into steps and findings
│   │   ├── analyze.rs           ★  ✓ one job's `config.xml` into kind, class, findings and a draft
│   │   ├── findings.rs             ✓ finding codes, severities, the words and the Flowgrid alternative for each
│   │   ├── draft.rs             ★  ✓ writes `.flowgrid.yml` safely and reads it back with the strict parser
│   │   ├── scan.rs              ★  ✓ the secret scanner: kind, line, masked preview of four characters
│   │   ├── migrate.rs              ✓ list, fetch, analyse: shared by the wizard and the command
│   │   ├── report.rs               ✓ summary, text, JSON, Markdown and CSV
│   │   ├── cli.rs                  ✓ `flowgrid migrate jenkins`
│   │   └── golden_tests.rs, client_tests.rs   ✓ samples against `.golden` files, the client against the fake
│   ├── server/
│   │   ├── mod.rs              ✓ options, router, limits, headers, origin check, route-table test; opens the database through `db::Db`
│   │   ├── auth.rs          ★  ✓ passwords, sessions, roles, the permission gate, the login limit
│   │   ├── users.rs         ★  ✓ users, names and pictures, project access, own password
│   │   ├── home.rs             ✓ the home dashboard (its reads are `db/runs_home.rs`)
│   │   ├── sessions_list.rs ★  ✓ sessions: your own (list, end one, end the others), a user's for an admin, last-seen time; linked sign-ins (reads and writes are `db/sessions.rs`)
│   │   ├── userpages_tests.rs  ✓ home scoping, tiles, sessions, and the database's names
│   │   ├── sso.rs           ★  ✓ SSO start and callback, flow state, who the subject is here, provider logout
│   │   ├── sso_admin.rs     ★  ✓ providers, their check, linked sign-ins, the password sign-in switch
│   │   ├── sso_tests.rs        ✓ the SSO scenarios, against `tests/fake_oidc`
│   │   ├── access_tests.rs     ✓ role matrix, non-members, revocation
│   │   ├── security_tests.rs   ✓ forgery, replay, races, limits
│   │   ├── poll.rs          ★  ✓ poll loop, diff against last-seen refs, one run per change, commit statuses, how often each repository is polled
│   │   ├── poll_tests.rs       ✓ polling and the connect flow against the fake API
│   │   ├── repo.rs          ★  ✓ a connected repository: which forge, and how to ask it (list, file, status, hooks)
│   │   ├── hooks.rs         ★  ✓ the webhook route, registering and removing hooks, disconnecting a repository
│   │   ├── hook_tests.rs       ✓ Bitbucket, webhooks and polling intervals against both fakes
│   │   ├── github_ui.rs     ★  ✓ manifest flow, repository picker
│   │   ├── bitbucket_ui.rs  ★  ✓ paste the token, repository picker
│   │   ├── api.rs              ✓ /api/v1 JSON handlers and the log event stream
│   │   ├── runs_list.rs     ★  ✓ the Jobs list: parsing, cursors and the page; every run the caller (or their token) may see, scoped in the SQL of `db/runs_list.rs`
│   │   ├── runs_list_tests.rs  ✓ scope and leakage, cursors, filters, 50,000 runs and query plans
│   │   ├── health.rs           ✓ /healthz, /readyz (cached, one at a time) and the stats of the Health page
│   │   ├── health_tests.rs     ✓ readiness failures, no leaks, day-boundary buckets, percentiles
│   │   ├── metrics.rs       ★  ✓ counters, the token, /metrics page and its cache and timeout
│   │   ├── metrics_tests.rs    ✓ strict text-format reader, values, cardinality, cost, token handling
│   │   ├── projects.rs      ★  ✓ projects added by URL: validation, settings, pipeline save
│   │   ├── projects_tests.rs   ✓ who may edit what, labels and sources
│   │   ├── notify/
│   │   │   ├── mod.rs       ★  ✓ events and rules, the outbox written when a run ends, the worker, retries
│   │   │   ├── chat.rs      ★  ✓ the accepted webhook address, the Cards v2 message, the post
│   │   │   ├── mail.rs      ★  ✓ the HTML and text template, the message, SMTP
│   │   │   ├── whatsapp.rs  ★  ✓ the template message through Meta's Cloud API: the fixed host, the four parameters, Meta's error codes as sentences, one request per number
│   │   │   ├── routes.rs    ★  ✓ channels (admin), a project's choices (maintainer), the test button
│   │   │   ├── tests.rs        ✓ fake Chat and SMTP servers, the Cards v2 validator, all scenarios
│   │   │   ├── tests/whatsapp.rs ✓ WhatsApp against a fake Graph API server: the four parameters, Meta's error codes, retries that skip who was sent to
│   │   │   └── golden/         ✓ cards and mails as reviewed
│   │   ├── schema_tests.rs     ✓ the conventions of DATABASE.md as tests: snake_case, STRICT, keys and foreign-key names, ON DELETE and indexes, CHECKs, `_at` as INTEGER, no list columns, a row in every table and clean `foreign_key_check` / `integrity_check`
│   │   ├── schema_seed.sql     ✓ that row in every table (placeholders only)
│   │   ├── fixtures.rs         ✓ (tests) a project with its source and labels, a runner with its labels
│   │   ├── jenkins.rs       ★  ✓ the wizard's API under `/api/v1/jenkins`: connections, test, scan (cancel, two-hour cap), drafts, import (secret agreement and redaction), reports. Admin only
│   │   ├── jenkins_tests.rs    ✓ the wizard end to end against the fake, and what must never leak
│   │   ├── web.rs              ✓ serves the embedded UI and its content security policies
│   │   ├── page.rs             ✓ cursor pagination: `limit`, `cursor`, `X-Next-Cursor` and `Link`
│   │   ├── tokens/          ★  ✓ personal API tokens. `mod.rs` the token, the bearer check, `authenticate`,
│   │   │                         the access narrowing. `declared.rs` which routes a token may use.
│   │   │                         `manage.rs` make, list, revoke, `me`. Their SQL is `db/tokens.rs`.
│   │   │                         `rate.rs` the limits. `openapi.json` and `openapi.rs` the document.
│   │   │                         `tests.rs`
│   │   ├── install.rs          ✓ /install/: the runner packages, their checksums, the install script. Public, read-only
│   │   ├── install_runner.sh   ✓ the install script, a template with the server's address
│   │   ├── install_tests.rs    ✓ listing, hostile names, the download cap, hostile addresses
│   │   ├── runner_api.rs    ★  ✓ register, claim, heartbeat, logs, status, version check
│   │   ├── queue.rs         ★  ✓ run states, leases, which runner may take which run
│   │   ├── step_secrets.rs  ★  ✓ project secrets: the routes, and which a step gets when its run is claimed
│   │   ├── registries.rs    ★  ✓ registry logins: the routes, what is refused, and which login a step's image is pulled with
│   │   ├── deploy.rs        ★  environments, allowed branches, approvals, deployment records
│   │   ├── artifacts.rs     ★  ✓ kept files: the runner's upload, download, removal, expiry
│   │   ├── logs.rs             ✓ log files and their cap, and what one page or one stream tick may read of them
│   │   ├── timing.rs           ✓ where a run's time went and what is usual for it, in plain code
│   │   ├── ai.rs            ★  ✓ the AI assistant's one endpoint: settings, the address rule, the client, the limits
│   │   ├── explain.rs       ★  ✓ "why did it fail" and "why was it slow": the one function everything sent passes through, what of an answer is shown
│   │   ├── gate.rs          ★  ✓ the security check: its fixed steps, taking a scanner's report, the verdict
│   │   ├── sarif.rs         ★  ✓ a scanner's report from a hostile repository: bounded, one pass, no source text kept
│   │   ├── findings.rs      ★  ✓ the findings routes, exceptions, rating an answer, running a check again
│   │   ├── triage.rs        ★  ✓ what a model is asked about findings, what may be sent, and what follows from its answer. Changes no verdict
│   │   ├── gate_tests.rs       ✓ the check end to end: nothing in a repository turns it off, new against old, pools, hostile reports
│   │   ├── testdata/           ✓ reports of the pinned scanner images, read by the tests of sarif.rs
│   │   ├── mcp.rs           ★  ✓ `POST /mcp`: the protocol and the seven tools, with the permissions of the API token
│   │   ├── ai_tests.rs, mcp_tests.rs, fake_openai.rs  ✓ against a fake model server: off means nothing sent, planted secrets, injection; the protocol and the tools' permissions
│   │   ├── geoip.rs            ✓ where an IP address is, from the operator's own GeoLite2-City database: read when a page is, never stored
│   │   ├── edge.rs          ★  ✓ the client address behind a trusted proxy (`--trusted-proxy`), the deadline of a body, the room for requests and streams
│   │   ├── shipper/            ✓ log shipping to OpenSearch
│   │   │   ├── mod.rs             ✓ settings of timing, counters, the handle the server holds
│   │   │   ├── config.rs       ★  ✓ settings and their checks: address, prefix, rotation and index names, secrets
│   │   │   ├── client.rs       ★  ✓ HTTP to OpenSearch, answers capped, failures cleaned of secrets
│   │   │   ├── docs.rs         ★  ✓ lines and documents: split, cut, UTF-8, `_id`, index
│   │   │   ├── deliver.rs         ✓ the task: batches, per-item results, back-off, checkpoints
│   │   │   ├── setup.rs           ✓ test connection, template, policy, index, test event
│   │   │   ├── api.rs          ★  ✓ the admin routes
│   │   │   └── fake_os.rs, tests*.rs  ✓ a fake OpenSearch, the tests, one ignored test for a real cluster
│   │   ├── db/              ★  ✓ THE DATA LAYER: every statement of the server. See [DATABASE.md](DATABASE.md)
│   │   │   ├── mod.rs          ✓ `Db` (the one pooled connection, SeaORM on the sqlx pool), `Tx`, `Conn`, `Error`; opens and migrates
│   │   │   ├── access.rs    ★  ✓ `Access` (Admin, Member, Token, Runner, System) and the visibility rule: `condition` for the query builder, `Sql::within` / `within_role` for raw statements
│   │   │   ├── sql.rs       ★  ✓ `Sql`: fixed `&'static str` fragments and bound values, the one raw-statement type
│   │   │   ├── entity/         ✓ 64 generated entities, one per table, private to `db/` (`UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests` writes them)
│   │   │   ├── projects.rs, forge.rs, github.rs, bitbucket.rs  ✓ projects, sources, polls, hooks, refs, members; the forge settings; the role of a caller in a project or run
│   │   │   ├── runs.rs, runs_list.rs, runs_home.rs, runners.rs  ✓ the queue, a run and its steps, the Jobs list (asserted plans), the home page, runners
│   │   │   ├── users.rs, sessions.rs, sso.rs, tokens.rs  ✓ people, sign-ins, providers, API tokens
│   │   │   ├── ai.rs           ✓ the AI assistant's settings and the per-project switch
│   │   │   ├── secrets.rs      ✓ a project's step secrets: sealed values and their branch and tag limits
│   │   │   ├── registries.rs   ✓ registry logins and their grants
│   │   │   ├── artifacts.rs    ✓ the archives steps kept
│   │   │   ├── gate.rs         ✓ the security check's runs, findings, exceptions and the model's opinions
│   │   │   ├── notify.rs, jenkins.rs, shipping.rs, health.rs  ✓ channels and the outbox, the importer, log shipping, whole-server counts
│   │   │   ├── audit/          ✓ both logs: `write.rs`, `read.rs`, `maintain.rs`, `names.rs` (the facts an entry names)
│   │   │   ├── entity_tests.rs ✓ the entity files and the compiled entities against the schema
│   │   │   ├── conventions_tests.rs ✓ nothing outside `db/` names sqlx or sea_orm; the files that may make `Access::system()`
│   │   │   ├── debug_tests.rs  ✓ a type that holds a sealed secret prints `[redacted]`, not its bytes
│   │   │   └── leak_tests/     ✓ the leak matrix: the fixture, and one file per area with its seed rows and an entry for every repository function
│   │   └── audit/           ★  ✓ the audit log and the event log
│   │       ├── mod.rs          ✓ `change` (the way to write an entry), `record` (the first interface, kept), Actor, Subject, Changes, request context
│   │       ├── registry.rs  ★  ✓ every action and event: category, tone, icon, sentence, fields; the sentence renderer
│   │       ├── types.rs        ✓ the closed sets (category, tone, icon, outcome, via, error kind)
│   │       ├── chain.rs     ★  ✓ the hash of an entry and the encoding it is a hash of
│   │       ├── redact.rs    ★  ✓ what of a long text may enter the log: hashes, and a diff with secrets hidden
│   │       ├── events.rs       ✓ the event log: runs, runners, polling, sign-in, refusals; the background tasks
│   │       ├── api.rs          ✓ what the UI and the exports read: lists, an entry, facets, check, settings, export
│   │       ├── prepare.rs   ★  ✓ an entry or event as rows: clipping, redaction, no database
│   │       ├── maintain.rs     ✓ check the chain, prune by retention, keep: the logic of the upkeep (its SQL is `db/audit/maintain.rs`)
│   │       └── tests/          ✓ by topic; `guard.rs` lists every route that changes state; `preview.rs` seeds a log to look at
│   └── runner/
│       ├── mod.rs              ✓ register, claim loop, heartbeat, drain
│       ├── docker.rs        ★  ✓ container executor: network, workspace volume, limits, cleanup
│       ├── keep.rs          ★  ✓ a step's `artifacts:`: the packing script, the file it lands in, the upload
│       ├── archive.rs       ★  ✓ reading a kept `.tar.gz` as hostile input: the check and the unpack
│       ├── shell.rs         ★  not built: shell executor (job user, clean environment, process cleanup)
│       ├── native.rs        ★  ✓ the built-in steps (`uses:`): a pinned image and a fixed command for each
│       ├── trigger.js       ★  ✓ the `zscan` and `qa-sephire` steps: start a run, wait for its verdict
│       └── clone.rs         ★  ✓ the fixed, hardened clone step
├── web/                        ✓ the React UI (TypeScript, Vite). Node at build time only
│   ├── package.json  package-lock.json  .npmrc   ✓ exact versions, no install scripts
│   ├── public/assets/          ✓ logo, third-party licences, theme.js and ambient.js (run before the first paint)
│   ├── test/                   ✓ `node --test`: the pure logic of every page, and `standards.test.mjs`, which fails on a page that breaks the UI's rules
│   └── src/                    ✓ the shell and the foundations: main.tsx (session, the page for a route), routes.ts (the one table of
│                                 routes), nav.ts (the sidebars), portal.tsx, shell.tsx, select.tsx, dialog.tsx, datatable.tsx and
│                                 tablelogic.ts, menu.tsx, tabs.tsx, fields.tsx (the 12-hour date and time), time.ts and timeview.tsx
│                                 (every time), ui.tsx, api.ts, entities.ts, user.ts, appearance.ts and prefs.ts (theme), style.css
│                               ✓ the user's pages: home.tsx, account.tsx, help.tsx, userui.tsx, format.ts, roles.ts, signin.ts, helptext.ts;
│                                 jobs.tsx and jobs-logic.ts (the Jobs page); projects.tsx (the Projects list); tokenpages.tsx, tokens.ts, tokens.css, apihelp.tsx, openapi.ts
│                               ✓ the admin portal: users.tsx, usertabs.tsx, sessions.tsx, userpage.css, userlogic.ts, runners.tsx, runner_install.tsx and runner_commands.ts,
│                                 mgmtprojects.tsx, health.tsx and stats.ts (the Overview), pages.tsx (projects, GitHub, Bitbucket),
│                                 notify.tsx and notifylogic.ts (Notifications), sso-page.tsx, sso-parts.tsx, sso.ts, sso.css (single sign-on),
│                                 jenkins-page.tsx, jenkins.ts, jenkins.css, migrate-select.tsx and migrate-dialog.tsx (the Jenkins wizard),
│                                 shipping*.ts(x), shipping.css (log shipping), auditlog.tsx, activity.tsx, logtable.tsx, logfilters.tsx,
│                                 logbits.tsx, entrydialog.tsx, auditselect.tsx, icons.tsx, auditlib.ts, auditTime.ts, auditlog.css (the logs)
│                               ✓ the background: ambient.ts, ambient-toggle.tsx, ambient.css; the project pages: run.tsx, wizard.tsx,
│                                 editor.ts, log.ts, art.tsx (own SVG), scene.ts, starter.yml, secrets.tsx (a project's Secrets tab), registries.tsx (registry logins and grants)
│                               ✓ timing.tsx (the run page's timing), explain.tsx (asking the AI assistant), ai.tsx (its admin page),
│                                 security.tsx (the security check: a project's tab, a run's findings, exceptions)
│                               ✓ the pipeline as steps and code: pipeline-ui.tsx, steps.ts (edits one step's lines of the file),
│                                 code.tsx (every code block and editor), highlight.ts, pipeline.css,
│                                 catalog.ts (the built-in step types of the add-step wizard)
├── fuzz/                       ✓ fuzz targets and seeds: pipeline, forge answers, ID token, Jenkins config, script and modules, log masking. Planned: archive
├── clippy.toml                 ✓ tests may unwrap
├── tests/                      ✓ e2e.rs: real containers. health.rs: the binary on sockets, TLS and healthcheck, no Docker. jenkins_cli.rs:
│                                 the command as a process. fake_github/, fake_bitbucket/, fake_oidc/, fake_jenkins/: the fake APIs.
│                                 jenkins_golden/: sample `config.xml` files and their expected results. Planned: deploy flow
│   ├── install/                ✓ run.sh: the install script in Ubuntu, Debian, Rocky, Alma and Alpine containers against a real server
│   └── mail/                   ✓ run.sh: the mail sender against a throwaway Postfix. systemd.sh, beside install/run.sh, needs a throwaway host
├── .github/workflows/          ✓ ci (scans, canary, runner packages, images; nightly also fuzz). Planned: release
└── docs/                       ✓ these documents (listed below)
```


## Documents

| File | Holds |
|---|---|
| `README.md` | What it is, deploy target, review entry point |
| `docs/STATUS.md` | What exists and what is decided |
| `docs/PLAN.md` | Scope, four milestones, phases with acceptance checks, open questions |
| `docs/SECURITY.md` | Threat model and controls |
| `docs/API.md` | The API and personal tokens: authentication, scopes, limits, errors, pages, recipes |
| `docs/ARCHITECTURE.md` | Components, network, runners, life of a run and a deploy, what survives what |
| `docs/DATABASE.md` | The schema: conventions, every table with its purpose and `ON DELETE` policy, an ER diagram, how to change it |
| `docs/TECH_STACK.md` | Choices and rejected alternatives |
| `docs/INTEGRATIONS.md` | Built-in integrations by release, GitHub and Bitbucket compared |
| `docs/JENKINS_REFERENCE.md` | Jenkins features from its source, with a verdict for each, and what the importer does with them |
| `docs/MIGRATING_FROM_JENKINS.md` | The Jenkins importer: classes, finding codes, drafts, the wizard, the command, limits |
| `docs/LESSONS.md` | Prior art and our own lessons |
| `docs/CODING_STANDARDS.md` | Rules for code and reviews |
| `docs/CODEMAP.md` | This file |
| `docs/AUDIT_ACTIONS.md` | Every action and event with category, tone, icon and sentence. Generated: a test fails when it drifts |

## ★ Security-critical modules

A change to a starred file needs: a second reviewer, a test for the refusing case (wrong
digest, missing role, untrusted run offered to a shell runner, masked output), and for parsers
a fuzz target. It also triggers the
`/security-audit --diff` step in [SECURITY.md](SECURITY.md#11-how-and-when-the-security-review-skill-runs).


## Components (`web/src/`)

| Component | Where | For |
|---|---|---|
| `Select`, `FilterSelect` | `select.tsx` | Every dropdown: single or multiple, search, groups. A filter in a toolbar is a pill |
| `Dialog`, `Drawer`, `ConfirmDialog` | `dialog.tsx` | Every modal, every side panel, every "Are you sure?" (never `window.confirm`) |
| `DataTable` | `datatable.tsx`, logic in `tablelogic.ts` | Every list of records: search, filters, sort, pages, selection, CSV, the view in the address |
| `MenuButton` | `menu.tsx` | A menu of actions: the "⋮" of a row |
| `Shell` | `shell.tsx` | The frame: sidebar, top bar, user menu, breadcrumbs. The sidebars are data in `nav.ts`, the routes are a table in `routes.ts` |
| `Time` and `formatDateTime` | `timeview.tsx`, `time.ts` | Every date and time, as "22 Dec 2026, 10:29 PM" |
| `Tabs` | `tabs.tsx` | Tabs with arrow keys and the ids that tie a tab to its panel; the chosen tab lives in the address (`useQueryState`) |
| `Empty` | `ui.tsx` | Every "nothing here": one rhythm, the action never primary |

`web/test/standards.test.mjs` checks that they are used.

## Where things go

| If you are adding | It goes in |
|---|---|
| A new route | `server/api.rs` or `projects.rs`, listed in `routes()` with its `Need`, in `tokens/declared.rs` (what a token may do: none unless you decide), in the role-matrix test, and, if it changes state, as an audit entry (`audit::change`, with before and after) listed in `audit/tests/guard.rs` with its action or with the reason it writes none. A route a token may use is also in `tokens/openapi.json` |
| A new list across projects | Its own module with its SQL in one place, taking `runs_list::Scope`-style access into the query, with a test that a member sees none of another project |
| A new action or event | one line in `audit/registry.rs` (the test `docs/AUDIT_ACTIONS.md` is generated from: run the tests with `UPDATE_GOLDEN=1`) |
| A new page | `web/src/`, its row in `routes.ts` and its place in `nav.ts`. The server's `/mgmt/{*page}` and `/account/{*page}` wildcards serve it; anywhere else it needs a `web::shell` route so that it loads directly |
| A third forge | `forge/<name>.rs` for its API, a variant of `Repo` in `server/repo.rs`. Do not widen `Repo` for one forge |
| Another executor | `runner/<name>.rs`. Ask first whether it is needed |
| A notification channel | One file under `server/notify/`, like `chat.rs`, `mail.rs` and `whatsapp.rs`, with its kind in `Config`, `routes::build`, the `kind` CHECK of `notify_channels`, the dropdown of `web/src/notify.tsx` (Slack and a generic webhook are not built) |
| A database change | A new numbered file in `migrations/` that only adds (`0001_init.sql` is frozen; rebuilding a table has its own rules). Then: `docs/DATABASE.md`, `schema_seed.sql` for a new table, `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`, `cargo test schema_tests`, and the repository functions that read the new columns (with their leak-matrix entries) |
| A new MCP tool | `tools()` and `run_tool` in `server/mcp.rs`, with the access check the REST route for the same thing uses, and a line in the MCP tests that someone without access is told "not found" |
| A new query | A repository function in `src/server/db/<area>.rs` that takes an `&Access`, and its `Entry` in `db/leak_tests/<area>.rs`. See "How to add a query" in [CODING_STANDARDS.md](CODING_STANDARDS.md) |
| A new subcommand | `main.rs`, and ask first whether it is needed |
| A new counter or gauge | `server/metrics.rs`. Labels are fixed lists, never a name or a path |
| A file the server hands out to hosts without Flowgrid | `server/install.rs`, with its route in `routes()` as `Public`, and a test that names it |
| A new Jenkins finding | Its words in `jenkins/findings.rs`, where the analysis raises it, a sample in `tests/jenkins_golden/` (the catalog test fails without one), a row in MIGRATING_FROM_JENKINS.md |
## Not in the tree on purpose

No `plugins/`, no `common/` or `utils/` grab-bag, no workspace of crates, no router, state or
animation library in the UI, no generated API client.
