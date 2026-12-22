-- A project's steps become one text in the `.millgate.yml` format. GitHub projects keep it empty.
ALTER TABLE projects ADD COLUMN pipeline TEXT NOT NULL DEFAULT '';

-- The originals, kept until someone has looked at the result.
CREATE TABLE projects_legacy_steps AS
  SELECT id, image, step1, step2 FROM projects WHERE github_repo_id IS NULL;

-- A JSON string is a YAML double-quoted string, so any script survives.
UPDATE projects SET pipeline = 'steps:' || char(10)
  || '  - {name: "step 1", image: ' || json_quote(image) || ', run: ' || json_quote(step1) || '}' || char(10)
  || '  - {name: "step 2", image: ' || json_quote(image) || ', run: ' || json_quote(step2) || '}' || char(10)
WHERE github_repo_id IS NULL;

ALTER TABLE projects DROP COLUMN step1;
ALTER TABLE projects DROP COLUMN step2;
ALTER TABLE projects DROP COLUMN image;
