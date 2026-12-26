import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { components, draw, React, shim } from "./render.mjs";

const { Select, FilterSelect, Dialog, ConfirmDialog, DataTable, Empty, Tabs, ProjectPipeline, labelClass } = components;
const h = React.createElement;

test("Select: a field, a filter, a multiple choice, the form, and its states", () => {
  const options = [{ value: "a", label: "Alpha" }, { value: "b", label: "Beta" }];
  let html = draw(h(Select, { label: "Role", options, value: "b" }));
  assert.match(html, /aria-haspopup="listbox"/);
  assert.match(html, /aria-expanded="false"/);
  assert.match(html, /<span class="select-label">Role: <\/span><span class="select-value">Beta<\/span>/);
  assert.match(draw(h(Select, { options, placeholder: "Choose a role" })), /select-value placeholder">Choose a role/);
  // A filter is only its name, "Role", until something is chosen (a screen reader still hears "All"), and is marked when something is.
  html = draw(h(FilterSelect, { label: "Role", options, value: "" }));
  assert.match(html, /<span class="select-label">Role<\/span><span class="select-value sr">All/);
  assert.doesNotMatch(html, /data-active/);
  assert.match(draw(h(FilterSelect, { label: "Role", options, value: "a" })), /data-active=""/);
  assert.match(draw(h(FilterSelect, { label: "Role", options, value: "a" })), /Role: <\/span><span class="select-value">Alpha/);
  // A multiple choice says how many.
  assert.match(draw(h(Select, { multiple: true, label: "Labels", options, value: ["a", "b"] })), /2 selected/);
  assert.match(draw(h(Select, { multiple: true, label: "Labels", options, value: ["a"] })), /Alpha/);
  // A plain form works: one hidden input for each value.
  assert.match(draw(h(Select, { name: "role", options, value: "a" })), /<input type="hidden" name="role" value="a"\/>/);
  assert.equal((draw(h(Select, { name: "tag", multiple: true, options, value: ["a", "b"] })).match(/name="tag"/g) ?? []).length, 2);
  // Errors, and size.
  html = draw(h(Select, { options, invalid: "Choose one.", size: "sm" }));
  assert.match(html, /aria-invalid="true"/);
  assert.match(html, /select-error">Choose one\./);
  assert.match(html, /class="select field sm/);
  assert.match(draw(h(Select, { options, disabled: true })), /disabled=""/);
  // Closed, there is no list: it is drawn when it opens.
  assert.doesNotMatch(draw(h(Select, { options })), /role="listbox"/);
});

test("Dialog: the title, the footer, the error, and what busy does", () => {
  const footer = h("button", { type: "button" }, "Save");
  let html = draw(h(Dialog, { open: true, onClose() {}, title: "Add user", footer, error: "that name is taken" }, h("p", null, "Body")));
  assert.match(html, /<dialog[^>]*aria-labelledby=/);
  assert.match(html, /<h2[^>]*>Add user<\/h2>/);
  assert.match(html, /aria-label="Close"/);
  assert.match(html, /class="alert dialog-error" role="alert">That name is taken/);
  assert.match(html, /<footer class="dialog-foot"><button type="button">Save<\/button><\/footer>/);
  assert.match(html, /closedby="any"/);
  html = draw(h(Dialog, { open: true, onClose() {}, title: "Working", busy: true }, "x"));
  assert.match(html, /closedby="none"/);
  assert.match(html, /aria-label="Close" disabled=""/);
  // A drawer is the same dialog on the side.
  assert.match(draw(h(Dialog, { open: true, onClose() {}, title: "D", drawer: true, size: "lg" }, "x")), /class="dialog lg drawer"/);
  // Shut, nothing of it is drawn but the shell, so that a form inside starts empty next time.
  assert.doesNotMatch(draw(h(Dialog, { open: false, onClose() {}, title: "Gone" }, h("p", null, "Body"))), /Body|Gone/);
});

test("ConfirmDialog: a danger button, and a name to type", () => {
  let html = draw(h(ConfirmDialog, { open: true, onClose() {}, onConfirm() {}, title: "Revoke runner", tone: "danger", confirm: "Revoke" }, h("p", null, "Sure?")));
  assert.match(html, /class="danger solid"[^>]*>Revoke/);
  assert.match(html, /Cancel/);
  assert.doesNotMatch(html, /<input/);
  html = draw(h(ConfirmDialog, { open: true, onClose() {}, onConfirm() {}, title: "Revoke", requireText: "builder-1", confirm: "Revoke", tone: "danger" }, "x"));
  // One span: a label is a grid, so loose words and the name would each get a line.
  assert.match(html, /<span>Type <strong>builder-1<\/strong> to confirm<\/span>/);
  assert.match(html, /<input data-autofocus/);
  // Nothing typed yet: the button waits.
  assert.match(html, /class="danger solid" disabled=""/);
});

const people = Array.from({ length: 25 }, (_, i) => ({ id: String(i + 1), name: `person${String(i + 1).padStart(2, "0")}`, role: i % 2 ? "admin" : "member" }));
const columns = [
  { id: "name", header: "Name", accessor: (r) => r.name, sortable: true, searchable: true },
  { id: "role", header: "Role", accessor: (r) => r.role, sortable: true, filter: { type: "select", label: "Role", options: [{ value: "admin", label: "Admin" }, { value: "member", label: "Member" }] } },
];
const table = (props = {}) => h(DataTable, { tableKey: "t", rows: people, rowId: (r) => r.id, rowLabel: (r) => r.name, columns, noun: ["person", "people"], ...props });

test("DataTable: the table, the pages, the sort, the filters and the selection", () => {
  shim("?size=10");
  let html = draw(table({ bulkActions: [{ id: "x", label: "Do", run() {} }] }));
  assert.match(html, /<table class="dt"/);
  // One density, and an Export button unless the table says no.
  assert.doesNotMatch(html, />Compact</);
  assert.match(html, /Export CSV/);
  assert.doesNotMatch(draw(table({ noExport: true })), /Export CSV/);
  // The first column takes the spare room; the others are as wide as what is in them.
  assert.match(html, /<th scope="col" class="col-p1  grow card-lead"/);
  assert.match(html, /<th scope="col"[^>]*aria-sort="none"/);
  assert.match(html, /Showing 1 to 10 of 25/);
  // "Page" is a span of its own: a phone leaves it to a screen reader.
  assert.match(html, /Page <\/span>1 of 3</);
  assert.equal((html.match(/<tr id="row-t-/g) ?? []).length, 10);
  assert.match(html, /aria-label="Select person01"/);
  assert.match(html, /aria-label="Select this page"/);
  assert.match(html, /disabled=""[^>]*>Previous|Previous<\/button>/);
  // A sort in the address is applied, and said.
  shim("?size=10&sort=-name");
  html = draw(table());
  assert.match(html, /aria-sort="descending"/);
  assert.ok(html.indexOf("person25") < html.indexOf("person16") && !html.includes("person15<"), "the last come first");
  // A filter in the address is applied, counted, and can be cleared.
  shim("?f.role=admin");
  html = draw(table());
  assert.match(html, /12 of 25 people match · 1 filter active/);
  assert.match(html, /Clear filters/);
  assert.match(html, /Showing 1 to 12 of 12/);
  assert.match(html, /data-active=""/);
  // Search.
  shim("?q=person07");
  assert.match(draw(table()), /1 of 25 people match/);
  // Nothing matches: a state of its own, with the way out.
  shim("?q=zzz");
  html = draw(table());
  assert.match(html, /No people match/);
  assert.match(html, /Clear filters/);
  // A page past the end is the last page.
  shim("?size=10&page=99");
  assert.match(draw(table()), /Page <\/span>3 of 3</);
  // Garbage in the address is ignored.
  shim("?size=7&sort=-nope&f.role=root&page=x");
  assert.match(draw(table()), /Showing 1 to 25 of 25/);
  shim("");
});

test("DataTable: loading, empty, error", () => {
  shim("");
  const loading = draw(table({ rows: undefined }));
  assert.match(loading, /aria-busy="true"/);
  assert.equal((loading.match(/class="skeleton"/g) ?? []).length, 6);
  const empty = draw(table({ rows: [], emptyText: "Add one.", emptyAction: h("button", { type: "button" }, "Add the first") }));
  assert.match(empty, /No people yet/);
  assert.match(empty, /<div class="empty-action"><button type="button">Add the first<\/button><\/div>/);
  assert.doesNotMatch(empty, /<p><button/);
  const failed = draw(table({ rows: undefined, error: "not found", onRetry() {} }));
  assert.match(failed, /role="alert">not found/);
  assert.match(failed, /Try again/);
});

test("DataTable: a row is a real link when it has a page", () => {
  shim("");
  const html = draw(table({ rowHref: (r) => `/people/${r.id}` }));
  assert.match(html, /<a href="\/people\/1" class="row-open">person01<\/a>/);
  assert.match(html, /class="click"/);
});

test("Empty: an icon, a title, a line, and an action under a gap of its own", () => {
  const html = draw(h(Empty, { title: "No runners yet", action: h("button", { type: "button" }, "Create") }, "Create a token."));
  assert.match(html, /<div class="empty"><svg[^>]*class="void"/);
  assert.match(html, /<h3>No runners yet<\/h3><p>Create a token\.<\/p><div class="empty-action">/);
  assert.doesNotMatch(draw(h(Empty, { title: "T" })), /<p>/);
});

test("Tabs: one tab in the tab order, each tied to its panel", () => {
  const html = draw(h(Tabs, { prefix: "u", label: "About", tabs: [{ id: "a", label: "A" }, { id: "b", label: "B" }], value: "b", onChange() {} }));
  assert.match(html, /role="tablist" aria-label="About"/);
  assert.match(html, /id="u-tab-a" aria-controls="u-panel-a" aria-selected="false" tabindex="-1"/);
  assert.match(html, /id="u-tab-b" aria-controls="u-panel-b" aria-selected="true" tabindex="0"/);
});

test("ProjectPipeline: stage headings, and a built-in step's inputs instead of commands", () => {
  const step = (over) => ({ name: "a", image: "", run: "", timeout_secs: null, stage: "", uses: "", with: {}, headers: {}, ...over });
  const steps = [step({ image: "alpine:3", run: "make" }), step({ name: "Notify", stage: "Notify", uses: "webhook", with: { url: "https://h.example.com" }, headers: { "X-Team": "payments" } })];
  const html = draw(h(ProjectPipeline, { p: { id: 1, role: "viewer", github: false, pipeline: "", check: { problem: null, warnings: [], steps } } }));
  assert.equal((html.match(/class="pl-stage"/g) ?? []).length, 1);
  assert.match(html, /<h3>Notify<\/h3>/);
  assert.match(html, /<dt>URL<\/dt><dd><code>https:\/\/h\.example\.com<\/code>/);
  assert.match(html, /<dt>Header X-Team<\/dt><dd><code>payments/);
  assert.equal((html.match(/class="pl-code"/g) ?? []).length, 1);
});

test("Avatar: initials from the name, else the address, with the picture over them when there is one", () => {
  const { Avatar } = components;
  const bare = draw(h(Avatar, { user: { email: "ada.lovelace@example.com", name: "", avatar: null } }));
  assert.match(bare, /^<span class="avatar av[0-5]" aria-hidden="true">AL<\/span>$/);
  const named = draw(h(Avatar, { user: { email: "ada.lovelace@example.com", name: "Grace Brewster Hopper", avatar: "/api/v1/users/3/avatar?v=ab12" }, large: true }));
  assert.match(named, /class="avatar av[0-5] large" aria-hidden="true">GH<img src="\/api\/v1\/users\/3\/avatar\?v=ab12" alt=""\/><\/span>$/);
  // The colour follows the address, not the name.
  assert.equal(bare.match(/av[0-5]"/)[0], draw(h(Avatar, { user: { email: "ada.lovelace@example.com", name: "Someone Else" } })).match(/av[0-5]"/)[0]);
});

test("a label keeps one colour, one of eight", () => {
  const names = ["linux", "gpu", "docker", "arm64", "macos", "high-memory", "ssd", "release", "x86_64", "région-ouest"];
  for (const n of names) assert.match(labelClass(n), /^lbl lbl-[0-7]$/);
  assert.equal(labelClass("linux"), labelClass("linux"));
  assert.ok(new Set(names.map(labelClass)).size > 3, "names spread over the colours");
});

test("SessionList: the device in words, the whole user agent only when unknown, how it was signed in, and an end for each", () => {
  const agent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0 Safari/537.36";
  const row = { id: "a", current: true, user_agent: agent, address: "203.0.113.7", provider: null, created_at: 1, last_seen_at: 1, expires_at: 2 };
  const rows = [row, { ...row, id: "b", current: false, user_agent: "<img src=x>", address: "", provider: "Okta" }];
  const html = draw(h(components.SessionList, { rows, verb: "Revoke", busy: false, question: () => "", onEnd: async () => {} }));
  assert.match(html, /<strong>Chrome 148 on Windows<\/strong><span class="badge">This device<\/span>/);
  assert.ok(!html.includes(agent), "a known browser is named, not spelled out");
  assert.ok(html.includes("&lt;img src=x&gt;") && !html.includes("<img"), "and only ever as text");
  assert.match(html, /203\.0\.113\.7/);
  assert.match(html, />Password<\/td>/);
  assert.match(html, />Okta<\/td>/);
  assert.match(html, /aria-label="Revoke this device"/);
  assert.match(html, /aria-label="Revoke Unknown browser, unknown address"/);
  // Where an address is, under it; no line when that is not known.
  assert.doesNotMatch(html, /ip-where/);
  const placed = draw(h(components.SessionList, { rows: [{ ...row, location: "Mumbai, India" }], verb: "Revoke", busy: false, question: () => "", onEnd: async () => {} }));
  assert.match(placed, /<code>203\.0\.113\.7<\/code><small class="ip-where muted">Mumbai, India<\/small>/);
});

test("an account with a name is called by it, with the address in reach", () => {
  const actor = { kind: "user", id: 2, name: "priya@example.com", display: "Priya Rao", role: "admin", via: "session" };
  const who = draw(h(components.Who, { row: { actor }, me: 1 }));
  assert.match(who, /title="Priya Rao \(priya@example\.com\)">Priya Rao</);
  assert.match(who, />PR</);
  assert.match(draw(h(components.Who, { row: { actor }, me: 2 })), />You</);
  // In a sentence: the actor and a user it was done to.
  const part = (id, label, display) => ({ type: "entity", kind: "user", id, label, display, exists: true, current: null, link: null });
  const row = { actor, message_parts: [part(2, "priya@example.com", "Priya Rao"), { type: "text", text: " added " }, part(3, "raj@example.com", "Raj Shah")] };
  const said = draw(h(components.Sentence, { row, me: 1, plain: true }));
  assert.equal(said.replace(/<[^>]+>/g, ""), "Priya Rao added Raj Shah");
  assert.match(said, /title="raj@example\.com"/);
});

test("SecretDialog: who may read it is chosen, never assumed, and the value is never filled in", () => {
  const { SecretDialog } = components;
  const dialog = (props) => draw(h(SecretDialog, { id: "1", url: false, open: true, onClose() {}, onSaved: async () => {}, ...props }));
  let html = dialog();
  assert.match(html, /Every branch, tag and pull request of this repository/);
  assert.match(html, /Only these branches and tags/);
  assert.equal((html.match(/type="radio" name="reach"/g) ?? []).length, 2);
  assert.doesNotMatch(html, /checked=""/);
  for (const hint of [
    "Anyone who can push to this repository can read an unlimited secret.",
    "Tags limit nothing unless the forge protects them.",
    "Runs that get a limited secret use no cache.",
  ]) assert.ok(html.includes(hint), hint);
  // Replacing: the name is fixed, the value empty, the choice still to be made, and what holds now is said.
  html = dialog({ secret: { name: "NPM_TOKEN", only: [{ kind: "tag", pattern: "v*" }], updated_at: 1, updated_by: "" } });
  assert.match(html, /<input[^>]*readOnly=""[^>]*value="NPM_TOKEN"|<input[^>]*value="NPM_TOKEN"[^>]*readOnly=""/);
  assert.match(html, /<textarea[^>]*><\/textarea>/);
  assert.match(html, /Now: tag v\*\./);
  assert.doesNotMatch(html, /checked=""/);
  // A project added by URL has no branches to limit to.
  html = dialog({ url: true });
  assert.doesNotMatch(html, /type="radio"|Only these branches/);
  assert.match(html, /can read an unlimited secret/);
});

test("secretBody: what is sent, and what is not", () => {
  const { secretBody } = components;
  const form = (over) => ({ name: "NPM_TOKEN", value: "12345678", reach: "every", only: [{ kind: "branch", pattern: "" }], ...over });
  assert.deepEqual(secretBody(form(), false, false), { name: "NPM_TOKEN", value: "12345678", only: [], replace: false });
  assert.deepEqual(secretBody(form({ reach: "only", only: [{ kind: "branch", pattern: " release/* " }, { kind: "tag", pattern: "" }] }), true, false),
    { name: "NPM_TOKEN", value: "12345678", only: [{ kind: "branch", pattern: "release/*" }], replace: true });
  // "Only these" with nothing listed must not turn into "every branch".
  assert.match(secretBody(form({ reach: "only" }), false, false), /at least one/);
  assert.match(secretBody(form({ reach: "" }), false, false), /Choose/);
  assert.deepEqual(secretBody(form({ reach: "" }), false, true).only, []);
  // A project disconnected from its forge: a replace would send no limits, and so remove them.
  const limited = form({ reach: "", only: [{ kind: "branch", pattern: "main" }] });
  assert.match(secretBody(limited, true, true), /delete it and add it again/);
  assert.deepEqual(secretBody(form({ reach: "" }), true, true).only, []);
  const two = [{ kind: "branch", pattern: "main" }, { kind: "branch", pattern: "main" }];
  assert.match(secretBody(form({ reach: "only", only: two }), false, false), /twice/);
  assert.match(secretBody(form({ reach: "only", only: Array.from({ length: 21 }, (_, i) => ({ kind: "tag", pattern: `v${i}` })) }), false, false), /At most 20/);
  for (const name of ["", "npm", "1A", "A-B", "A".repeat(65)]) assert.match(secretBody(form({ name }), false, false), /capital letters/, name);
  for (const name of ["CI", "PATH", "HOME", "FLOWGRID_X", "FG_X", "GIT_X"]) assert.match(secretBody(form({ name }), false, false), /reserved/, name);
  assert.equal(typeof secretBody(form({ name: "CIRCLE" }), false, false), "object");
  // Bytes, not characters.
  for (const value of ["1234567", "x".repeat(16385)]) assert.match(secretBody(form({ value }), false, false), /8 bytes to 16 KiB/);
  assert.equal(typeof secretBody(form({ value: "é".repeat(4) }), false, false), "object");
  assert.match(secretBody(form({ value: "1234567\0" }), false, false), /NUL/);
});

test("StepSecrets: a name the project has not set is warned of, and nothing is where the names are not known", () => {
  const { StepSecrets } = components;
  const field = (props) => draw(h(StepSecrets, { value: ["NPM_TOKEN", "MISSING"], onChange() {}, ...props }));
  assert.match(field(), /value="NPM_TOKEN, MISSING"/);
  assert.doesNotMatch(field(), /Not set in this project/);
  assert.match(field({ known: ["NPM_TOKEN"] }), /Not set in this project: MISSING\. The step fails until it is\./);
  assert.doesNotMatch(field({ known: ["NPM_TOKEN", "MISSING"] }), /Not set/);
});

test("ProjectTabs: Secrets is there only for who keeps them", () => {
  const { ProjectTabs } = components;
  assert.doesNotMatch(draw(h(ProjectTabs, { id: "1", at: "runs" })), /Secrets/);
  assert.match(draw(h(ProjectTabs, { id: "1", at: "secrets", secrets: true })), /href="\/projects\/1\?tab=secrets"[^>]*aria-current="page"/);
});

// A server render draws each state once, so it cannot see a hook that only some renders reach.
test("DataTable: every hook runs before it can return early", () => {
  const src = readFileSync(new URL("../src/datatable.tsx", import.meta.url), "utf8");
  const body = src.slice(src.indexOf("export function DataTable"));
  const early = body.indexOf("  if (error) {");
  assert.ok(early > 0);
  assert.doesNotMatch(body.slice(early, body.indexOf("\n}\n")), /\buse[A-Z]\w*[(<]/);
});

test("LoginDialog: the token is never filled in, and each registry says which token to make", () => {
  const { LoginDialog, registryName } = components;
  const dialog = (login) => draw(h(LoginDialog, { open: true, login, onClose() {}, onSaved: async () => {} }));
  let html = dialog();
  assert.match(html, /type="password"[^>]* value=""/);
  assert.match(html, /Repository Read-only/);
  // Replacing: the registry is fixed, the user is filled in, the token is not.
  html = dialog({ id: 1, registry: "ghcr.io", username: "acme-bot", updated_at: 1, updated_by: "", grants: [] });
  assert.match(html, /Replace the login for GitHub \(ghcr\.io\)/);
  assert.match(html, /value="acme-bot"/);
  assert.match(html, /type="password"[^>]* value=""/);
  assert.match(html, /classic personal access token \(ghp_\) with read:packages/);
  assert.equal(registryName("docker.io"), "Docker Hub");
  assert.equal(registryName("registry.example.com:5000"), "registry.example.com:5000");
});

test("GrantsDialog: who may pull what, and who can then read it", () => {
  const { GrantsDialog } = components;
  const login = { id: 1, registry: "docker.io", username: "acme-bot", updated_at: 1, updated_by: "", grants: [{ project_id: 2, project: "api", pull: "acme/*" }] };
  const html = draw(h(GrantsDialog, { login, projects: [{ id: 2, name: "api" }], onClose() {}, onChanged: async () => {} }));
  assert.match(html, /Anyone who can push to a granted project/);
  assert.match(html, /Projects that share a runner can run each other&#x27;s private images\./);
  assert.match(html, /<code class="wrap">acme\/\*<\/code>/);
  assert.match(html, /aria-label="Revoke from api"/);
  // Nothing is chosen for them.
  assert.match(html, /Choose a project/);
});

test("ScopeDialog: says who shares what, and a limited runner that would serve more is warned about", () => {
  const { ScopeDialog, widens } = components;
  const runner = { id: 1, name: "build-01", restricted: true, projects: [2] };
  const html = draw(h(ScopeDialog, { runner, projects: [{ id: 2, name: "api" }], onClose() {}, onSaved: async () => {} }));
  assert.match(html, /Projects that share a runner can run each other&#x27;s private images\./);
  assert.doesNotMatch(html, /remove the pulled images/);
  // Widened, or given a project it did not have. Not: the same, fewer, or an open runner being limited.
  assert.ok(widens(runner, false, [2]));
  assert.ok(widens(runner, true, [2, 3]));
  assert.ok(!widens(runner, true, [2]));
  assert.ok(!widens(runner, true, []));
  assert.ok(!widens({ restricted: false, projects: [] }, true, [2]));
});

test("on a phone the filters are behind one button, which counts what is set", () => {
  shim("?f.role=admin");
  const html = draw(table()).replace(/<!-- -->/g, "");
  assert.match(html, /class="dt-toggle" aria-expanded="false">.*?Filters \(1\)<\/button><div class="dt-controls shut">/);
  // A table with nothing to filter keeps its tools in sight.
  shim("");
  assert.doesNotMatch(draw(table({ columns: [columns[0]] })), /dt-toggle|shut/);
});

test("the audit toolbar keeps the rare filters behind More filters until one is set", () => {
  const { Toolbar, EMPTY } = components;
  const features = { facets: true, actor: true, via: true, errorKind: true, action: true, project: true, outcome: true, from: true, views: true };
  const bar = (f) => draw(h(Toolbar, { f: { ...EMPTY, ...f }, set() {}, facets: null, features, total: 3, capped: false })).replace(/<!-- -->/g, "");
  assert.match(bar({}), /class="al-more" aria-expanded="false"/);
  assert.doesNotMatch(bar({}), /Signed in by|>Error/);
  assert.match(bar({ via: "sso" }), /Signed in by/);
  assert.match(bar({ via: "sso" }), /Filters \(1\)/);
});

test("Sentence: beside an Actor or a Project column it does not say that name again", () => {
  const who = { type: "entity", kind: "user", id: 2, label: "ann@example.com", exists: true };
  const project = { type: "entity", kind: "project", id: 7, label: "api", exists: true };
  const row = { actor: { kind: "user", id: 2, name: who.label }, project: { id: 7 }, message_parts: [who, { type: "text", text: " started run " }, { type: "entity", kind: "run", id: 9, label: "#2", exists: true }, { type: "text", text: " of " }, project] };
  const said = (beside, parts = row.message_parts) => draw(h(components.Sentence, { row: { ...row, message_parts: parts }, me: 1, plain: true, beside })).replace(/<[^>]+>/g, "");
  assert.equal(said(undefined), "ann@example.com started run #2 of api");
  assert.equal(said({ actor: true, project: false }), "Started run #2 of api");
  // Kept in the markup, hidden: a phone has no Project column.
  assert.match(draw(h(components.Sentence, { row, me: 1, plain: true, beside: { actor: true, project: true } })), /Started run .*<span class="al-dup"> of .*api/);
  assert.equal(said({ actor: true, project: false }, [{ type: "text", text: "Runner a was paused by " }, who]), "Runner a was paused");
  assert.equal(said({ actor: true, project: "page" }), "Started run #2");
});
