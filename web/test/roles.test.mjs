import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { ACTIONS, actionsOf, allows, asRole, canRun, ROLES, summary } from "../src/roles.ts";
import { PIPELINE_EXAMPLE } from "../src/helptext.ts";

const server = readFileSync(new URL("../../src/server/mod.rs", import.meta.url), "utf8");

test("every role can do what the one below it can", () => {
  for (let i = 1; i < ROLES.length; i++) {
    const lower = actionsOf(ROLES[i - 1]).map((a) => a.id);
    const upper = actionsOf(ROLES[i]).map((a) => a.id);
    for (const id of lower) assert.ok(upper.includes(id), `${ROLES[i]} lacks ${id}`);
  }
  assert.ok(actionsOf("admin").length === ACTIONS.length);
});

test("the table says what each role can do", () => {
  const ids = (role) => actionsOf(role).map((a) => a.id);
  assert.deepEqual(ids("viewer"), ["read"]);
  assert.deepEqual(ids("operator"), ["read", "run", "cancel"]);
  assert.deepEqual(ids("maintainer"), ["read", "run", "cancel", "edit"]);
  assert.deepEqual(ids("admin"), ["read", "run", "cancel", "edit", "admin"]);
  for (const role of ROLES) assert.ok(summary[role].length > 10);
});

test("the run button follows the role, and a GitHub project has none", () => {
  assert.equal(canRun("viewer", false), false);
  assert.equal(canRun("operator", false), true);
  assert.equal(canRun("maintainer", false), true);
  assert.equal(canRun("admin", false), true);
  for (const role of ROLES) assert.equal(canRun(role, true), false);
  assert.equal(canRun("operator", false), allows("operator", ACTIONS.find((a) => a.id === "run")));
});

/** The `Need` the server's route table gives `METHOD path`. */
function need(route) {
  const [method, path] = route.split(" ");
  const flat = server.replace(/\s+/g, " ");
  const escaped = path.replace(/[{}]/g, "\\$&");
  const pattern = new RegExp(`\\b${method === "GET" ? "g" : "p"}\\( ?"${escaped}", ?(Admin|Public|User|Runner|project\\((\\w+)\\)|run\\((\\w+)\\))`);
  const m = pattern.exec(flat);
  assert.ok(m, `no route ${route} in src/server/mod.rs`);
  return m[2] ?? m[3] ?? m[1];
}

test("the table agrees with the server's route table", () => {
  for (const action of ACTIONS) {
    const found = need(action.route);
    assert.equal(found.toLowerCase(), action.min, `${action.route}: the server asks for ${found}`);
  }
});

test("a role this code does not know is the weakest", () => {
  assert.equal(asRole("maintainer"), "maintainer");
  for (const bad of ["", "root", "ADMIN", "__proto__"]) assert.equal(asRole(bad), "viewer");
});

test("the pipeline example on the help page is the one in docs/GETTING_STARTED.md", () => {
  const guide = readFileSync(new URL("../../docs/GETTING_STARTED.md", import.meta.url), "utf8");
  const block = /```yaml\n(# \.millgate\.yml\n[\s\S]*?)```/.exec(guide);
  assert.ok(block, "no example in docs/GETTING_STARTED.md");
  assert.equal(PIPELINE_EXAMPLE, block[1]);
});

test("how a user signs in, and whether there is a password to change", async () => {
  const { hasPassword, signInLabel } = await import("../src/signin.ts");
  // Today's session says nothing about it: a password.
  assert.equal(hasPassword({}), true);
  assert.equal(signInLabel({}), "Password");
  assert.equal(hasPassword({ password: false, sso_provider: "Okta" }), false);
  assert.equal(signInLabel({ password: false, sso_provider: "Okta" }), "Single sign-on (Okta)");
  assert.equal(signInLabel({ password: true, sso_provider: "Okta" }), "Password, and Single sign-on (Okta)");
  assert.equal(signInLabel({ password: true, sso_provider: null }), "Password");
  // A user without a password signs in through single sign-on, named or not. Never "Password".
  assert.equal(signInLabel({ password: false }), "Single sign-on");
  assert.equal(signInLabel({ password: false, sso_provider: "" }), "Single sign-on");
  assert.equal(signInLabel({ password: false, sso_provider: null }), "Single sign-on");
  // The server says nothing of a password, but of a provider: still single sign-on.
  assert.equal(signInLabel({ sso_provider: "Okta" }), "Single sign-on (Okta)");
});
