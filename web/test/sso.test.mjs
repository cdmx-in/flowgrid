import assert from "node:assert/strict";
import { test } from "node:test";
import { domainList, failureReference, logoutTarget, nextOf, presetFor, presets, problem, safePath, signInFailure, startUrl } from "../src/sso.ts";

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

test("only a reference of the right shape is shown", () => {
  assert.equal(failureReference("?sso_error=hQvEh-z_"), "hQvEh-z_");
  for (const bad of ["?sso_error=<script>", "?sso_error=short", "?sso_error=waytoolongreference", "?sso_error=", "?x=1"]) {
    assert.equal(failureReference(bad), "", bad);
  }
});

test("a failed sign-in says what to do, and gives a reference only for a set-up fault", () => {
  const at = (why) => signInFailure(`?sso_error=hQvEh-z_${why}`);
  assert.deepEqual(at("&why=access"), { title: "You don't have access", text: "This account has no access to MillGate. Ask your administrator to add you.", reference: "" });
  assert.equal(at("&why=email").title, "No verified email address");
  assert.equal(at("&why=email").reference, "");
  assert.equal(at("&why=retry").title, "Please try again");
  assert.equal(at("&why=retry").reference, "");
  for (const why of ["", "&why=", "&why=other", "&why=constructor", "&why=__proto__", "&why=Access"]) {
    assert.equal(at(why).title, "Single sign-on is not working", why);
    assert.equal(at(why).reference, "hQvEh-z_", why);
  }
  // No reference of the right shape: the sign-in page was not sent here by a failure.
  for (const none of ["", "?why=access", "?sso_error=short&why=access"]) assert.equal(signInFailure(none), null, none);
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
});

test("presets", () => {
  assert.deepEqual(presets.map((p) => p.kind), ["google", "authbridge", "generic"]);
  assert.equal(presetFor("google").issuer, "https://accounts.google.com");
  assert.equal(presetFor("nonsense").kind, "generic");
  for (const p of presets) assert.ok(p.scopes.split(" ").includes("openid"));
});

