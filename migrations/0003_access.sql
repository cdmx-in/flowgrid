ALTER TABLE users ADD COLUMN is_admin INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN disabled INTEGER NOT NULL DEFAULT 0;
-- Until now /setup made the only user, and that user is the admin.
UPDATE users SET is_admin = 1;
CREATE UNIQUE INDEX users_name ON users(lower(username));

-- What a user who is not an admin may do, project by project.
CREATE TABLE members (
  user_id INTEGER NOT NULL REFERENCES users(id),
  project_id INTEGER NOT NULL REFERENCES projects(id),
  role TEXT NOT NULL CHECK (role IN ('viewer', 'operator', 'maintainer')),
  PRIMARY KEY (user_id, project_id)
) STRICT;

CREATE TABLE audit (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  actor_id INTEGER,              -- NULL: setup, a failed login, a runner
  actor TEXT NOT NULL,           -- the name at the time
  action TEXT NOT NULL,
  user_id INTEGER,               -- what it was done to
  project_id INTEGER,
  runner_id INTEGER,
  detail TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
