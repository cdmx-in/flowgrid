import assert from "node:assert/strict";
import { test } from "node:test";
import {
  ACTIVE, CHIPS, ENDED, ICONS, NO_FILTERS, apiQuery, began, chipCount, chipOf, dayKey, dayLabel,
  feedStates, groupByDay, isFiltered, unseen, parseFilters, patch,
  rangeFrom, shortSha, stateView, summary, ticks, timing, toSearch, trigger, visibleChips,
} from "../src/jobs-logic.ts";

const job = (over = {}) => ({
  id: 1, number: 1, project_id: 1, project: "p", state: "success", kind: "branch", ref_name: "main",
  branch: "main", sha: "0123456789abcdef", message: "m", author: "a", runner_id: null, runner: null,
  created_at: 1_000_000, started_at: null, finished_at: null, error: "", waiting: null,
  cancelling: false, can_cancel: false, ...over,
});

test("filters go to the address and come back", () => {
  assert.equal(toSearch(NO_FILTERS), "");
  assert.deepEqual(parseFilters(""), NO_FILTERS);
  const f = { state: "failed", project: "12", kind: "pr", branch: "release/1.0", runner: "3", q: "fix: a&b %", range: "7d" };
  const search = toSearch(f);
  assert.ok(search.startsWith("?") && !search.includes(" "), search);
  assert.deepEqual(parseFilters(search), f);
  // One filter, in a stable order.
  assert.equal(toSearch({ ...NO_FILTERS, q: "x", state: "running" }), "?state=running&q=x");
  assert.equal(isFiltered(NO_FILTERS), false);
  assert.equal(isFiltered({ ...NO_FILTERS, kind: "tag" }), true);
});

test("an address with nonsense in it is no filter", () => {
  const f = parseFilters("?state=nope&project=-4&runner=abc&kind=push&range=1y&branch=" + "x".repeat(300) + "&q=" + "y".repeat(300));
  assert.equal(f.state, "all");
  assert.equal(f.project, "");
  assert.equal(f.runner, "");
  assert.equal(f.kind, "");
  assert.equal(f.range, "");
  assert.equal(f.branch.length, 100);
  assert.equal(f.q.length, 100);
  assert.equal(parseFilters("?project=007").project, "");
  assert.equal(parseFilters("?project=7").project, "7");
});

test("the server's query holds the filters, the states and a fixed start", () => {
  const f = { ...NO_FILTERS, project: "3", kind: "tag", branch: " main ", q: " fix ", runner: "2" };
  const query = new URLSearchParams(apiQuery(f, ["failure", "lost"], 120, { limit: "50" }));
  assert.deepEqual(Object.fromEntries(query), {
    state: "failure,lost", project: "3", kind: "tag", branch: "main", runner: "2", q: "fix", from: "120", limit: "50",
  });
  assert.equal(apiQuery(NO_FILTERS, [], null), "");
  // Blank text is no filter.
  assert.equal(apiQuery({ ...NO_FILTERS, q: "   ", branch: " " }, [], null), "");
  // The start is to the minute, and none for any time.
  assert.equal(rangeFrom("1h", 10_000), 6_360);
  assert.equal(rangeFrom("1h", 10_019), 6_360);
  assert.equal(rangeFrom("1h", 10_020), 6_420);
  assert.equal(rangeFrom("", 10_000), null);
  assert.equal(rangeFrom("nope", 10_000), null);
});

test("with no chip chosen, active and ended runs are two lists", () => {
  assert.deepEqual(feedStates(NO_FILTERS, "active"), ACTIVE);
  assert.deepEqual(feedStates(NO_FILTERS, "ended"), ENDED);
  assert.deepEqual(feedStates(NO_FILTERS, "all"), []);
  assert.deepEqual(feedStates({ ...NO_FILTERS, state: "failed" }, "ended"), ["failure", "timed_out", "lost"]);
  assert.deepEqual(feedStates({ ...NO_FILTERS, state: "running" }, "active"), ["running"]);
  // Every state is in one of the two, and in only one.
  assert.equal(new Set([...ACTIVE, ...ENDED]).size, 8);
});

test("chips count what they show", () => {
  const counts = { queued: 2, running: 1, success: 10, failure: 3, timed_out: 1, lost: 1, cancelled: 4, skipped: 0 };
  assert.equal(chipCount(chipOf("all"), counts), 22);
  assert.equal(chipCount(chipOf("failed"), counts), 5);
  assert.equal(chipCount(chipOf("succeeded"), counts), 10);
  assert.equal(chipCount(chipOf("running"), {}), 0);
  assert.equal(chipOf("nope").key, "all");
  assert.deepEqual(summary(counts), { running: 1, queued: 2 });
  assert.deepEqual(summary({}), { running: 0, queued: 0 });
  // Skipped has a chip only when there is something to show.
  assert.equal(visibleChips(counts, "all").some((c) => c.key === "skipped"), false);
  assert.equal(visibleChips({ ...counts, skipped: 1 }, "all").some((c) => c.key === "skipped"), true);
  assert.equal(visibleChips(counts, "skipped").some((c) => c.key === "skipped"), true);
  assert.deepEqual(visibleChips(counts, "all").map((c) => c.label), [
    "All", "Running", "Queued", "Failed", "Succeeded", "Cancelled",
  ]);
  // No state is in two chips.
  const states = CHIPS.flatMap((c) => c.states);
  assert.equal(new Set(states).size, states.length);
});

test("every state has a word, a tone and an icon, and they say it is not colour alone", () => {
  const tones = {};
  for (const state of [...ACTIVE, ...ENDED]) {
    const v = stateView(state);
    assert.ok(v.label.length > 0 && v.icon.startsWith("M"), state);
    tones[state] = v.tone;
  }
  assert.deepEqual(tones, {
    queued: "queued", running: "run", success: "ok", failure: "bad",
    timed_out: "bad", lost: "bad", cancelled: "muted", skipped: "muted",
  });
  // Two states that share a tone still differ in word and in icon.
  assert.notEqual(stateView("failure").icon, stateView("lost").icon);
  assert.notEqual(stateView("cancelled").icon, stateView("skipped").icon);
  assert.equal(stateView("success").label, "Succeeded");
  assert.equal(stateView("failure").label, "Failed");
  // A state from a newer server is muted and still has a word and an icon.
  assert.deepEqual(stateView("on_hold"), { label: "on hold", tone: "muted", icon: ICONS.lost });
});

test("a run's timing, in one place", () => {
  const now = 5000;
  // Waiting runs count from when they were made.
  assert.deepEqual(timing(job({ state: "queued", created_at: 4000 }), now), { label: "waiting", secs: 1000, ticking: true });
  // Running: from the start, and without one nothing is claimed.
  assert.deepEqual(timing(job({ state: "running", started_at: 4990 }), now), { label: "running", secs: 10, ticking: true });
  assert.equal(timing(job({ state: "running" }), now), null);
  // Ended: the time between its start and its end, and without both nothing is claimed.
  assert.deepEqual(timing(job({ started_at: 100, finished_at: 190 }), now), { label: "took", secs: 90, ticking: false });
  assert.equal(timing(job({ started_at: 100 }), now), null);
  assert.equal(timing(job({ state: "failure" }), now), null);
  assert.equal(began(job({ created_at: 7 })), 7);
  assert.equal(began(job({ created_at: 7, started_at: 9 })), 9);
  // The page ticks once a second only while something counts.
  assert.equal(ticks([job(), job({ state: "queued" })], now), true);
  assert.equal(ticks([job(), job({ state: "failure" })], now), false);
  assert.equal(ticks([job({ state: "running" })], now), false);
  assert.equal(ticks([job({ state: "running", started_at: 1 })], now), true);
});

test("what started a run", () => {
  assert.deepEqual(trigger(job({ kind: "branch", ref_name: "dev" })), { icon: "branch", text: "dev", title: "Push to branch dev" });
  assert.equal(trigger(job({ kind: "branch", ref_name: "", branch: "x" })).text, "x");
  assert.deepEqual(trigger(job({ kind: "tag", ref_name: "v1.2" })), { icon: "tag", text: "v1.2", title: "Tag v1.2" });
  assert.deepEqual(trigger(job({ kind: "pr", ref_name: "42", branch: "feat" })), { icon: "pr", text: "#42", title: "Pull request #42 from feat" });
  assert.equal(trigger(job({ kind: "pr", ref_name: "7", branch: "" })).title, "Pull request #7");
  assert.deepEqual(trigger(job({ kind: "manual", ref_name: "" })), { icon: "hand", text: "Manual", title: "Started by hand" });
  assert.equal(shortSha("0123456789abcdef"), "0123456");
  assert.equal(shortSha(""), "");
});

test("runs are grouped by the day they were made", () => {
  // 2026-12-22 22:30 UTC, and a clock five and a half hours east, where it is already the 23rd.
  const now = Date.UTC(2026, 11, 22, 22, 30) / 1000;
  assert.equal(dayKey(now, 0), "2026-12-22");
  assert.equal(dayKey(now, 330), "2026-12-23");
  assert.equal(dayKey(now, -300), "2026-12-22");
  assert.equal(dayLabel("2026-12-22", "2026-12-22"), "Today");
  assert.equal(dayLabel("2026-12-21", "2026-12-22"), "Yesterday");
  assert.equal(dayLabel("2026-12-20", "2026-12-22"), "Sun 20 Dec");
  assert.equal(dayLabel("2025-12-31", "2026-01-01"), "Yesterday");
  assert.equal(dayLabel("2025-11-03", "2026-12-22"), "Mon 3 Nov 2025");
  assert.equal(dayLabel("2026-03-01", "2026-12-22"), "Sun 1 Mar");
  const at = (d, h) => Date.UTC(2026, 11, d, h) / 1000;
  const items = [
    job({ id: 9, created_at: at(22, 20) }), job({ id: 8, created_at: at(22, 1) }),
    job({ id: 7, created_at: at(21, 23) }), job({ id: 6, created_at: at(19, 5) }),
  ];
  const days = groupByDay(items, now, 0);
  assert.deepEqual(days.map((d) => [d.label, d.items.map((i) => i.id)]), [
    ["Today", [9, 8]], ["Yesterday", [7]], ["Sat 19 Dec", [6]],
  ]);
  // The same runs seen from the east: the late one has moved to the next day.
  assert.deepEqual(groupByDay(items, now, 330).map((d) => [d.label, d.items.map((i) => i.id)]), [
    ["Today", [9]], ["Yesterday", [8, 7]], ["Sat 19 Dec", [6]],
  ]);
  assert.deepEqual(groupByDay([], now, 0), []);
  // Order is kept, and a day that comes back later in the list is a new group.
  const odd = groupByDay([items[0], items[2], items[1]], now, 0);
  assert.equal(odd.length, 3);
});

test("a refresh updates the runs on screen without moving them", () => {
  const shown = [job({ id: 5, state: "running" }), job({ id: 4, state: "queued" }), job({ id: 3 })];
  const fresh = [job({ id: 7 }), job({ id: 6 }), job({ id: 5, state: "success" }), job({ id: 4, state: "running" })];
  const next = patch(shown, fresh);
  assert.deepEqual(next.map((j) => [j.id, j.state]), [[5, "success"], [4, "running"], [3, "success"]]);
  // New runs are unseen, and so is an old one that has just come to match: it is not on screen.
  assert.equal(unseen(shown, fresh), 2);
  assert.equal(unseen(shown, [...fresh, job({ id: 3 }), job({ id: 2 })]), 3);
  assert.equal(unseen([], fresh), 4);
  assert.equal(unseen(shown, []), 0);
});


