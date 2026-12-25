import assert from "node:assert/strict";
import test from "node:test";
import { components } from "./render.mjs";

const names = (gate, ...all) => components.titled({ gate, steps: all.map((name, idx) => ({ idx, name })) }).steps.map((s) => s.name);

test("built-in step names start with a capital, a repository's own stay as written", () => {
  assert.deepEqual(names("strict", "checkout", "prepare", "secrets (gitleaks)"), ["Checkout", "Prepare", "Secrets (gitleaks)"]);
  assert.deepEqual(names("", "checkout", "npm test", "checkout"), ["Checkout", "npm test", "checkout"]);
});
