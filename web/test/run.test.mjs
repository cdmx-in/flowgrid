import assert from "node:assert/strict";
import test from "node:test";
import { components, draw, React } from "./render.mjs";

const names = (gate, ...all) => components.titled({ gate, steps: all.map((name, idx) => ({ idx, name })) }).steps.map((s) => s.name);

test("built-in step names start with a capital, a repository's own stay as written", () => {
  assert.deepEqual(names("strict", "checkout", "prepare", "secrets (gitleaks)"), ["Checkout", "Prepare", "Secrets (gitleaks)"]);
  assert.deepEqual(names("", "checkout", "npm test", "checkout"), ["Checkout", "npm test", "checkout"]);
});

test("a failed step without output stays shut, and what a failure does is said only of a step that failed", () => {
  const log = (state, blocks = []) => draw(React.createElement(components.Log, {
    runId: "1", step: { idx: 1, name: "a", state, on_failure: "ignore", exit_code: null, skip_reason: "" }, blocks, cut: 0, live: false, gate: false, seconds: null,
  }));
  assert.doesNotMatch(log("failure"), /<details[^>]* open=/);
  assert.match(log("failure", [{ text: "no\n", start: 1, lines: 1 }]), /<details[^>]* open=/);
  assert.match(log("failure"), /Failure ignored/);
  assert.doesNotMatch(log("success") + log("skipped"), /Failure ignored/);
});

test("each warning of a step is written once, under it, as a sentence that leaves a script's names alone", () => {
  const messages = ["sudo does not help", "version is read but nothing sets it", "params.x is Jenkins syntax"];
  const html = draw(React.createElement(components.ProjectPipeline, { p: { id: 1, role: "viewer", github: false, pipeline: "", check: {
    problem: null, warnings: messages.map((message) => ({ step: 0, field: "run", line: 1, code: "x", message })),
    steps: [{ name: "a", image: "alpine:3", run: "sudo x", timeout_secs: null, stage: "", uses: "", with: {}, headers: {} }],
  } } }));
  assert.match(html, /1 step, 3 warnings/);
  for (const text of ["Sudo does not help", "version is read", "params.x is Jenkins"]) assert.equal(html.split(text).length - 1, 1, text);
});
