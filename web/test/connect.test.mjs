// Suggestions for connecting projects added by URL (connect.ts): a hint only, and never one repository twice.
import assert from "node:assert/strict";
import { test } from "node:test";
import { fill, hint, repos } from "../src/connect.ts";

const all = repos(
  [{ installation: 9, id: 1, full_name: "Acme/Billing-API" }, { installation: 9, id: 2, full_name: "acme/web" }, { installation: 9, id: 3, full_name: "other/web" }],
  [{ uuid: "{u1}", full_name: "acme/reports" }],
);
const project = (id, name, repo_url = "") => ({ id, name, repo_url });
const why = (p) => { const h = hint(p, all); return h && [h.repo.value, h.why]; };

test("by address, whatever its case and its ending", () => {
  assert.deepEqual(why(project(1, "x", "https://github.com/acme/billing-api.git")), ["github:1", "same address"]);
  assert.deepEqual(why(project(1, "x", "https://bitbucket.org/acme/reports/")), ["bitbucket:{u1}", "same address"]);
  // An address on a forge that is not offered is not answered by name: it says where the code is.
  assert.equal(why(project(1, "acme/web", "https://github.com/elsewhere/web")), undefined);
});

test("by name, when one repository has it", () => {
  assert.deepEqual(why(project(1, "team/billing_api")), ["github:1", "same name"]);
  assert.deepEqual(why(project(1, "Reports", "https://git.example.invalid/x")), ["bitbucket:{u1}", "same name"]);
  assert.deepEqual(why(project(1, "other/web")), undefined, "two repositories are called web");
  assert.equal(why(project(1, "nothing-like-it")), undefined);
  assert.equal(why(project(1, "///")), undefined);
});

test("filling in keeps what was chosen and gives no repository twice", () => {
  const projects = [project(1, "a/billing-api"), project(2, "b/billing-api"), project(3, "reports"), project(4, "x")];
  assert.deepEqual(fill(projects, all, {}), { 3: "bitbucket:{u1}" });
  assert.deepEqual(fill(projects, all, { 1: "github:2" }), { 1: "github:2", 2: "github:1", 3: "bitbucket:{u1}" });
  assert.deepEqual(fill(projects, all, { 4: "bitbucket:{u1}" }), { 4: "bitbucket:{u1}" });
});

test("what the server is told", () => {
  assert.deepEqual(all[0].target, { forge: "github", installation: 9, repo: 1 });
  assert.deepEqual(all[3].target, { forge: "bitbucket", repo: "{u1}" });
});
