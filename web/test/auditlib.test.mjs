import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import {
  EMPTY, ICON_NAMES, actorLabel, auditNav, browserOf, chainState, chips, diffWithWords, fold,
  humanBytes, humanDuration, iconOf, isNumbered, lineDiff, listDiff, logRoute, outcomeTone, pageCount,
  pageItems, parseFilters, partyName, partyTitle, resultCount, rowsOf, selfTarget, showing, spelled, toApiQuery, toSearch, toneOf, typedValue, without, words, wordDiff,
} from "../src/auditlib.ts";

const text = (spans) => spans.map((s) => s.text).join("");

test("names from the server keep their own capitals", () => {
  assert.deepEqual(["session", "sso", "api_token"].map(spelled), ["session", "SSO", "API token"]);
  assert.equal(words("api_token"), "API token");
});

test("values are shown by their type", () => {
  assert.deepEqual(typedValue("bool", "true"), { kind: "bool", text: "On" });
  assert.deepEqual(typedValue("bool", "false"), { kind: "bool", text: "Off" });
  assert.deepEqual(typedValue("role", "maintainer"), { kind: "role", text: "maintainer" });
  assert.equal(typedValue("duration", "600").text, "10 min");
  assert.equal(typedValue("duration", "192").text, "3 min 12 s");
  assert.equal(typedValue("duration", "soon").text, "soon");
  assert.equal(typedValue("bytes", String(2 * 1024 * 1024)).text, "2.0 MiB");
  assert.equal(typedValue("number", "1234567").text, "1,234,567");
  assert.deepEqual(typedValue("list", "a\nb"), { kind: "list", text: "a, b", items: ["a", "b"] });
  assert.deepEqual(typedValue("list", ""), { kind: "list", text: "(empty)", items: [] });
  assert.deepEqual(typedValue("secret", null), { kind: "none", text: "(none)" });
  assert.equal(typedValue("secret", "x").text, "•••• changed");
  assert.equal(typedValue("long_text", "a\nb").kind, "long");
  assert.equal(typedValue("text", "<b>x</b>").text, "<b>x</b>");
  assert.equal(typedValue("unheard-of", "v").text, "v");
  assert.equal(humanDuration(3900), "1 h 5 min");
  assert.equal(humanDuration(-4), "0 s");
  assert.equal(humanBytes(512), "512 B");
});

test("list changes: what was kept, added and removed", () => {
  assert.deepEqual(listDiff("a\nb", "b\nc"), { kept: ["b"], added: ["c"], removed: ["a"] });
  assert.deepEqual(listDiff(null, "x"), { kept: [], added: ["x"], removed: [] });
  assert.deepEqual(listDiff("x", null), { kept: [], added: [], removed: ["x"] });
  assert.deepEqual(listDiff("", ""), { kept: [], added: [], removed: [] });
});

test("line diff", () => {
  const d = lineDiff("a\nb\nc\n", "a\nB\nc\nd\n");
  assert.deepEqual(d.map((l) => l.kind + ":" + l.text), ["same:a", "del:b", "add:B", "same:c", "add:d"]);
  assert.deepEqual(d.map((l) => [l.a, l.b]), [[1, 1], [2, undefined], [undefined, 2], [3, 3], [undefined, 4]]);
  assert.deepEqual(lineDiff("", "x\ny"), [{ kind: "add", text: "x", b: 1 }, { kind: "add", text: "y", b: 2 }]);
  assert.deepEqual(lineDiff("x", ""), [{ kind: "del", text: "x", a: 1 }]);
  assert.deepEqual(lineDiff("same\n", "same\n").map((l) => l.kind), ["same"]);
  assert.deepEqual(lineDiff("", ""), []);
  // Rebuilding either side from the diff gives it back.
  const before = Array.from({ length: 40 }, (_, i) => `line ${i}`).join("\n");
  const after = before.replace("line 7", "seven").replace("line 30\n", "").concat("\nmore");
  const dd = lineDiff(before, after);
  assert.equal(dd.filter((l) => l.kind !== "add").map((l) => l.text).join("\n"), before);
  assert.equal(dd.filter((l) => l.kind !== "del").map((l) => l.text).join("\n"), after);
  // A text too big to compare is shown whole as removed and added, never a wrong diff.
  const big = Array.from({ length: 2500 }, (_, i) => `a${i}`).join("\n");
  const other = Array.from({ length: 2500 }, (_, i) => `b${i}`).join("\n");
  const huge = lineDiff(big, other);
  assert.equal(huge.filter((l) => l.kind === "del").length, 2500);
  assert.equal(huge.filter((l) => l.kind === "add").length, 2500);
});

test("word diff", () => {
  const w = wordDiff("run: make test", "run: make check");
  assert.equal(text(w.old), "run: make test");
  assert.equal(text(w.new), "run: make check");
  assert.deepEqual(w.old.filter((s) => s.changed).map((s) => s.text), ["test"]);
  assert.deepEqual(w.new.filter((s) => s.changed).map((s) => s.text), ["check"]);
  assert.deepEqual(wordDiff("same", "same").old, [{ text: "same", changed: false }]);
  const u = wordDiff("héllo wörld 🚀", "héllo wörld ✨");
  assert.deepEqual(u.new.filter((s) => s.changed).map((s) => s.text), ["✨"]);
  // Lines changed one for one carry their words; a lone added line does not.
  const lines = diffWithWords("a\nrun: x\nb", "a\nrun: y\nb\nnew");
  assert.ok(lines.find((l) => l.kind === "del").words);
  assert.ok(lines.find((l) => l.text === "run: y").words);
  assert.equal(lines.find((l) => l.text === "new").words, undefined);
});

test("long unchanged runs are folded and short ones are not", () => {
  const before = Array.from({ length: 40 }, (_, i) => `l${i}`).join("\n");
  const after = before.replace("l20", "L20");
  const segs = fold(lineDiff(before, after), 3);
  assert.deepEqual(segs.map((s) => [s.fold, s.lines.length]), [[true, 17], [false, 8], [true, 16]]);
  assert.equal(segs.flatMap((s) => s.lines).length, 41);
  const small = fold(lineDiff("a\nb\nc\nd\ne\nf\ng\nh", "a\nb\nc\nX\ne\nf\ng\nh"), 3);
  assert.deepEqual(small.map((s) => s.fold), [false]);
  assert.deepEqual(fold([]), []);
});

test("filters to the address and back, whatever the address says", () => {
  const f = parseFilters("?q=disabled&category=users&outcome=denied&actor=user:3&project=12&via=session&range=24h&size=50&page=3&sort=asc");
  assert.deepEqual(f, { ...EMPTY, q: "disabled", category: "users", outcome: "denied", actor: "user:3", project: "12", via: "session", range: "24h", size: 50, page: 3, sort: "asc" });
  assert.equal(toSearch(f), "?q=disabled&category=users&outcome=denied&actor=user%3A3&project=12&via=session&range=24h&sort=asc&size=50&page=3");
  assert.deepEqual(parseFilters(toSearch(f)), f);
  assert.equal(toSearch(EMPTY), "");
  assert.deepEqual(parseFilters(""), EMPTY);
  const custom = parseFilters("?range=custom&from=1766424000&to=1766427600");
  assert.deepEqual([custom.range, custom.from, custom.to], ["custom", 1766424000, 1766427600]);
  assert.deepEqual(parseFilters(toSearch(custom)), custom);
  const cursor = parseFilters("?cursor=1766424000.77&dir=prev&page=9");
  assert.deepEqual([cursor.cursor, cursor.dir, cursor.page], ["1766424000.77", "prev", 1]);
  assert.deepEqual(parseFilters(toSearch(cursor)), cursor);
});

test("garbage in the address is dropped, never believed", () => {
  const garbage = [
    "?category=nonsense&outcome=maybe&via=carrier-pigeon&error_kind=sad",
    "?actor=user:abc&actor=admin&target=project&target=:3&project=0&project=-3&project=1e9&project=12abc",
    "?range=forever&range=&from=abc&to=-1&size=7&size=1000&page=-4&page=abc&sort=sideways&dir=up&cursor=abc",
    "?action=../../etc/passwd&action=UPPER&q=" + "x".repeat(5000),
    "?range=custom&from=200&to=100", "?range=custom&from=1", "?range=custom&from=0&to=99999999999",
    "?%E0%A4%A", "?=&&&==&a", "?q=%00%01%02 tab\there", "?page=99999999999999999999",
  ];
  for (const g of garbage) {
    const f = parseFilters(g);
    assert.ok(f.q.length <= 200, g);
    assert.equal(f.q.includes("\u0000"), false, g);
    // Whatever it made, it makes again from its own address.
    assert.deepEqual(parseFilters(toSearch(f)), f, g);
  }
  const f = parseFilters(garbage[0]);
  assert.deepEqual([f.category, f.outcome, f.via, f.error_kind], ["", "", "", ""]);
  const g = parseFilters(garbage[1]);
  assert.deepEqual([g.actor, g.target, g.project], ["", "", ""]);
  assert.equal(parseFilters("?actor=system").actor, "system");
  const h = parseFilters(garbage[2]);
  assert.deepEqual([h.range, h.size, h.page, h.sort, h.cursor, h.dir], ["", 25, 1, "desc", "", "next"]);
  assert.equal(parseFilters(garbage[3]).action, "");
  for (const bad of garbage.slice(4, 7)) assert.equal(parseFilters(bad).range, "", bad);
  assert.equal(parseFilters("?q=%00%01%02 tab\there").q, "tab here");
  assert.equal(parseFilters("?page=99999999999999999999").page, 1);
  assert.equal(parseFilters("?size=10&page=5000").page, 1000);
  assert.equal(parseFilters("?size=100&page=5000").page, 100);
});

test("the question for the server", () => {
  const f = parseFilters("?q=raj&category=users&actor=user:3&range=custom&from=100&to=200&sort=asc&size=10&page=2");
  const q = new URLSearchParams(toApiQuery(f, { from: 100, to: 200 }));
  assert.deepEqual(Object.fromEntries(q), { limit: "10", q: "raj", category: "users", actor: "user:3", from: "100", to: "200", sort: "asc", page: "2" });
  const c = new URLSearchParams(toApiQuery(parseFilters("?cursor=5.6&dir=prev"), {}, { newer_than: "9" }));
  assert.deepEqual(Object.fromEntries(c), { limit: "25", cursor: "5.6", direction: "prev", newer_than: "9" });
  assert.equal(toApiQuery(EMPTY, {}), "limit=25");
});

test("chips and removing a filter", () => {
  const f = parseFilters("?q=raj&category=users&range=custom&from=100&to=200&page=4");
  const say = (k, v) => (k === "category" ? "Users" : v);
  assert.deepEqual(chips(f, say).map((c) => c.label), ["Search: raj", "Category: Users", "Time: custom"]);
  const w = without(f, "range");
  assert.deepEqual([w.range, w.from, w.to, w.page], ["", undefined, undefined, 1]);
  assert.equal(without(f, "q").q, "");
  assert.deepEqual(chips(EMPTY), []);
});

test("pagination arithmetic", () => {
  assert.equal(pageCount(1284, 25), 52);
  assert.equal(pageCount(0, 25), 1);
  assert.equal(pageCount(25, 25), 1);
  assert.equal(pageCount(26, 25), 2);
  assert.deepEqual(rowsOf(2, 25, 1284), { first: 26, last: 50 });
  assert.deepEqual(rowsOf(52, 25, 1284), { first: 1276, last: 1284 });
  assert.deepEqual(rowsOf(1, 25, 0), { first: 0, last: 0 });
  assert.deepEqual(rowsOf(9, 25, 30), { first: 30, last: 30 });
  assert.equal(showing(2, 25, 1284, false, 25), "Showing 26 to 50 of 1,284");
  assert.equal(showing(1, 25, 10000, true, 25), "Showing 1 to 25 of 10,000+");
  assert.equal(showing(1, 25, 0, false, 0), "No entries");
  assert.equal(showing(1, 25, null, false, 25), "Showing 25 entries");
  assert.equal(showing(1, 25, null, false, 1), "Showing 1 entry");
  assert.equal(resultCount(1284, false), "1,284 results");
  assert.equal(resultCount(1, false), "1 result");
  assert.equal(resultCount(10000, true), "10,000+ results");
  assert.equal(resultCount(null, false), "");
  assert.equal(isNumbered(1284, false), true);
  assert.equal(isNumbered(10000, false), true);
  assert.equal(isNumbered(10000, true), false);
  assert.equal(isNumbered(null, false), false);
  assert.deepEqual(pageItems(1, 3), [1, 2, 3]);
  assert.deepEqual(pageItems(1, 52), [1, 2, "gap", 51, 52]);
  assert.deepEqual(pageItems(26, 52), [1, 2, "gap", 25, 26, 27, "gap", 51, 52]);
  assert.deepEqual(pageItems(52, 52), [1, 2, "gap", 51, 52]);
  assert.deepEqual(pageItems(3, 8), [1, 2, 3, 4, "gap", 7, 8]);
});

test("who is shown as what", () => {
  assert.equal(actorLabel({ kind: "user", id: 1, name: "priya" }, 1), "You");
  assert.equal(actorLabel({ kind: "user", id: 2, name: "raj" }, 1), "raj");
  assert.equal(actorLabel({ kind: "user", id: null, name: "" }, 1), "A user");
  assert.equal(actorLabel({ kind: "system", id: null, name: "" }, 1), "System");
  assert.equal(actorLabel({ kind: "anonymous", id: null, name: "" }, 1), "Someone");
  assert.equal(actorLabel({ kind: "runner", id: 1, name: "build-01" }, 1), "Runner build-01");
  assert.equal(actorLabel({ kind: "runner", id: 1, name: "build-01" }, null), "Runner build-01");
  // An account's own name stands for the address the log recorded; "You" stays "You".
  const priya = { kind: "user", id: 2, name: "priya@example.com", display: "Priya Rao" };
  assert.equal(actorLabel(priya, 1), "Priya Rao");
  assert.equal(actorLabel(priya, 2), "You");
  assert.equal(partyName(priya), "Priya Rao");
  assert.equal(partyTitle(priya), "Priya Rao (priya@example.com)");
  assert.equal(partyName({ name: "raj@example.com", display: null }), "raj@example.com");
  assert.equal(partyTitle({ name: "raj@example.com", display: null }), "raj@example.com");
  assert.equal(browserOf("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/159.0.0.0 Safari/537.36"), "Chrome 159 on Linux");
  assert.equal(browserOf("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15"), "Safari 17 on macOS");
  assert.equal(browserOf("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/120.0.0.0 Safari/537.36 Edg/120.0.0.0"), "Edge 120 on Windows");
  assert.equal(browserOf("Mozilla/5.0 (X11; Linux x86_64; rv:121.0) Gecko/20100101 Firefox/121.0"), "Firefox 121 on Linux");
  assert.equal(browserOf("curl/8.5.0"), "curl 8");
  assert.equal(browserOf(""), "");
  assert.equal(browserOf(undefined), "");
});

test("tones and icons: what is not known is neutral and a circle", () => {
  for (const t of ["success", "info", "warning", "danger", "neutral"]) assert.equal(toneOf(t), t);
  assert.equal(toneOf("purple"), "neutral");
  assert.equal(toneOf(""), "neutral");
  assert.equal(outcomeTone("success"), "success");
  assert.equal(outcomeTone("denied"), "warning");
  assert.equal(outcomeTone("failed"), "danger");
  assert.equal(outcomeTone("???"), "neutral");
  for (const i of ICON_NAMES) assert.equal(iconOf(i), i);
  assert.equal(iconOf("rocket-ship"), "circle");
  assert.equal(new Set(ICON_NAMES).size, ICON_NAMES.length);
  // The icons the pages draw are drawn, and the server's list is ours.
  const drawn = readFileSync(new URL("../src/icons.tsx", import.meta.url), "utf8");
  for (const i of ICON_NAMES) assert.ok(drawn.includes(`"${i}"`), `${i} is not drawn`);
  const rust = readFileSync(new URL("../../src/server/audit/types.rs", import.meta.url), "utf8");
  const block = rust.slice(rust.indexOf("Icon {"), rust.indexOf("text_enum! {\n    ActorKind"));
  for (const [, name] of block.matchAll(/= "([a-z_]+)"/g)) assert.ok(ICON_NAMES.includes(name), `the server has ${name}`);
});

test("the menu and the routes: only an admin has the audit log", () => {
  assert.deepEqual(auditNav(true).map((n) => [n.label, n.to]), [["Activity", "/mgmt/activity"], ["Audit log", "/mgmt/audit"]]);
  assert.deepEqual(auditNav(false), []);
  assert.deepEqual(logRoute("/mgmt/audit", true), { page: "audit", id: undefined });
  assert.deepEqual(logRoute("/mgmt/audit/42", true), { page: "audit", id: 42 });
  assert.deepEqual(logRoute("/mgmt/activity/7", true), { page: "activity", id: 7 });
  assert.deepEqual(logRoute("/mgmt/audit", false), { page: "none" });
  assert.deepEqual(logRoute("/mgmt/audit/42", false), { page: "none" });
  assert.deepEqual(logRoute("/mgmt/activity", false), { page: "none" });
  assert.deepEqual(logRoute("/settings/audit", true), { page: "redirect", to: "/mgmt/audit" });
  assert.deepEqual(logRoute("/settings/audit", false), { page: "none" });
  assert.deepEqual(logRoute("/projects/5/activity", false), { page: "project-activity", project: "5", id: undefined });
  assert.deepEqual(logRoute("/projects/5/activity/9", true), { page: "project-activity", project: "5", id: 9 });
  for (const other of ["/", "/projects/5", "/mgmt", "/mgmt/audit/x", "/mgmt/audit/1/2", "/mgmt/auditx", "/projects/x/activity", "/runners"]) assert.equal(logRoute(other, true), null, other);
});

test("what the dialog says of an entry's integrity", () => {
  const ok = { status: "ok", verified_id: 10, broken_id: null };
  assert.equal(chainState({ id: 5 }, ok).state, "verified");
  assert.equal(chainState({ id: 11 }, ok).state, "unverified");
  assert.equal(chainState({ id: 5 }, null).state, "unverified");
  const broken = { status: "broken", verified_id: 3, broken_id: 4 };
  assert.equal(chainState({ id: 3 }, broken).state, "verified");
  assert.equal(chainState({ id: 4 }, broken).state, "broken");
  assert.equal(chainState({ id: 9 }, broken).state, "broken");
});

test("no page builds markup from text, runs text, or styles an element by attribute", () => {
  const dir = new URL("../src/", import.meta.url);
  for (const file of readdirSync(dir)) {
    if (!/\.(tsx?|css)$/.test(file)) continue;
    const src = readFileSync(new URL(file, dir), "utf8");
    assert.doesNotMatch(src, /dangerouslySetInnerHTML|\.innerHTML|\.outerHTML|insertAdjacentHTML|document\.write|\beval\s*\(|new Function\s*\(/, file);
  }
  // The dropdowns of this feature are one component, and no page of ours draws a browser's own.
  const ours = ["logtable.tsx", "logfilters.tsx", "logbits.tsx", "entrydialog.tsx", "auditlog.tsx", "activity.tsx", "icons.tsx"];
  for (const file of ours) {
    assert.doesNotMatch(readFileSync(new URL(file, dir), "utf8"), /<select\b|<option\b|<optgroup\b|<datalist\b|window\.confirm|\bconfirm\(|\balert\(|\bprompt\(/, file);
  }
  assert.doesNotMatch(readFileSync(new URL("auditselect.tsx", dir), "utf8"), /<select\b|<option\b|<datalist\b/);
  assert.doesNotMatch(readFileSync(new URL("auditlog.css", dir), "utf8"), /text-transform:\s*(uppercase|capitalize)|letter-spacing:\s*0?\.\d+(em|rem)/);
  // Our own files have no style attribute either.
  for (const file of ["logtable.tsx", "entrydialog.tsx", "auditlog.tsx", "activity.tsx", "icons.tsx", "auditselect.tsx", "logfilters.tsx"]) {
    assert.doesNotMatch(readFileSync(new URL(file, dir), "utf8"), /\bstyle\s*=\s*\{|\bstyle\s*=\s*"/, file);
  }
});

test("a stored diff is read back with its line numbers, its gaps and its words", async () => {
  const { parseStoredDiff } = await import("../src/auditlib.ts");
  const stored = "@@ -7,7 +7,7 @@\n line 7\n line 8\n line 9\n-line 10\n+line ten\n line 11\n line 12\n line 13\n"
    + "@@ -15,6 +15,6 @@\n line 15\n line 16\n line 17\n-line 18\n+line 18, edited\n line 19\n line 20\n";
  const { rows, added, removed } = parseStoredDiff(stored);
  assert.deepEqual([added, removed], [2, 2]);
  // Six lines come before the first hunk and one between the hunks: not kept.
  assert.deepEqual(rows[0], { kind: "gap", skipped: 6 });
  assert.deepEqual(rows[1], { kind: "same", text: "line 7", a: 7, b: 7 });
  const del = rows.find((r) => r.kind === "del" && r.text === "line 10");
  const add = rows.find((r) => r.kind === "add" && r.text === "line ten");
  assert.deepEqual([del.a, del.b, add.a, add.b], [10, undefined, undefined, 10]);
  assert.ok(del.words.some((w) => w.changed) && add.words.some((w) => w.changed));
  assert.deepEqual(rows.filter((r) => r.kind === "gap"), [{ kind: "gap", skipped: 6 }, { kind: "gap", skipped: 1 }]);
  // The second hunk counts on from its own header, not from the first.
  assert.equal(rows.find((r) => r.kind === "same" && r.text === "line 19").a, 19);
  assert.equal(rows.find((r) => r.kind === "same" && r.text === "line 19").b, 19);
});

test("a stored diff that is cut, empty or not a diff does no harm", async () => {
  const { parseStoredDiff } = await import("../src/auditlib.ts");
  assert.deepEqual(parseStoredDiff(""), { rows: [], added: 0, removed: 0 });
  // Text with no header is not read as lines of a diff.
  assert.deepEqual(parseStoredDiff("+not a diff\n-nor this\n").rows, []);
  const cut = parseStoredDiff("@@ -1,0 +1,3 @@\n+a\n+b\n+c, cut mid-wo");
  assert.equal(cut.added, 3);
  assert.equal(cut.rows[3].text, "c, cut mid-wo");
  // A line made of markup is only text.
  assert.equal(parseStoredDiff("@@ -1,0 +1,1 @@\n+<script>alert(1)</script>\n").rows[1].text, "<script>alert(1)</script>");
});

test("a target that is the actor's own account", () => {
  const actor = { kind: "user", id: 3 };
  const target = { kind: "user", id: 3, exists: true };
  assert.equal(selfTarget({ actor, target }), true);
  for (const other of [null, { ...target, id: 4 }, { ...target, kind: "runner" }, { ...target, exists: false }]) assert.ok(!selfTarget({ actor, target: other }), JSON.stringify(other));
  assert.ok(!selfTarget({ actor: { kind: "system", id: null }, target }));
});
