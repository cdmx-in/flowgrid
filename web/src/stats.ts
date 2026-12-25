// The logic of the health page, free of React so that `node --test` can run it: what the
// server's numbers say, how to write them, and where the chart bars go.
import { formatDuration as duration, formatTime } from "./time.ts"; // .ts: node runs this file in its tests
import type { Runner } from "./api.ts";

export interface Bucket { t: number; success: number; failure: number; other: number }
interface Window { success: number; failure: number; other: number; p50_secs: number | null; p95_secs: number | null }
export interface RunnerRow {
  id: number; name: string; state: "online" | "paused" | "offline" | "outdated"; labels: string;
  capacity: number; in_use: number; restricted: boolean; seen_secs_ago: number | null;
}
export interface Forge {
  name: string; connected: boolean; projects: number; failing_projects: number;
  last_poll_at: number | null; last_clean_at: number | null; last_poll_millis: number;
  interval_secs: number; next_poll_at: number | null; errors: number; paused_secs: number;
  budget_left: number | null;
}
export interface Stats {
  now: number;
  ready: { failing: string | null };
  server: {
    version: string; started_at: number; uptime_secs: number; memory_bytes: number | null;
    db_bytes: number; wal_bytes: number; disk_total_bytes: number | null; disk_free_bytes: number | null;
    data_dir: string; data_bytes: number | null; log_bytes: number | null;
  };
  queue: { queued: number; awaiting_approval: number; running: number; oldest_wait_secs: number | null };
  runs: { hourly: Bucket[]; daily: Bucket[]; day: Window; day_before: number; week: Window };
  runners: {
    online: number; paused: number; offline: number; outdated: number; revoked: number;
    capacity: number; in_use: number; listed: RunnerRow[];
  };
  forges: Forge[];
  security: { login_failures: number; lockouts: number; hashing_in_use: number; hashing_limit: number };
}

// --- Writing numbers ---

const dash = "\u2014";
const bad = (n: number | null | undefined): n is null | undefined => n == null || !Number.isFinite(n) || n < 0;

/** 1536 becomes "1.5 KiB". Binary units, because that is what a disk is measured in. */
export function formatBytes(n: number | null | undefined): string {
  if (bad(n)) return dash;
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let unit = 0;
  let value = n;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit++; }
  if (unit === 0) return `${Math.round(value)} B`;
  let text = value < 100 ? value.toFixed(1) : String(Math.round(value));
  // 1023.99 KiB rounds to 1024.0: say 1.0 MiB.
  if (Number(text) >= 1024 && unit < units.length - 1) { text = (Number(text) / 1024).toFixed(1); unit++; }
  return `${text} ${units[unit]}`;
}

/** 80 becomes "1 min 20 s": the shared one, so that every duration of the app reads the same. */
export const formatDuration = duration;

/** How long ago something was: "just now", "12s ago", "3m 5s ago". */
export function relativeTime(secsAgo: number | null | undefined): string {
  if (bad(secsAgo)) return "never";
  return secsAgo < 5 ? "just now" : `${formatDuration(secsAgo)} ago`;
}

/** Until something happens: "in 18s", or "due" once it is time. */
export function untilTime(secs: number | null | undefined): string {
  if (secs == null || !Number.isFinite(secs)) return dash;
  return secs < 1 ? "due" : `in ${formatDuration(secs)}`;
}

/** A thousands separator for counts. Fixed locale, so that the text is the same everywhere. */
export const count = (n: number) => n.toLocaleString("en-US");

/** Share of `part` in `whole`, in whole percent. `null` for nothing. */
export function percent(part: number, whole: number): number | null {
  return whole > 0 ? Math.round((part / whole) * 100) : null;
}

/** Passed over passed or failed. Cancelled and skipped runs say nothing about the pipeline. */
export function successRate(w: { success: number; failure: number }): number | null {
  return percent(w.success, w.success + w.failure);
}

export const total = (b: { success: number; failure: number; other: number }) => b.success + b.failure + b.other;

/** "+12 more" or "3 fewer" than before, for the caption of a number. */
export function change(now: number, before: number, what: string): string {
  if (now === 0 && before === 0) return `No runs in the ${what} before`;
  const diff = now - before;
  if (diff === 0) return `Same as the ${what} before`;
  return `${diff > 0 ? "+" : "\u2212"}${count(Math.abs(diff))} against the ${what} before`;
}

// --- Charts ---

/** The top of the scale: 1, 2 or 5 times a power of ten, and at least 4 so that one run is small. */
export function niceMax(n: number): number {
  if (n <= 4) return 4;
  const power = 10 ** Math.floor(Math.log10(n));
  return [1, 2, 5, 10].map((m) => m * power).find((v) => v >= n) ?? n;
}

export interface Bar { x: number; segments: { kind: "success" | "failure" | "other"; y: number; h: number }[] }
export const SLOT = 10;
const GAP = 3;

/**
 * Where each bar goes, in a box `slot` wide per bucket and `height` high. The passed runs are
 * at the bottom, then the failed, then the rest. A segment is never thinner than `min`, so that
 * one run in a busy hour can still be seen, and the stack never leaves the box.
 */
export function stackBars(buckets: Bucket[], height: number, max = niceMax(Math.max(0, ...buckets.map(total))), min = 1.5): Bar[] {
  return buckets.map((b, i) => {
    let y = height;
    const segments: Bar["segments"] = [];
    for (const kind of ["success", "failure", "other"] as const) {
      if (!b[kind]) continue;
      const h = Math.min(y, Math.max(min, (b[kind] / max) * height));
      y -= h;
      segments.push({ kind, y, h });
    }
    return { x: i * SLOT + GAP / 2, segments };
  });
}

export const BAR_WIDTH = SLOT - GAP;

/**
 * "14:00": when a bar's hour starts, in the zone given (the browser's, if none). The bars are
 * whole UTC hours, so in a zone that is not a whole number of hours from UTC this says "13:30".
 */
export function hourLabel(t: number, timeZone?: string): string {
  return formatTime(t, { timeZone });
}

/** "Mon 22 Dec". Days are UTC days, because that is how the server cuts them. */
export function dayLabel(t: number): string {
  return new Date(t * 1000).toLocaleDateString("en-GB", { weekday: "short", day: "numeric", month: "short", timeZone: "UTC" });
}

// --- What it all says ---

export type Level = "ok" | "degraded" | "not_ready";
export type Severity = "bad" | "warn" | "info";
export type Area = "server" | "queue" | "runners" | "forges" | "security";
export interface Reason { id: string; area: Area; severity: Severity; title: string; hint: string; to?: string; action?: string }
export interface Status { level: Level; reasons: Reason[] }

/** Free space under which the disk is a problem, in share and in bytes. */
export const DISK_WARN = 0.2;
export const DISK_BAD = 0.1;
export const DISK_MIN_BYTES = 1024 ** 3;
/** How long a run may wait before that is worth a word, in seconds. */
export const QUEUE_WARN = 10 * 60;
export const QUEUE_BAD = 60 * 60;

const failing: Record<string, [string, string]> = {
  database: ["The database does not answer", "Look at the server log. If the disk is full or the file is locked, that is the cause."],
  data_dir: ["The data directory cannot be written", "Check that the volume is mounted, has space, and belongs to the user the server runs as."],
  migrations: ["The database is behind this version", "Restart the server so that it can finish its migrations. Check the log if it does not."],
};

/** Share of the disk that is free, if the server could tell. */
export function diskFree(s: Stats["server"]): number | null {
  return s.disk_total_bytes && s.disk_free_bytes != null ? s.disk_free_bytes / s.disk_total_bytes : null;
}

/**
 * Whether any runner can take a build. One for security checks cannot, nor can one that is not
 * online, is paused, or is dedicated to no project.
 */
// ponytail: not per project or label. A run that no runner matches says so on its own page.
export const canBuild = (runners: Pick<Runner, "status" | "pool" | "restricted" | "projects">[]) =>
  runners.some((r) => r.status === "online" && r.pool === "build" && (!r.restricted || r.projects.length > 0));

/**
 * Turns the numbers into a verdict, and for everything that is wrong, what to do about it.
 * `runners` is the list of them, once it has arrived: the numbers do not say what each takes.
 */
export function deriveStatus(s: Stats, runners?: Parameters<typeof canBuild>[0]): Status {
  const reasons: Reason[] = [];
  const add = (r: Reason) => reasons.push(r);
  const r = s.runners;
  const registered = r.online + r.paused + r.offline + r.outdated;

  if (s.ready.failing) {
    const [title, hint] = failing[s.ready.failing] ?? ["The server is not ready", "Look at the server log."];
    add({ id: "not-ready", area: "server", severity: "bad", title, hint });
  }

  if (registered === 0) {
    const waiting = s.queue.queued > 0;
    add({
      id: "no-runner", area: "runners", severity: waiting ? "bad" : "warn", to: "/mgmt/runners", action: "Add a runner",
      title: waiting ? "Runs are waiting and no runner is registered" : "No runner is registered yet",
      hint: "Create a registration token on the Runners page and register a runner. Nothing can run before that.",
    });
  } else if (r.online === 0) {
    const why = r.paused > 0 ? "Resume a paused runner on the Runners page." : "Check that the runner service is running and can reach this server.";
    add({
      id: "no-runner-online", area: "runners", severity: s.queue.queued > 0 ? "bad" : "warn", to: "/mgmt/runners", action: "See the runners",
      title: "No runner is online", hint: why,
    });
  } else if (r.offline > 0) {
    add({
      id: "runner-offline", area: "runners", severity: "warn", to: "/mgmt/runners",
      title: `${r.offline} ${r.offline === 1 ? "runner is" : "runners are"} not responding`,
      hint: "Check the runner service on that host. Revoke a runner that is gone for good.",
    });
  }
  if (r.online > 0 && runners && !canBuild(runners)) {
    add({
      id: "no-builder", area: "runners", severity: s.queue.queued > 0 ? "bad" : "warn", to: "/mgmt/runners", action: "Add a runner",
      title: "No runner can build",
      hint: "Those online only run security checks, are paused or serve no project. Add a runner for builds, or change one, on the Runners page.",
    });
  }
  if (r.outdated > 0) {
    add({
      id: "runner-outdated", area: "runners", severity: "warn", to: "/mgmt/runners",
      title: `${r.outdated} ${r.outdated === 1 ? "runner speaks" : "runners speak"} an old protocol`,
      hint: "Upgrade the runner to the same release as the server. It takes no work until then.",
    });
  }

  const wait = s.queue.oldest_wait_secs;
  if (wait != null && wait >= QUEUE_WARN) {
    add({
      id: "queue-stuck", area: "queue", severity: wait >= QUEUE_BAD ? "bad" : "warn",
      title: `The oldest run has waited ${formatDuration(wait)}`,
      hint: "A run waits while every runner with its labels is busy, paused or offline. Open the run to see which.",
    });
  }

  for (const f of s.forges.filter((f) => f.connected)) {
    const label = f.name === "github" ? "GitHub" : f.name;
    if (f.paused_secs > 0) {
      add({
        id: `${f.name}-limit`, area: "forges", severity: "warn",
        title: `${label} rate limit: polling is paused for ${formatDuration(f.paused_secs)}`,
        hint: "Nothing is lost. Polling resumes by itself. Fewer repositories or a longer poll interval keep it from coming back.",
      });
    }
    if (f.failing_projects > 0) {
      add({
        id: `${f.name}-failing`, area: "forges", severity: "warn",
        title: `Polling fails for ${f.failing_projects} ${f.failing_projects === 1 ? "repository" : "repositories"}`,
        hint: "Open the project to read the error. A removed app installation or a renamed repository are the usual causes.",
      });
    }
    const quiet = f.last_clean_at != null ? s.now - f.last_clean_at : null;
    if (quiet != null && f.interval_secs > 0 && quiet > f.interval_secs * 3 + 60 && f.paused_secs === 0 && f.failing_projects === 0) {
      add({
        id: `${f.name}-quiet`, area: "forges", severity: "warn",
        title: `No clean poll of ${label} for ${formatDuration(quiet)}`,
        hint: "Look at the server log for 'poll cycle failed'.",
      });
    }
  }

  const free = diskFree(s.server);
  if (free != null) {
    const bytes = s.server.disk_free_bytes ?? 0;
    const severity: Severity | null = free < DISK_BAD || bytes < DISK_MIN_BYTES ? "bad" : free < DISK_WARN ? "warn" : null;
    if (severity) {
      add({
        id: "disk", area: "server", severity,
        title: `The disk has ${formatBytes(bytes)} free (${Math.round(free * 100)}%)`,
        hint: "Runs fail when the disk is full. Free space on the volume of the data directory, or make it larger.",
      });
    }
  }

  if (s.security.lockouts > 0) {
    add({
      id: "lockouts", area: "security", severity: "info", to: "/mgmt/audit",
      title: `${count(s.security.lockouts)} login ${s.security.lockouts === 1 ? "attempt was" : "attempts were"} turned away since the server started`,
      hint: "Someone may be guessing passwords, or a user forgot theirs. The audit log shows which accounts.",
    });
  }

  const level: Level = s.ready.failing ? "not_ready" : reasons.some((x) => x.severity !== "info") ? "degraded" : "ok";
  return { level, reasons };
}

/** How old numbers may get before they count as stale: three refreshes and a little more. */
export const staleAfter = (every = 10) => every * 3 + 5;

/** How the page stands against its own refreshes. `age` is how old the data is, in seconds. */
export function staleness(age: number, failed: boolean, every = 10): "fresh" | "stale" {
  return failed || age > staleAfter(every) ? "stale" : "fresh";
}
