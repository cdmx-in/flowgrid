import assert from "node:assert/strict";
import { test } from "node:test";
import { generatePassword, lengthMeter, PASSWORD_ALPHABET, passwordProblem, usernameProblem, whyNot } from "../src/userlogic.ts";

test("username: the server's rule, with a message for each way to break it", () => {
  assert.equal(usernameProblem("ada.lovelace_2-x"), "");
  assert.equal(usernameProblem("a"), "");
  assert.equal(usernameProblem("a".repeat(64)), "");
  assert.match(usernameProblem(""), /Enter/);
  assert.match(usernameProblem("a".repeat(65)), /64/);
  assert.match(usernameProblem("Ada"), /lower case/);
  for (const bad of ["a b", "é", "a/b", "a@b", "日本", "a\n", "a;b", "😀"]) assert.match(usernameProblem(bad), /a-z/, JSON.stringify(bad));
  assert.match(usernameProblem("ada", ["bob", "ada"]), /taken/);
  assert.equal(usernameProblem("ada", ["bob"]), "");
});

test("password: only the length is a rule", () => {
  assert.match(passwordProblem(""), /12/);
  assert.match(passwordProblem("12345678901"), /12/);
  assert.equal(passwordProblem("123456789012"), "");
  assert.equal(passwordProblem("a".repeat(256)), "");
  assert.match(passwordProblem("a".repeat(257)), /256/);
  assert.equal(lengthMeter(""), 0);
  assert.equal(lengthMeter("a"), 1);
  assert.equal(lengthMeter("a".repeat(12)), 3);
  assert.equal(lengthMeter("a".repeat(20)), 4);
  assert.equal(lengthMeter("a".repeat(200)), 4);
});

test("generated password: length, alphabet, nothing ambiguous, never twice", () => {
  assert.equal(generatePassword().length, 20);
  assert.equal(generatePassword(32).length, 32);
  assert.equal(generatePassword(1).length, 1);
  const seen = new Set();
  const counts = {};
  for (let i = 0; i < 2000; i++) {
    const p = generatePassword();
    assert.equal(p.length, 20);
    assert.equal(passwordProblem(p), "");
    for (const ch of p) { assert.ok(PASSWORD_ALPHABET.includes(ch), ch); counts[ch] = (counts[ch] ?? 0) + 1; }
    assert.ok(!/[0O1lIio]/.test(p), p);
    seen.add(p);
  }
  assert.equal(seen.size, 2000);
  // Every character of the alphabet turns up: no bias that drops some.
  assert.equal(Object.keys(counts).length, PASSWORD_ALPHABET.length);
  assert.ok(!/[0O1lIio]/.test(PASSWORD_ALPHABET));
  // Values at the top of the range, where a plain modulo would be biased, are thrown away and drawn again.
  let calls = 0;
  const out = generatePassword(5, (a) => { calls++; a.fill(calls === 1 ? 0xffffffff : 7); });
  assert.equal(out, PASSWORD_ALPHABET[7].repeat(5));
  assert.equal(calls, 2);
});

const user = (id, o = {}) => ({ id, username: `u${id}`, admin: false, disabled: false, access: [], ...o });
test("who may not be disabled or demoted, and why", () => {
  const admin1 = user(1, { admin: true }), admin2 = user(2, { admin: true }), plain = user(3), off = user(4, { admin: true, disabled: true });
  const two = [admin1, admin2, plain], one = [admin1, plain, off];
  assert.match(whyNot("disable", admin1, admin1, two), /your own/);
  assert.equal(whyNot("disable", admin2, admin1, two), "");
  assert.equal(whyNot("disable", plain, admin1, two), "");
  assert.equal(whyNot("demote", admin2, admin1, two), "");
  // Alone, the only active administrator may be neither disabled nor demoted. A disabled admin does not count.
  assert.match(whyNot("demote", admin1, plain, one), /last administrator/);
  assert.match(whyNot("disable", admin1, plain, one), /last administrator/);
  assert.equal(whyNot("disable", off, admin1, one), "");
  assert.equal(whyNot("demote", plain, admin1, one), "");
});
