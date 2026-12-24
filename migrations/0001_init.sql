-- Flowgrid database schema. One file: before the first release it is edited in place, and from
-- then on every change is a new numbered migration that only adds (see docs/DATABASE.md).
--
-- CONVENTIONS (a test in src/server/schema_tests.rs fails when one is broken)
--   * Names are snake_case: ^[a-z][a-z0-9]*(_[a-z0-9]+)*$ for tables, columns, indexes, triggers.
--   * Tables are plural nouns and STRICT. A table with exactly one row is named for the thing
--     (`github_app`, `bitbucket_workspace`, `audit_chain`) or is `*_settings`; its `id` is 1 by CHECK.
--   * Every table has `id INTEGER PRIMARY KEY`, except a join table or list (its primary key is
--     its columns), `sessions` and `registration_tokens` (their hash is the key).
--   * A foreign key is `<singular of the table it points at>_id`, with a role in front where
--     the role matters (`created_by_user_id`). Every foreign key has an index that starts
--     with its columns, and an explicit ON DELETE:
--       CASCADE   a pure child: members, sessions, tokens, identities, labels, steps, offsets
--       SET NULL  a user who did something (created_by, started_by): the thing outlives him
--       RESTRICT  history: a project or a runner with runs cannot be deleted
--   * Every point in time is `<what>_at`, INTEGER, seconds since the epoch, UTC. Where the code
--     has no time to give, a `_at` that is NOT NULL says "never" as 0 and is documented as such;
--     all others are NULL until it happens.
--   * A boolean is INTEGER NOT NULL CHECK (x IN (0, 1)). A state, kind, role or outcome has a
--     CHECK (x IN (...)) with every value the code writes.
--   * A list is a table (one row per item, UNIQUE per owner, `position` where order shows), never
--     a comma-separated or JSON column. A BLOB is a secret sealed under the master key, but for
--     `user_avatars.image`, which is a picture.
--   * The audit and event tables name the user, project or runner they are about with a plain
--     id and the name as it was, and have NO foreign keys on purpose: a row must stay true after
--     its subject is renamed or gone. `runs.job` is a snapshot on purpose, too: what ran is what
--     was resolved when the run was made, whatever the project says later.

-- ================================================================================================
-- 1. People: users, single sign-on, sessions
-- ================================================================================================

-- Someone who can sign in. A user is disabled, never deleted: the audit log names ids.
CREATE TABLE users (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL CHECK (length(email) > 0), -- what they sign in with, kept in lower case
  name TEXT NOT NULL DEFAULT '',                -- shown to others, at most 100 characters. '': none
  password_hash TEXT NOT NULL,                  -- '' for a user who only signs in with SSO
  is_admin INTEGER NOT NULL DEFAULT 0 CHECK (is_admin IN (0, 1)),
  disabled INTEGER NOT NULL DEFAULT 0 CHECK (disabled IN (0, 1))
) STRICT;
CREATE UNIQUE INDEX users_email ON users (lower(email));

-- A user's picture, fetched from their provider at sign-in (at most 1 MiB, the type read from the
-- bytes). Its key is the user's: there is one or none.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE user_avatars (
  user_id INTEGER PRIMARY KEY NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  mime TEXT NOT NULL CHECK (mime IN ('image/png', 'image/jpeg', 'image/gif', 'image/webp')),
  image BLOB NOT NULL,
  hash TEXT NOT NULL                            -- SHA-256 of the bytes, in hex
) STRICT;

-- An OpenID Connect provider. Flowgrid is the relying party.
CREATE TABLE sso_providers (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL CHECK (length(name) > 0),
  kind TEXT NOT NULL CHECK (kind IN ('google', 'authbridge', 'generic')),
  issuer_url TEXT NOT NULL,
  client_id TEXT NOT NULL,
  client_secret BLOB,                           -- sealed. NULL: a public client
  create_users INTEGER NOT NULL DEFAULT 0 CHECK (create_users IN (0, 1)),
  link_by_email INTEGER NOT NULL DEFAULT 0 CHECK (link_by_email IN (0, 1)),
  enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
  created_at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX sso_providers_name ON sso_providers (lower(name));

-- The scopes a provider is asked for, in the order they were typed.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE sso_provider_scopes (
  sso_provider_id INTEGER NOT NULL REFERENCES sso_providers (id) ON DELETE CASCADE,
  position INTEGER NOT NULL CHECK (position >= 0),
  scope TEXT NOT NULL CHECK (length(scope) BETWEEN 1 AND 128 AND scope NOT LIKE '% %'),
  PRIMARY KEY (sso_provider_id, position),
  UNIQUE (sso_provider_id, scope)
) STRICT, WITHOUT ROWID;

-- The email domains that may sign in through a provider. No rows: any.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE sso_provider_domains (
  sso_provider_id INTEGER NOT NULL REFERENCES sso_providers (id) ON DELETE CASCADE,
  position INTEGER NOT NULL CHECK (position >= 0),
  domain TEXT NOT NULL CHECK (length(domain) BETWEEN 1 AND 255 AND domain NOT LIKE '% %'),
  PRIMARY KEY (sso_provider_id, position),
  UNIQUE (sso_provider_id, domain)
) STRICT, WITHOUT ROWID;

-- The names in a provider's `groups` claim that may sign in ('allowed') and that make an admin
-- ('admin'). No rows of a role: no rule of that kind.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE sso_provider_groups (
  sso_provider_id INTEGER NOT NULL REFERENCES sso_providers (id) ON DELETE CASCADE,
  role TEXT NOT NULL CHECK (role IN ('allowed', 'admin')),
  position INTEGER NOT NULL CHECK (position >= 0),
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 128),
  PRIMARY KEY (sso_provider_id, role, position),
  UNIQUE (sso_provider_id, role, name)
) STRICT, WITHOUT ROWID;

-- What an admin chose about signing in. One row. `password_login` is only the admin's choice:
-- the server offers a password all the same while no provider can be used, or when it is
-- started with --force-password-login.
CREATE TABLE signin_settings (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  password_login INTEGER NOT NULL DEFAULT 1 CHECK (password_login IN (0, 1))
) STRICT;
INSERT INTO signin_settings (id) VALUES (1);

-- Who a provider's subject is here. The key is never the email.
-- ON DELETE CASCADE from both: an identity is meaningless without its user or its provider.
CREATE TABLE user_identities (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  sso_provider_id INTEGER NOT NULL REFERENCES sso_providers (id) ON DELETE CASCADE,
  issuer_url TEXT NOT NULL,                     -- of the provider when this was linked
  sub TEXT NOT NULL,
  email TEXT NOT NULL DEFAULT '',               -- verified, at the last sign-in
  created_at INTEGER NOT NULL,
  last_login_at INTEGER NOT NULL,
  UNIQUE (sso_provider_id, issuer_url, sub)
) STRICT;
CREATE INDEX user_identities_user_id ON user_identities (user_id);

-- A sign-in. The browser holds the token, the database its hash. `public_id` is what the UI and
-- the API call a session: random, and not computable from the hash.
-- ON DELETE CASCADE from the user and from the provider: they end the session.
CREATE TABLE sessions (
  token_hash TEXT PRIMARY KEY NOT NULL,
  public_id TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))) UNIQUE,
  user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL DEFAULT (unixepoch()),
  last_seen_at INTEGER NOT NULL DEFAULT (unixepoch()),
  expires_at INTEGER NOT NULL,
  user_agent TEXT NOT NULL DEFAULT '',
  client_address TEXT NOT NULL DEFAULT '',
  -- A session made by SSO remembers its provider and ID token (sealed), for the provider's logout.
  sso_provider_id INTEGER REFERENCES sso_providers (id) ON DELETE CASCADE,
  id_token BLOB,
  CHECK (id_token IS NULL OR sso_provider_id IS NOT NULL)
) STRICT;
CREATE INDEX sessions_user_id ON sessions (user_id);
CREATE INDEX sessions_sso_provider_id ON sessions (sso_provider_id);
CREATE INDEX sessions_expires_at ON sessions (expires_at);

-- ================================================================================================
-- 2. Forges: the GitHub App and the Bitbucket workspace (one of each, at most)
-- ================================================================================================

-- The app Flowgrid registered on GitHub. One row. The key is sealed.
CREATE TABLE github_app (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  github_app_id INTEGER NOT NULL,
  slug TEXT NOT NULL,
  github_client_id TEXT NOT NULL,
  private_key BLOB NOT NULL
) STRICT;

-- The Bitbucket Cloud workspace. One row. Both tokens are sealed.
CREATE TABLE bitbucket_workspace (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  slug TEXT NOT NULL,
  token BLOB NOT NULL,                          -- the admin token: reads, statuses, webhooks
  clone_token BLOB,                             -- what runners clone with: reads only. NULL: none given
  clone_fallback_at INTEGER NOT NULL DEFAULT 0  -- when an admin accepted cloning with the admin token. 0: not
) STRICT;

-- The scopes Bitbucket reported for the clone token, as it listed them. No rows: it did not say.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE bitbucket_clone_scopes (
  bitbucket_workspace_id INTEGER NOT NULL REFERENCES bitbucket_workspace (id) ON DELETE CASCADE,
  position INTEGER NOT NULL CHECK (position >= 0),
  scope TEXT NOT NULL CHECK (length(scope) > 0),
  PRIMARY KEY (bitbucket_workspace_id, position)
) STRICT, WITHOUT ROWID;

-- ================================================================================================
-- 3. Projects
-- ================================================================================================

-- What is built. `source_kind` says where its code and its steps come from, and exactly one
-- row of the table of that kind (section "Where a project's code comes from") says the rest.
-- A project is never deleted: its runs are history (RESTRICT, see `runs`).
CREATE TABLE projects (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL CHECK (length(name) > 0),
  source_kind TEXT NOT NULL DEFAULT 'url' CHECK (source_kind IN ('url', 'github', 'bitbucket')),
  -- Whether the AI assistant may be asked about this project's runs. An admin can switch it off.
  ai_allowed INTEGER NOT NULL DEFAULT 1 CHECK (ai_allowed IN (0, 1)),
  -- Whether the server makes a security run for every new commit (a forge project only). Only an
  -- admin changes it.
  security_gate INTEGER NOT NULL DEFAULT 0 CHECK (security_gate IN (0, 1)),
  -- The forge's default branch, as the poller last saw it: its newest kept files are not pushed
  -- out by another ref's. '': not known, or a project by URL.
  default_branch TEXT NOT NULL DEFAULT '',
  UNIQUE (id, source_kind)
) STRICT;

-- The labels a runner must have to take the project's runs: every one of them. No rows: any runner.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_labels (
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  label TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 32 AND label NOT GLOB '*[^a-z0-9._-]*'),
  PRIMARY KEY (project_id, label)
) STRICT, WITHOUT ROWID;

-- Where a project's code comes from: one table for each kind. The composite key says that a
-- source row exists only for a project of its own kind, and the primary key that there is
-- one at most. A `url` project always has its row (the trigger below makes it); a forge project's
-- row is inserted in the transaction that makes the project, because it has no defaults.

-- By URL: the steps are the project's own text, in the `.flowgrid.yml` format.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_url_sources (
  project_id INTEGER NOT NULL,
  source_kind TEXT NOT NULL DEFAULT 'url' CHECK (source_kind = 'url'),
  repo_url TEXT NOT NULL DEFAULT '',            -- what runners clone. '' for none (a job imported without one)
  pipeline TEXT NOT NULL DEFAULT '',            -- a document, kept whole: edited and hashed as text
  PRIMARY KEY (project_id, source_kind),
  FOREIGN KEY (project_id, source_kind) REFERENCES projects (id, source_kind) ON DELETE CASCADE
) STRICT;

-- On GitHub: told apart by the repository's number, which a rename keeps. The steps come from
-- the pipeline file in the repository. The clone address is https://github.com/<full_name>.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_github_sources (
  project_id INTEGER NOT NULL,
  source_kind TEXT NOT NULL DEFAULT 'github' CHECK (source_kind = 'github'),
  github_repo_id INTEGER NOT NULL UNIQUE,
  github_installation_id INTEGER NOT NULL,
  full_name TEXT NOT NULL CHECK (length(full_name) > 0),
  PRIMARY KEY (project_id, source_kind),
  FOREIGN KEY (project_id, source_kind) REFERENCES projects (id, source_kind) ON DELETE CASCADE
) STRICT;

-- On Bitbucket Cloud: told apart by the repository's UUID (with braces), which a rename keeps.
-- The clone address is https://bitbucket.org/<full_name>.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_bitbucket_sources (
  project_id INTEGER NOT NULL,
  source_kind TEXT NOT NULL DEFAULT 'bitbucket' CHECK (source_kind = 'bitbucket'),
  bitbucket_repo_uuid TEXT NOT NULL UNIQUE,
  full_name TEXT NOT NULL CHECK (length(full_name) > 0),
  PRIMARY KEY (project_id, source_kind),
  FOREIGN KEY (project_id, source_kind) REFERENCES projects (id, source_kind) ON DELETE CASCADE
) STRICT;

-- The clone address of every project, whatever its kind: the one place that knows how it is made.
CREATE VIEW project_repo_urls AS
SELECT p.id AS project_id,
       COALESCE(CASE p.source_kind
         WHEN 'url' THEN u.repo_url
         WHEN 'github' THEN 'https://github.com/' || g.full_name
         ELSE 'https://bitbucket.org/' || b.full_name
       END, '') AS repo_url
FROM projects p
LEFT JOIN project_url_sources u ON u.project_id = p.id
LEFT JOIN project_github_sources g ON g.project_id = p.id
LEFT JOIN project_bitbucket_sources b ON b.project_id = p.id;

-- A project is made as a `url` project with an empty source row, and it stays one until its
-- forge is disconnected (the app removes the forge row first, then sets the kind back).
CREATE TRIGGER projects_make_url_source AFTER INSERT ON projects WHEN NEW.source_kind = 'url'
BEGIN
  INSERT INTO project_url_sources (project_id) VALUES (NEW.id);
END;
CREATE TRIGGER projects_back_to_url_source AFTER UPDATE OF source_kind ON projects
  WHEN NEW.source_kind = 'url' AND OLD.source_kind != 'url'
BEGIN
  INSERT INTO project_url_sources (project_id) VALUES (NEW.id);
END;
CREATE TRIGGER projects_never_become_forge BEFORE UPDATE OF source_kind ON projects
  WHEN NEW.source_kind != OLD.source_kind AND NEW.source_kind != 'url'
BEGIN
  SELECT RAISE(ABORT, 'a project is made as a forge project: it cannot become one');
END;

-- What the poller keeps of a project that follows a forge. A row exists for each one (the
-- triggers make it) and goes with the forge. `baselined`: what was in the repository when it was
-- connected has been recorded, so that only what comes after is built.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_polls (
  project_id INTEGER PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
  baselined INTEGER NOT NULL DEFAULT 0 CHECK (baselined IN (0, 1)),
  poll_error TEXT NOT NULL DEFAULT '',          -- why the last poll failed. '' it did not
  hook_error TEXT NOT NULL DEFAULT ''           -- why the last webhook registration failed. '' it did not
) STRICT;
CREATE TRIGGER project_github_sources_poll AFTER INSERT ON project_github_sources
BEGIN
  INSERT OR IGNORE INTO project_polls (project_id) VALUES (NEW.project_id);
END;
CREATE TRIGGER project_bitbucket_sources_poll AFTER INSERT ON project_bitbucket_sources
BEGIN
  INSERT OR IGNORE INTO project_polls (project_id) VALUES (NEW.project_id);
END;

-- The webhook the forge was told to call. The key is in its URL and only says which project a
-- delivery is for; the secret, sealed, is what proves it came from the forge. A row exists
-- while a registration is under way or made.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_hooks (
  project_id INTEGER PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
  hook_key TEXT NOT NULL UNIQUE,
  hook_secret BLOB NOT NULL,
  forge_hook_id TEXT NOT NULL DEFAULT '',       -- the forge's own number for it, to remove it. '': not yet
  last_delivery_at INTEGER NOT NULL DEFAULT 0   -- a correctly signed delivery last arrived. 0: none yet
) STRICT;

-- The last state seen of each branch, tag and open pull request ('pr') of a forge project.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_refs (
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('branch', 'tag', 'pr')),
  ref_name TEXT NOT NULL,
  sha TEXT NOT NULL,
  PRIMARY KEY (project_id, kind, ref_name)
) STRICT, WITHOUT ROWID;

-- What a user who is not an admin may do, project by project.
-- ON DELETE CASCADE from both: a membership is meaningless without either.
CREATE TABLE members (
  user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  role TEXT NOT NULL CHECK (role IN ('viewer', 'operator', 'maintainer')),
  PRIMARY KEY (user_id, project_id)
) STRICT;
CREATE INDEX members_project_id ON members (project_id);

-- A value a build step is given by name. Write-only: no API returns it. Sealed under the master
-- key with the purpose `project-secret:<project_id>:<name>`, so that it opens nowhere else.
-- ON DELETE CASCADE from the project: a pure child. SET NULL from the user who set it.
CREATE TABLE project_secrets (
  id INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64
    AND name NOT GLOB '*[^A-Z0-9_]*' AND name GLOB '[A-Z_]*'),
  value BLOB NOT NULL,
  updated_at INTEGER NOT NULL,
  updated_by_user_id INTEGER REFERENCES users (id) ON DELETE SET NULL,
  UNIQUE (project_id, name)
) STRICT;
CREATE INDEX project_secrets_updated_by_user_id ON project_secrets (updated_by_user_id);

-- The branches and tags a secret is limited to. `*` in a pattern is any text. No rows: every
-- branch, tag and pull request of the repository itself. A limited one never goes to a pull request.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_secret_refs (
  project_secret_id INTEGER NOT NULL REFERENCES project_secrets (id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('branch', 'tag')),
  pattern TEXT NOT NULL CHECK (length(pattern) BETWEEN 1 AND 255),
  PRIMARY KEY (project_secret_id, kind, pattern)
) STRICT, WITHOUT ROWID;

-- A login to a container registry, for the whole server: admins set it and grant it to projects.
-- `registry` is the host an image names ('docker.io' for Docker Hub). Write-only: no API returns
-- the password. Sealed with the purpose `registry-login:<registry>:<username>`, so that it opens
-- for no other host or user. SET NULL from the user who set it.
CREATE TABLE registry_logins (
  id INTEGER PRIMARY KEY,
  registry TEXT NOT NULL CHECK (length(registry) BETWEEN 1 AND 255
    AND registry NOT GLOB '*[^a-z0-9.:-]*'),
  username TEXT NOT NULL CHECK (length(username) BETWEEN 1 AND 255),
  password BLOB NOT NULL,
  updated_at INTEGER NOT NULL,
  updated_by_user_id INTEGER REFERENCES users (id) ON DELETE SET NULL,
  UNIQUE (registry, username),
  UNIQUE (id, registry)
) STRICT;
CREATE INDEX registry_logins_updated_by_user_id ON registry_logins (updated_by_user_id);

-- Which project may pull with which login, and which repositories of its registry: one login for
-- a project and a registry. `*` in `pull` is any text. The registry is the login's own.
-- ON DELETE CASCADE: a pure child of the project and of the login.
CREATE TABLE registry_grants (
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  registry TEXT NOT NULL,
  registry_login_id INTEGER NOT NULL,
  pull TEXT NOT NULL CHECK (length(pull) BETWEEN 1 AND 255),
  PRIMARY KEY (project_id, registry),
  FOREIGN KEY (registry_login_id, registry) REFERENCES registry_logins (id, registry) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX registry_grants_registry_login_id ON registry_grants (registry_login_id, registry);

-- ================================================================================================
-- 4. Runners
-- ================================================================================================

-- A machine that takes runs. Revoked, never deleted: its runs are history.
CREATE TABLE runners (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
  capacity INTEGER NOT NULL CHECK (capacity BETWEEN 1 AND 64),
  credential_hash TEXT NOT NULL UNIQUE,
  protocol_version INTEGER NOT NULL,            -- of the runner protocol, as the runner said at its last call
  paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
  revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
  -- 1: takes the runs of the projects in `runner_projects` only, and none if there are none.
  restricted INTEGER NOT NULL DEFAULT 0 CHECK (restricted IN (0, 1)),
  last_seen_at INTEGER NOT NULL DEFAULT 0,      -- its last call. 0: never
  -- It takes the runs of its own pool only. An admin chose it with the registration token.
  pool TEXT NOT NULL DEFAULT 'build' CHECK (pool IN ('build', 'security', 'qa', 'uat', 'fix', 'deploy'))
) STRICT;

-- What a runner offers. A run goes to a runner that has every label of its project.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE runner_labels (
  runner_id INTEGER NOT NULL REFERENCES runners (id) ON DELETE CASCADE,
  label TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 32 AND label NOT GLOB '*[^a-z0-9._-]*'),
  PRIMARY KEY (runner_id, label)
) STRICT, WITHOUT ROWID;

-- The projects a restricted runner serves.
-- ON DELETE CASCADE from both: a pure join.
CREATE TABLE runner_projects (
  runner_id INTEGER NOT NULL REFERENCES runners (id) ON DELETE CASCADE,
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  PRIMARY KEY (runner_id, project_id)
) STRICT;
CREATE INDEX runner_projects_project_id ON runner_projects (project_id);

-- What a new runner shows to register. Used once. `restricted` is passed on to the runner.
CREATE TABLE registration_tokens (
  token_hash TEXT PRIMARY KEY NOT NULL,
  restricted INTEGER NOT NULL DEFAULT 0 CHECK (restricted IN (0, 1)),
  expires_at INTEGER NOT NULL,
  pool TEXT NOT NULL DEFAULT 'build' CHECK (pool IN ('build', 'security', 'qa', 'uat', 'fix', 'deploy'))
) STRICT;

-- ================================================================================================
-- 5. Runs
-- ================================================================================================

-- One build of a project. `kind` is what made it: by hand, or a push to a branch or a tag, or a
-- pull request ('pr', named by its number). RESTRICT on both keys: a run is history, so neither its
-- project nor its runner can be deleted while it exists.
CREATE TABLE runs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE RESTRICT,
  number INTEGER NOT NULL DEFAULT 0 CHECK (number >= 0),   -- of the project, from 1
  state TEXT NOT NULL CHECK (state IN
    ('queued', 'awaiting_approval', 'running', 'success', 'failure', 'timed_out', 'cancelled',
     'lost', 'skipped')),
  kind TEXT NOT NULL DEFAULT 'manual' CHECK (kind IN ('manual', 'branch', 'tag', 'pr')),
  -- What the run builds, fixed when it is made. Text of the forge, kept as it was.
  ref_name TEXT NOT NULL DEFAULT '',
  branch TEXT NOT NULL DEFAULT '',
  sha TEXT NOT NULL DEFAULT '',
  author TEXT NOT NULL DEFAULT '',
  message TEXT NOT NULL DEFAULT '',
  job TEXT NOT NULL DEFAULT '',                 -- the resolved pipeline, as JSON: a snapshot on purpose
  runner_id INTEGER REFERENCES runners (id) ON DELETE RESTRICT,
  cancel_requested INTEGER NOT NULL DEFAULT 0 CHECK (cancel_requested IN (0, 1)),
  lease_expires_at INTEGER NOT NULL DEFAULT 0,  -- the runner must have called by then. 0: no lease
  available_at INTEGER NOT NULL DEFAULT 0,      -- may be taken from then on (a given-back run waits). 0: now
  -- The commit status last accepted by the forge. '': none sent.
  status_sent TEXT NOT NULL DEFAULT '' CHECK (status_sent IN ('', 'pending', 'success', 'failure', 'error')),
  error TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL,
  started_at INTEGER,                           -- a runner took it (NULL again if it was given back)
  finished_at INTEGER,                          -- it ended. NULL while it is not over
  -- Why it was still queued, as last seen (every 10 seconds) or as it was given back. '': never seen waiting.
  waited TEXT NOT NULL DEFAULT '',
  -- A check the server itself runs on a commit. '': an ordinary build of the project's pipeline.
  gate TEXT NOT NULL DEFAULT '' CHECK (gate IN ('', 'security', 'health', 'qa', 'uat', 'fix')),
  -- Only a runner of this pool may take it.
  pool TEXT NOT NULL DEFAULT 'build' CHECK (pool IN ('build', 'security', 'qa', 'uat', 'fix', 'deploy')),
  -- A gate run: when every report had arrived and the server gave its verdict. NULL: no verdict.
  judged_at INTEGER,
  -- A gate run: when its commit was first seen at the head of the default branch. NULL: not seen
  -- there. The newest judged one is what "new" is measured against.
  on_default_at INTEGER,
  -- A check that a person asked to be run again. The server's own second check of a commit is
  -- 'manual' too and has 0: it is dropped like any other when its ref moves on.
  by_hand INTEGER NOT NULL DEFAULT 0 CHECK (by_hand IN (0, 1)),
  -- A pull request from a fork: never given a secret.
  fork INTEGER NOT NULL DEFAULT 0 CHECK (fork IN (0, 1))
) STRICT;
CREATE INDEX runs_state ON runs (state);
-- The runs of a project in the order they were made (by id): the pages of a project's runs.
CREATE INDEX runs_project ON runs (project_id);
-- Two runs of a project never share a number, and the next number is one seek (the largest).
CREATE UNIQUE INDEX runs_number ON runs (project_id, number);
-- The runs of a runner in the order they were made: the runs list filtered by runner.
CREATE INDEX runs_runner_id ON runs (runner_id);
-- The runs a runner holds are counted on every claim: by runner and state, from the index alone.
CREATE INDEX runs_runner_state ON runs (runner_id, state);
CREATE INDEX runs_created_at ON runs (created_at);
CREATE INDEX runs_project_created ON runs (project_id, created_at);
-- Counts a member's runs by state from the index alone.
CREATE INDEX runs_project_state ON runs (project_id, state);
-- The health page's counts by hour, from the index alone.
CREATE INDEX runs_finished ON runs (finished_at, state);
-- One build per change. For a pull request the name is its number.
CREATE UNIQUE INDEX runs_once ON runs (project_id, kind, ref_name, sha)
  WHERE kind != 'manual' AND gate = '';
-- One check per commit, whichever branch or pull request showed it first: the status a forge
-- shows is the commit's. A run made again by hand ('manual') is allowed.
CREATE UNIQUE INDEX runs_gate_once ON runs (project_id, sha, gate) WHERE kind != 'manual' AND gate != '';
CREATE INDEX runs_on_default ON runs (project_id, on_default_at) WHERE on_default_at IS NOT NULL;
-- The checks of one commit, the ones made again included.
CREATE INDEX runs_gate_sha ON runs (project_id, sha) WHERE gate != '';
-- When a project last had a check taken, which says whose turn it is.
CREATE INDEX runs_gate_started ON runs (project_id, started_at) WHERE gate != '';
-- The other runs of a commit, asked before a build's success is reported: the builds of one
-- kind share one status. The hash leads, so that no query by project alone is tempted by it.
CREATE INDEX runs_sha ON runs (sha, project_id);

-- The steps of a run. Step 0 is the checkout.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE steps (
  run_id INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
  step_index INTEGER NOT NULL CHECK (step_index >= 0),
  name TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN
    ('queued', 'running', 'success', 'failure', 'cancelled', 'timed_out', 'lost', 'skipped')),
  exit_code INTEGER,
  -- By the server's clock, when the runner said the step began and ended. NULL: not measured.
  started_at INTEGER,
  finished_at INTEGER,
  reported_at INTEGER,                          -- a scanner's report was accepted. NULL: none
  unscanned INTEGER NOT NULL DEFAULT 0 CHECK (unscanned >= 0),   -- files it did not scan to the end
  -- Why the step's `when` left it out of this run; such a step is made `skipped` and no runner is
  -- told of it. Empty: the step is part of the job.
  skip_reason TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (run_id, step_index)
) STRICT;

-- The files a step kept (`artifacts:` in the pipeline): one archive a step. The bytes are in the
-- data directory, in artifacts/<id>.tar.gz; an id is never used twice. `name` is the step's.
-- ON DELETE CASCADE: a pure child of its step.
CREATE TABLE artifacts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  run_id INTEGER NOT NULL,
  step_index INTEGER NOT NULL,
  name TEXT NOT NULL,
  sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
  size INTEGER NOT NULL CHECK (size > 0),
  created_at INTEGER NOT NULL,
  UNIQUE (run_id, step_index, name),
  FOREIGN KEY (run_id, step_index) REFERENCES steps (run_id, step_index) ON DELETE CASCADE
) STRICT;
CREATE INDEX artifacts_stored ON artifacts (created_at);

-- What the security check found: one row for each distinct finding of a project, told apart by
-- `fingerprint`, a keyed hash of tool, rule, path and the line's text (for a secret: of a hash of
-- the secret). No source text and no secret is kept. An exception is a person's, with a reason
-- and an end.
-- ON DELETE CASCADE: a pure child (a project with runs cannot be deleted anyway).
CREATE TABLE findings (
  id INTEGER PRIMARY KEY,
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL CHECK (length(fingerprint) = 64),
  tool TEXT NOT NULL CHECK (tool IN ('gitleaks', 'trivy', 'semgrep')),
  rule_name TEXT NOT NULL,
  severity TEXT NOT NULL CHECK (severity IN ('critical', 'high', 'medium', 'low')),
  path TEXT NOT NULL,
  title TEXT NOT NULL,
  first_seen_at INTEGER NOT NULL,
  last_seen_at INTEGER NOT NULL,
  -- SET NULL: who made an exception may be gone; the audit log keeps the name.
  excepted_by_user_id INTEGER REFERENCES users (id) ON DELETE SET NULL,
  excepted_reason TEXT NOT NULL DEFAULT '',
  excepted_until_at INTEGER,                    -- NULL: never had one. 0: taken away
  -- What the model made of it, if it was asked. Read by the pages only: no verdict of a check
  -- looks here. The quoted line is checked and then kept as a number, not as source text.
  ai_verdict TEXT CHECK (ai_verdict IN ('real', 'false_alarm', 'unsure')),   -- NULL: not asked
  ai_fixable INTEGER NOT NULL DEFAULT 0 CHECK (ai_fixable IN (0, 1)),
  ai_reason TEXT NOT NULL DEFAULT '',
  ai_fix TEXT NOT NULL DEFAULT '',
  ai_line INTEGER NOT NULL DEFAULT 0 CHECK (ai_line >= 0),       -- of the quoted line. 0: none
  ai_model TEXT NOT NULL DEFAULT '',            -- '': decided without a call
  ai_at INTEGER,
  ai_from_default INTEGER NOT NULL DEFAULT 0 CHECK (ai_from_default IN (0, 1)),
  ai_rating TEXT NOT NULL DEFAULT '' CHECK (ai_rating IN ('', 'right', 'wrong')),   -- a person's answer
  -- SET NULL: who answered may be gone; the audit log keeps the name.
  ai_rated_by_user_id INTEGER REFERENCES users (id) ON DELETE SET NULL,
  UNIQUE (project_id, fingerprint)
) STRICT;
CREATE INDEX findings_excepted_by_user_id ON findings (excepted_by_user_id);
CREATE INDEX findings_ai_rated_by_user_id ON findings (ai_rated_by_user_id);

-- Which findings a run saw, how often, and whether that is new against the default branch.
-- ON DELETE CASCADE from both: a pure join.
CREATE TABLE run_findings (
  run_id INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
  finding_id INTEGER NOT NULL REFERENCES findings (id) ON DELETE CASCADE,
  line INTEGER NOT NULL CHECK (line >= 0),      -- of the first place. 0: none
  occurrences INTEGER NOT NULL CHECK (occurrences >= 1),
  is_new INTEGER NOT NULL CHECK (is_new IN (0, 1)),
  PRIMARY KEY (run_id, finding_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX run_findings_finding_id ON run_findings (finding_id);

-- What happened to a run (created, started, ended) is not kept here: it is in `events` (section 10)
-- as `run.created`, `run.started`, `run.succeeded` ..., and the log shipper reads it from there.

-- ================================================================================================
-- 6. API tokens
-- ================================================================================================

-- A personal token for scripts. Only the public id and a SHA-256 of the secret are kept; the
-- token is shown once. ON DELETE CASCADE: a pure child of its user.
CREATE TABLE api_tokens (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
  public_id TEXT NOT NULL UNIQUE CHECK (length(public_id) = 12),
  secret_hash TEXT NOT NULL CHECK (length(secret_hash) = 64),
  scope TEXT NOT NULL CHECK (scope IN ('read', 'write')),
  -- 1: every project the user can reach. 0: only the rows of api_token_projects. A flag and not
  -- "no rows", so that deleting the listed projects can never widen a token.
  all_projects INTEGER NOT NULL CHECK (all_projects IN (0, 1)),
  expires_at INTEGER,                           -- NULL: never. Only while the admin setting allows it
  created_at INTEGER NOT NULL,
  last_used_at INTEGER,                         -- at most once a minute. NULL: never
  last_used_address TEXT,
  revoked_at INTEGER
) STRICT;
CREATE INDEX api_tokens_user_id ON api_tokens (user_id);

-- The projects a token is limited to, always a subset of what its user can reach.
-- ON DELETE CASCADE from both: a pure join.
CREATE TABLE api_token_projects (
  api_token_id INTEGER NOT NULL REFERENCES api_tokens (id) ON DELETE CASCADE,
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  PRIMARY KEY (api_token_id, project_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX api_token_projects_project_id ON api_token_projects (project_id);

-- Instance settings of the API. One row.
CREATE TABLE api_settings (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  allow_no_expiry INTEGER NOT NULL DEFAULT 0 CHECK (allow_no_expiry IN (0, 1))
) STRICT;
INSERT INTO api_settings (id) VALUES (1);

-- The one OpenAI-compatible endpoint the AI features call. No row: they are off, and nothing is
-- ever sent. So there is no seed row.
CREATE TABLE ai_settings (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
  base_url TEXT NOT NULL,
  allow_plain_http INTEGER NOT NULL DEFAULT 0 CHECK (allow_plain_http IN (0, 1)),
  sealed_key BLOB,                             -- sealed to the address. NULL: no key
  model TEXT NOT NULL,
  updated_at INTEGER NOT NULL
) STRICT;

-- ================================================================================================
-- 7. Notifications: where a finished run is reported, who chose it, and what waits to be sent
-- ================================================================================================

-- A channel is one Google Chat space ('chat'), one mail account with its recipients ('email') or one
-- WhatsApp Business phone number with its recipients ('whatsapp'). The columns of the other kinds are
-- NULL. `secret` is the Chat webhook URL, the SMTP password or the WhatsApp access token, sealed with
-- the channel's id and target bound in; the API never returns it.
-- AUTOINCREMENT: the id is part of what a secret is sealed for, so an id is never given out twice.
-- `all_projects`, with `notify_channel_projects`, says which projects a maintainer may connect to
-- it. `dropped` counts messages not queued because 200 already waited for this channel.
-- WhatsApp: the Graph API host is fixed in the code, so a channel names only the sending phone
-- number (digits, as Meta gives it), the approved template and its language code.
CREATE TABLE notify_channels (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL CHECK (length(name) > 0),
  kind TEXT NOT NULL CHECK (kind IN ('chat', 'email', 'whatsapp')),
  enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
  all_projects INTEGER NOT NULL DEFAULT 0 CHECK (all_projects IN (0, 1)),
  dropped INTEGER NOT NULL DEFAULT 0 CHECK (dropped >= 0),
  secret BLOB NOT NULL,
  chat_hint TEXT,                               -- the end of the webhook's token, to tell two apart
  mail_host TEXT,
  mail_port INTEGER CHECK (mail_port BETWEEN 1 AND 65535),
  mail_tls TEXT CHECK (mail_tls IN ('starttls', 'tls', 'none')),
  mail_username TEXT,
  mail_from TEXT,
  mail_reply_to TEXT NOT NULL DEFAULT '',
  mail_ca_pem TEXT NOT NULL DEFAULT '',         -- a private certificate authority to trust. Public
  whatsapp_phone_number_id TEXT
    CHECK (length(whatsapp_phone_number_id) BETWEEN 5 AND 24 AND whatsapp_phone_number_id NOT GLOB '*[^0-9]*'),
  whatsapp_template TEXT CHECK (length(whatsapp_template) BETWEEN 1 AND 512),
  whatsapp_language TEXT CHECK (length(whatsapp_language) BETWEEN 2 AND 8),
  CHECK (
    (kind = 'chat' AND chat_hint IS NOT NULL AND mail_host IS NULL AND mail_port IS NULL
       AND mail_tls IS NULL AND mail_username IS NULL AND mail_from IS NULL
       AND whatsapp_phone_number_id IS NULL AND whatsapp_template IS NULL
       AND whatsapp_language IS NULL)
    OR
    (kind = 'email' AND chat_hint IS NULL AND mail_host IS NOT NULL AND mail_port IS NOT NULL
       AND mail_tls IS NOT NULL AND mail_username IS NOT NULL AND mail_from IS NOT NULL
       AND whatsapp_phone_number_id IS NULL AND whatsapp_template IS NULL
       AND whatsapp_language IS NULL)
    OR
    (kind = 'whatsapp' AND chat_hint IS NULL AND mail_host IS NULL AND mail_port IS NULL
       AND mail_tls IS NULL AND mail_username IS NULL AND mail_from IS NULL
       AND whatsapp_phone_number_id IS NOT NULL AND whatsapp_template IS NOT NULL
       AND whatsapp_language IS NOT NULL)
  )
) STRICT;
CREATE UNIQUE INDEX notify_channels_name ON notify_channels (lower(name));

-- The recipients of an email channel (addresses) or a WhatsApp channel (phone numbers in E.164, with
-- the plus), in the order they were typed, once each whatever the case.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE notify_channel_recipients (
  notify_channel_id INTEGER NOT NULL REFERENCES notify_channels (id) ON DELETE CASCADE,
  position INTEGER NOT NULL CHECK (position >= 0),
  address TEXT NOT NULL CHECK (length(address) > 0),
  PRIMARY KEY (notify_channel_id, position)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX notify_channel_recipients_address
  ON notify_channel_recipients (notify_channel_id, lower(address));

-- ON DELETE CASCADE from both: a pure join.
CREATE TABLE notify_channel_projects (
  notify_channel_id INTEGER NOT NULL REFERENCES notify_channels (id) ON DELETE CASCADE,
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  PRIMARY KEY (notify_channel_id, project_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX notify_channel_projects_project_id ON notify_channel_projects (project_id);

-- Which channels a project reports to, and for which finishes: every finish ('all'), failures
-- only ('failures'), or failures and the first success after one ('recovery').
-- ON DELETE CASCADE from both: a pure join.
CREATE TABLE notify_subscriptions (
  project_id INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  notify_channel_id INTEGER NOT NULL REFERENCES notify_channels (id) ON DELETE CASCADE,
  rule TEXT NOT NULL CHECK (rule IN ('all', 'failures', 'recovery')),
  PRIMARY KEY (project_id, notify_channel_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX notify_subscriptions_notify_channel_id ON notify_subscriptions (notify_channel_id);

-- One row per run and channel, made in the transaction that ends the run. UNIQUE is what makes a
-- repeated finish report, or a restart, send nothing twice. `event` is the snapshot to send, as
-- JSON: the message shows the run as it ended, whatever is renamed later.
-- ON DELETE CASCADE from both: a message about nothing is not sent.
CREATE TABLE notify_outbox (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  run_id INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
  notify_channel_id INTEGER NOT NULL REFERENCES notify_channels (id) ON DELETE CASCADE,
  event TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'sent', 'failed')),
  attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  next_attempt_at INTEGER NOT NULL DEFAULT 0,   -- not before. 0: now
  created_at INTEGER NOT NULL,
  error TEXT NOT NULL DEFAULT '',
  UNIQUE (run_id, notify_channel_id)
) STRICT;
CREATE INDEX notify_outbox_due ON notify_outbox (state, next_attempt_at);
CREATE INDEX notify_outbox_notify_channel_id ON notify_outbox (notify_channel_id);

-- Who a message was already sent to, for a channel that sends one message per recipient (WhatsApp),
-- so that a retry after a timeout sends to the recipients that are left and not to everyone again
-- (Meta charges for each message). `recipient_hash` is the SHA-256 of the phone number: the number
-- itself is not kept in the queue. ON DELETE CASCADE: a pure child, gone when the message is pruned.
CREATE TABLE notify_outbox_deliveries (
  notify_outbox_id INTEGER NOT NULL REFERENCES notify_outbox (id) ON DELETE CASCADE,
  recipient_hash TEXT NOT NULL CHECK (length(recipient_hash) = 64),
  PRIMARY KEY (notify_outbox_id, recipient_hash)
) STRICT, WITHOUT ROWID;

-- ================================================================================================
-- 8. Moving from Jenkins: connections, what a scan found, and what became a project
-- ================================================================================================
-- The raw `config.xml` is never stored: only what the analysis found.

CREATE TABLE jenkins_connections (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
  base_url TEXT NOT NULL,
  username TEXT NOT NULL CHECK (length(username) BETWEEN 1 AND 128),
  -- Sealed with the master key, bound to this connection. NULL: not stored, asked for each time.
  token_sealed BLOB,
  -- A public CA certificate, for a private authority. Empty: the system's.
  ca_pem TEXT NOT NULL DEFAULT '',
  allow_plain_http INTEGER NOT NULL DEFAULT 0 CHECK (allow_plain_http IN (0, 1)),
  plain_http_acknowledged_at INTEGER,
  -- SET NULL on both users: the connection outlives them, and the audit log keeps who.
  plain_http_acknowledged_by_user_id INTEGER REFERENCES users (id) ON DELETE SET NULL,
  created_by_user_id INTEGER REFERENCES users (id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  CHECK (allow_plain_http = 0 OR plain_http_acknowledged_at IS NOT NULL)
) STRICT;
CREATE UNIQUE INDEX jenkins_connections_target ON jenkins_connections (base_url, username);
CREATE INDEX jenkins_connections_created_by_user_id ON jenkins_connections (created_by_user_id);
CREATE INDEX jenkins_connections_plain_http_acknowledged_by_user_id
  ON jenkins_connections (plain_http_acknowledged_by_user_id);

-- ON DELETE CASCADE from the connection: a scan is of it. SET NULL on the user who started it.
CREATE TABLE jenkins_scans (
  id INTEGER PRIMARY KEY,
  jenkins_connection_id INTEGER NOT NULL REFERENCES jenkins_connections (id) ON DELETE CASCADE,
  state TEXT NOT NULL CHECK (state IN ('running', 'done', 'failed')),
  phase TEXT NOT NULL DEFAULT '' CHECK (phase IN ('', 'listing', 'analysing', 'saving')),
  jobs_done INTEGER NOT NULL DEFAULT 0,
  jobs_total INTEGER NOT NULL DEFAULT 0,
  requests INTEGER NOT NULL DEFAULT 0,
  folders INTEGER NOT NULL DEFAULT 0,
  jenkins_version TEXT NOT NULL DEFAULT '',
  error TEXT NOT NULL DEFAULT '',
  started_by_user_id INTEGER REFERENCES users (id) ON DELETE SET NULL,
  started_at INTEGER NOT NULL,
  finished_at INTEGER
) STRICT;
CREATE INDEX jenkins_scans_connection ON jenkins_scans (jenkins_connection_id, id);
CREATE INDEX jenkins_scans_started_by_user_id ON jenkins_scans (started_by_user_id);
-- One scan at a time per connection.
CREATE UNIQUE INDEX jenkins_scans_one_running ON jenkins_scans (jenkins_connection_id) WHERE state = 'running';

-- ON DELETE CASCADE: a pure child.
CREATE TABLE jenkins_scan_notes (
  id INTEGER PRIMARY KEY,
  jenkins_scan_id INTEGER NOT NULL REFERENCES jenkins_scans (id) ON DELETE CASCADE,
  note TEXT NOT NULL
) STRICT;
CREATE INDEX jenkins_scan_notes_jenkins_scan_id ON jenkins_scan_notes (jenkins_scan_id);

-- A job found in Jenkins. SET NULL on the project it became: the job outlives the project record.
CREATE TABLE jenkins_jobs (
  id INTEGER PRIMARY KEY,
  jenkins_connection_id INTEGER NOT NULL REFERENCES jenkins_connections (id) ON DELETE CASCADE,
  path TEXT NOT NULL,                           -- folders and the job's name, with `/` between
  jenkins_class TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL CHECK (kind IN
    ('freestyle', 'declarative_pipeline', 'scripted_pipeline', 'pipeline_scm', 'multibranch',
     'matrix', 'other')),
  classification TEXT NOT NULL CHECK (classification IN ('ready', 'ready_with_notes', 'partial', 'manual')),
  status TEXT NOT NULL CHECK (status IN ('not_started', 'draft_ready', 'imported', 'needs_manual_work')),
  disabled INTEGER NOT NULL DEFAULT 0 CHECK (disabled IN (0, 1)),
  uses_credentials INTEGER NOT NULL DEFAULT 0 CHECK (uses_credentials IN (0, 1)),
  placeholder_image INTEGER NOT NULL DEFAULT 0 CHECK (placeholder_image IN (0, 1)),
  scm_url TEXT NOT NULL DEFAULT '',
  draft TEXT,                                   -- the `.flowgrid.yml` to import. NULL: no faithful draft
  draft_edited INTEGER NOT NULL DEFAULT 0 CHECK (draft_edited IN (0, 1)),
  config_sha256 TEXT NOT NULL DEFAULT '',
  project_id INTEGER REFERENCES projects (id) ON DELETE SET NULL,
  imported_at INTEGER,
  seen_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE (jenkins_connection_id, path),
  CHECK (status != 'imported' OR project_id IS NOT NULL OR imported_at IS NOT NULL)
) STRICT;
CREATE INDEX jenkins_jobs_project_id ON jenkins_jobs (project_id);

-- ON DELETE CASCADE: a pure child.
CREATE TABLE jenkins_job_findings (
  id INTEGER PRIMARY KEY,
  jenkins_job_id INTEGER NOT NULL REFERENCES jenkins_jobs (id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  code TEXT NOT NULL,
  severity TEXT NOT NULL CHECK (severity IN ('info', 'warn', 'blocker', 'fatal')),
  line INTEGER,
  preview TEXT,
  detail TEXT NOT NULL DEFAULT '',
  UNIQUE (jenkins_job_id, position)
) STRICT;

-- ON DELETE CASCADE: a pure child.
CREATE TABLE jenkins_job_facts (
  jenkins_job_id INTEGER NOT NULL REFERENCES jenkins_jobs (id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  fact_label TEXT NOT NULL,
  fact_value TEXT NOT NULL,
  PRIMARY KEY (jenkins_job_id, position)
) STRICT;

-- A label the job asks for in Jenkins, and the runner label that would answer it.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE jenkins_job_labels (
  jenkins_job_id INTEGER NOT NULL REFERENCES jenkins_jobs (id) ON DELETE CASCADE,
  label TEXT NOT NULL,
  runner_label TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (jenkins_job_id, label)
) STRICT;

-- ON DELETE CASCADE: a pure child.
CREATE TABLE jenkins_job_plugins (
  jenkins_job_id INTEGER NOT NULL REFERENCES jenkins_jobs (id) ON DELETE CASCADE,
  plugin TEXT NOT NULL,
  PRIMARY KEY (jenkins_job_id, plugin)
) STRICT;

-- ON DELETE CASCADE: a pure child.
CREATE TABLE jenkins_plugins (
  jenkins_connection_id INTEGER NOT NULL REFERENCES jenkins_connections (id) ON DELETE CASCADE,
  short_name TEXT NOT NULL,
  version TEXT NOT NULL DEFAULT '',
  enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
  PRIMARY KEY (jenkins_connection_id, short_name)
) STRICT;

-- ON DELETE CASCADE: a pure child.
CREATE TABLE jenkins_nodes (
  id INTEGER PRIMARY KEY,
  jenkins_connection_id INTEGER NOT NULL REFERENCES jenkins_connections (id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  executors INTEGER NOT NULL DEFAULT 0,
  online INTEGER NOT NULL DEFAULT 1 CHECK (online IN (0, 1)),
  UNIQUE (jenkins_connection_id, name)
) STRICT;

-- ON DELETE CASCADE: a pure child.
CREATE TABLE jenkins_node_labels (
  jenkins_node_id INTEGER NOT NULL REFERENCES jenkins_nodes (id) ON DELETE CASCADE,
  label TEXT NOT NULL,
  PRIMARY KEY (jenkins_node_id, label)
) STRICT;

-- ================================================================================================
-- 9. Log shipping to OpenSearch
-- ================================================================================================
-- All SQL on these tables lives in src/server/shipper/store.rs, so that it ports as one unit.

-- Where logs go. One row today (kind 'opensearch', id 1), and a column of its own for the day
-- there is a second kind. Everything an admin sets is here; progress counters are at the end.
CREATE TABLE log_shipping_destinations (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL DEFAULT 'opensearch' CHECK (kind IN ('opensearch')),
  -- Off until an admin turns it on. While off, nothing is read and no request is made.
  enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
  paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
  url TEXT NOT NULL DEFAULT '',
  auth_kind TEXT NOT NULL DEFAULT 'none' CHECK (auth_kind IN ('none', 'basic', 'api_key')),
  username TEXT NOT NULL DEFAULT '',
  -- The password or API key, sealed with the master key. Never returned by any API.
  sealed_secret BLOB,
  secret_hint TEXT NOT NULL DEFAULT '',
  ca_pem TEXT NOT NULL DEFAULT '',              -- a private CA. A certificate is not a secret
  index_prefix TEXT NOT NULL DEFAULT 'flowgrid',
  -- The index name is <prefix>-<suffix>: YYYY.MM.DD, YYYY.MM or YYYY, from the event's own time.
  rotation TEXT NOT NULL DEFAULT 'daily' CHECK (rotation IN ('daily', 'monthly', 'yearly')),
  -- Put in every document and `_id`. Made up with the row and kept: two servers must not share a
  -- name by default.
  instance_name TEXT NOT NULL CHECK (instance_name <> ''),
  -- Which kinds of event are shipped.
  ship_step_logs INTEGER NOT NULL DEFAULT 0 CHECK (ship_step_logs IN (0, 1)),
  ship_audit_events INTEGER NOT NULL DEFAULT 0 CHECK (ship_audit_events IN (0, 1)),
  ship_run_events INTEGER NOT NULL DEFAULT 0 CHECK (ship_run_events IN (0, 1)),
  -- At the first start, send what is already recorded too. Otherwise only what comes after.
  ship_existing INTEGER NOT NULL DEFAULT 0 CHECK (ship_existing IN (0, 1)),
  batch_documents INTEGER NOT NULL DEFAULT 500 CHECK (batch_documents BETWEEN 1 AND 5000),
  batch_bytes INTEGER NOT NULL DEFAULT 5242880 CHECK (batch_bytes BETWEEN 16384 AND 10485760),
  flush_seconds INTEGER NOT NULL DEFAULT 2 CHECK (flush_seconds BETWEEN 1 AND 60),
  gzip INTEGER NOT NULL DEFAULT 0 CHECK (gzip IN (0, 1)),
  index_shards INTEGER NOT NULL DEFAULT 1 CHECK (index_shards BETWEEN 1 AND 20),
  index_replicas INTEGER NOT NULL DEFAULT 1 CHECK (index_replicas BETWEEN 0 AND 5),
  refresh_seconds INTEGER NOT NULL DEFAULT 5 CHECK (refresh_seconds BETWEEN 1 AND 60),
  -- Documents are kept at least this long. The retention policy adds one rotation period.
  retention_days INTEGER NOT NULL DEFAULT 30 CHECK (retention_days BETWEEN 1 AND 3650),
  dashboards_url TEXT NOT NULL DEFAULT '',
  -- Step logs of runs before this one are not shipped. Set when the streams are first seeded.
  first_run_id INTEGER NOT NULL DEFAULT 0 CHECK (first_run_id >= 0),
  -- Progress. Moves in the same transaction as the checkpoints.
  documents_shipped INTEGER NOT NULL DEFAULT 0 CHECK (documents_shipped >= 0),
  documents_skipped INTEGER NOT NULL DEFAULT 0 CHECK (documents_skipped >= 0),
  last_success_at INTEGER,
  updated_at INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT INTO log_shipping_destinations (id, instance_name) VALUES (1, 'fg-' || lower(hex(randomblob(4))));

-- How far each step's log file has been shipped, in bytes from its start. A step with no row has
-- not been looked at. `is_done` is set once its run has ended and the file is read to the end.
-- ON DELETE CASCADE from the destination and from the step: a pure child of both.
CREATE TABLE log_shipping_step_offsets (
  log_shipping_destination_id INTEGER NOT NULL REFERENCES log_shipping_destinations (id) ON DELETE CASCADE,
  run_id INTEGER NOT NULL,
  step_index INTEGER NOT NULL,
  shipped_offset INTEGER NOT NULL DEFAULT 0 CHECK (shipped_offset >= 0),
  is_done INTEGER NOT NULL DEFAULT 0 CHECK (is_done IN (0, 1)),
  PRIMARY KEY (log_shipping_destination_id, run_id, step_index),
  FOREIGN KEY (run_id, step_index) REFERENCES steps (run_id, step_index) ON DELETE CASCADE
) STRICT;
CREATE INDEX log_shipping_step_offsets_step ON log_shipping_step_offsets (run_id, step_index);

-- The highest row shipped of each append-only table.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE log_shipping_streams (
  log_shipping_destination_id INTEGER NOT NULL REFERENCES log_shipping_destinations (id) ON DELETE CASCADE,
  stream TEXT NOT NULL CHECK (stream IN ('audit_events', 'run_events')),
  last_shipped_id INTEGER NOT NULL DEFAULT 0 CHECK (last_shipped_id >= 0),
  PRIMARY KEY (log_shipping_destination_id, stream)
) STRICT;

-- ================================================================================================
-- 10. The audit log and the event log
-- ================================================================================================
-- Two logs, two purposes. `audit_entries` and `audit_changes` say who changed what: they are
-- append-only, hash-chained, and kept until an admin sets a retention. `events` says what
-- happened in the system: state transitions, prunable. Neither points at `users`, `projects` or
-- `runners` with a foreign key, on purpose: a row names its subject as it was called at the time,
-- so it stays readable and valid after the subject is gone.

CREATE TABLE audit_entries (
  id INTEGER PRIMARY KEY AUTOINCREMENT,         -- the sequence of the chain: ascending, gap-free
  created_at INTEGER NOT NULL,
  action TEXT NOT NULL,                         -- an id of the registry, like 'user.disabled'
  category TEXT NOT NULL CHECK (category IN
    ('auth', 'users', 'projects', 'runners', 'runs', 'integrations', 'settings', 'security', 'system')),
  outcome TEXT NOT NULL DEFAULT 'success' CHECK (outcome IN ('success', 'denied', 'failed')),
  error_kind TEXT NOT NULL DEFAULT '' CHECK (error_kind IN
    ('', 'wrong_password', 'unknown_user', 'locked_out', 'forbidden', 'not_found',
     'invalid_input', 'conflict', 'upstream_error', 'internal')),
  -- Who: the name and role as they were at the time. Neither is a foreign key.
  actor_kind TEXT NOT NULL CHECK (actor_kind IN ('user', 'runner', 'system', 'anonymous')),
  actor_id INTEGER,
  actor_name TEXT NOT NULL DEFAULT '',
  actor_role TEXT NOT NULL DEFAULT '' CHECK (actor_role IN
    ('', 'member', 'viewer', 'operator', 'maintainer', 'admin')),
  actor_is_admin INTEGER NOT NULL DEFAULT 0 CHECK (actor_is_admin IN (0, 1)),
  -- How: 'api_token' and credential_id are for the user-level API tokens.
  via TEXT NOT NULL DEFAULT 'none' CHECK (via IN
    ('none', 'session', 'sso', 'api_token', 'runner', 'system')),
  credential_id INTEGER,
  -- To what.
  target_kind TEXT CHECK (target_kind IS NULL OR target_kind IN
    ('user', 'project', 'runner', 'run', 'session', 'setting', 'integration', 'sso_provider',
     'notification_channel', 'webhook', 'log_shipper', 'api_token', 'github_app', 'audit_log',
     'system')),
  target_id INTEGER,
  target_name TEXT NOT NULL DEFAULT '',
  project_id INTEGER,
  project_name TEXT NOT NULL DEFAULT '',
  -- From where: kept for authentication events and denials only.
  client_address TEXT,
  user_agent TEXT NOT NULL DEFAULT '',
  request_id TEXT NOT NULL DEFAULT '',
  note TEXT NOT NULL DEFAULT '',                -- free text of callers that give no changes
  change_count INTEGER NOT NULL DEFAULT 0 CHECK (change_count >= 0),
  changes_omitted INTEGER NOT NULL DEFAULT 0 CHECK (changes_omitted >= 0),
  -- The canonical encoding of the docs that entry_hash was made with. Every entry is chained: there
  -- is one encoding, version 1. A second one is a new number here and a verifier that knows both.
  schema_version INTEGER NOT NULL DEFAULT 1 CHECK (schema_version = 1),
  prev_hash TEXT NOT NULL DEFAULT '',
  entry_hash TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX audit_entries_created ON audit_entries (created_at, id);
CREATE INDEX audit_entries_category ON audit_entries (category, created_at, id);
CREATE INDEX audit_entries_outcome ON audit_entries (outcome, created_at, id);
CREATE INDEX audit_entries_action ON audit_entries (action, created_at, id);
CREATE INDEX audit_entries_actor ON audit_entries (actor_kind, actor_id, created_at, id);
CREATE INDEX audit_entries_target ON audit_entries (target_kind, target_id, created_at, id);
CREATE INDEX audit_entries_project ON audit_entries (project_id, created_at, id)
  WHERE project_id IS NOT NULL;
CREATE INDEX audit_entries_via ON audit_entries (via, created_at, id);
CREATE INDEX audit_entries_error_kind ON audit_entries (error_kind, created_at, id)
  WHERE error_kind != '';
CREATE INDEX audit_entries_request ON audit_entries (request_id) WHERE request_id != '';
-- "has this person had this entry lately", asked on every refusal: a seek, never a scan.
CREATE INDEX audit_entries_recent ON audit_entries (action, actor_id, created_at);

-- One row per changed field. Covered by the hash of its entry. RESTRICT: the log is append-only,
-- and a prune removes the changes before their entry.
CREATE TABLE audit_changes (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  audit_entry_id INTEGER NOT NULL REFERENCES audit_entries (id) ON DELETE RESTRICT,
  position INTEGER NOT NULL CHECK (position >= 0),
  field TEXT NOT NULL,
  value_type TEXT NOT NULL CHECK (value_type IN
    ('text', 'bool', 'number', 'role', 'duration', 'bytes', 'list', 'long_text', 'diff', 'secret')),
  before_value TEXT,                            -- NULL: there was none
  after_value TEXT,                             -- NULL: there is none
  is_secret INTEGER NOT NULL DEFAULT 0 CHECK (is_secret IN (0, 1)),
  before_truncated INTEGER NOT NULL DEFAULT 0 CHECK (before_truncated IN (0, 1)),
  after_truncated INTEGER NOT NULL DEFAULT 0 CHECK (after_truncated IN (0, 1)),
  UNIQUE (audit_entry_id, position),
  -- A secret is recorded as having changed, never as a value.
  CHECK (is_secret = 0 OR (before_value IS NULL AND after_value IS NULL))
) STRICT;

-- Where the chain stands, how far it was verified, what was pruned and exported. One row.
CREATE TABLE audit_chain (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  head_id INTEGER NOT NULL DEFAULT 0,           -- the newest entry, and its hash
  head_hash TEXT NOT NULL DEFAULT '',
  anchor_id INTEGER NOT NULL DEFAULT 0,         -- the newest pruned entry, and its hash
  anchor_hash TEXT NOT NULL DEFAULT '',
  verified_id INTEGER NOT NULL DEFAULT 0,       -- the chain was verified up to here
  verified_hash TEXT NOT NULL DEFAULT '',
  verified_at INTEGER,
  full_verified_at INTEGER,                     -- the last check of the whole chain, not of the new part
  status TEXT NOT NULL DEFAULT 'unverified' CHECK (status IN ('unverified', 'ok', 'broken')),
  broken_id INTEGER,
  broken_reason TEXT NOT NULL DEFAULT '',
  exported_through_id INTEGER NOT NULL DEFAULT 0, -- a full export reached this entry
  exported_at INTEGER
) STRICT;
INSERT INTO audit_chain (id) VALUES (1);

-- How long the logs are kept. One row.
CREATE TABLE log_settings (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  event_retention_days INTEGER NOT NULL DEFAULT 90
    CHECK (event_retention_days BETWEEN 1 AND 3650),
  event_max_rows INTEGER NOT NULL DEFAULT 1000000
    CHECK (event_max_rows BETWEEN 1000 AND 100000000),
  -- 0 keeps the audit log for ever. Anything else prunes only what was exported.
  audit_retention_days INTEGER NOT NULL DEFAULT 0
    CHECK (audit_retention_days = 0 OR audit_retention_days BETWEEN 30 AND 36500)
) STRICT;
INSERT INTO log_settings (id) VALUES (1);

CREATE TABLE events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  created_at INTEGER NOT NULL,
  last_occurred_at INTEGER NOT NULL,            -- later than created_at for an aggregated row
  action TEXT NOT NULL,
  category TEXT NOT NULL CHECK (category IN
    ('auth', 'users', 'projects', 'runners', 'runs', 'integrations', 'settings', 'security', 'system')),
  actor_kind TEXT NOT NULL CHECK (actor_kind IN ('user', 'runner', 'system', 'anonymous')),
  actor_id INTEGER,
  actor_name TEXT NOT NULL DEFAULT '',
  target_kind TEXT CHECK (target_kind IS NULL OR target_kind IN
    ('user', 'project', 'runner', 'run', 'session', 'setting', 'integration', 'sso_provider',
     'notification_channel', 'webhook', 'log_shipper', 'api_token', 'github_app', 'audit_log',
     'system')),
  target_id INTEGER,
  target_name TEXT NOT NULL DEFAULT '',
  project_id INTEGER,                           -- only what belongs to a project: members read by it
  project_name TEXT NOT NULL DEFAULT '',
  value TEXT NOT NULL DEFAULT '',               -- the one typed value of the sentence
  count INTEGER NOT NULL DEFAULT 1 CHECK (count >= 1),
  duration_secs INTEGER CHECK (duration_secs IS NULL OR duration_secs >= 0),
  client_address TEXT,
  request_id TEXT NOT NULL DEFAULT '',
  group_key TEXT                                -- repeats of one thing in one window share a row
) STRICT;
CREATE UNIQUE INDEX events_group_key ON events (group_key) WHERE group_key IS NOT NULL;
CREATE INDEX events_created ON events (created_at, id);
CREATE INDEX events_category ON events (category, created_at, id);
CREATE INDEX events_action ON events (action, created_at, id);
CREATE INDEX events_actor ON events (actor_kind, actor_id, created_at, id);
CREATE INDEX events_target ON events (target_kind, target_id, created_at, id);
CREATE INDEX events_project ON events (project_id, created_at, id) WHERE project_id IS NOT NULL;

-- What each transition detector saw last, so that a change is reported once.
CREATE TABLE event_states (
  state_key TEXT PRIMARY KEY NOT NULL,
  state_value TEXT NOT NULL,
  changed_at INTEGER NOT NULL
) STRICT;

-- Rows are only ever added. The one exception is the oldest part of the log, which a prune may
-- remove once it has moved `anchor_id` past it, in the same transaction and in a way that
-- `verify` checks against the chain.
CREATE TRIGGER audit_entries_no_update BEFORE UPDATE ON audit_entries
  BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
CREATE TRIGGER audit_entries_no_delete BEFORE DELETE ON audit_entries
  WHEN OLD.id > (SELECT anchor_id FROM audit_chain WHERE id = 1)
  BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
CREATE TRIGGER audit_changes_no_update BEFORE UPDATE ON audit_changes
  BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
CREATE TRIGGER audit_changes_no_delete BEFORE DELETE ON audit_changes
  WHEN OLD.audit_entry_id > (SELECT anchor_id FROM audit_chain WHERE id = 1)
  BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
-- The record of the chain moves forward only.
CREATE TRIGGER audit_chain_forward BEFORE UPDATE ON audit_chain
  WHEN NEW.head_id < OLD.head_id OR NEW.anchor_id < OLD.anchor_id
    OR NEW.exported_through_id < OLD.exported_through_id
  BEGIN SELECT RAISE(ABORT, 'the audit chain only moves forward'); END;
CREATE TRIGGER audit_chain_no_delete BEFORE DELETE ON audit_chain
  BEGIN SELECT RAISE(ABORT, 'the audit chain record stays'); END;
