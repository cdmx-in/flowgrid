// Pure helpers for the user pages: free of React and the DOM so that `node --test` can run them.
// Times and durations are time.ts's.
import { formatDate, formatRelative } from "./time.ts"; // .ts: node runs this file in its tests

export interface Agent { browser: string; os: string }

const major = (text: string | undefined) => (text ? /\d{1,3}/.exec(text)?.[0] ?? "" : "");

/** First match of any pattern: `[name, pattern]`. The name is ours, never part of the input. */
function first(ua: string, table: [string, RegExp][]): string {
  for (const [name, pattern] of table) {
    const m = pattern.exec(ua);
    if (m) {
      const version = major(m[1]);
      return version ? `${name} ${version}` : name;
    }
  }
  return "";
}

// Order matters: Edge, Opera and Samsung also say Chrome, and Chrome also says Safari.
const browsers: [string, RegExp][] = [
  ["Edge", /\b(?:Edg|EdgA|EdgiOS|Edge)\/([\d.]+)/],
  ["Opera", /\b(?:OPR|Opera)\/([\d.]+)/],
  ["Samsung Internet", /\bSamsungBrowser\/([\d.]+)/],
  ["Vivaldi", /\bVivaldi\/([\d.]+)/],
  ["Firefox", /\b(?:Firefox|FxiOS)\/([\d.]+)/],
  ["Chrome", /\b(?:Headless)?(?:Chrome|CriOS|Chromium)\/([\d.]+)/],
  ["Safari", /\bVersion\/([\d.]+).*\bSafari\//],
  ["curl", /\bcurl\/([\d.]+)/],
  ["Wget", /\bWget\/([\d.]+)/],
  ["HTTPie", /\bHTTPie\/([\d.]+)/],
  ["Postman", /\bPostmanRuntime\/([\d.]+)/],
  ["Python requests", /\bpython-requests\/([\d.]+)/],
  ["Go HTTP client", /\bGo-http-client\/([\d.]+)/],
];

// Windows 10 and 11 both say "Windows NT 10.0", so only the family is given.
const systems: [string, RegExp][] = [
  ["Windows Phone", /\bWindows Phone\b/],
  ["Windows", /\bWindows NT\b/],
  ["Android", /\bAndroid\s+([\d.]+)/],
  ["Android", /\bAndroid\b/],
  ["iOS", /\b(?:iPhone|iPad|iPod)\b.*?\bOS\s+(\d+)[_\d]*/],
  ["iOS", /\b(?:iPhone|iPad|iPod)\b/],
  ["macOS", /\bMac OS X\b/],
  ["ChromeOS", /\bCrOS\b/],
  ["Linux", /\b(?:Linux|X11)\b/],
  ["FreeBSD", /\bFreeBSD\b/],
];

/**
 * A browser and a system, from a user agent. Only names from the lists above and digits of
 * a version come out, never the text that went in: a hostile string shows as "Unknown browser".
 */
export function parseAgent(ua: string | null | undefined): Agent {
  const text = typeof ua === "string" ? ua.slice(0, 300) : "";
  return { browser: first(text, browsers) || "Unknown browser", os: first(text, systems) };
}

/** "Firefox 130 on Linux", "curl 8", "Unknown browser". */
export function describeAgent(ua: string | null | undefined): string {
  const { browser, os } = parseAgent(ua);
  return os ? `${browser} on ${os}` : browser;
}

/**
 * The server's clock as this page keeps it. The offset is taken ONCE, when an answer arrives,
 * and every later reading adds the time that has passed since: so durations tick. Taking the
 * offset again at each reading would give the answer's own time every time.
 */
export interface ServerClock { offset: number }
export const clockFrom = (serverNow: number, clientMs: number): ServerClock => ({ offset: serverNow - Math.floor(clientMs / 1000) });
/** The server's time now, in epoch seconds, as of `clientMs` on this browser's clock. */
export const serverNow = (clock: ServerClock, clientMs: number): number => Math.floor(clientMs / 1000) + clock.offset;

// ---- The week, as the server counts it: the last seven days, in epoch seconds ----

export const WEEK_SECS = 7 * 24 * 60 * 60;

/** `[since, until]` of "this week" at `now`. The server's `WEEK_SECS`, and no calendar. */
export function weekWindow(now: number): { since: number; until: number } {
  return { since: now - WEEK_SECS, until: now };
}

/** Whether a run made at `created` is in the week. The start belongs to it. */
export function inWeek(created: number, now: number): boolean {
  const { since, until } = weekWindow(now);
  return created >= since && created <= until;
}

/** "22 Dec 2026 to 29 Dec 2026", in the zone chosen. Only the label of the window, not its edges. */
export function weekLabel(now: number): string {
  const { since, until } = weekWindow(now);
  return `${formatDate(since)} to ${formatDate(until)}`;
}

/** "62%", or a dash when nothing finished. */
export function percent(rate: number | null | undefined): string {
  return rate == null || !Number.isFinite(rate) ? "–" : `${Math.round(rate * 100)}%`;
}

/** Under the home page's success rate, which counts builds only. */
export const successLine = (succeeded: number, finished: number) =>
  finished === 0 ? "No build has finished" : `${succeeded} of ${finished} build${finished === 1 ? "" : "s"} succeeded`;

// ---- Run history strips ----

export interface RunMark { run_id: number; number: number; state: string; at: number }

const words: Record<string, string> = {
  success: "succeeded", failure: "failed", timed_out: "timed out", lost: "lost",
  cancelled: "cancelled", skipped: "skipped", running: "running", queued: "queued", pending: "pending",
};
/** The state in plain words. A state this UI does not know shows as it came, as text. */
export const stateWord = (state: string) => words[state] ?? state.replaceAll("_", " ");

/** The marks of a strip: the newest `size`, oldest first, each with its words. */
export function stripMarks(strip: RunMark[], now: number, size = 10): { key: number; state: string; label: string }[] {
  return strip.slice(-size).map((m) => ({
    key: m.run_id,
    state: m.state,
    label: `Run ${m.number}: ${stateWord(m.state)}, ${formatRelative(m.at, now)}`,
  }));
}

/** "Last 3 runs: 2 passed, 1 failed". The text alternative of the whole strip. */
export function stripSummary(strip: RunMark[], size = 10): string {
  const marks = strip.slice(-size);
  if (marks.length === 0) return "No runs yet";
  const counts = new Map<string, number>();
  for (const m of marks) counts.set(m.state, (counts.get(m.state) ?? 0) + 1);
  const parts = [...counts].map(([state, n]) => `${n} ${stateWord(state)}`);
  return `Last ${marks.length} run${marks.length === 1 ? "" : "s"}: ${parts.join(", ")}`;
}

/** The server's source of a project, short: `github.com/acme/app`, not the whole URL. */
export function shortSource(url: string): string {
  return url.replace(/^[a-z+]+:\/\//i, "").replace(/\.git$/, "").replace(/\/+$/, "").replace(/^[^@/]*@/, "");
}

/** Seconds since `since`, never negative. `now` is the server's clock, as the page keeps it. */
export function elapsed(since: number | null | undefined, now: number): number | null {
  return since == null ? null : Math.max(0, Math.floor(now) - since);
}

/**
 * The states in a runner's `status`, which the server writes as a list, "online, paused". A
 * state with a space before it matches nothing: the Paused filter of the table never did.
 */
export const runnerStates = (status: string): string[] => status.split(",").map((s) => s.trim()).filter(Boolean);

/** A size in bytes the way a person reads it: 640 B, 12 KiB, 3.5 MiB. */
export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KiB`;
  const mib = n / (1024 * 1024);
  return `${mib < 10 ? mib.toFixed(1) : Math.round(mib)} MiB`;
}
