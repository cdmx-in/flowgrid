import assert from "node:assert/strict";
import { test } from "node:test";
import {
  BAR_WIDTH, SLOT, change, count, dayLabel, canBuild, deriveStatus, diskFree, formatBytes, formatDuration,
  hourLabel, niceMax, percent, relativeTime, stackBars, staleAfter, staleness, successRate, untilTime,
} from "../src/stats.ts";

test("formatBytes", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(1023), "1023 B");
  assert.equal(formatBytes(1024), "1.0 KiB");
  assert.equal(formatBytes(1536), "1.5 KiB");
  assert.equal(formatBytes(61 * 1024 * 1024 + 300 * 1024), "61.3 MiB");
  assert.equal(formatBytes(250 * 1024 ** 2), "250 MiB");
  assert.equal(formatBytes(2 * 1024 ** 3), "2.0 GiB");
  assert.equal(formatBytes(3 * 1024 ** 4), "3.0 TiB");
  assert.equal(formatBytes(5000 * 1024 ** 4), "5000 TiB");
  // Rounds into the next unit rather than writing 1024.
  assert.equal(formatBytes(1024 ** 2 - 1), "1.0 MiB");
  for (const odd of [null, undefined, NaN, -1, Infinity]) assert.equal(formatBytes(odd), "\u2014");
});

test("formatDuration", () => {
  assert.equal(formatDuration(0), "0 s");
  assert.equal(formatDuration(0.4), "0 s");
  assert.equal(formatDuration(45), "45 s");
  assert.equal(formatDuration(60), "1 min");
  assert.equal(formatDuration(80), "1 min 20 s");
  assert.equal(formatDuration(3600), "1 h");
  assert.equal(formatDuration(3661), "1 h 1 min");
  assert.equal(formatDuration(86400), "1 d");
  assert.equal(formatDuration(90000), "1 d 1 h");
  assert.equal(formatDuration(3 * 86400 + 23 * 3600 + 59 * 60), "3 d 23 h");
  assert.equal(formatDuration(null), "\u2014");
  assert.equal(formatDuration(-5), "\u2014");
});

test("relativeTime and untilTime", () => {
  assert.equal(relativeTime(0), "just now");
  assert.equal(relativeTime(4), "just now");
  assert.equal(relativeTime(12), "12 s ago");
  assert.equal(relativeTime(200), "3 min 20 s ago");
  assert.equal(relativeTime(null), "never");
  assert.equal(untilTime(18), "in 18 s");
  assert.equal(untilTime(0), "due");
  assert.equal(untilTime(-3), "due");
  assert.equal(untilTime(null), "\u2014");
});

test("counts and shares", () => {
  assert.equal(count(1234567), "1,234,567");
  assert.equal(percent(1, 3), 33);
  assert.equal(percent(2, 3), 67);
  assert.equal(percent(0, 0), null);
  assert.equal(successRate({ success: 9, failure: 1 }), 90);
  assert.equal(successRate({ success: 0, failure: 0 }), null);
  assert.equal(change(0, 0, "24 hours"), "No runs in the 24 hours before");
  assert.equal(change(5, 5, "24 hours"), "Same as the 24 hours before");
  assert.equal(change(12, 4, "24 hours"), "+8 against the 24 hours before");
  assert.equal(change(1, 4, "24 hours"), "\u22123 against the 24 hours before");
});

const bucket = (success, failure = 0, other = 0, t = 0) => ({ t, success, failure, other });

test("niceMax", () => {
  assert.equal(niceMax(0), 4);
  assert.equal(niceMax(4), 4);
  assert.equal(niceMax(5), 5);
  assert.equal(niceMax(6), 10);
  assert.equal(niceMax(11), 20);
  assert.equal(niceMax(20), 20);
  assert.equal(niceMax(21), 50);
  assert.equal(niceMax(101), 200);
  assert.equal(niceMax(951), 1000);
});

test("stackBars stacks passed, failed, other from the bottom and keeps to the box", () => {
  const bars = stackBars([bucket(5, 3, 2), bucket(0), bucket(1)], 100, 10);
  assert.equal(bars.length, 3);
  assert.deepEqual(bars[0].segments.map((s) => s.kind), ["success", "failure", "other"]);
  assert.deepEqual(bars[0].segments.map((s) => [s.y, s.h]), [[50, 50], [20, 30], [0, 20]]);
  assert.deepEqual(bars[1].segments, []);
  // One run is thin but visible.
  assert.deepEqual(bars[2].segments, [{ kind: "success", y: 90, h: 10 }]);
  const thin = stackBars([bucket(1)], 100, 1000)[0].segments[0];
  assert.equal(thin.h, 1.5);
  assert.equal(thin.y, 98.5);
  // Bars sit in their slots, with a gap.
  assert.deepEqual(bars.map((b) => b.x), [1.5, 11.5, 21.5]);
  assert.ok(BAR_WIDTH < SLOT);
  // The stack never leaves the box, even when the scale is too small for the data.
  for (const b of stackBars([bucket(50, 50, 50)], 100, 10)) {
    for (const s of b.segments) assert.ok(s.y >= 0 && s.y + s.h <= 100, JSON.stringify(s));
  }
  // The scale is taken from the data when none is given.
  assert.equal(stackBars([bucket(20)], 100)[0].segments[0].h, 100);
  assert.equal(stackBars([], 100).length, 0);
  assert.equal(stackBars([bucket(0), bucket(0)], 100).every((b) => b.segments.length === 0), true);
});

test("labels", () => {
  assert.equal(hourLabel(1_700_000_000, "UTC"), "10:13 PM");
  // A bar is a whole UTC hour. Where the zone is not a whole number of hours away, it starts at :30.
  const eight = 1_699_948_800; // 2023-11-14 08:00 UTC
  assert.equal(hourLabel(eight, "UTC"), "8:00 AM");
  assert.equal(hourLabel(eight, "Asia/Kolkata"), "1:30 PM");
  assert.equal(hourLabel(eight, "Asia/Kathmandu"), "1:45 PM");
  assert.equal(hourLabel(eight, "America/St_Johns"), "4:30 AM");
  assert.equal(hourLabel(eight, "Europe/Berlin"), "9:00 AM");
  assert.equal(dayLabel(1_700_000_000), "Tue 14 Nov");
  // A day is a UTC day, whatever the browser's zone.
  assert.equal(dayLabel(20_000 * 86_400), "Fri 4 Oct");
  assert.equal(dayLabel(20_000 * 86_400 - 1), "Thu 3 Oct");
});

/** A server that is well, with one runner, and nothing to do. */
function healthy() {
  const day = { success: 0, failure: 0, other: 0, p50_secs: null, p95_secs: null };
  return {
    now: 1_000_000,
    ready: { failing: null },
    server: {
      version: "0.0.0", started_at: 0, uptime_secs: 10, memory_bytes: 1, db_bytes: 1, wal_bytes: 0,
      disk_total_bytes: 100 * 1024 ** 3, disk_free_bytes: 60 * 1024 ** 3, data_dir: "/d", data_bytes: 1, log_bytes: 0,
    },
    queue: { queued: 0, awaiting_approval: 0, running: 0, oldest_wait_secs: null },
    runs: { hourly: [], daily: [], day, day_before: 0, week: day },
    runners: { online: 1, paused: 0, offline: 0, outdated: 0, revoked: 0, capacity: 2, in_use: 0, listed: [] },
    forges: [{
      name: "github", connected: true, projects: 2, failing_projects: 0, last_poll_at: 999_990, last_clean_at: 999_990,
      last_poll_millis: 10, interval_secs: 30, next_poll_at: 1_000_020, errors: 0, paused_secs: 0, budget_left: 4000,
    }],
    security: { login_failures: 0, lockouts: 0, hashing_in_use: 0, hashing_limit: 4 },
  };
}

const ids = (s) => deriveStatus(s).reasons.map((r) => r.id);

test("a healthy server has no reasons", () => {
  assert.deepEqual(deriveStatus(healthy()), { level: "ok", reasons: [] });
});

test("a new installation warns that nothing can build, and says where to go", () => {
  const s = healthy();
  s.runners.online = 0;
  s.forges = [{ ...s.forges[0], connected: false }];
  const status = deriveStatus(s, []);
  assert.equal(status.level, "degraded");
  assert.deepEqual(status.reasons.map((r) => [r.id, r.severity, r.to]), [["no-runner", "warn", "/mgmt/runners"]]);
  // But with runs waiting, it is not.
  s.queue.queued = 3;
  assert.deepEqual(deriveStatus(s).reasons.map((r) => [r.id, r.severity]), [["no-runner", "bad"]]);
  assert.equal(deriveStatus(s).level, "degraded");
});

test("not ready is its own level, with the check named", () => {
  for (const check of ["database", "data_dir", "migrations", "something-new"]) {
    const s = healthy();
    s.ready.failing = check;
    const status = deriveStatus(s);
    assert.equal(status.level, "not_ready");
    assert.equal(status.reasons[0].id, "not-ready");
    assert.ok(status.reasons[0].hint.length > 10);
  }
});

test("no runner online", () => {
  const s = healthy();
  Object.assign(s.runners, { online: 0, offline: 2 });
  let status = deriveStatus(s);
  assert.deepEqual(status.reasons.map((r) => [r.id, r.severity]), [["no-runner-online", "warn"]]);
  assert.match(status.reasons[0].hint, /service is running/);
  Object.assign(s.runners, { paused: 1, offline: 1 });
  assert.match(deriveStatus(s).reasons[0].hint, /Resume/);
  s.queue.queued = 1;
  assert.equal(deriveStatus(s).reasons[0].severity, "bad");
  assert.equal(deriveStatus(s).reasons[0].to, "/mgmt/runners");
});

test("runners online that cannot build", () => {
  const builder = { status: "online", pool: "build", restricted: false, projects: [] };
  for (const [other, can] of [
    [{}, true],
    [{ restricted: true, projects: [1] }, true],
    [{ pool: "security" }, false],
    [{ status: "online, paused" }, false],
    [{ status: "offline" }, false],
    [{ restricted: true }, false],
  ]) assert.equal(canBuild([{ ...builder, ...other }]), can, JSON.stringify(other));
  // Only security checks: the numbers look well, and nothing can build.
  const gate = [{ ...builder, pool: "security" }];
  const status = deriveStatus(healthy(), gate);
  assert.equal(status.level, "degraded");
  assert.deepEqual(status.reasons.map((r) => [r.id, r.severity, r.to]), [["no-builder", "warn", "/mgmt/runners"]]);
  const s = healthy();
  s.queue.queued = 1;
  assert.equal(deriveStatus(s, gate).reasons[0].severity, "bad");
  assert.deepEqual(deriveStatus(healthy(), [...gate, builder]).reasons, []);
});

test("some runners gone, some outdated", () => {
  const s = healthy();
  Object.assign(s.runners, { online: 1, offline: 1, outdated: 2 });
  const status = deriveStatus(s);
  assert.deepEqual(status.reasons.map((r) => r.id), ["runner-offline", "runner-outdated"]);
  assert.equal(status.reasons[0].title, "1 runner is not responding");
  assert.equal(status.reasons[1].title, "2 runners speak an old protocol");
  assert.equal(status.level, "degraded");
});

test("a stuck queue", () => {
  const s = healthy();
  s.queue = { queued: 1, awaiting_approval: 0, running: 0, oldest_wait_secs: 599 };
  assert.deepEqual(ids(s), []);
  s.queue.oldest_wait_secs = 600;
  assert.deepEqual(deriveStatus(s).reasons.map((r) => [r.id, r.severity]), [["queue-stuck", "warn"]]);
  assert.equal(deriveStatus(s).reasons[0].title, "The oldest run has waited 10 min");
  s.queue.oldest_wait_secs = 3600;
  assert.equal(deriveStatus(s).reasons[0].severity, "bad");
});

test("polling that fails, pauses or goes quiet", () => {
  const s = healthy();
  s.forges[0].failing_projects = 2;
  assert.equal(deriveStatus(s).reasons[0].title, "Polling fails for 2 repositories");
  s.forges[0].failing_projects = 0;
  s.forges[0].paused_secs = 125;
  assert.equal(deriveStatus(s).reasons[0].title, "GitHub rate limit: polling is paused for 2 min 5 s");
  s.forges[0].paused_secs = 0;
  // 30 s interval: 3 rounds and a minute of slack.
  s.forges[0].last_clean_at = s.now - 150;
  assert.deepEqual(ids(s), []);
  s.forges[0].last_clean_at = s.now - 151;
  assert.deepEqual(ids(s), ["github-quiet"]);
  // A forge that is not connected is never quiet.
  s.forges[0].connected = false;
  assert.deepEqual(ids(s), []);
});

test("a disk that is filling up", () => {
  const s = healthy();
  const gib = 1024 ** 3;
  assert.equal(diskFree(s.server), 0.6);
  s.server.disk_free_bytes = 19 * gib;
  assert.deepEqual(deriveStatus(s).reasons.map((r) => [r.id, r.severity]), [["disk", "warn"]]);
  assert.equal(deriveStatus(s).reasons[0].title, "The disk has 19.0 GiB free (19%)");
  s.server.disk_free_bytes = 9 * gib;
  assert.equal(deriveStatus(s).reasons[0].severity, "bad");
  // A small disk is in trouble at a gigabyte, whatever the share.
  s.server.disk_total_bytes = 4 * gib;
  s.server.disk_free_bytes = 0.9 * gib;
  assert.equal(deriveStatus(s).reasons[0].severity, "bad");
  // Not told: nothing to say.
  s.server.disk_total_bytes = null;
  assert.equal(diskFree(s.server), null);
  assert.deepEqual(ids(s), []);
});

test("turned-away logins are a note, not an illness", () => {
  const s = healthy();
  s.security.lockouts = 1;
  const status = deriveStatus(s);
  assert.equal(status.level, "ok");
  assert.deepEqual(status.reasons.map((r) => [r.id, r.severity, r.to]), [["lockouts", "info", "/mgmt/audit"]]);
  assert.match(status.reasons[0].title, /1 login attempt was turned away/);
});

test("staleness", () => {
  assert.equal(staleness(3, false), "fresh");
  assert.equal(staleness(35, false), "fresh");
  assert.equal(staleness(36, false), "stale");
  assert.equal(staleness(1, true), "stale");
  assert.equal(staleAfter(), 35);
  assert.equal(staleAfter(5), 20);
  assert.equal(staleness(Infinity, false), "stale");
});
