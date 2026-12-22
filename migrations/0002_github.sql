-- The app millgate registered on GitHub. One per instance. The key is sealed.
CREATE TABLE github_app (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  app_id INTEGER NOT NULL,
  slug TEXT NOT NULL,
  client_id TEXT NOT NULL,
  private_key BLOB NOT NULL
) STRICT;

-- A GitHub project has a repository ID and takes its steps from the pipeline file.
ALTER TABLE projects ADD COLUMN github_repo_id INTEGER;
ALTER TABLE projects ADD COLUMN github_installation INTEGER;
ALTER TABLE projects ADD COLUMN full_name TEXT NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN baselined INTEGER NOT NULL DEFAULT 0;
ALTER TABLE projects ADD COLUMN poll_error TEXT NOT NULL DEFAULT '';
CREATE UNIQUE INDEX projects_repo ON projects(github_repo_id) WHERE github_repo_id IS NOT NULL;

-- What a run builds, fixed when it is created.
ALTER TABLE runs ADD COLUMN job TEXT NOT NULL DEFAULT '';
ALTER TABLE runs ADD COLUMN number INTEGER NOT NULL DEFAULT 0;
ALTER TABLE runs ADD COLUMN kind TEXT NOT NULL DEFAULT 'manual';
ALTER TABLE runs ADD COLUMN ref_name TEXT NOT NULL DEFAULT '';
ALTER TABLE runs ADD COLUMN branch TEXT NOT NULL DEFAULT '';
ALTER TABLE runs ADD COLUMN sha TEXT NOT NULL DEFAULT '';
ALTER TABLE runs ADD COLUMN author TEXT NOT NULL DEFAULT '';
ALTER TABLE runs ADD COLUMN message TEXT NOT NULL DEFAULT '';
-- The commit status last accepted by the forge.
ALTER TABLE runs ADD COLUMN status_sent TEXT NOT NULL DEFAULT '';
ALTER TABLE runs ADD COLUMN not_before INTEGER NOT NULL DEFAULT 0;
-- One run per change. For a pull request the name is its number.
CREATE UNIQUE INDEX runs_once ON runs(project_id, kind, ref_name, sha) WHERE kind != 'manual';
-- Runs made before this have no job to hand out.
UPDATE runs SET state = 'lost', error = 'the server was upgraded' WHERE state IN ('queued', 'running');

-- The last state seen of each branch, tag and open pull request.
CREATE TABLE refs (
  project_id INTEGER NOT NULL REFERENCES projects(id),
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  sha TEXT NOT NULL,
  PRIMARY KEY (project_id, kind, name)
) STRICT;
