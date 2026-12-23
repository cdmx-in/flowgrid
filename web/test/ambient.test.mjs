import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { get, set, subscribe } from "../src/ambient.ts";

// A page of one: the storage, the media query and <html>, as ambient.ts reads them.
let store, reduced, root;
beforeEach(() => {
  store = new Map();
  reduced = false;
  root = { dataset: {} };
  globalThis.localStorage = {
    getItem: (k) => store.get(k) ?? null,
    setItem: (k, v) => void store.set(k, String(v)),
  };
  globalThis.matchMedia = (q) => ({ matches: reduced && q.includes("prefers-reduced-motion") });
  globalThis.document = { documentElement: root };
});

test("on by default", () => {
  assert.equal(get(), "on");
});

test("a stored choice wins", () => {
  store.set("millgate.ambient", "off");
  assert.equal(get(), "off");
  reduced = true;
  store.set("millgate.ambient", "on");
  assert.equal(get(), "on");
});

test("a stored value that is neither on nor off is ignored", () => {
  for (const bad of ["", "ON", "true", "0", "{}"]) {
    store.set("millgate.ambient", bad);
    assert.equal(get(), "on", bad);
  }
  reduced = true;
  assert.equal(get(), "off");
});

test("reduced motion turns it off until the user chooses", () => {
  reduced = true;
  assert.equal(get(), "off");
});

test("storage that refuses is the default, and set still applies the choice", () => {
  const refuse = () => { throw new Error("denied"); };
  globalThis.localStorage = { getItem: refuse, setItem: refuse };
  assert.equal(get(), "on");
  set("off");
  assert.equal(root.dataset.ambient, "off");
});

test("set stores the choice and writes it to <html>", () => {
  set("off");
  assert.equal(store.get("millgate.ambient"), "off");
  assert.equal(root.dataset.ambient, "off");
  assert.equal(get(), "off");
  set("on");
  assert.equal(root.dataset.ambient, "on");
  assert.equal(get(), "on");
});

test("subscribe hears every set until it is stopped", () => {
  const heard = [];
  const stop = subscribe((v) => heard.push(v));
  const other = [];
  const stopOther = subscribe((v) => other.push(v));
  set("off");
  set("on");
  stop();
  set("off");
  stopOther();
  set("on");
  assert.deepEqual(heard, ["off", "on"]);
  assert.deepEqual(other, ["off", "on", "off"]);
});
