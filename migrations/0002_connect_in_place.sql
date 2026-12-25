-- A project added by URL can be connected to GitHub or Bitbucket in place: it keeps its id, so
-- its runs, members, secrets and grants stay. 0001 made a forge project only at its creation.

-- What a project connected in place had before: the text of its own steps, which a forge project
-- does not run. It is shown on the project's page and comes back if the forge is disconnected. A
-- row also says that the project's caches are told apart by repository.
-- ON DELETE CASCADE: a pure child.
CREATE TABLE project_former_url_sources (
  project_id INTEGER PRIMARY KEY NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
  pipeline TEXT NOT NULL
) STRICT;

-- One forge still does not become another: a project is disconnected first.
DROP TRIGGER projects_never_become_forge;
CREATE TRIGGER projects_never_change_forge BEFORE UPDATE OF source_kind ON projects
  WHEN NEW.source_kind != OLD.source_kind AND NEW.source_kind != 'url' AND OLD.source_kind != 'url'
BEGIN
  SELECT RAISE(ABORT, 'a project is disconnected before it follows another forge');
END;
