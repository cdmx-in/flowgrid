import assert from "node:assert/strict";
import { test } from "node:test";
import { formatDate, formatDateTime, formatDuration, formatExact, formatRange, formatRelative, formatTime, formatTimeSeconds, getTimePrefs, resetTimePrefs, sanitizeTimePrefs, setTimePrefs, subscribeTimePrefs, zoneLabel } from "../src/time.ts";

const at = (y, m, d, h = 0, mi = 0, s = 0) => Date.UTC(y, m - 1, d, h, mi, s) / 1000;
const utc = { timeZone: "UTC" };

test("12-hour clock: midnight, noon, single digits", () => {
  assert.equal(formatTime(at(2026, 1, 5, 0, 0), utc), "12:00 AM");
  assert.equal(formatTime(at(2026, 1, 5, 0, 5), utc), "12:05 AM");
  assert.equal(formatTime(at(2026, 1, 5, 12, 0), utc), "12:00 PM");
  assert.equal(formatTime(at(2026, 1, 5, 13, 7), utc), "1:07 PM");
  assert.equal(formatTime(at(2026, 1, 5, 23, 59), utc), "11:59 PM");
  assert.equal(formatTime(at(2026, 1, 5, 9, 3), utc), "9:03 AM");
  assert.equal(formatTimeSeconds(at(2026, 12, 22, 22, 29, 28), utc), "10:29:28 PM");
  assert.equal(formatTimeSeconds(at(2026, 12, 22, 22, 9, 8), utc), "10:09:08 PM");
});

test("the whole date and time", () => {
  assert.equal(formatDateTime(at(2026, 12, 22, 22, 29), utc), "22 Dec 2026, 10:29 PM");
  assert.equal(formatDateTime(at(2026, 1, 1, 0, 0), utc), "1 Jan 2026, 12:00 AM");
  assert.equal(formatDate(at(2026, 9, 3, 8), utc), "3 Sep 2026");
  assert.equal(formatExact(at(2026, 12, 22, 22, 29, 28), utc), "22 Dec 2026, 10:29:28 PM UTC");
  assert.ok(!/[\u202f\u00a0]/.test(formatDateTime(at(2026, 12, 22, 22, 29), utc)), "plain spaces only");
});

test("24-hour mode", () => {
  assert.equal(formatTime(at(2026, 1, 5, 0, 5), { ...utc, hour12: false }), "00:05");
  assert.equal(formatTime(at(2026, 1, 5, 12, 0), { ...utc, hour12: false }), "12:00");
  assert.equal(formatTime(at(2026, 1, 5, 23, 59), { ...utc, hour12: false }), "23:59");
  assert.equal(formatDateTime(at(2026, 1, 5, 9, 3), { ...utc, hour12: false }), "5 Jan 2026, 09:03");
});

test("zones: whole hours, half hours, 45 minutes, negative half hour, UTC mode", () => {
  const t = at(2026, 12, 22, 16, 59, 28);
  assert.equal(formatDateTime(t, { timeZone: "Asia/Kolkata" }), "22 Dec 2026, 10:29 PM");
  assert.equal(formatDateTime(t, { timeZone: "Asia/Kathmandu" }), "22 Dec 2026, 10:44 PM");
  assert.equal(formatDateTime(t, { timeZone: "America/St_Johns" }), "22 Dec 2026, 1:29 PM");
  assert.equal(formatDateTime(t, { timeZone: "Asia/Tokyo" }), "23 Dec 2026, 1:59 AM");
  assert.equal(formatDateTime(t, { zone: "utc" }), "22 Dec 2026, 4:59 PM");
  assert.equal(zoneLabel({ timeZone: "Asia/Kolkata" }, t), "GMT+5:30");
  assert.equal(zoneLabel({ timeZone: "Asia/Kathmandu" }, t), "GMT+5:45");
  assert.equal(zoneLabel({ timeZone: "America/St_Johns" }, t), "GMT-3:30");
  assert.equal(zoneLabel({ zone: "utc" }, t), "UTC");
});

test("a change of summer time", () => {
  const ny = { timeZone: "America/New_York" };
  assert.equal(formatTimeSeconds(at(2026, 3, 8, 6, 59, 59), ny), "1:59:59 AM");
  assert.equal(formatTimeSeconds(at(2026, 3, 8, 7, 0, 0), ny), "3:00:00 AM");
  assert.equal(formatTime(at(2026, 11, 1, 5, 30), ny), "1:30 AM");
  assert.equal(formatTime(at(2026, 11, 1, 6, 30), ny), "1:30 AM");
  assert.equal(zoneLabel(ny, at(2026, 7, 1)), "EDT");
  assert.equal(zoneLabel(ny, at(2026, 12, 1)), "EST");
});

test("not a time: a safe placeholder", () => {
  for (const bad of [null, undefined, NaN, Infinity, -Infinity, -1, -86400, 1e15, 253_402_300_800, "1700000000", {}, [], true]) {
    assert.equal(formatDateTime(bad, utc), "—", String(bad));
    assert.equal(formatTime(bad, utc), "—");
    assert.equal(formatDate(bad, utc), "—");
    assert.equal(formatTimeSeconds(bad, utc), "—");
    assert.equal(formatExact(bad, utc), "—");
    assert.equal(formatRelative(bad, 1e9), "—");
  }
  assert.equal(formatDateTime(0, utc), "—");
  assert.equal(formatDateTime(1, utc), "1 Jan 1970, 12:00 AM");
  assert.equal(formatRange(null, 5), "—");
  assert.equal(formatRange(5, NaN), "—");
  assert.equal(formatDuration(null), "—");
  assert.equal(formatDuration(-1), "—");
  assert.equal(formatDuration(NaN), "—");
  assert.equal(formatDuration(1e12), "—");
});

test("relative times and where they stop", () => {
  const now = at(2026, 12, 22, 12, 0, 0);
  assert.equal(formatRelative(now, now), "just now");
  assert.equal(formatRelative(now - 44, now), "just now");
  assert.equal(formatRelative(now + 30, now), "just now");
  assert.equal(formatRelative(now - 45, now), "1 minute ago");
  assert.equal(formatRelative(now - 119, now), "1 minute ago");
  assert.equal(formatRelative(now - 240, now), "4 minutes ago");
  assert.equal(formatRelative(now - 3599, now), "59 minutes ago");
  assert.equal(formatRelative(now - 3600, now), "1 hour ago");
  assert.equal(formatRelative(now + 7300, now), "in 2 hours");
  assert.equal(formatRelative(now - 86399, now), "23 hours ago");
  assert.equal(formatRelative(now - 86400, now), "1 day ago");
  assert.equal(formatRelative(now - 6 * 86400 - 3600, now), "6 days ago");
  assert.equal(formatRelative(now + 3 * 86400, now), "in 3 days");
  assert.equal(formatRelative(now - 7 * 86400, now, utc), "15 Dec 2026");
  assert.equal(formatRelative(now + 9 * 86400, now, utc), "31 Dec 2026");
});

test("durations", () => {
  assert.equal(formatDuration(0), "0 s");
  assert.equal(formatDuration(45), "45 s");
  assert.equal(formatDuration(60), "1 min");
  assert.equal(formatDuration(192), "3 min 12 s");
  assert.equal(formatDuration(3600), "1 h");
  assert.equal(formatDuration(3900), "1 h 5 min");
  assert.equal(formatDuration(90061), "1 d 1 h");
  assert.equal(formatDuration(86400), "1 d");
  assert.equal(formatDuration(12.9), "12 s");
});

test("ranges: one day, across midnight, across a year", () => {
  assert.equal(formatRange(at(2026, 12, 22, 22, 0), at(2026, 12, 22, 23, 0), utc), "22 Dec 2026, 10:00 PM to 11:00 PM");
  assert.equal(formatRange(at(2026, 12, 22, 22, 0), at(2026, 12, 23, 1, 0), utc), "22 Dec 2026, 10:00 PM to 23 Dec 2026, 1:00 AM");
  assert.equal(formatRange(at(2026, 12, 31, 23, 30), at(2027, 1, 1, 0, 30), utc), "31 Dec 2026, 11:30 PM to 1 Jan 2027, 12:30 AM");
  assert.equal(formatRange(at(2026, 12, 22, 18, 0), at(2026, 12, 22, 19, 0), { timeZone: "Asia/Kolkata" }), "22 Dec 2026, 11:30 PM to 23 Dec 2026, 12:30 AM");
});

test("preferences: defaults, validation, change, and a page that listens", () => {
  resetTimePrefs();
  assert.deepEqual(getTimePrefs(), { zone: "local", hour12: true, relative: true });
  assert.deepEqual(sanitizeTimePrefs('{"zone":"utc","hour12":false,"relative":false}'), { zone: "utc", hour12: false, relative: false });
  assert.deepEqual(sanitizeTimePrefs({ zone: "mars", hour12: "yes", relative: 1 }), { zone: "local", hour12: true, relative: true });
  assert.deepEqual(sanitizeTimePrefs("{{{"), { zone: "local", hour12: true, relative: true });
  assert.deepEqual(sanitizeTimePrefs(null), { zone: "local", hour12: true, relative: true });
  let heard = 0;
  const stop = subscribeTimePrefs(() => heard++);
  setTimePrefs({ zone: "utc", hour12: false });
  assert.equal(heard, 1);
  assert.equal(formatDateTime(at(2026, 12, 22, 22, 29)), "22 Dec 2026, 22:29");
  setTimePrefs({ hour12: true });
  assert.equal(formatDateTime(at(2026, 12, 22, 22, 29)), "22 Dec 2026, 10:29 PM");
  stop();
  setTimePrefs({ zone: "nonsense" });
  assert.equal(getTimePrefs().zone, "local");
  resetTimePrefs();
});
