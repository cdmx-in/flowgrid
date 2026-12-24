// The AI assistant's page: what Test and Save send must be what the server's form takes.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { formOf } from "../src/ailogic.ts";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("the page sends exactly the fields of the server's form", () => {
  const form = read("../../src/server/ai.rs").match(/pub struct Form \{([^}]*)\}/)[1];
  const takes = [...form.matchAll(/^\s*(\w+):/gm)].map((m) => m[1]).sort();
  // As the server shows it, with what only the server says.
  const saved = { enabled: true, base_url: "https://llm.example.com/v1", allow_plain_http: false, key_set: true, model: "m", updated_at: 1 };
  assert.deepEqual(Object.keys(formOf(saved)).sort(), takes);
});

test("Test and Save send the form itself, with nothing added", () => {
  const page = read("../src/ai.tsx");
  assert.equal([...page.matchAll(/api(?:<\w+>)?\("\/ai\/(?:settings|test)", form\)/g)].length, 2);
  assert.ok(!/\.\.\.saved\b/.test(page), "the form is built by formOf");
});
