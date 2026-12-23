import assert from "node:assert/strict";
import { test } from "node:test";
import { domainList, logoutTarget, nextOf, presetFor, presets, problem, safePath, signInFailure, startUrl, switchLocked } from "../src/sso.ts";

test("a path is ours or nothing", () => {
  assert.equal(safePath("/runs/5?x=1"), "/runs/5?x=1");
  for (const bad of ["//evil.example", "/\\evil.example", "https://evil.example", "javascript:alert(1)", "evil", "", "/a b", "/a\tb", "/a\nb", "/\u0000", "/" + "a".repeat(300)]) {
    assert.equal(safePath(bad), "", JSON.stringify(bad));
  }
  assert.equal(safePath(null), "");
  assert.equal(nextOf("?next=%2Fruns%2F9"), "/runs/9");
  assert.equal(nextOf("?next=%2F%2Fevil.example"), "");
  assert.equal(nextOf(""), "");
});

test("the button goes to the start route", () => {
  assert.equal(startUrl(3), "/api/auth/oidc/3/start");
  assert.equal(startUrl(3, "/runs/4"), "/api/auth/oidc/3/start?next=%2Fruns%2F4");
  assert.equal(startUrl(3, "//evil.example"), "/api/auth/oidc/3/start");
});

test("a failed sign-in is one line, with no reference", () => {
  const at = (why) => signInFailure(`?sso_error=hQvEh-z_${why}`);
  assert.equal(at("&why=access"), "Account not found or inactive. Contact your administrator.");
  assert.equal(at("&why=email"), "No verified email address from your sign-in provider.");
  assert.equal(at("&why=retry"), "Sign-in did not finish. Try again.");
  for (const why of ["", "&why=", "&why=other", "&why=constructor", "&why=__proto__", "&why=Access"]) {
    assert.equal(at(why), "Could not sign you in. Contact your administrator.", why);
  }
  for (const none of ["", "?why=access", "?next=%2F"]) assert.equal(signInFailure(none), "", none);
});

test("the password switch says why it cannot move", () => {
  const s = { password_login: true, forced_on: false, sso_available: true, can_turn_off: true };
  assert.equal(switchLocked(s), "");
  assert.match(switchLocked({ ...s, can_turn_off: false }), /^Sign in through single sign-on first/);
  assert.match(switchLocked({ ...s, sso_available: false, can_turn_off: false }), /^No single sign-on provider/);
  assert.match(switchLocked({ ...s, forced_on: true, can_turn_off: false }), /FLOWGRID_FORCE_PASSWORD_LOGIN/);
  // Off: turning it on again is never locked.
  assert.equal(switchLocked({ ...s, password_login: false, can_turn_off: false }), "");
  // Stored off with no provider left: passwords work, and the panel says so.
  assert.match(switchLocked({ ...s, password_login: false, sso_available: false, can_turn_off: false }), /^On for now/);
});

test("the provider's logout is https, or http on this machine", () => {
  assert.equal(logoutTarget("https://idp.example/end-session?a=b"), "https://idp.example/end-session?a=b");
  assert.equal(logoutTarget("http://localhost:9000/end-session"), "http://localhost:9000/end-session");
  for (const bad of ["http://idp.example/x", "javascript:alert(1)", "//idp.example/x", "/end-session", "data:text/html,x", "", null, 5, "ftp://localhost/"]) {
    assert.equal(logoutTarget(bad), "", String(bad));
  }
});

test("domains and the form", () => {
  assert.deepEqual(domainList("Example.com, corp.example  b.c"), ["example.com", "corp.example", "b.c"]);
  assert.deepEqual(domainList(" , "), []);
  const ok = { name: "Google", issuer: "https://accounts.google.com", client_id: "abc", scopes: "openid email", domains: "example.com" };
  assert.equal(problem(ok), "");
  assert.equal(problem({ ...ok, issuer: "http://idp.example.com" }) === "", false);
  assert.equal(problem({ ...ok, issuer: "http://localhost:9000" }), "");
  assert.equal(problem({ ...ok, issuer: "https://idp.example.com/?x=1" }) === "", false);
  assert.equal(problem({ ...ok, name: " " }) === "", false);
  assert.equal(problem({ ...ok, client_id: "" }) === "", false);
  assert.equal(problem({ ...ok, scopes: "email" }) === "", false);
  assert.equal(problem({ ...ok, domains: "not a domain!" }) === "", false);
  const bridge = { ...ok, kind: "authbridge", allowed_groups: "", admin_groups: "admins" };
  assert.match(problem(bridge), /Add groups to the scopes/);
  assert.equal(problem({ ...bridge, scopes: "openid email groups" }), "");
  assert.equal(problem({ ...bridge, admin_groups: " " }), "");
  assert.equal(problem({ ...bridge, kind: "generic" }), "");
});

test("presets", () => {
  assert.deepEqual(presets.map((p) => p.kind), ["google", "authbridge", "generic"]);
  assert.equal(presetFor("google").issuer, "https://accounts.google.com");
  assert.equal(presetFor("nonsense").kind, "generic");
  for (const p of presets) assert.ok(p.scopes.split(" ").includes("openid"));
});

