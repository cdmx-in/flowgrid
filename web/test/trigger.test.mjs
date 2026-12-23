// The runner's zscan and qa-sephire steps (src/runner/trigger.js) against a fake of each service.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { test } from "node:test";

const script = readFileSync(new URL("../../src/runner/trigger.js", import.meta.url), "utf8");

/** Runs the step against a server that answers `routes`, each request taking the next reply of its route. */
async function run(env, routes) {
  const seen = [];
  const server = createServer((req, res) => {
    const route = `${req.method} ${req.url}`;
    seen.push(`${route} ${req.headers["x-api-key"]}`);
    const replies = routes[route] ?? [[404, {}]];
    const [status, body, headers] = replies.length > 1 ? replies.shift() : replies[0];
    res.writeHead(status, headers).end(JSON.stringify(body));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const child = spawn(process.execPath, ["-e", script], {
    env: { FG_URL: `http://127.0.0.1:${server.address().port}/`, FG_KEY: "k", FG_TARGET: "p1", FG_POLL: "0.01", FG_WAIT: "true", FG_KIND: "web", FG_FAIL_ON: "high", ...env },
  });
  let out = "";
  child.stdout.on("data", (d) => { out += d; });
  child.stderr.on("data", (d) => { out += d; });
  const code = await new Promise((done) => child.on("close", done));
  server.close();
  return { code, out, seen };
}

const zscan = (counts, more = {}) => ({
  "POST /api/v1/scan-profiles/p1/execute": [[201, { id: "s1", status: "queued" }]],
  "GET /api/v1/scans/s1/progress": [[429, {}], [200, { status: "running" }], [200, { status: "completed", ...counts }]],
  ...more,
});

test("a scan is waited for and judged by the chosen severity", async () => {
  const clean = await run({ FG_TOOL: "zscan" }, zscan({ medium_count: 3 }));
  assert.equal(clean.code, 0, clean.out);
  assert.ok(clean.seen.every((s) => s.endsWith(" k")), "every request carries the key");
  const found = await run({ FG_TOOL: "zscan" }, zscan({ high_count: 1 }));
  assert.equal(found.code, 1, found.out);
  assert.equal((await run({ FG_TOOL: "zscan", FG_FAIL_ON: "critical" }, zscan({ high_count: 1 }))).code, 0);
  assert.equal((await run({ FG_TOOL: "zscan", FG_FAIL_ON: "none" }, zscan({ critical_count: 1 }))).code, 0);
});

test("a scan that could not be queued fails, and one not waited for passes once started", async () => {
  const stuck = await run({ FG_TOOL: "zscan" }, { "POST /api/v1/scan-profiles/p1/execute": [[201, { id: "s1", status: "pending" }]] });
  assert.equal(stuck.code, 1, stuck.out);
  const fired = await run({ FG_TOOL: "zscan", FG_WAIT: "false" }, zscan({ critical_count: 9 }));
  assert.equal(fired.code, 0, fired.out);
  assert.equal(fired.seen.length, 1);
});

test("a code scan has its own addresses", async () => {
  const done = await run({ FG_TOOL: "zscan", FG_KIND: "code" }, {
    "POST /api/v1/code-scan-profiles/p1/execute": [[201, { id: "c1", status: "pending" }]],
    "GET /api/v1/code-scans/c1": [[200, { status: "failed" }]],
  });
  assert.equal(done.code, 1, done.out);
  assert.match(done.out, /code-scans\/c1/);
});

test("a test plan passes only when it completed and ran something", async () => {
  const plan = (status, totalTests) => ({
    "POST /api/test-plans/p1/execute": [[200, { data: { execution: { id: "e1", status: "running" } } }]],
    "GET /api/test-plans/p1/executions": [[200, { data: [{ id: "e0", status: "failed" }, { id: "e1", status, totalTests, passedTests: totalTests }] }]],
  });
  const env = { FG_TOOL: "qa-sephire" };
  assert.equal((await run(env, plan("completed", 4))).code, 0);
  assert.equal((await run(env, plan("completed", 0))).code, 1);
  assert.equal((await run(env, plan("failed", 4))).code, 1);
});

test("a refusal or a redirect fails at once", async () => {
  const env = { FG_TOOL: "qa-sephire" };
  const refused = await run(env, { "POST /api/test-plans/p1/execute": [[401, { error: "no" }]] });
  assert.equal(refused.code, 1);
  assert.match(refused.out, /HTTP 401/);
  const moved = await run(env, { "POST /api/test-plans/p1/execute": [[307, {}, { location: "/elsewhere" }]] });
  assert.equal(moved.code, 1);
  assert.equal(moved.seen.length, 1, "the key is not taken along");
});
