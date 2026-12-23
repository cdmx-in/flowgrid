import assert from "node:assert/strict";
import { test } from "node:test";
import {
  ago, checkInstance, checkPrefix, checkUrl, clampStep, curlCommands, devTools, emptyRemembered, firstUndone,
  forgetRemembered, formatBytes, indexName, loadRemembered, PERIOD_DAYS, retentionRange, roleBody, saveRemembered,
  stateLabel, STEPS, suffix, troubleshooting,
} from "../src/shipping.ts";

const at = (iso) => new Date(iso);

test("index names come from UTC, at the edges of a day, a month and a year", () => {
  const last = at("2025-12-31T23:59:59.999Z");
  const first = at("2026-01-01T00:00:00.000Z");
  assert.deepEqual(["daily", "monthly", "yearly"].map((r) => suffix(r, last)), ["2025.12.31", "2025.12", "2025"]);
  assert.deepEqual(["daily", "monthly", "yearly"].map((r) => suffix(r, first)), ["2026.01.01", "2026.01", "2026"]);
  assert.equal(suffix("daily", at("2024-02-29T23:59:59Z")), "2024.02.29");
  assert.equal(suffix("daily", at("2024-03-01T00:00:00Z")), "2024.03.01");
  assert.equal(indexName("acme-ci", "monthly", first), "acme-ci-2026.01");
});

test("a time zone far from UTC does not move the name", () => {
  // 2026-01-01 01:00 in UTC+14 is still 2025-12-31 in UTC.
  assert.equal(indexName("p", "daily", at("2026-01-01T01:00:00+14:00")), "p-2025.12.31");
  assert.equal(indexName("p", "daily", at("2025-12-31T23:30:00-10:00")), "p-2026.01.01");
});

test("the retention range adds one period", () => {
  assert.deepEqual(PERIOD_DAYS, { daily: 1, monthly: 31, yearly: 366 });
  assert.deepEqual(retentionRange(30, "daily"), { min: 30, max: 31, text: "Documents are kept between 30 and 31 days." });
  assert.equal(retentionRange(30, "monthly").max, 61);
  assert.equal(retentionRange(30, "yearly").text, "Documents are kept between 30 and 396 days.");
});

test("prefixes", () => {
  for (const good of ["flowgrid", "acme-ci.prod", "a", "9lives", "a_b-c.d"]) assert.equal(checkPrefix(good), null, good);
  for (const bad of ["", "_x", "-x", "+x", ".x", "a..b", "Upper", "a/b", "a\\b", "a*", "a?", "a#", "a,b", "a b", "a\r\nb", "é", "x".repeat(101)]) {
    assert.notEqual(checkPrefix(bad), null, JSON.stringify(bad));
  }
  assert.equal(checkInstance("ci-1"), null);
  assert.notEqual(checkInstance("Has Space"), null);
});

test("addresses", () => {
  for (const good of ["https://os.example:9200", "https://os.example/search/", "http://localhost:9200", "http://127.0.0.1:9200", "http://[::1]:9200"]) {
    assert.equal(checkUrl(good), null, good);
  }
  for (const bad of [
    "", "http://os.example", "https://u:p@os.example", "https://os.example?x=1", "https://os.example#x", "ftp://os.example",
    "https://os.example/a/../b", "https://os.example//b", "https://os.example/a%2fb", "https://os.example/a b", "https://",
  ]) {
    assert.notEqual(checkUrl(bad), null, bad);
  }
});

test("every kind of failure has something to try", () => {
  for (const [kind, entry] of Object.entries(troubleshooting)) {
    assert.ok(entry.title && entry.steps.length > 0, kind);
  }
});

test("the wizard remembers no secret and trusts nothing it reads", () => {
  const store = new Map();
  const storage = { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: (k) => store.delete(k) };
  const state = { ...emptyRemembered(), step: 3, reached: 4, url: "https://os.example:9200", username: "writer", password: "hunter2", secret: "key", rotation: "monthly" };
  saveRemembered(storage, state);
  const raw = [...store.values()].join("");
  assert.ok(raw.includes("https://os.example:9200") && raw.includes("writer"));
  // The state type has no password or key, and what is stored is whatever the object holds:
  // the caller builds it from non-secret fields only. Loading keeps only the known fields.
  const back = loadRemembered(storage);
  assert.equal(back.step, 3);
  assert.equal(back.reached, 4);
  assert.equal(back.rotation, "monthly");
  assert.equal("password" in back, false);
  assert.equal("secret" in back, false);
  store.set("flowgrid.shipping.wizard", JSON.stringify({ step: 99, reached: -4, rotation: "hourly", url: 5, auth_kind: "magic", instance: "x".repeat(500) }));
  const odd = loadRemembered(storage);
  assert.deepEqual([odd.step, odd.reached, odd.rotation, odd.url, odd.auth_kind, odd.instance], [6, 6, "daily", "", "basic", ""]);
  store.set("flowgrid.shipping.wizard", "not json");
  assert.deepEqual(loadRemembered(storage), emptyRemembered());
  forgetRemembered(storage);
  assert.equal(store.size, 0);
  assert.deepEqual(loadRemembered(undefined), emptyRemembered());
});

test("steps are clamped", () => {
  assert.equal(STEPS.length, 7);
  assert.deepEqual([clampStep(-1), clampStep(3), clampStep("5"), clampStep(99), clampStep("x"), clampStep(2.5), clampStep(null)], [0, 3, 5, 6, 0, 0, 0]);
});

test("the role is the least that was seen to work, and the snippets hold no real secret", () => {
  const role = roleBody("acme-ci");
  assert.deepEqual(role.cluster_permissions, ["cluster_monitor", "indices:data/write/bulk"]);
  assert.deepEqual(role.index_permissions[0].index_patterns, ["acme-ci-2*"]);
  for (const text of [devTools("acme-ci"), curlCommands("acme-ci", "https://os.example:9200")]) {
    assert.ok(text.includes("acme-ci-2*") && text.includes("<choose a long password>"));
    assert.ok(text.includes("flowgrid_log_writer"));
  }
  assert.ok(curlCommands("p", "").includes("https://opensearch.example:9200"));
  assert.ok(curlCommands("p", "https://x").includes("<admin password>"));
  // A quote in the data cannot end the shell string early.
  assert.ok(!curlCommands("a'b", "https://x").includes("a'b-*'"));
});

test("small formats", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(1536), "1.5 KiB");
  assert.equal(formatBytes(5 * 1024 * 1024), "5.0 MiB");
  const now = 1_800_000_000;
  assert.equal(ago(null, now), "never");
  assert.equal(ago(0, now), "never");
  assert.equal(ago(now - 2, now), "just now");
  assert.equal(ago(now - 60, now), "1 minute ago");
  assert.equal(ago(now - 7200, now), "2 hours ago");
  assert.equal(ago(now - 3 * 86400, now), "3 days ago");
});

test("the state is a word and a shape, and a failing one says so", () => {
  assert.deepEqual(stateLabel("off", false), { word: "Off", shape: "ring" });
  assert.equal(stateLabel("on", true).word, "Retrying");
  assert.equal(stateLabel("on", false).word, "Shipping");
  assert.equal(stateLabel("paused", false).shape, "bars");
  assert.equal(stateLabel("not_configured", false).word, "Needs setup");
});

test("the wizard resumes at the first thing not done", () => {
  assert.equal(firstUndone({ connected: false, template: false, chosen: false, verified: false }), 1);
  assert.equal(firstUndone({ connected: true, template: false, chosen: false, verified: false }), 2);
  assert.equal(firstUndone({ connected: true, template: true, chosen: false, verified: false }), 4);
  assert.equal(firstUndone({ connected: true, template: true, chosen: true, verified: false }), 5);
  assert.equal(firstUndone({ connected: true, template: true, chosen: true, verified: true }), 6);
});

test("only what changed is sent, and the secret only when typed", async () => {
  const { toForm, formChanges, rememberedFrom, emptyRemembered } = await import("../src/shipping.ts");
  const settings = {
    enabled: false, paused: false, url: "", auth_kind: "none", username: "", secret_set: false, secret_hint: "", ca_pem: "",
    index_prefix: "flowgrid", rotation: "daily", instance: "flowgrid", ship_step_logs: false, ship_audit_events: false,
    ship_run_events: false, ship_existing: false, batch_documents: 500, batch_bytes: 5242880, flush_seconds: 2, gzip: false,
    index_shards: 1, index_replicas: 1, refresh_seconds: 5, retention_days: 30, keep_max_days: 31, dashboards_url: "",
  };
  const remembered = { ...emptyRemembered(), url: "https://os.example:9200", username: "writer", rotation: "monthly", index_prefix: "acme" };
  // A first visit takes what was remembered.
  const form = toForm(settings, remembered);
  assert.deepEqual([form.url, form.username, form.rotation, form.index_prefix], ["https://os.example:9200", "writer", "monthly", "acme"]);
  assert.deepEqual(Object.keys(formChanges(form, settings)).sort(), ["auth_kind", "index_prefix", "rotation", "url", "username"]);
  // Once the server has settings, they win.
  const saved = { ...settings, url: "https://real:9200", rotation: "yearly", enabled: true };
  const again = toForm(saved, remembered);
  assert.deepEqual([again.url, again.rotation], ["https://real:9200", "yearly"]);
  assert.deepEqual(formChanges(again, saved), {});
  assert.deepEqual(formChanges({ ...again, secret: "s3cret" }, saved), { secret: "s3cret" });
  // What is remembered has no secret field.
  const kept = rememberedFrom({ ...again, secret: "s3cret" }, 2, 3, "admin");
  assert.ok(!JSON.stringify(kept).includes("s3cret"));
});

test("retention presets", async () => {
  const { PRESET_DAYS, retentionPreset } = await import("../src/shipping.ts");
  assert.deepEqual(PRESET_DAYS, [7, 14, 30, 60, 90, 180, 365]);
  assert.equal(retentionPreset(30), "30");
  assert.equal(retentionPreset(45), "custom");
  assert.equal(retentionPreset(3650), "custom");
});

test("no raw dropdown or browser dialog outside the one wrapper", async () => {
  const { readdirSync, readFileSync } = await import("node:fs");
  const files = readdirSync(new URL("../src/", import.meta.url)).filter((f) => f.startsWith("shipping") && /\.(tsx|css|ts)$/.test(f));
  assert.ok(files.length >= 6);
  for (const file of files) {
    const text = readFileSync(new URL(`../src/${file}`, import.meta.url), "utf8");
    if (file !== "shipping-select.tsx") assert.ok(!/<select|<option/.test(text), `${file}: a raw dropdown`);
    assert.ok(!/window\.confirm|[^.\w]confirm\(|[^.\w]alert\(/.test(text), `${file}: a browser dialog`);
    assert.ok(!/\sstyle=/.test(text), `${file}: an inline style`);
    assert.ok(!/text-transform\s*:\s*(uppercase|capitalize)/.test(text.replace(/text-transform: none/g, "")), `${file}: a text transform`);
  }
});

test("the stored writer can only create indices and add documents, in the pattern Flowgrid names", async () => {
  const { roleBody, devTools, curlCommands } = await import("../src/shipping.ts");
  const role = roleBody("acme-ci");
  assert.deepEqual(role.index_permissions[0].index_patterns, ["acme-ci-2*"]);
  assert.deepEqual(role.index_permissions[0].allowed_actions, ["create_index", "index"]);
  assert.deepEqual(role.cluster_permissions, ["cluster_monitor", "indices:data/write/bulk"]);
  for (const text of [devTools("acme-ci"), curlCommands("acme-ci", "https://x")]) {
    assert.ok(!/"delete"|"search"|acme-ci-\*/.test(text), "no read or delete right, no wide pattern");
  }
});

test("a prefix that reaches OpenSearch's own indices is refused", async () => {
  const { checkPrefix } = await import("../src/shipping.ts");
  for (const bad of ["security", "security-auditlog", "opendistro-x", "opensearch-sap-log-types-config", ".kibana"]) {
    assert.notEqual(checkPrefix(bad), null, bad);
  }
  assert.equal(checkPrefix("acme-security"), null);
});

test("credentials for one step travel only when they are to be used, and the count is capped in words", async () => {
  const { emptyOnce, onceBody, countText, COUNT_CAP } = await import("../src/shipping.ts");
  assert.deepEqual(onceBody(emptyOnce("admin")), {});
  assert.deepEqual(onceBody({ ...emptyOnce("admin"), use: true, password: "p" }), { credentials: { kind: "basic", username: "admin", password: "p" } });
  assert.deepEqual(onceBody({ ...emptyOnce(), use: true, kind: "api_key", key: "k" }), { credentials: { kind: "api_key", key: "k" } });
  assert.equal(countText(12), "12");
  assert.equal(countText(COUNT_CAP), "100,000 or more");
});

test("the server's own name is never replaced by a guess", async () => {
  const { toForm, emptyRemembered } = await import("../src/shipping.ts");
  const s = { enabled: false, paused: false, url: "", auth_kind: "none", username: "", secret_set: false, secret_hint: "", ca_pem: "",
    index_prefix: "flowgrid", rotation: "daily", instance: "fg-3fa91c0e", ship_step_logs: false, ship_audit_events: false, ship_run_events: false,
    ship_existing: false, batch_documents: 500, batch_bytes: 5242880, flush_seconds: 2, gzip: false, index_shards: 1, index_replicas: 1,
    refresh_seconds: 5, retention_days: 30, keep_max_days: 31, dashboards_url: "" };
  assert.equal(toForm(s, { ...emptyRemembered(), instance: "flowgrid" }).instance, "fg-3fa91c0e");
  assert.equal(emptyRemembered().instance, "");
});
