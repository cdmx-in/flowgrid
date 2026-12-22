-- A restricted runner takes runs of the listed projects only, and none if the list is empty.
ALTER TABLE runners ADD COLUMN restricted INTEGER NOT NULL DEFAULT 0;
ALTER TABLE registration_tokens ADD COLUMN restricted INTEGER NOT NULL DEFAULT 0;
CREATE TABLE runner_projects (
  runner_id INTEGER NOT NULL REFERENCES runners(id),
  project_id INTEGER NOT NULL REFERENCES projects(id),
  PRIMARY KEY (runner_id, project_id)
) STRICT;
