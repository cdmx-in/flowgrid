import assert from "node:assert/strict";
import { test } from "node:test";
import {
  composeLocal, formatDate, formatDateTime, formatRange, formatRelative, formatTime, monthStart,
  presetRange, splitLocal, twelve, validateRange, wall, wallToEpoch, MAX_SPAN,
} from "../src/auditTime.ts";

const utc = (y, mo, d, h = 0, mi = 0, s = 0) => Date.UTC(y, mo - 1, d, h, mi, s) / 1000;

test("a 12-hour clock: midnight is 12 AM, noon is 12 PM", () => {
  assert.deepEqual(twelve(0), { hour: 12, ampm: "AM" });
  assert.deepEqual(twelve(12), { hour: 12, ampm: "PM" });
  assert.deepEqual(twelve(13), { hour: 1, ampm: "PM" });
  assert.deepEqual(twelve(23), { hour: 11, ampm: "PM" });
  assert.equal(formatTime(utc(2026, 12, 22, 0, 0), { zone: "UTC" }), "12:00 AM");
  assert.equal(formatTime(utc(2026, 12, 22, 12, 0), { zone: "UTC" }), "12:00 PM");
  assert.equal(formatTime(utc(2026, 12, 22, 0, 5), { zone: "UTC" }), "12:05 AM");
  assert.equal(formatTime(utc(2026, 12, 22, 12, 59, 59), { zone: "UTC", seconds: true }), "12:59:59 PM");
  assert.equal(formatTime(utc(2026, 12, 22, 23, 59), { zone: "UTC" }), "11:59 PM");
});

test("a date and time as the table shows them", () => {
  const t = utc(2026, 12, 22, 16, 59, 28);
  assert.equal(formatDateTime(t, { zone: "Asia/Kolkata" }), "22 Dec 2026, 10:29 PM");
  assert.equal(formatDateTime(t, { zone: "Asia/Kolkata", seconds: true }), "22 Dec 2026, 10:29:28 PM");
  assert.equal(formatDateTime(t, { zone: "Asia/Kolkata", seconds: true, zoneName: true }), "22 Dec 2026, 10:29:28 PM GMT+5:30");
  assert.equal(formatDateTime(t, { zone: "UTC", seconds: true, zoneName: true }), "22 Dec 2026, 4:59:28 PM UTC");
  assert.equal(formatDate(t, { zone: "UTC" }), "22 Dec 2026");
  // The month names are ours, whatever the language of the browser.
  assert.equal(formatDateTime(utc(2026, 9, 1, 8, 0), { zone: "UTC" }), "1 Sep 2026, 8:00 AM");
});

test("zones with a half-hour or a 45-minute offset", () => {
  const t = utc(2026, 6, 15, 18, 30);
  assert.equal(formatTime(t, { zone: "Asia/Kolkata" }), "12:00 AM"); // +05:30, to the next day
  assert.equal(formatDateTime(t, { zone: "Asia/Kolkata" }), "16 Jun 2026, 12:00 AM");
  assert.equal(formatDateTime(t, { zone: "Asia/Kathmandu" }), "16 Jun 2026, 12:15 AM"); // +05:45
  assert.equal(formatDateTime(utc(2026, 1, 1, 0, 0), { zone: "America/St_Johns" }), "31 Dec 2025, 8:30 PM"); // -03:30
});

test("a change to summer time", () => {
  // New York, 2026: clocks go forward at 2:00 AM on 8 March and back at 2:00 AM on 1 November.
  assert.equal(formatTime(utc(2026, 3, 8, 6, 59), { zone: "America/New_York" }), "1:59 AM");
  assert.equal(formatTime(utc(2026, 3, 8, 7, 0), { zone: "America/New_York" }), "3:00 AM");
  assert.equal(formatTime(utc(2026, 11, 1, 5, 30), { zone: "America/New_York" }), "1:30 AM"); // EDT
  assert.equal(formatTime(utc(2026, 11, 1, 6, 30), { zone: "America/New_York" }), "1:30 AM"); // EST, the same wall time again
  // And back from a wall time: a day that is 23 hours long, and one that is 25.
  const a = wallToEpoch(2026, 3, 8, 0, 0, "America/New_York");
  const b = wallToEpoch(2026, 3, 9, 0, 0, "America/New_York");
  assert.equal((b - a) / 3600, 23);
  const c = wallToEpoch(2026, 11, 1, 0, 0, "America/New_York");
  const d = wallToEpoch(2026, 11, 2, 0, 0, "America/New_York");
  assert.equal((d - c) / 3600, 25);
  // The hour that does not exist lands after the jump.
  assert.equal(formatTime(wallToEpoch(2026, 3, 8, 2, 30, "America/New_York"), { zone: "America/New_York" }), "3:30 AM");
});

test("a time that is none", () => {
  for (const bad of [NaN, Infinity, -Infinity, undefined, null, "x", 1e20]) {
    assert.equal(formatDateTime(bad), "Unknown time");
    assert.equal(formatTime(bad), "Unknown time");
    assert.equal(formatRelative(bad, 100), "Unknown time");
    assert.equal(wall(bad), null);
  }
  assert.equal(formatDateTime(1, { zone: "Not/A_Zone" }), "Unknown time");
  assert.equal(formatRange(NaN, NaN), "Any time");
});

test("relative time", () => {
  const now = 1_800_000_000;
  assert.equal(formatRelative(now - 5, now), "just now");
  assert.equal(formatRelative(now - 60, now), "a minute ago");
  assert.equal(formatRelative(now - 4 * 60, now), "4 minutes ago");
  assert.equal(formatRelative(now - 3600, now), "an hour ago");
  assert.equal(formatRelative(now - 3 * 3600, now), "3 hours ago");
  assert.equal(formatRelative(now - 86400, now), "yesterday");
  assert.equal(formatRelative(now - 3 * 86400, now), "3 days ago");
  assert.equal(formatRelative(now + 5 * 60, now), "in 5 minutes");
  assert.equal(formatRelative(now + 2 * 3600, now), "in 2 hours");
  assert.match(formatRelative(now - 90 * 86400, now), /^\d{1,2} \w{3} \d{4}$/);
});

test("a range in words", () => {
  const from = utc(2026, 12, 22, 16, 30);
  assert.equal(formatRange(from, from + 3600, { zone: "Asia/Kolkata" }), "22 Dec 2026, 10:00 PM to 11:00 PM");
  assert.equal(formatRange(from, from + 3 * 3600, { zone: "Asia/Kolkata" }), "22 Dec 2026, 10:00 PM to 23 Dec 2026, 1:00 AM");
  assert.equal(formatRange(from, undefined, { zone: "UTC" }), "Since 22 Dec 2026, 4:30 PM");
  assert.equal(formatRange(undefined, from, { zone: "UTC" }), "Until 22 Dec 2026, 4:30 PM");
  assert.equal(formatRange(undefined, undefined), "Any time");
});

test("the custom range: fields to time and back", () => {
  const zone = "Asia/Kolkata";
  const t = composeLocal({ date: "2026-12-22", hour: 10, minute: 0, ampm: "PM" }, zone);
  assert.equal(t, utc(2026, 12, 22, 16, 30));
  assert.deepEqual(splitLocal(t, zone), { date: "2026-12-22", hour: 10, minute: 0, ampm: "PM" });
  assert.equal(composeLocal({ date: "2026-12-22", hour: 12, minute: 0, ampm: "AM" }, "UTC"), utc(2026, 12, 22, 0, 0));
  assert.equal(composeLocal({ date: "2026-12-22", hour: 12, minute: 0, ampm: "PM" }, "UTC"), utc(2026, 12, 22, 12, 0));
  assert.equal(composeLocal({ date: "2026-12-22", hour: 11, minute: 59, ampm: "PM" }, "UTC"), utc(2026, 12, 22, 23, 59));
  for (const bad of [
    { date: "2026-02-30", hour: 1, minute: 0, ampm: "AM" }, { date: "nope", hour: 1, minute: 0, ampm: "AM" },
    { date: "2026-12-22", hour: 0, minute: 0, ampm: "AM" }, { date: "2026-12-22", hour: 13, minute: 0, ampm: "AM" },
    { date: "2026-12-22", hour: 1, minute: 60, ampm: "AM" }, { date: "2026-12-22", hour: 1.5, minute: 0, ampm: "AM" },
    { date: "", hour: 1, minute: 0, ampm: "AM" },
  ]) assert.equal(composeLocal(bad, "UTC"), null, JSON.stringify(bad));
  assert.equal(splitLocal(NaN), null);
});

test("what the presets mean, and the checks of a custom range", () => {
  const now = utc(2026, 12, 22, 16, 59, 28);
  assert.deepEqual(presetRange("15m", now), { from: now - 900 });
  assert.deepEqual(presetRange("1h", now), { from: now - 3600 });
  assert.deepEqual(presetRange("24h", now), { from: now - 86400 });
  assert.deepEqual(presetRange("7d", now), { from: now - 7 * 86400 });
  assert.deepEqual(presetRange("30d", now), { from: now - 30 * 86400 });
  assert.deepEqual(presetRange("custom", now), {});
  assert.deepEqual(presetRange("whenever", now), {});
  assert.equal(presetRange("month", now, "UTC").from, utc(2026, 12, 1));
  // "This month" is the month of the reader: late on 31 Dec in UTC is January in Kolkata.
  const late = utc(2026, 12, 31, 20, 0);
  assert.equal(monthStart(late, "UTC"), utc(2026, 12, 1));
  assert.equal(monthStart(late, "Asia/Kolkata"), utc(2026, 12, 31, 18, 30));
  assert.equal(validateRange(100, 200), null);
  assert.match(validateRange(200, 200), /after the start/);
  assert.match(validateRange(300, 200), /after the start/);
  assert.match(validateRange(0, MAX_SPAN + 1), /longer than a year/);
  assert.equal(validateRange(0, MAX_SPAN), null);
  assert.match(validateRange(undefined, 5), /both/);
  assert.match(validateRange(NaN, 5), /not a time/);
});

test("the day a row belongs to", async () => {
  const { dayLabel } = await import("../src/auditTime.ts");
  const now = utc(2026, 12, 22, 20, 0);
  assert.equal(dayLabel(utc(2026, 12, 22, 1, 0), now, "UTC"), "Today");
  assert.equal(dayLabel(utc(2026, 12, 21, 23, 59), now, "UTC"), "Yesterday");
  assert.equal(dayLabel(utc(2026, 12, 20, 12, 0), now, "UTC"), "Sun, 20 Dec 2026");
  // The same instant is another day for someone else.
  assert.equal(dayLabel(utc(2026, 12, 22, 20, 0), utc(2026, 12, 22, 20, 0), "Asia/Kolkata"), "Today");
  assert.equal(dayLabel(utc(2026, 12, 22, 20, 0), utc(2026, 12, 22, 20, 0) + 31 * 3600, "Asia/Kolkata"), "Yesterday");
  assert.equal(dayLabel(NaN, now), "Unknown time");
});
