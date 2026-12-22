import assert from "node:assert/strict";
import { test } from "node:test";
import { addStep, insertion, lineRange, takers } from "../src/editor.ts";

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

test("addStep", () => {
  const starter = "# c\nsteps:\n  - name: a\n";
  assert.equal(addStep("steps:\n  - name: b", starter), "steps:\n  - name: b\n  - name: a\n");
});

test("takers", () => {
  const runner = { labels: "gpu,linux", status: "online", revoked: false, restricted: false, projects: [] };
  const all = [runner, { ...runner, status: "offline" }, { ...runner, restricted: true, projects: [3] }];
  assert.equal(takers(all, "", 0), 1);
  assert.equal(takers(all, "GPU", 3), 2);
  assert.equal(takers(all, "arm", 3), 0);
});
