// The Projects list (projects.tsx): a row of the shared table for each project.
import assert from "node:assert/strict";
import { test } from "node:test";
import { components, draw, React } from "./render.mjs";

const { DataTable, projectColumns } = components;
const row = (over) => ({ id: 1, name: "billing-export", repo_url: "", last_state: null, role: "viewer", labels: "", ...over });
const table = (rows) => draw(React.createElement(DataTable, {
  tableKey: "my-projects", rows, rowId: (p) => String(p.id), rowHref: (p) => `/projects/${p.id}`, noun: ["project", "projects"], columns: projectColumns(["gpu", "linux"]),
})).replace(/<!-- -->/g, "");

test("a project with no repository, no runs and none of the optional fields", () => {
  const html = table([row({})]);
  assert.match(html, /href="\/projects\/1"/);
  assert.match(html, /No repository/);
  assert.match(html, /No runs yet/);
  assert.match(html, /Viewer/);
  assert.doesNotMatch(html, /Run \d|undefined|null/);
});

test("a security check is in a column of its own, and a project with only checks has no builds, not no runs", () => {
  const text = table([row({ check_state: "failure" })]).replace(/<[^>]+>/g, " ");
  assert.match(text, /Security check/);
  assert.match(text, /Failed/);
  assert.match(text, /No builds yet/);
});

test("an instance admin, who is admin everywhere, gets no role column", () => {
  const ids = (admin) => projectColumns([], admin).map((c) => c.id);
  assert.ok(ids(false).includes("role"));
  assert.ok(!ids(true).includes("role"));
  assert.equal(ids(true).length, ids(false).length - 1);
});

test("a project with a repository, a last run and labels", () => {
  // With no `last_at`: <Time> reads the preferences from the browser, and cannot be drawn in node.
  const html = table([row({ repo_url: "https://github.com/example-co/web.git", last_state: "success", labels: "linux,gpu", last_number: 12, steps: 3 })]);
  const text = html.replace(/<[^>]+>/g, " ");
  assert.match(text, /github\.com\/example-co\/web/);
  assert.match(text, /Succeeded/);
  assert.match(text, /linux\s+gpu/);
});
