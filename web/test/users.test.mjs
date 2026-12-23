import assert from "node:assert/strict";
import { test } from "node:test";
import { addUserWhy, generatePassword, lengthMeter, nameProblem, PASSWORD_ALPHABET, passwordProblem, emailProblem, userChanges, whyNot } from "../src/userlogic.ts";

test("email: the server's rule, with a message for each way to break it", () => {
  for (const good of ["ada@example.com", "  Ada.Lovelace+ci@Mail.Example.co.uk  ", "a@b.co", `${"a".repeat(64)}@example.com`, `a@${"b".repeat(248)}.com`]) {
    assert.equal(emailProblem(good), "", JSON.stringify(good));
  }
  assert.match(emailProblem(""), /Enter an email/);
  assert.match(emailProblem("   "), /Enter an email/);
  assert.match(emailProblem(`a@${"b".repeat(249)}.com`), /254/);
  assert.match(emailProblem(`${"a".repeat(65)}@example.com`), /64/);
  for (const bad of ["ada", "@example.com", "ada@", "a@b@c.com"]) assert.match(emailProblem(bad), /like name@/, JSON.stringify(bad));
  for (const bad of ["é@example.com", "ada@exämple.com", "a\tb@example.com", "a\n@example.com", "😀@example.com"]) assert.match(emailProblem(bad), /plain/, JSON.stringify(bad));
  assert.match(emailProblem("a b@example.com"), /spaces/);
  assert.match(emailProblem("ada@localhost"), /needs a dot/);
  for (const bad of ["ada@.com", "ada@example.", "ada@a..b", "ada@exa mple.com", "ada@ex_ample.com", "ada@example.com/x"]) assert.match(emailProblem(bad), /letters, digits/, JSON.stringify(bad));
  // The server keeps addresses in lower case: another capital letter is not another address.
  assert.match(emailProblem("Ada@Example.com", ["bob@example.com", "ada@example.com"]), /taken/);
  assert.equal(emailProblem("ada@example.com", ["bob@example.com"]), "");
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

const user = (id, o = {}) => ({ id, email: `u${id}@example.com`, admin: false, disabled: false, access: [], ...o });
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

test("name: optional, at most 100 characters once trimmed, no control characters", () => {
  for (const good of ["", "   ", "Ada Lovelace", "  Ada  ", "a".repeat(100), "😀".repeat(100), "日本語"]) assert.equal(nameProblem(good), "", JSON.stringify(good));
  assert.match(nameProblem("a".repeat(101)), /100/);
  for (const bad of ["a\tb", "a\nb", "a\u0000b", "a\u007fb", "a\u0085b"]) assert.match(nameProblem(bad), /control/, JSON.stringify(bad));
});

test("an edit sends only what changed, and an empty name clears it", () => {
  const user = { name: "Ada", email: "ada@example.com" };
  assert.deepEqual(userChanges(user, "Ada", "ada@example.com"), {});
  assert.deepEqual(userChanges(user, "  Ada  ", " ADA@Example.com "), {});
  assert.deepEqual(userChanges(user, "Ada Lovelace", "ada@example.com"), { name: "Ada Lovelace" });
  assert.deepEqual(userChanges(user, "", "ada@example.com"), { name: "" });
  assert.deepEqual(userChanges(user, "Ada", "Countess@Example.com"), { email: "countess@example.com" });
  assert.deepEqual(userChanges({ name: "", email: "a@b.co" }, "Bea", "bea@b.co"), { name: "Bea", email: "bea@b.co" });
});

test("why Add user is disabled", () => {
  const ok = "correct horse battery";
  assert.equal(addUserWhy("", "ada@example.com", ok, []), "");
  assert.equal(addUserWhy("Ada", "ada@example.com", ok, []), "");
  assert.match(addUserWhy("", "", "", []), /email address and a password of 12/);
  assert.match(addUserWhy("", "", ok, []), /Enter an email address/);
  assert.equal(addUserWhy("", "ada@", ok, []), "Check the email address.");
  assert.equal(addUserWhy("", "ada@example.com", ok, ["ada@example.com"]), "Check the email address.");
  assert.match(addUserWhy("", "ada@example.com", "short", []), /password of 12/);
  assert.equal(addUserWhy("a".repeat(101), "ada@example.com", ok, []), "Check the name.");
});
