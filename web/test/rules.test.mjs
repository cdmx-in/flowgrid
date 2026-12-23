// House rules for the user pages (home, account, help), checked on their source. The shared rules of the
// whole UI (dropdowns, dialogs, tokens) are standards.test.mjs.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (name) => readFileSync(new URL(`../src/${name}`, import.meta.url), "utf8");
const pages = ["home.tsx", "account.tsx", "help.tsx"];
const mine = [...pages, "userui.tsx", "appearance.ts", "format.ts", "prefs.ts", "roles.ts", "signin.ts"];

test("no raw dropdown, confirm, alert or inline style in the pages", () => {
  for (const name of pages) {
    const text = read(name);
    assert.ok(!/<select|<option/.test(text), `${name}: a raw <select>`);
    assert.ok(!/\bconfirm\(|window\.confirm|\balert\(|\bprompt\(/.test(text), `${name}: a browser dialog`);
  }
  for (const name of mine) {
    const text = read(name);
    assert.ok(!/\sstyle=/.test(text), `${name}: an inline style attribute`);
    assert.ok(!/dangerouslySetInnerHTML|innerHTML|\beval\(/.test(text), `${name}: markup from text`);
  }
});

test("the home page's clock takes its offset once per answer", () => {
  const text = read("home.tsx");
  assert.ok(/useMemo\(\(\) => clockFrom\(/.test(text), "the offset is not taken in a useMemo on the answer");
  assert.ok(!/data\.now - Math\.floor\(Date\.now/.test(text), "the offset is taken again at every render");
});

test("the profile names the account by its address, once", () => {
  const text = read("account.tsx");
  assert.ok(!text.includes("Not recorded"));
  assert.equal(text.match(/<dt>Email<\/dt>/g)?.length, 1);
  assert.ok(!/username/i.test(text));
});

test("what a missing page offers goes to the project list, which is not home", () => {
  for (const name of ["ui.tsx", "main.tsx"]) {
    assert.ok(!/<Link to="\/">Back to your projects/.test(read(name)), name);
  }
});
