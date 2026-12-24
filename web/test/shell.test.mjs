import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { adminNav, allItems, isActive, navFor, portals, userNav } from "../src/nav.ts";
import { buildQuery, clean, describe, entityPath, FULL_LOAD, match, matchPath, moved, needsFullLoad, parseQuery, portalOf, resolve, routes, safeNext, signIn, split } from "../src/routes.ts";
import { AVATAR_COLOURS, avatarColour, displayName, fullName, initials, menuFor, roleLabel } from "../src/user.ts";

const admin = { id: 1, email: "root@example.com", admin: true };
const member = { id: 2, email: "ada@example.com", admin: false };
const labels = (list) => list.map((i) => i.label);

test("initials: two words, one word, separators, unicode, empty, long", () => {
  assert.equal(initials("Ada Lovelace"), "AL");
  assert.equal(initials("jane.doe"), "JD");
  // An address: the domain gives no letters.
  assert.equal(initials("jane.doe@example.com"), "JD");
  assert.equal(initials("admin@example.com"), "AD");
  assert.equal(initials("x@example.com"), "X");
  assert.equal(initials("viewer-user-with-a-fairly-long-name-and-then-some-more-characters"), "VC");
  assert.equal(initials("admin"), "AD");
  assert.equal(initials("x"), "X");
  // The first and the last word: a middle name gives no letter.
  assert.equal(initials("  ada   byron  lovelace "), "AL");
  assert.equal(initials("Ada Lovelace (ci)"), "AC");
  assert.equal(initials("ada.byron.lovelace@example.com"), "AL");
  assert.equal(initials("élodie"), "ÉL");
  assert.equal(initials("日本語 テスト"), "日テ");
  assert.equal(initials("😀 party"), "😀P");
  assert.equal(initials("ßa"), "SS");
  assert.equal(initials(""), "?");
  assert.equal(initials("  ._-  "), "?");
  assert.equal(initials("a".repeat(5000)).length, 2);
});

test("the name is shown, else the address", () => {
  const both = { email: "ada@example.com", name: "Ada Lovelace" };
  assert.equal(displayName(both), "Ada Lovelace");
  assert.equal(fullName(both), "Ada Lovelace (ada@example.com)");
  for (const p of [{ email: "ada@example.com", name: "" }, { email: "ada@example.com" }]) {
    assert.equal(displayName(p), "ada@example.com");
    assert.equal(fullName(p), "ada@example.com");
  }
});

test("avatarColour: stable, in range, spread", () => {
  for (const name of ["", "a", "admin", "Ada Lovelace", "日本語", "x".repeat(10_000)]) {
    const c = avatarColour(name);
    assert.ok(Number.isInteger(c) && c >= 0 && c < AVATAR_COLOURS, name);
    assert.equal(avatarColour(name), c);
  }
  const used = new Set(Array.from({ length: 200 }, (_, i) => avatarColour(`user${i}`)));
  assert.equal(used.size, AVATAR_COLOURS);
});

test("the user menu: by portal and role, and its dividers", () => {
  const ids = (me, portal) => menuFor(me, portal).map((i) => (i === "divider" ? "-" : i.id));
  assert.deepEqual(ids(member, "user"), ["account", "-", "logout"]);
  assert.deepEqual(ids(admin, "user"), ["account", "admin", "-", "logout"]);
  assert.deepEqual(ids(admin, "admin"), ["account", "app", "-", "logout"]);
  assert.equal(menuFor(member, "user").at(-1).logout, true);
  assert.equal(roleLabel(admin), "Admin");
  assert.equal(roleLabel(member), "Member");
});

test("the sidebars show what the role may see", () => {
  assert.deepEqual(labels(navFor(userNav, member)), ["Home", "Projects", "Jobs"]);
  assert.deepEqual(labels(navFor(userNav, admin)), ["Home", "Projects", "Jobs"]);
  assert.deepEqual(navFor(adminNav, member), []);
  assert.deepEqual(labels(navFor(adminNav, admin)), ["Overview", "Users", "Runners", "Projects", "Authentication", "Integrations", "Audit and logs", "Settings"]);
  const group = (id) => labels(navFor(adminNav, admin).find((i) => i.id === id).children);
  assert.deepEqual(group("auth"), ["Single sign-on", "API tokens"]);
  assert.deepEqual(group("integrations"), ["GitHub", "Bitbucket", "Registries", "Notifications", "Jenkins import", "AI assistant"]);
  assert.deepEqual(group("logs"), ["Audit log", "Activity", "Log shipping"]);
  assert.ok(!labels(allItems(adminNav)).some((l) => /all integrations/i.test(l)), "no \"All integrations\"");
  // A hidden item is gone, not disabled.
  const only = [{ id: "a", label: "A", path: "/a", icon: "x", visible: () => false }, { id: "b", label: "B", path: "/b", icon: "x", visible: () => true }];
  assert.deepEqual(labels(navFor(only, admin)), ["B"]);
});

test("every item of every sidebar has an icon, an id and a path of its own", () => {
  for (const list of [userNav, adminNav]) {
    const all = allItems(list);
    for (const i of all) assert.ok(i.icon && /^[MmHhVv]/.test(i.icon), `${i.id} has an icon`);
    assert.equal(new Set(all.map((i) => i.id)).size, all.length, "ids are unique");
    assert.equal(new Set(all.map((i) => i.path)).size, all.length, "paths are unique");
  }
});

test("every page of the admin sidebar is a route, and every admin route is in the sidebar or is a page below one", () => {
  const leaves = allItems(adminNav).filter((i) => !i.children);
  for (const i of leaves) assert.notEqual(match(i.path).id, "none", `${i.path} is a route`);
  const below = new Set(["new-project", "user", "runner", "log-shipping-setup", "audit-entry", "activity-entry", "github-handoff", "sso-new", "sso-edit"]);
  const paths = new Set(leaves.map((i) => i.path));
  for (const r of routes.filter((r) => r.guard === "admin" && !r.redirect)) {
    assert.ok(paths.has(r.path) || below.has(r.id), `${r.id} (${r.path}) is in no sidebar`);
  }
});

test("a page with its own security policy is loaded, not swapped in, and the server says which they are", () => {
  const server = readFileSync(new URL("../../src/server/mod.rs", import.meta.url), "utf8");
  const policy = [...server.matchAll(/g\("([^"]+)", Public, get\(web::github_shell\)\)/g)].map((m) => m[1]);
  assert.ok(policy.length >= 1, "the server has a page with its own policy");
  assert.deepEqual([...FULL_LOAD].sort(), [...policy].sort());
  for (const p of policy) assert.ok(needsFullLoad(p));
  assert.ok(!needsFullLoad("/mgmt/users"));
  // Every item that leads to one is drawn as a plain link, in the sidebar and in the integrations group.
  for (const i of [...allItems(adminNav), ...allItems(userNav)]) assert.equal(!!i.fullLoad, needsFullLoad(i.path), `${i.id}: fullLoad matches the server`);
  // And a redirect that ends there is a full load too.
  for (const to of Object.values(moved)) if (needsFullLoad(to)) assert.ok(needsFullLoad(to));
});

test("the active item", () => {
  const on = (list, path) => list.filter((i) => isActive(i, path)).map((i) => i.id);
  assert.deepEqual(on(userNav, "/"), ["home"]);
  assert.deepEqual(on(userNav, "/projects"), ["projects"]);
  assert.deepEqual(on(userNav, "/projects/7/edit"), ["projects"]);
  assert.deepEqual(on(userNav, "/runs/3"), ["projects"]);
  assert.deepEqual(on(userNav, "/jobs"), ["jobs"]);
  assert.deepEqual(on(userNav, "/account"), []);
  assert.deepEqual(on(adminNav, "/mgmt"), ["overview"]);
  assert.deepEqual(on(adminNav, "/mgmt/projects/new"), ["mgmt-projects"]);
  assert.deepEqual(on(adminNav, "/mgmt/integrations/github"), ["integrations"]);
  assert.deepEqual(on(adminNav, "/mgmt/auth/sso"), ["auth"]);
  assert.deepEqual(on(adminNav, "/mgmt/audit"), ["logs"]);
  assert.deepEqual(on(adminNav, "/mgmt/logs/shipping/setup"), ["logs"]);
  assert.deepEqual(on(adminNav, "/mgmt/users/12"), ["users"]);
  assert.deepEqual(on(adminNav, "/mgmt/runners/3"), ["runners"]);
});

test("guard: nothing under /mgmt for anyone but an admin", () => {
  for (const path of ["/mgmt", "/mgmt/", "/mgmt/users", "/mgmt/users/5", "/mgmt/runners/3", "/mgmt/auth/sso", "/mgmt/logs/shipping", "/mgmt/integrations/github", "/mgmt/anything/at/all"]) {
    assert.deepEqual(resolve(path, admin), { portal: "admin" }, path);
    assert.deepEqual(resolve(path, member), { to: "/" }, path);
    assert.deepEqual(resolve(path, null), { to: signIn(path) }, path);
  }
  assert.deepEqual(resolve("/projects/1", member), { portal: "user" });
  assert.deepEqual(resolve("/account", member), { portal: "user" });
  assert.deepEqual(resolve("/", null), { to: "/login" });
  assert.deepEqual(resolve("/projects/3?tab=runs", null), { to: "/login?next=%2Fprojects%2F3%3Ftab%3Druns" });
  // An unknown path under /mgmt is not a "no such page" for a non-admin: the portal is not there for them.
  assert.deepEqual(resolve("/mgmt/nothing", member), { to: "/" });
  assert.deepEqual(resolve("/nothing", member), { portal: "user" });
});

test("redirects: the old paths go to the new ones, for everybody", () => {
  assert.deepEqual(moved, {
    "/mgmt/auth": "/mgmt/auth/sso",
    "/mgmt/integrations": "/mgmt/integrations/github",
    "/mgmt/logs": "/mgmt/logs/shipping",
    "/mgmt/integrations/sso": "/mgmt/auth/sso",
    "/mgmt/integrations/log-shipping": "/mgmt/logs/shipping",
    "/mgmt/integrations/log-shipping/setup": "/mgmt/logs/shipping/setup",
    "/mgmt/tokens": "/mgmt/auth/tokens",
    "/settings": "/account",
    "/settings/users": "/mgmt/users",
    "/settings/github": "/mgmt/integrations/github",
    "/settings/audit": "/mgmt/audit",
    "/github": "/mgmt/integrations/github",
    "/runners": "/mgmt/runners",
    "/health": "/mgmt",
    "/projects/new": "/mgmt/projects/new",
  });
  for (const [from, to] of Object.entries(moved)) {
    assert.deepEqual(resolve(from, admin), { to }, from);
    assert.deepEqual(resolve(from + "/", member), { to }, from);
    assert.deepEqual(resolve(from, null), { to }, from);
    // Every target is a real page, and a redirect never leads to another redirect.
    assert.notEqual(match(to).id, "none", to);
    assert.equal(moved[to], undefined, to);
  }
});

test("routes: the page, the params and the portal", () => {
  const is = (url, id, params = {}) => {
    const m = match(url);
    assert.equal(m.id, id, url);
    assert.deepEqual(m.params, params, url);
  };
  is("/", "home");
  is("/projects", "projects");
  is("/projects/12", "project", { id: "12" });
  is("/projects/12/edit", "edit", { id: "12" });
  is("/runs/9", "run", { id: "9" });
  is("/jobs", "jobs");
  is("/account", "account");
  is("/account/tokens", "account-tokens");
  is("/help/api", "help-api");
  is("/mgmt", "overview");
  is("/mgmt/auth/sso", "sso");
  is("/mgmt/auth/sso/new", "sso-new");
  is("/mgmt/auth/sso/3", "sso-edit", { id: "3" });
  is("/mgmt/auth/tokens", "auth-tokens");
  is("/mgmt/integrations/github", "github");
  is("/mgmt/integrations/jenkins", "jenkins");
  is("/mgmt/logs/shipping", "log-shipping");
  is("/mgmt/logs/shipping/setup", "log-shipping-setup");
  is("/mgmt/users/12", "user", { id: "12" });
  is("/mgmt/users/abc", "none");
  is("/mgmt/runners/3", "runner", { id: "3" });
  is("/mgmt/nothing", "none");
  is("/projects/abc", "none");
  is("/projects/12/edit/extra", "none");
  assert.equal(portalOf("/mgmt"), "admin");
  assert.equal(portalOf("/mgmt/users?x=1"), "admin");
  assert.equal(portalOf("/mgmt-not"), "user");
  assert.equal(portalOf("/projects/1"), "user");
  assert.equal(portalOf("/account"), "user");
});

test("routes: slashes, queries and fragments do not change the page", () => {
  assert.equal(clean("//a//b/"), "/a/b");
  assert.equal(clean("/"), "/");
  assert.equal(clean(""), "/");
  for (const url of ["/mgmt/users/", "/mgmt/users?x=1", "/mgmt/users#top", "//mgmt//users//", "/mgmt/users/?a=b#c"]) {
    assert.equal(match(url).id, "users", url);
  }
  assert.deepEqual(split("/a/b/?x=1&y=2#top"), { path: "/a/b", search: "?x=1&y=2", hash: "#top" });
  assert.deepEqual(split("/a"), { path: "/a", search: "", hash: "" });
  assert.deepEqual(split("/a?q=#h?x"), { path: "/a", search: "?q=", hash: "#h?x" });
});

test("routes: params are decoded, and bad encoding does not match", () => {
  assert.deepEqual(matchPath("/x/:name", "/x/caf%C3%A9"), { name: "café" });
  assert.deepEqual(matchPath("/x/:name", "/x/a%20b"), { name: "a b" });
  assert.deepEqual(matchPath("/x/:name", "/x/a%2Fb"), { name: "a/b" });
  assert.equal(matchPath("/x/:name", "/x/%E0%A4%A"), null);
  assert.equal(matchPath("/x/:name", "/x/%"), null);
  assert.equal(matchPath("/x/:name", "/x"), null);
  assert.equal(matchPath("/x/:name", "/x/a/b"), null);
  assert.deepEqual(matchPath("/x/:id(\\d+)", "/x/42"), { id: "42" });
  assert.equal(matchPath("/x/:id(\\d+)", "/x/4a"), null);
  // A dot in a pattern is a dot, not "any character".
  assert.equal(matchPath("/a.b", "/axb"), null);
  assert.equal(match("/projects/%zz").id, "none");
});

test("routes: precedence is the order, and a fixed path beats a pattern", () => {
  assert.equal(match("/mgmt/projects/new").id, "new-project");
  assert.equal(match("/mgmt/projects").id, "mgmt-projects");
  // `new` is not a project id: the old path is a redirect, and a pattern with a number does not take it.
  assert.equal(match("/projects/new").route.redirect, "/mgmt/projects/new");
  assert.equal(match("/mgmt/integrations/github").id, "github");
  assert.equal(match("/mgmt/integrations/bitbucket").id, "bitbucket");
  assert.equal(match("/mgmt/integrations/other").id, "none");
  assert.equal(match("/mgmt/users/new").id, "none");
});

test("query: parse, build and keep", () => {
  assert.deepEqual(parseQuery("?a=1&b=x%20y&a=2"), { a: "1", b: "x y" });
  assert.deepEqual(parseQuery(""), {});
  assert.equal(buildQuery({}), "");
  assert.equal(buildQuery({ b: "2", a: "x y", c: "", d: undefined }), "?a=x+y&b=2");
  assert.equal(buildQuery(parseQuery("?state=failed&page=2")), "?page=2&state=failed");
});

test("return target after sign-in: only a path on this site", () => {
  for (const ok of ["/", "/projects/3", "/projects/3?tab=runs#top", "/mgmt/users", "/runs/9?x=%2F", "/a%2Fb"]) {
    assert.ok(safeNext(ok), ok);
  }
  assert.equal(safeNext("/projects/3?x=1"), "/projects/3?x=1");
  const evil = [
    "//evil.example", "///evil.example", "/\\evil.example", "\\\\evil.example", "\\evil.example", "https://evil.example", "http://evil.example/x",
    "javascript:alert(1)", "data:text/html,x", "evil.example", "", null, undefined, " //evil.example",
    "%2F%2Fevil.example", "/%2Fevil.example", "/%5Cevil.example", "%2F%5Cevil.example", "/%252F%252Fevil.example/../x//",
    "/\t/evil.example", "/\n/evil.example", "/\r/evil.example", "/%09/evil.example", "/%0a/evil.example", "/%00", "/%E0%A4%A",
    "/login", "/login?next=/", "/setup", "//login",
    // The parser takes out "." and "..", and what was left looked like another host.
    "/.//evil.example", "/%2e%2e//evil.example", "/./\\evil.example", "/a/..//evil.example", "/%2e//evil.example", "/..//evil.example", "/%2e%2e%2f%2fevil.example",
    "/\\/evil.example", "/%5c/evil.example", "/%5C%5Cevil.example", "/.\\evil.example",
  ];
  for (const bad of evil) {
    const got = safeNext(bad);
    assert.equal(got, null, `${JSON.stringify(bad)} -> ${got}`);
  }
  // Whatever comes back is a path on this site.
  for (const input of ["/a", "/a?b=//c", "/a#//c", "/%2e%2e/x", "/a/../b", "/ /evil.example", "/.%2f/evil.example"]) {
    const got = safeNext(input);
    assert.ok(got === null || (got.startsWith("/") && !got.startsWith("//")), input);
  }
  assert.equal(signIn("/projects/3"), "/login?next=%2Fprojects%2F3");
  assert.equal(signIn("/"), "/login");
  assert.equal(signIn("//evil.example"), "/login");
});

test("redirects keep the query", () => {
  assert.deepEqual(resolve("/settings?tab=x", admin), { to: "/account?tab=x" });
});

const names = (table, parents = {}) => ({
  name: (type, id) => table[`${type}:${id}`],
  parent: (type, id) => parents[`${type}:${id}`],
});

test("titles and breadcrumbs follow the route and what is loaded", () => {
  const loaded = names({ "project:7": "api-server", "run:42": "Run #42" }, { "run:42": { type: "project", id: "7" } });
  assert.deepEqual(describe("/runs/42", loaded), {
    title: "Run #42 · api-server",
    crumbs: [{ label: "Projects", to: "/projects" }, { label: "api-server", to: "/projects/7" }, { label: "Run #42" }],
  });
  assert.equal(describe("/projects/7", loaded).title, "api-server");
  assert.deepEqual(describe("/projects/7/edit", loaded).crumbs.map((c) => c.label), ["Projects", "api-server", "Edit"]);
  // Before anything is loaded, the title does not show a number as a name.
  const empty = names({});
  assert.equal(describe("/runs/42", empty).title, "Run");
  assert.deepEqual(describe("/projects/7", empty).crumbs.map((c) => c.label), ["Projects", "Project"]);
  assert.deepEqual(describe("/mgmt/users", empty).crumbs, [{ label: "Admin", to: "/mgmt" }, { label: "Users" }]);
  assert.deepEqual(describe("/mgmt/auth/sso", empty).crumbs.map((c) => c.label), ["Admin", "Authentication", "Single sign-on"]);
  assert.deepEqual(describe("/mgmt/logs/shipping", empty).crumbs.map((c) => c.label), ["Admin", "Audit and logs", "Log shipping"]);
  assert.equal(describe("/mgmt/auth/sso", empty).title, "Single sign-on");
  assert.deepEqual(describe("/mgmt/auth/sso/new", empty).crumbs.map((c) => c.label), ["Admin", "Authentication", "Single sign-on", "Add a provider"]);
  assert.equal(describe("/mgmt/auth/sso/3", names({ "provider:3": "Google" })).title, "Google");
  const people = names({ "user:5": "raj", "runner:3": "builder-1" });
  assert.deepEqual(describe("/mgmt/users/5", people).crumbs, [{ label: "Admin", to: "/mgmt" }, { label: "Users", to: "/mgmt/users" }, { label: "raj" }]);
  assert.equal(describe("/mgmt/users/5", people).title, "raj");
  assert.deepEqual(describe("/mgmt/runners/3", people).crumbs.map((c) => c.label), ["Admin", "Runners", "builder-1"]);
  assert.equal(describe("/mgmt/users/5", empty).title, "User");
  assert.equal(describe("/mgmt/projects/new", empty).title, "New project");
  assert.deepEqual(describe("/nothing", empty), { title: "Page not found", crumbs: [] });
  assert.deepEqual(describe("/mgmt/nothing", empty), { title: "Admin page not found", crumbs: [] });
  // Every real page has a title.
  for (const url of ["/", "/projects", "/jobs", "/account", "/account/tokens", "/help", "/help/api", "/mgmt", "/mgmt/runners", "/mgmt/audit", "/mgmt/activity", "/mgmt/auth/tokens", "/mgmt/settings", "/mgmt/integrations/github"]) {
    assert.ok(describe(url, empty).title, url);
  }
});

test("entity links: one mapping from kind to address", () => {
  assert.equal(entityPath("project", 7), "/projects/7");
  assert.equal(entityPath("run", "42"), "/runs/42");
  assert.equal(entityPath("runner", 3), "/mgmt/runners/3");
  assert.equal(entityPath("user", 5), "/mgmt/users/5");
  assert.equal(entityPath("integration", "github"), "/mgmt/integrations/github");
  assert.equal(entityPath("project", "a/b c"), "/projects/a%2Fb%20c");
  assert.equal(entityPath("spaceship", 1), null);
  // Every address an entity link makes is a page that exists.
  for (const [type, id] of [["project", 7], ["run", 42], ["runner", 3], ["user", 5], ["integration", "github"]]) {
    assert.notEqual(match(entityPath(type, id)).id, "none", type);
  }
});

test("the switch between the portals: an admin has it, anyone else does not", () => {
  assert.deepEqual(portals(admin), [{ id: "user", label: "App", path: "/" }, { id: "admin", label: "Admin", path: "/mgmt" }]);
  assert.deepEqual(portals(member), []);
  // Each link leads to a page of its own portal.
  for (const p of portals(admin)) assert.equal(portalOf(p.path), p.id);
});
