import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  ago, baseUrl, body, curlExample, DAY, expiryText, expiryTone, filterTokens, lastUsed, shellQuote, shown, span,
  TOKEN_REGEX, tokenPrefix, validate,
} from "../src/tokens.ts";
import { byTag, curlFor, operations, resolve, samplePath } from "../src/openapi.ts";

const NOW = 1_800_000_000;
const limits = { max_days: 365, allow_no_expiry: false };
const good = { name: "deploy", scope: "write", days: 90, allProjects: true, projects: [], password: "" };

test("span uses the largest whole unit", () => {
  assert.equal(span(0), "0 seconds");
  assert.equal(span(1), "1 second");
  assert.equal(span(59), "59 seconds");
  assert.equal(span(60), "1 minute");
  assert.equal(span(3599), "59 minutes");
  assert.equal(span(2 * 3600 + 5), "2 hours");
  assert.equal(span(DAY), "1 day");
  assert.equal(span(6 * DAY + 86399), "6 days");
  assert.equal(span(-5), "0 seconds");
});

test("ago and last used", () => {
  assert.equal(ago(NOW - 10, NOW), "just now");
  assert.equal(ago(NOW - 300, NOW), "5 minutes ago");
  assert.equal(lastUsed(null, NOW), "Never used");
  assert.equal(lastUsed(NOW - 2 * DAY, NOW), "Used 2 days ago");
});

test("expiry tone: neutral, warning under seven days, danger when over", () => {
  assert.equal(expiryTone(null, NOW), "neutral");
  assert.equal(expiryTone(NOW + 90 * DAY, NOW), "neutral");
  assert.equal(expiryTone(NOW + 7 * DAY, NOW), "neutral");
  assert.equal(expiryTone(NOW + 7 * DAY - 1, NOW), "warning");
  assert.equal(expiryTone(NOW + 1, NOW), "warning");
  assert.equal(expiryTone(NOW, NOW), "danger");
  assert.equal(expiryTone(NOW - 5, NOW), "danger");
});

test("expiry wording", () => {
  assert.equal(expiryText(null, NOW), "Never expires");
  assert.equal(expiryText(NOW + 3 * DAY + 100, NOW), "Expires in 3 days");
  assert.equal(expiryText(NOW + 3 * 3600, NOW), "Expires in 3 hours");
  assert.equal(expiryText(NOW - 2 * DAY, NOW), "Expired 2 days ago");
  assert.equal(expiryText(NOW - 5, NOW), "Expired just now");
});

test("what a token's pill says", () => {
  const t = (status, expires_at) => ({ status, expires_at });
  assert.equal(shown(t("active", NOW + 30 * DAY), NOW), "active");
  assert.equal(shown(t("active", null), NOW), "active");
  assert.equal(shown(t("active", NOW + DAY), NOW), "expiring");
  assert.equal(shown(t("active", NOW - 1), NOW), "expired");
  assert.equal(shown(t("expired", NOW - 1), NOW), "expired");
  assert.equal(shown(t("revoked", NOW + DAY), NOW), "revoked");
});

test("the visible prefix", () => {
  assert.equal(tokenPrefix("a1b2c3d4e5f6"), "fgt_a1b2c3d4e5f6…");
});

test("curl example fills in the address and the token", () => {
  const token = `fgt_${"a".repeat(12)}_${"b".repeat(64)}`;
  assert.equal(baseUrl("https://ci.example/", "http://x"), "https://ci.example");
  assert.equal(baseUrl(null, "http://localhost:5181"), "http://localhost:5181");
  assert.equal(
    curlExample("https://ci.example", token),
    `curl -sS -H 'Authorization: Bearer ${token}' 'https://ci.example/api/v1/me'`,
  );
  assert.equal(curlExample("https://ci.example", "t", "/api/v1/projects"), "curl -sS -H 'Authorization: Bearer t' 'https://ci.example/api/v1/projects'");
  assert.equal(shellQuote("it's"), `'it'\\''s'`);
});

test("form validation", () => {
  assert.deepEqual(validate(good, limits), {});
  assert.ok(validate({ ...good, name: "   " }, limits).name);
  assert.ok(validate({ ...good, name: "x".repeat(65) }, limits).name);
  assert.equal(validate({ ...good, name: "😀".repeat(64) }, limits).name, undefined);
  assert.ok(validate({ ...good, name: "two\nlines" }, limits).name);
  const token = `fgt_${"a".repeat(12)}_${"b".repeat(64)}`;
  assert.ok(validate({ ...good, name: `my ${token}` }, limits).name);
  assert.ok(validate({ ...good, scope: "admin" }, limits).scope);
  for (const days of [0, 366, 1.5, -1, Number.NaN]) assert.ok(validate({ ...good, days }, limits).days, String(days));
  for (const days of [1, 7, 30, 90, 365]) assert.equal(validate({ ...good, days }, limits).days, undefined);
  assert.ok(validate({ ...good, days: "never" }, limits).days);
  assert.equal(validate({ ...good, days: "never" }, { ...limits, allow_no_expiry: true }).days, undefined);
  assert.ok(validate({ ...good, allProjects: false, projects: [] }, limits).projects);
  assert.equal(validate({ ...good, allProjects: false, projects: [2] }, limits).projects, undefined);
  assert.equal(new RegExp(TOKEN_REGEX).test(token), true);
});

test("the password is asked for only when the account has one", () => {
  assert.equal(validate(good, limits, false).password, undefined);
  assert.ok(validate(good, limits, true).password);
  assert.equal(validate({ ...good, password: "secret" }, limits, true).password, undefined);
});

test("the body the server takes", () => {
  assert.deepEqual(body(good), { name: "deploy", scope: "write", expires_in_days: 90, projects: null });
  assert.deepEqual(body({ ...good, password: "pw" }).current_password, "pw");
  assert.deepEqual(body({ ...good, name: " n ", days: "never", allProjects: false, projects: [3] }),
    { name: "n", scope: "write", no_expiry: true, projects: [3] });
});

test("filtering a list of tokens", () => {
  const row = (name, owner, status, expires_at, public_id) => ({ name, owner, status, expires_at, public_id });
  const list = [
    row("ci", "ann", "active", NOW + 30 * DAY, "aaaaaaaaaaaa"),
    row("deploy", "bob", "active", NOW + DAY, "bbbbbbbbbbbb"),
    row("old", "bob", "revoked", NOW + DAY, "cccccccccccc"),
  ];
  assert.equal(filterTokens(list, NOW, {}).length, 3);
  assert.deepEqual(filterTokens(list, NOW, { owner: "bob" }).map((t) => t.name), ["deploy", "old"]);
  assert.deepEqual(filterTokens(list, NOW, { shown: "expiring" }).map((t) => t.name), ["deploy"]);
  assert.deepEqual(filterTokens(list, NOW, { text: " CI " }).map((t) => t.name), ["ci"]);
  assert.deepEqual(filterTokens(list, NOW, { text: "cccc" }).map((t) => t.name), ["old"]);
  // The admin page shows the owner by name: what is on the card can be searched for.
  assert.deepEqual(filterTokens([{ ...list[0], owner_name: "Ann Author" }], NOW, { text: "author" }).map((t) => t.name), ["ci"]);
});

// The API help page is drawn from the document the server serves.
const spec = JSON.parse(readFileSync(new URL("../../src/server/tokens/openapi.json", import.meta.url), "utf8"));

test("operations read from the OpenAPI document", () => {
  const ops = operations(spec);
  assert.ok(ops.length >= 8);
  const start = ops.find((o) => o.id === "startRun");
  assert.deepEqual([start.method, start.path, start.scope], ["POST", "/api/v1/projects/{id}/runs", "write"]);
  assert.deepEqual(start.params.map((p) => [p.name, p.in, p.required]), [["id", "path", true]]);
  assert.equal(ops.find((o) => o.id === "getOpenApi").scope, null);
  assert.equal(ops.find((o) => o.id === "listProjects").params.length, 2);
  for (const o of ops) assert.ok(o.summary && o.responses.length > 0, o.id);
  assert.equal(resolve(spec, { $ref: "#/components/parameters/Limit" }).name, "limit");
  const names = byTag(spec, ops).map(([tag]) => tag);
  assert.deepEqual(names, ["Identity", "Projects", "Runs", "Meta"]);
});

test("curl for an operation", () => {
  const ops = operations(spec);
  const cancel = ops.find((o) => o.id === "cancelRun");
  assert.equal(samplePath(cancel), "/api/v1/runs/1/cancel");
  assert.equal(curlFor(cancel), `curl -sS -X POST -H "Authorization: Bearer $FLOWGRID_TOKEN" "$FLOWGRID/api/v1/runs/1/cancel"`);
  assert.equal(curlFor(ops.find((o) => o.id === "getMe")), `curl -sS -H "Authorization: Bearer $FLOWGRID_TOKEN" "$FLOWGRID/api/v1/me"`);
});
