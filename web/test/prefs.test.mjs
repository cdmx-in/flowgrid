import assert from "node:assert/strict";
import { test } from "node:test";
import { DEFAULTS, opposite, PREFS_KEY, readPrefs, readTheme, resolveTheme, THEME_KEY, writePrefs, writeTheme } from "../src/prefs.ts";

/** A store that behaves like localStorage: it keeps strings. */
function store(initial = {}) {
  const data = new Map(Object.entries(initial));
  return {
    getItem: (k) => (data.has(k) ? data.get(k) : null),
    setItem: (k, v) => void data.set(k, String(v)),
    removeItem: (k) => void data.delete(k),
    data,
  };
}

test("defaults when nothing is stored", () => {
  assert.deepEqual(readPrefs(store()), DEFAULTS);
  assert.equal(readTheme(store()), "system");
});

test("what is stored comes back", () => {
  const s = store();
  writePrefs(s, { rows: 50 });
  assert.deepEqual(readPrefs(s), { rows: 50 });
  assert.deepEqual(JSON.parse(s.data.get(PREFS_KEY)), { rows: 50 });
});

test("a stored value that is not ours is ignored, one at a time", () => {
  const bad = [
    "not json", "null", "42", "[]", '"utc"', "{}", "true",
    '{"rows":7}', '{"rows":"50"}', '{"rows":1e9}', '{"rows":null}', '{"__proto__":{"rows":50}}',
  ];
  for (const text of bad) {
    const got = readPrefs(store({ [PREFS_KEY]: text }));
    for (const key of Object.keys(DEFAULTS)) assert.ok(key in got, text);
    assert.ok([10, 25, 50, 100].includes(got.rows), text);
  }
  // A good value next to junk is kept.
  assert.deepEqual(readPrefs(store({ [PREFS_KEY]: '{"rows":50,"time":"mars"}' })), { rows: 50 });
});

test("a theme that is not light or dark is the system's", () => {
  for (const value of ["", "blue", "LIGHT", "system", "null", "{}"]) {
    assert.equal(readTheme(store({ [THEME_KEY]: value })), "system", value);
  }
  assert.equal(readTheme(store({ [THEME_KEY]: "dark" })), "dark");
  assert.equal(readTheme(store({ [THEME_KEY]: "light" })), "light");
});

test("choosing the system's theme removes the stored one", () => {
  const s = store({ [THEME_KEY]: "dark" });
  writeTheme(s, "system");
  assert.equal(s.getItem(THEME_KEY), null);
  writeTheme(s, "light");
  assert.equal(s.getItem(THEME_KEY), "light");
});

test("the theme shown, and what the quick toggle does", () => {
  assert.equal(resolveTheme("system", true), "light");
  assert.equal(resolveTheme("system", false), "dark");
  assert.equal(resolveTheme("dark", true), "dark");
  assert.equal(resolveTheme("light", false), "light");
  assert.equal(opposite("dark"), "light");
  assert.equal(opposite("light"), "dark");
  // The toggle and the preference page share one key, so they agree: after the toggle the
  // page reads back exactly what the toggle chose.
  const s = store();
  writeTheme(s, opposite(resolveTheme(readTheme(s), false)));
  assert.equal(readTheme(s), "light");
});

test("a store that throws does not break the page", () => {
  const broken = {
    getItem() { throw new Error("blocked"); },
    setItem() { throw new Error("blocked"); },
    removeItem() { throw new Error("blocked"); },
  };
  assert.deepEqual(readPrefs(broken), DEFAULTS);
  assert.equal(readTheme(broken), "system");
  writePrefs(broken, DEFAULTS);
  writeTheme(broken, "dark");
});
