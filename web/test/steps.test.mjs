import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { TYPES } from "../src/catalog.ts";
import { shell, yaml } from "../src/highlight.ts";
import { addStep, differs, fromServer, moveStep, namesOf, removeStep, scriptLine, secondsText, setStep, splitStep, stageHeadings, summary, textSeconds, whenText, writeStep } from "../src/steps.ts";

const FILE = `# The pipeline
clone:
  depth: 0

steps:
  # builds it
  - name: build
    image: alpine:3   # pinned
    run: |
      make
      # a shell comment
    timeout: 10m

  # ships it
  - name: ship
    image: alpine:3
    run: ./ship.sh

cache:
  - target
`;
// What the server answers: each step with the 1-based, inclusive lines of its list item.
const STEPS = [
  { name: "build", image: "alpine:3", run: "make\n# a shell comment\n", timeout_secs: 600, line: 7, end_line: 12 },
  { name: "ship", image: "alpine:3", run: "./ship.sh", timeout_secs: null, line: 15, end_line: 17 },
];
const form = () => fromServer(FILE, STEPS);

test("a change rewrites its step only, and keeps its comments", () => {
  const out = setStep(form(), 0, { image: "rust:1" }).source;
  assert.equal(out, FILE.replace(`  - name: build
    image: alpine:3   # pinned
    run: |
      make
      # a shell comment
    timeout: 10m
`, `  # pinned
  - name: "build"
    image: "rust:1"
    run: |
      make
      # a shell comment
    timeout: "10m"
`));
});

test("moving takes a step with the comment above it, and twice is where it was", () => {
  const down = moveStep(form(), 0, 1);
  assert.ok(down.source.indexOf("# ships it") < down.source.indexOf("# builds it"));
  assert.ok(down.source.indexOf("# builds it") < down.source.indexOf("cache:"));
  assert.deepEqual(down.blocks.map((b) => b.name), ["ship", "build"]);
  assert.equal(moveStep(down, 1, -1).source, FILE);
  assert.equal(moveStep(form(), 0, -1).source, FILE);
});

test("removing and adding leave the rest", () => {
  const removed = removeStep(form(), 0).source;
  assert.ok(!removed.includes("builds it") && !removed.includes("make"));
  assert.ok(removed.includes("depth: 0") && removed.includes("# ships it") && removed.endsWith("cache:\n  - target\n"));
  const added = addStep(form(), { name: "last", image: "a", run: "true\n", timeout: "" });
  assert.ok(added.source.indexOf('- name: "last"') < added.source.indexOf("cache:"));
  assert.ok(added.source.indexOf('- name: "last"') > added.source.indexOf("./ship.sh"));
  assert.ok(added.source.includes('./ship.sh\n\n  - name: "last"'), "kept apart like the others");
  // The lines of each step are found again, so that the next change goes to the right place.
  assert.ok(setStep(added, 2, { image: "b" }).source.includes('- name: "last"\n    image: "b"'));
});

test("splitting makes two steps", () => {
  const two = splitStep(form(), 0, 1);
  assert.deepEqual(two.blocks.map((b) => [b.name, b.run]), [["build", "make\n"], ["build (2)", "# a shell comment\n"], ["ship", "./ship.sh"]]);
  assert.ok(two.source.includes('  - name: "build (2)"\n    image: "alpine:3"\n    run: |\n      # a shell comment\n    timeout: "10m"\n'));
  assert.ok(two.source.includes('timeout: "10m"\n\n  - name: "build (2)"'));
});

test("the run block says the text exactly", () => {
  const run = (text) => setStep(form(), 1, { run: text }).source.split('image: "alpine:3"\n')[1].split("\ncache:")[0];
  assert.equal(run("a\nb"), "    run: |-\n      a\n      b\n");
  assert.equal(run("  indented\n"), "    run: |2\n        indented\n");
  assert.equal(run("a\n\n"), "    run: |\n      a\n");
  assert.equal(run(""), '    run: ""\n');
});

test("what a rewrite would drop locks the step, or the whole form", () => {
  const extra = "steps:\n  - name: a\n    image: b\n    run: c\n    shell: bash\n";
  const locked = fromServer(extra, [{ name: "a", image: "b", run: "c", timeout_secs: null, line: 2, end_line: 5 }]);
  assert.equal(locked.blocks[0].locked, "shell");
  assert.equal(setStep(locked, 0, { image: "z" }).source, extra);
  const list = "steps:\n  - name: a\n    image: b\n    run:\n      - make\n";
  assert.equal(fromServer(list, [{ name: "a", image: "b", run: "", timeout_secs: null, line: 2, end_line: 5 }]).blocks[0].locked, "run");
  const empty = "steps:\n  - name: a\n    image: b\n    run: \"\"\n";
  assert.equal(fromServer(empty, [{ name: "a", image: "b", run: "", timeout_secs: null, line: 2, end_line: 4 }]).blocks[0].locked, undefined);
  assert.equal(fromServer("steps: [{name: a}]\n", [{ name: "a", image: "", run: "", timeout_secs: null, line: 1, end_line: 1 }]), null);
});

test("a wrong timeout stays as written", () => {
  const text = "steps:\n  - name: a\n    image: b\n    run: c\n    timeout: soon\n";
  const f = fromServer(text, [{ name: "a", image: "b", run: "c", timeout_secs: null, line: 2, end_line: 5 }]);
  assert.equal(f.blocks[0].timeout, "soon");
  assert.equal(secondsText(5400), "90m");
  assert.equal(textSeconds("2h"), 7200);
  assert.equal(textSeconds("soon"), null);
});

test("differs, scriptLine and summary", () => {
  assert.equal(differs(form(), STEPS), false);
  assert.equal(differs(form(), [STEPS[0]]), true);
  assert.equal(differs(form(), [{ ...STEPS[0], run: "other" }, STEPS[1]]), true);
  assert.equal(scriptLine(FILE, STEPS[0], 11), 2);
  assert.equal(scriptLine(FILE, STEPS[1], 17), 1);
  assert.equal(summary(2, []), "2 steps, no problems found");
  assert.equal(summary(1, [{ kind: "error" }, { kind: "warning" }, { kind: "warning" }]), "1 step, 1 error, 2 warnings");
});

test("colouring keeps every character of a line", () => {
  const shellText = [
    'if [ -n "$A" ]; then echo "x ${B:-y} $(date +%s)" # c', "fi", "cat <<'EOF' > f", "  $not #x", "EOF", "a='open", "still' && b \\", "  c 12 \"never closed",
  ].join("\n");
  const yamlText = `${FILE}steps: [{name: "a", run: 'b'}]\n- - x: |2\n      y\n"odd: \n  run: echo "$HOME" # c\n\t\n`;
  for (const [colour, text] of [[shell, shellText], [yaml, yamlText]]) {
    assert.equal(colour(text).map((line) => line.map(([, t]) => t).join("")).join("\n"), text);
  }
  assert.ok(shell("make $A # c")[0].some(([cls]) => cls === "v"));
  assert.deepEqual(yaml("image: x # c")[0].map(([cls]) => cls).filter(Boolean), ["key", "p", "s", "c"]);
});

// Built-in steps: `uses:` with its inputs and headers, and the stage any step may have.
const HOOK = `steps:
  - name: test
    stage: QA
    image: node:22
    run: npm test
  # tells the team
  - name: "Notify"
    stage: "Notify"
    uses: "webhook"
    with:
      url: "https://hooks.example.com/x"   # where
      body: |
        {"ok": true}
        # part of the body
    headers:
      X-Team: "payments"
      "true": ""
    timeout: "1m"
cache:
  - target
`;
const HOOKS = [
  { name: "test", image: "node:22", run: "npm test", timeout_secs: null, stage: "QA", uses: "", with: {}, headers: {}, line: 2, end_line: 5 },
  // As the server has it: its maps are sorted by key.
  { name: "Notify", image: "", run: "", timeout_secs: 60, stage: "Notify", uses: "webhook",
    with: { body: '{"ok": true}\n# part of the body\n', url: "https://hooks.example.com/x" }, headers: { "X-Team": "payments", true: "" }, line: 7, end_line: 18 },
];
const hooked = () => fromServer(HOOK, HOOKS);

test("a built-in step is read, rewritten in its own order, and read back", () => {
  const f = hooked();
  assert.deepEqual(f.blocks.map((b) => b.locked), [undefined, undefined]);
  assert.deepEqual(f.blocks[1].headers, [["X-Team", "payments"], ["true", ""]]);
  assert.deepEqual(Object.keys(f.blocks[1].with), ["url", "body"]);
  assert.equal(differs(f, HOOKS), false);
  const out = setStep(f, 1, { with: { ...f.blocks[1].with, method: "PUT", expect: "" } });
  assert.equal(out.source.slice(out.source.indexOf("  # tells"), out.source.indexOf("cache:")), `  # tells the team
  # where
  - name: "Notify"
    stage: "Notify"
    uses: "webhook"
    with:
      url: "https://hooks.example.com/x"
      body: "{\\"ok\\": true}\\n# part of the body\\n"
      method: "PUT"
    headers:
      X-Team: "payments"
      "true": ""
    timeout: "1m"
`);
  // What the server would answer for that text: the form reads it again, not locked, and agrees with it.
  const line = out.blocks[1].start + 1;
  const after = [HOOKS[0], { ...HOOKS[1], with: { ...HOOKS[1].with, method: "PUT" }, line, end_line: out.blocks[1].end }];
  assert.equal(differs(out, after), false);
  const again = fromServer(out.source, after);
  assert.equal(again.blocks[1].locked, undefined);
  assert.deepEqual([again.blocks[1].with, again.blocks[1].headers], [{ url: "https://hooks.example.com/x", body: HOOKS[1].with.body, method: "PUT" }, f.blocks[1].headers]);
});

test("differs sees the new fields, and not an empty header row or input", () => {
  const f = hooked();
  for (const change of [{ stage: "x" }, { on_failure: "ignore" }, { uses: "secret-scan" }, { with: { url: "https://b" } }, { headers: [["X-Team", "other"], ["true", ""]] }]) {
    assert.equal(differs(setStep(f, 1, change), HOOKS), true, JSON.stringify(change));
  }
  const blank = setStep(f, 1, { headers: [...f.blocks[1].headers, ["", ""]], with: { ...f.blocks[1].with, method: "" } });
  assert.equal(differs(blank, HOOKS), false);
  assert.equal(blank.blocks[1].headers.length, 3);
});

test("moving, removing, adding and splitting keep the new keys", () => {
  const up = moveStep(hooked(), 1, -1);
  assert.ok(up.source.indexOf("# tells the team") < up.source.indexOf("- name: test"));
  assert.equal(moveStep(up, 0, 1).source, HOOK);
  const gone = removeStep(hooked(), 1).source;
  assert.ok(!gone.includes("webhook") && !gone.includes("X-Team") && gone.endsWith("cache:\n  - target\n"));
  assert.equal(splitStep(hooked(), 1, 1).source, HOOK);
  const added = addStep(hooked(), { name: "Secret scan", stage: "Security", uses: "secret-scan" });
  assert.ok(added.source.includes('  - name: "Secret scan"\n    stage: "Security"\n    uses: "secret-scan"\ncache:'));
  assert.deepEqual(writeStep({ ...added.blocks[2], stage: "" }, ""), ['- name: "Secret scan"', '  uses: "secret-scan"']);
});

test("a built-in step the form cannot keep is locked", () => {
  const lockOf = (body, read) => {
    const text = `steps:\n  - name: a\n    uses: webhook\n${body}`;
    const step = { name: "a", image: "", run: "", timeout_secs: null, uses: "webhook", with: {}, headers: {}, line: 2, end_line: text.split("\n").length - 1, ...read };
    return fromServer(text, [step]).blocks[0].locked;
  };
  assert.equal(lockOf("    with:\n      url: x\n", { with: { url: "x" } }), undefined);
  assert.equal(lockOf('    with:\n      url: "a\n        b"\n', { with: { url: "a b" } }), undefined);
  assert.equal(lockOf("    with: {url: x}\n", { with: { url: "x" } }), "with");
  assert.equal(lockOf("    with:\n      - x\n", {}), "with");
  assert.equal(lockOf("    with:\n    - x\n", {}), "with");
  assert.equal(lockOf("    with:\n      url:\n        - x\n", { with: { url: "" } }), "with");
  assert.equal(lockOf("    with:\n      url: [x]\n", { with: { url: "" } }), "with");
  assert.equal(lockOf("    headers:\n      A: null\n", { headers: { A: "" } }), "headers");
  assert.equal(lockOf("    headers:\n      A: x\n      B: y\n", { headers: { A: "x" } }), "headers");
  assert.equal(lockOf("    stage:\n      - x\n", {}), "stage");
  assert.equal(lockOf("    run: make\n", { run: "make" }), "run");
  assert.equal(lockOf("    retries: 2\n", {}), "retries");
  assert.equal(lockOf('    "retries": 2\n', {}), "retries");
  assert.equal(lockOf("    timeout:\n      - 1m\n", {}), "timeout");
});

test("on_failure: written only when the run goes on, and `stop` as written is the same as nothing", () => {
  const text = "steps:\n  - name: a\n    image: b\n    run: c\n    on_failure: stop\n";
  const read = [{ name: "a", image: "b", run: "c", timeout_secs: null, on_failure: "stop", line: 2, end_line: 5 }];
  const f = fromServer(text, read);
  assert.deepEqual([f.blocks[0].on_failure, f.blocks[0].locked, differs(f, read)], ["", undefined, false]);
  assert.ok(!setStep(f, 0, { name: "z" }).source.includes("on_failure"));
  const on = setStep(f, 0, { on_failure: "continue" });
  assert.ok(on.source.endsWith('  on_failure: "continue"\n'));
  assert.equal(differs(on, [{ ...read[0], on_failure: "continue" }]), false);
  // What the server did not read as a word is not dropped.
  const list = fromServer("steps:\n  - name: a\n    image: b\n    run: c\n    on_failure:\n      - x\n", [{ ...read[0], on_failure: "", end_line: 6 }]);
  assert.equal(list.blocks[0].locked, "on_failure");
});

test("the catalog offers the types and inputs the server takes", () => {
  const rust = readFileSync(new URL("../../src/pipeline.rs", import.meta.url), "utf8");
  const actions = /const ACTIONS[^=]*= \[([\s\S]*?)\n\];/.exec(rust)[1];
  const server = [...actions.matchAll(/"([\w-]+)",\s*&\[([^\]]*)\]/g)].map(([, uses, keys]) => [uses, [...keys.matchAll(/"(\w+)"/g)].map((m) => m[1]).sort()]);
  assert.deepEqual(Object.fromEntries(TYPES.map((t) => [t.uses, t.inputs.map((i) => i.key).sort()])), Object.fromEntries(server));
});

test("a heading where the stage changes", () => {
  assert.deepEqual(stageHeadings(["", "QA", "QA", "", "", "QA", "Security"]), ["", "QA", "", "No stage", "", "QA", "Security"]);
  assert.deepEqual(stageHeadings([undefined, undefined]), ["", ""]);
  assert.deepEqual(stageHeadings(["Notify", "Notify"]), ["Notify", ""]);
});

test("conditions are read, written as lists, and compared", () => {
  const source = `steps:
  - name: ship
    image: a
    run: x
    when:
      # only the real one
      branch: main
      paths: [src/**, "*.toml"]
`;
  const when = { branch: ["main"], paths: ["src/**", "*.toml"] };
  const read = [{ name: "ship", image: "a", run: "x", timeout_secs: null, line: 2, end_line: 8, when }];
  const form = fromServer(source, read);
  assert.equal(form.blocks[0].locked, undefined);
  assert.deepEqual(form.blocks[0].when, { branch: "main", paths: "src/**, *.toml" });
  assert.equal(differs(form, read), false);
  assert.equal(whenText(form.blocks[0].when), "branch main; changes in src/**, *.toml");
  assert.equal(whenText({ branch: "main", tag: "v*", trigger: "push, tag" }), "branch main or tag v*; on push, tag");
  assert.equal(whenText({ branch: " , " }), "");

  const out = setStep(form, 0, { when: { ...form.blocks[0].when, tag: "v*, ", paths: "" } });
  assert.ok(out.source.includes('  - name: "ship"\n    when:\n      branch: ["main"]\n      tag: ["v*"]\n    image: "a"'), out.source);
  assert.ok(out.source.includes("# only the real one"));
  assert.equal(differs(out, [{ ...read[0], when: { branch: ["main"], tag: ["v*"] } }]), false);
  assert.equal(differs(out, read), true);
  assert.ok(!setStep(form, 0, { when: {} }).source.includes("when:"));

  // In braces on one line, its keys are not taken for the step's.
  const flow = `steps:\n  - name: a\n    image: a\n    run: x\n    when: {branch: main}\n`;
  const one = { name: "a", image: "a", run: "x", timeout_secs: null, line: 2, end_line: 5, when: { branch: ["main"] } };
  assert.equal(fromServer(flow, [one]).blocks[0].locked, undefined);
  // What the form cannot hold is left to the YAML view.
  assert.equal(fromServer(flow, [{ ...one, when_odd: true }]).blocks[0].locked, "when");
  assert.equal(fromServer(flow, [{ ...one, when: { paths: ["a,b"] } }]).blocks[0].locked, "when");
});

// The secrets a step is given: names, and nothing else.
const SECRETS = `steps:
  - name: publish
    image: node:22
    run: npm publish
    secrets: [NPM_TOKEN, "DEPLOY_KEY"]  # both
  - name: e2e
    uses: browser-test
    secrets:
      - E2E_PASSWORD # the login
`;
const WITH_SECRETS = [
  { name: "publish", image: "node:22", run: "npm publish", timeout_secs: null, secrets: ["NPM_TOKEN", "DEPLOY_KEY"], line: 2, end_line: 5 },
  { name: "e2e", image: "", run: "", timeout_secs: null, uses: "browser-test", secrets: ["E2E_PASSWORD"], line: 6, end_line: 9 },
];

test("secrets are read, rewritten and read back", () => {
  const f = fromServer(SECRETS, WITH_SECRETS);
  assert.deepEqual(f.blocks.map((b) => [b.locked, b.secrets]), [[undefined, ["NPM_TOKEN", "DEPLOY_KEY"]], [undefined, ["E2E_PASSWORD"]]]);
  assert.equal(differs(f, WITH_SECRETS), false);
  const out = setStep(f, 1, { name: "browser" });
  assert.match(out.source, /  # the login\n  - name: "browser"\n    uses: "browser-test"\n    secrets: \[E2E_PASSWORD\]\n$/);
  assert.match(setStep(f, 0, { image: "node:24" }).source, /    secrets: \[NPM_TOKEN, DEPLOY_KEY\]\n/);
  // None left: the key goes too. A name YAML would read as something else is quoted.
  assert.doesNotMatch(setStep(f, 0, { secrets: [] }).source.split("- name: e2e")[0], /secrets/);
  assert.match(setStep(f, 0, { secrets: ["TRUE", "_A"] }).source, /secrets: \["TRUE", "_A"\]/);
  assert.equal(differs(setStep(f, 0, { secrets: ["NPM_TOKEN"] }), WITH_SECRETS), true);
  assert.deepEqual(namesOf(" NPM_TOKEN,DEPLOY_KEY  OTHER, "), ["NPM_TOKEN", "DEPLOY_KEY", "OTHER"]);
});

test("secrets written in a way the form cannot keep lock the step", () => {
  const step = (written, secrets) => fromServer(`steps:\n  - name: a\n    image: b\n    run: c\n${written}`,
    [{ name: "a", image: "b", run: "c", timeout_secs: null, secrets, line: 2, end_line: 4 + written.split("\n").length - 1 }]).blocks[0].locked;
  for (const written of ["", "    secrets: []\n", "    secrets:\n    - A\n    - 'B'\n"]) {
    assert.equal(step(written, written.includes("A") ? ["A", "B"] : []), undefined, written);
  }
  for (const [written, read] of [
    ["    secrets: A\n", []], ["    secrets: [A, {b: c}]\n", ["A"]], ["    secrets: [A,\n      B]\n", ["A", "B"]], ["    secrets: ~\n", []],
    ["    secrets:\n      - A\n        B\n", ["A B"]], ["    secrets:\n      - [A]\n", []], ["    secrets: [\"A B\"]\n", ["A B"]],
    // A server that does not read them yet: a rewrite would drop them.
    ["    secrets: [A]\n", undefined],
  ]) assert.equal(step(written, read), "secrets", written);
});

test("artifacts: written as a list, read back, and never dropped by a rewrite", () => {
  const source = `steps:
  - name: build
    image: alpine
    run: make
    artifacts: [dist, "*.log"]
`;
  const read = [{ name: "build", image: "alpine", run: "make", timeout_secs: null, line: 2, end_line: 5, artifacts: ["dist", "*.log"] }];
  const form = fromServer(source, read);
  assert.deepEqual(form.blocks[0].artifacts, ["dist", "*.log"]);
  assert.equal(form.blocks[0].locked, undefined);
  // The box's empty lines are not paths.
  const out = setStep(form, 0, { artifacts: ["dist", "", "my reports", ""] });
  assert.ok(out.source.includes('    artifacts:\n      - "dist"\n      - "my reports"'), out.source);
  assert.equal(differs(out, [{ ...read[0], artifacts: ["dist", "my reports"] }]), false);
  assert.equal(differs(out, [{ ...read[0], artifacts: ["dist"] }]), true);
  assert.equal(differs(out, [{ ...read[0], artifacts: undefined }]), true);
  assert.ok(!setStep(form, 0, { artifacts: [""] }).source.includes("artifacts"));
  // Something there that the server did not read as a list: the form leaves the step alone.
  const word = fromServer(source.replace('[dist, "*.log"]', "dist"), [{ ...read[0], artifacts: [] }]);
  assert.equal(word.blocks[0].locked, "artifacts");
});

// One step with all a step can say: the three are written by one rewrite and none drops another.
test("conditions, secrets and artifacts of one step live together", () => {
  const source = `steps:
  - name: ship
    image: a
    run: x
    when:
      branch: main
    secrets: [TOKEN]
    artifacts:
      - dist
`;
  const read = [{ name: "ship", image: "a", run: "x", timeout_secs: null, line: 2, end_line: 9, when: { branch: ["main"] }, secrets: ["TOKEN"], artifacts: ["dist"] }];
  const form = fromServer(source, read);
  assert.equal(form.blocks[0].locked, undefined);
  assert.equal(differs(form, read), false);
  const out = setStep(form, 0, { name: "publish" });
  assert.ok(out.source.includes('    when:\n      branch: ["main"]\n    image: "a"'), out.source);
  assert.ok(out.source.includes('    secrets: [TOKEN]\n    artifacts:\n      - "dist"\n'), out.source);
  const written = [{ ...read[0], name: "publish" }];
  assert.equal(differs(out, written), false);
  for (const lost of [{ when: undefined }, { secrets: undefined }, { artifacts: undefined }]) {
    assert.equal(differs(out, [{ ...written[0], ...lost }]), true, Object.keys(lost)[0]);
  }
  // Each on its own change leaves the other two.
  for (const change of [{ when: {} }, { secrets: [] }, { artifacts: [] }]) {
    const kept = setStep(form, 0, change).source;
    for (const key of ["when", "secrets", "artifacts"]) {
      assert.equal(kept.includes(`${key}:`), !(key in change), `${key} after ${Object.keys(change)[0]}`);
    }
  }
});
