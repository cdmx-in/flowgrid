import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { insertion, lineRange, takers } from "../src/editor.ts";

test("lineRange", () => {
  assert.deepEqual(lineRange("ab\ncd\n", 1), [0, 2]);
  assert.deepEqual(lineRange("ab\ncd\n", 2), [3, 5]);
  assert.deepEqual(lineRange("ab", 9), [2, 2]);
});

test("Tab and Enter", () => {
  assert.equal(insertion("Tab", "", 0), "  ");
  assert.equal(insertion("Enter", "a:\n    run: x", 13), "\n    ");
  assert.equal(insertion("Enter", "  a", 0), "\n");
  assert.equal(insertion("x", "", 0), null);
});

test("takers", () => {
  const runner = { labels: "gpu,linux", status: "online", revoked: false, restricted: false, projects: [] };
  const all = [runner, { ...runner, status: "offline" }, { ...runner, restricted: true, projects: [3] }];
  assert.equal(takers(all, "", 0), 1);
  assert.equal(takers(all, "GPU", 3), 2);
  assert.equal(takers(all, "arm", 3), 0);
});

// The wizard's effects need a browser, so its source is read: a check that fails must end the spinner.
test("a pipeline check that fails is said", () => {
  const wizard = readFileSync(new URL("../src/wizard.tsx", import.meta.url), "utf8");
  assert.match(wizard, /\(e: Error\) => \{ if \(!stale\) setUnread\(e\.message\)/);
  assert.match(wizard, /The pipeline could not be checked: \{unread\}/);
});
