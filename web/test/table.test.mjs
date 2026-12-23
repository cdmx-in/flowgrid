import assert from "node:assert/strict";
import { test } from "node:test";
import {
  activeFilterCount, applyView, chosen, countSelected, csvCell, decodeView, emptyView, encodeView, isSelected, joinValues, matchesFilter,
  highlightPlan, noSelection, pageState, paginate, sanitizePrefs, selectAllMatching, sortRows, splitValues, toCsv, toggleRow, togglePage, toggleSort,
} from "../src/tablelogic.ts";

const rows = [
  { id: "1", name: "Ada", role: "admin", on: true, tags: ["a", "b"], n: 3, at: 1_700_000_000 },
  { id: "2", name: "bob", role: "member", on: false, tags: ["b"], n: 10, at: 1_700_100_000 },
  { id: "3", name: "Cy", role: "member", on: true, tags: [], n: 2, at: 1_800_000_000 },
  { id: "4", name: "dee", role: "member", on: true, tags: ["c"], n: null, at: null },
  { id: "5", name: "Eve", role: "admin", on: false, tags: ["a"], n: 10, at: 1_700_200_000 },
];
const columns = [
  { id: "name", header: "Name", accessor: (r) => r.name, sortable: true, searchable: true },
  { id: "role", header: "Role", accessor: (r) => r.role, sortable: true, filter: { type: "select", label: "Role", options: [{ value: "admin", label: "Admin" }, { value: "member", label: "Member" }] } },
  { id: "on", header: "On", accessor: (r) => r.on, sortable: true, filter: { type: "boolean", label: "On" } },
  { id: "tags", header: "Tags", accessor: (r) => r.tags, searchable: true, filter: { type: "multi", label: "Tag", options: ["a", "b", "c"].map((v) => ({ value: v, label: v })) } },
  { id: "n", header: "N", accessor: (r) => r.n, sortable: true },
  { id: "at", header: "At", accessor: (r) => r.at, sortable: true, filter: { type: "date", label: "Date" } },
  { id: "free", header: "Free", accessor: (r) => r.name, filter: { type: "text", label: "Free" } },
];
const ids = (list) => list.map((r) => r.id).join("");
const view = (o = {}) => ({ ...emptyView(25), ...o });

test("search: words, case, arrays", () => {
  assert.equal(ids(applyView(rows, columns, view({ q: "ADA" }))), "1");
  assert.equal(ids(applyView(rows, columns, view({ q: "e" }))), "45");
  assert.equal(ids(applyView(rows, columns, view({ q: "  b  a " }))), "1");
  assert.equal(ids(applyView(rows, columns, view({ q: "" }))), "12345");
  assert.equal(ids(applyView(rows, columns, view({ q: "zzz" }))), "");
});

test("filters: each type, and combined", () => {
  const f = (filters) => ids(applyView(rows, columns, view({ filters })));
  assert.equal(f({ role: "admin" }), "15");
  assert.equal(f({ on: "true" }), "134");
  assert.equal(f({ on: "false" }), "25");
  assert.equal(f({ on: "maybe" }), "");
  assert.equal(f({ tags: joinValues(["a"]) }), "15");
  assert.equal(f({ tags: joinValues(["a", "c"]) }), "145");
  assert.equal(f({ free: "d" }), "14");
  assert.equal(f({ role: "admin", on: "false" }), "5");
  assert.equal(f({ role: "admin", on: "false", tags: "c" }), "");
  assert.equal(f({ at: "2023-11-14..2023-11-15" }), "1");
  assert.equal(f({ at: "..2023-11-15" }), "1");
  assert.equal(f({ at: "2023-11-16.." }), "235");
  assert.equal(f({ at: "2030-01-01.." }), "");
  assert.equal(activeFilterCount(view({ q: "x", filters: { role: "admin", on: "" } })), 2);
  assert.equal(matchesFilter(rows[0], columns[1], ""), true);
});

test("sort: stable, multi-key, empty last, numeric", () => {
  const s = (sorts) => ids(sortRows(rows, columns, sorts));
  assert.equal(s([{ id: "name", dir: "asc" }]), "12345");
  assert.equal(s([{ id: "name", dir: "desc" }]), "54321");
  assert.equal(s([{ id: "n", dir: "asc" }]), "31254");
  assert.equal(s([{ id: "n", dir: "desc" }]), "25134");
  assert.equal(s([{ id: "role", dir: "asc" }, { id: "n", dir: "desc" }]), "51234");
  assert.equal(s([]), "12345");
  assert.equal(s([{ id: "nope", dir: "asc" }]), "12345");
  // Stable: rows tied on every key keep their order.
  assert.equal(s([{ id: "role", dir: "desc" }]), "2341" + "5" === "23415" ? "23415" : "");
  const big = Array.from({ length: 500 }, (_, i) => ({ id: String(i), role: i % 3 ? "a" : "b" }));
  const out = sortRows(big, [{ id: "role", accessor: (r) => r.role }], [{ id: "role", dir: "asc" }]);
  for (let i = 1; i < out.length; i++) if (out[i - 1].role === out[i].role) assert.ok(Number(out[i - 1].id) < Number(out[i].id));
  assert.deepEqual(rows.map((r) => r.id), ["1", "2", "3", "4", "5"]);
});

test("sort clicks: asc, desc, off; shift adds a key, up to three", () => {
  let s = toggleSort([], "a", false);
  assert.deepEqual(s, [{ id: "a", dir: "asc" }]);
  s = toggleSort(s, "a", false); assert.deepEqual(s, [{ id: "a", dir: "desc" }]);
  s = toggleSort(s, "a", false); assert.deepEqual(s, []);
  s = toggleSort([{ id: "a", dir: "desc" }], "b", false); assert.deepEqual(s, [{ id: "b", dir: "asc" }]);
  s = toggleSort([{ id: "a", dir: "asc" }], "b", true); assert.deepEqual(s, [{ id: "a", dir: "asc" }, { id: "b", dir: "asc" }]);
  s = toggleSort(s, "a", true); assert.deepEqual(s, [{ id: "a", dir: "desc" }, { id: "b", dir: "asc" }]);
  s = toggleSort(s, "a", true); assert.deepEqual(s, [{ id: "b", dir: "asc" }]);
  s = toggleSort([{ id: "a", dir: "asc" }, { id: "b", dir: "asc" }, { id: "c", dir: "asc" }], "d", true);
  assert.equal(s.length, 3);
});

test("pages: edges", () => {
  assert.deepEqual(paginate(83, 1, 25), { page: 1, pages: 4, size: 25, offset: 0, from: 1, to: 25, total: 83 });
  assert.deepEqual(paginate(83, 4, 25), { page: 4, pages: 4, size: 25, offset: 75, from: 76, to: 83, total: 83 });
  assert.equal(paginate(83, 99, 25).page, 4);
  assert.equal(paginate(83, 0, 25).page, 1);
  assert.equal(paginate(83, -3, 25).page, 1);
  assert.equal(paginate(83, NaN, 25).page, 1);
  assert.equal(paginate(83, 2.9, 25).page, 2);
  assert.deepEqual(paginate(0, 1, 25), { page: 1, pages: 1, size: 25, offset: 0, from: 0, to: 0, total: 0 });
  assert.equal(paginate(25, 1, 25).pages, 1);
  assert.equal(paginate(26, 2, 25).from, 26);
});

test("selection: pages, all matching, and one row out of all", () => {
  const all = ["1", "2", "3", "4", "5", "6"], page1 = ["1", "2", "3"], page2 = ["4", "5", "6"];
  let s = togglePage(noSelection, page1, true);
  assert.equal(pageState(s, page1), "all"); assert.equal(pageState(s, page2), "none");
  s = toggleRow(s, "4", all);
  assert.equal(pageState(s, page2), "some"); assert.equal(countSelected(s, 6), 4);
  s = togglePage(s, page1, false);
  assert.deepEqual(s.ids, ["4"]);
  s = selectAllMatching();
  assert.equal(countSelected(s, 6), 6); assert.equal(isSelected(s, "6"), true);
  s = toggleRow(s, "2", all);
  assert.deepEqual(s, { ids: ["1", "3", "4", "5", "6"], all: false });
  assert.deepEqual(chosen(selectAllMatching(), all), all);
  // Ids that no longer match are not acted on.
  assert.deepEqual(chosen({ ids: ["1", "9"], all: false }, all), ["1"]);
  assert.deepEqual(togglePage(selectAllMatching(), page1, false), noSelection);
});

test("csv: quoting, and spreadsheet formulas", () => {
  assert.equal(csvCell("plain"), "plain");
  assert.equal(csvCell('a,"b"'), '"a,""b"""');
  assert.equal(csvCell("line\nbreak"), '"line\nbreak"');
  assert.equal(csvCell(" padded "), '" padded "');
  assert.equal(csvCell(null), "");
  assert.equal(csvCell(["a", "b"]), '"a; b"');
  assert.equal(csvCell("a;b"), '"a;b"');
  assert.equal(csvCell(-5), "-5");
  assert.equal(csvCell(true), "true");
  for (const bad of ["=1+1", "+1", "-1", "@SUM(A1)", "\tx", "\rx", "=HYPERLINK(\"http://evil\")"]) {
    const out = csvCell(bad);
    assert.ok(out.startsWith("'") || out.startsWith("\"'"), `${JSON.stringify(bad)} -> ${out}`);
  }
  const csv = toCsv([columns[0], columns[3]], [{ name: "=cmd", tags: ["x", "y,z"] }]);
  assert.equal(csv, "\ufeffName,Tags\r\n'=cmd,\"x; y,z\"\r\n");
  // One column on screen may be two in the file: the name and the address of a person, each still safe.
  const person = { id: "user", header: "User", accessor: (r) => r.name || r.email, csvColumns: [{ header: "Name", value: (r) => r.name }, { header: "Email", value: (r) => r.email }] };
  assert.equal(toCsv([person, columns[1]], [{ name: "=Ada", email: "ada@example.com", role: "admin" }, { name: "", email: "bob@example.com", role: "member" }]),
    "\ufeffName,Email,Role\r\n'=Ada,ada@example.com,admin\r\n,bob@example.com,member\r\n");
});

test("url: round trip, defaults left out, garbage ignored", () => {
  const defaults = emptyView(25);
  const v = { q: "ada", filters: { role: "admin", tags: joinValues(["a", "c,d"]) }, sorts: [{ id: "name", dir: "desc" }, { id: "n", dir: "asc" }], page: 3, size: 50 };
  const q = Object.fromEntries(Object.entries(encodeView(v, columns, defaults)).filter(([, x]) => x !== undefined));
  assert.deepEqual(q, { q: "ada", sort: "-name,n", page: "3", size: "50", "f.role": "admin", "f.tags": "a,c%2Cd" });
  assert.deepEqual(encodeView(defaults, columns, defaults), { q: undefined, sort: undefined, page: undefined, size: undefined, "f.role": undefined, "f.on": undefined, "f.tags": undefined, "f.at": undefined, "f.free": undefined });
  const back = decodeView({ q: "ada", sort: "-name,n", page: "3", size: "50", "f.role": "admin", "f.tags": "a" }, columns, defaults);
  assert.deepEqual(back, { q: "ada", filters: { role: "admin", tags: "a" }, sorts: [{ id: "name", dir: "desc" }, { id: "n", dir: "asc" }], page: 3, size: 50 });
  const junk = decodeView({ q: "x".repeat(5000), sort: "-nope,name,name,tags,-n,at,role", page: "-4", size: "7", "f.role": "root", "f.on": "maybe", "f.at": "yesterday", "f.nope": "x", "f.tags": "zzz", "f.free": "ok" }, columns, defaults);
  assert.equal(junk.q.length, 200); assert.equal(junk.page, 1); assert.equal(junk.size, 25);
  assert.deepEqual(junk.sorts, [{ id: "name", dir: "asc" }, { id: "n", dir: "desc" }, { id: "at", dir: "asc" }]);
  assert.deepEqual(junk.filters, { free: "ok" });
  assert.equal(decodeView({ page: "1e9" }, columns, defaults).page, 1);
  assert.equal(decodeView({ page: "abc" }, columns, defaults).page, 1);
  assert.deepEqual(splitValues(joinValues(["a,b", "c%d", "é"])), ["a,b", "c%d", "é"]);
  assert.deepEqual(decodeView({}, columns, defaults), defaults);
});

test("stored preferences are validated", () => {
  const defaults = { hidden: ["at"], density: "comfortable", size: 25, sorts: [] };
  assert.deepEqual(sanitizePrefs(null, columns, defaults), defaults);
  assert.deepEqual(sanitizePrefs("not json", columns, defaults), defaults);
  assert.deepEqual(sanitizePrefs(42, columns, defaults), defaults);
  const ok = sanitizePrefs(JSON.stringify({ hidden: ["n", "gone", 3], density: "compact", size: 50, sorts: [{ id: "name", dir: "desc" }, { id: "tags", dir: "asc" }, { id: "n", dir: "sideways" }, "x"] }), columns, defaults);
  assert.deepEqual(ok, { hidden: ["n"], density: "compact", size: 50, sorts: [{ id: "name", dir: "desc" }] });
  const bad = sanitizePrefs({ hidden: "all", density: "huge", size: 7, sorts: "name" }, columns, defaults);
  assert.deepEqual(bad, defaults);
});

test("a new row is shown once: its page is opened, it is scrolled to, and nothing pulls the table back", () => {
  const ids = Array.from({ length: 60 }, (_, i) => String(i + 1));
  // The new row is the 53rd: on page 3 of 25. First pass: go there.
  assert.deepEqual(highlightPlan(ids, "53", 25, 1, ""), { action: "page", page: 3 });
  // On the page: scroll to it, and the owner is told.
  assert.deepEqual(highlightPlan(ids, "53", 25, 3, ""), { action: "scroll" });
  // Then a poll, or the person going to page 1 again, does nothing.
  for (const page of [1, 2, 3]) assert.deepEqual(highlightPlan(ids, "53", 25, page, "53"), { action: "none" });
  // A poll that brings new rows in front does not matter either once it was handled.
  assert.deepEqual(highlightPlan(["x", ...ids], "53", 25, 2, "53"), { action: "none" });
  assert.deepEqual(highlightPlan(ids, "999", 25, 1, ""), { action: "none" });
  assert.deepEqual(highlightPlan(ids, undefined, 25, 1, ""), { action: "none" });
  // A different row is a new highlight.
  assert.deepEqual(highlightPlan(ids, "2", 25, 3, "53"), { action: "page", page: 1 });
});
