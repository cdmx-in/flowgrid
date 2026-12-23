// Every date and time the app shows comes from here: "22 Dec 2026, 10:29 PM". Built on Intl.DateTimeFormat with
// explicit options and a fixed locale, so that the digits and the month names do not change with the browser's language.
// Times are epoch seconds, as the API sends them. Anything that is not a time is shown as "—".

export interface TimePrefs { zone: "local" | "utc"; hour12: boolean; relative: boolean }
export const defaultTimePrefs: TimePrefs = { zone: "local", hour12: true, relative: true };
export interface Opts { hour12?: boolean; zone?: "local" | "utc"; /** An IANA name such as "Asia/Kolkata": for tests and for a time that belongs to a place. */ timeZone?: string }

export const NONE = "—";
const LOCALE = "en-US";
/** Year 9999. Anything beyond is a mistake, not a date. */
const MAX = 253_402_300_799;

// ---- the preferences: one small store, so that a page that edits them updates every page at once

const KEY = "millgate.prefs.time";
const listeners = new Set<() => void>();
let current: TimePrefs | undefined;

/** What was stored, made safe to use. A value of the wrong kind falls back to its default. */
export function sanitizeTimePrefs(raw: unknown): TimePrefs {
  let r: unknown = raw;
  if (typeof r === "string") { try { r = JSON.parse(r); } catch { return { ...defaultTimePrefs }; } }
  const o = r && typeof r === "object" ? (r as Record<string, unknown>) : {};
  return {
    zone: o.zone === "utc" || o.zone === "local" ? o.zone : defaultTimePrefs.zone,
    hour12: typeof o.hour12 === "boolean" ? o.hour12 : defaultTimePrefs.hour12,
    relative: typeof o.relative === "boolean" ? o.relative : defaultTimePrefs.relative,
  };
}
const store = () => (typeof localStorage === "undefined" ? undefined : localStorage);
export function getTimePrefs(): TimePrefs {
  if (!current) {
    let raw: string | null = null;
    try { raw = store()?.getItem(KEY) ?? null; } catch { /* storage refused */ }
    current = sanitizeTimePrefs(raw);
  }
  return current;
}
export function setTimePrefs(patch: Partial<TimePrefs>) {
  current = sanitizeTimePrefs({ ...getTimePrefs(), ...patch });
  try { store()?.setItem(KEY, JSON.stringify(current)); } catch { /* the choice lasts until the page is closed */ }
  listeners.forEach((l) => l());
}
export function subscribeTimePrefs(listener: () => void): () => void {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}
/** For tests: forget what was read. */
export const resetTimePrefs = () => { current = undefined; };

// ---- formatting

const formats = new Map<string, Intl.DateTimeFormat>();
function parts(epoch: number, opts: Opts, fields: Intl.DateTimeFormatOptions): Record<string, string> {
  const prefs = getTimePrefs();
  const timeZone = opts.timeZone ?? ((opts.zone ?? prefs.zone) === "utc" ? "UTC" : undefined);
  const hour12 = opts.hour12 ?? prefs.hour12;
  const options: Intl.DateTimeFormatOptions = { ...fields, timeZone };
  if (fields.hour) options.hourCycle = hour12 ? "h12" : "h23";
  const key = JSON.stringify(options);
  let f = formats.get(key);
  if (!f) formats.set(key, (f = new Intl.DateTimeFormat(LOCALE, options)));
  const out: Record<string, string> = {};
  for (const p of f.formatToParts(epoch * 1000)) out[p.type] = p.value;
  return out;
}
/** A time is after 1970: a 0 from the API means "never", not midnight of 1 January 1970. */
const valid = (t: unknown): t is number => typeof t === "number" && Number.isFinite(t) && t > 0 && t <= MAX;

const dateOf = (p: Record<string, string>) => `${p.day} ${p.month} ${p.year}`;
const clock = (p: Record<string, string>, seconds: boolean, hour12: boolean) =>
  `${hour12 ? p.hour : p.hour!.padStart(2, "0")}:${p.minute}${seconds ? `:${p.second}` : ""}${hour12 ? ` ${(p.dayPeriod ?? "").toUpperCase()}` : ""}`;
const is12 = (opts: Opts) => opts.hour12 ?? getTimePrefs().hour12;
const DATE = { day: "numeric", month: "short", year: "numeric" } as const;
const TIME = { hour: "numeric", minute: "2-digit" } as const;
const TIME_S = { hour: "numeric", minute: "2-digit", second: "2-digit" } as const;

/** "22 Dec 2026" */
export function formatDate(t: number | null | undefined, opts: Opts = {}): string {
  return valid(t) ? dateOf(parts(t, opts, DATE)) : NONE;
}
/** "10:29 PM", or "22:29" in 24-hour mode */
export function formatTime(t: number | null | undefined, opts: Opts = {}): string {
  return valid(t) ? clock(parts(t, opts, TIME), false, is12(opts)) : NONE;
}
/** "10:29:28 PM" */
export function formatTimeSeconds(t: number | null | undefined, opts: Opts = {}): string {
  return valid(t) ? clock(parts(t, opts, TIME_S), true, is12(opts)) : NONE;
}
/** "22 Dec 2026, 10:29 PM" */
export function formatDateTime(t: number | null | undefined, opts: Opts = {}): string {
  if (!valid(t)) return NONE;
  const p = parts(t, opts, { ...DATE, ...TIME });
  return `${dateOf(p)}, ${clock(p, false, is12(opts))}`;
}
/** The whole of it, for a tooltip: "22 Dec 2026, 10:29:28 PM IST". */
export function formatExact(t: number | null | undefined, opts: Opts = {}): string {
  if (!valid(t)) return NONE;
  const p = parts(t, opts, { ...DATE, ...TIME_S, timeZoneName: "short" });
  return `${dateOf(p)}, ${clock(p, true, is12(opts))} ${p.timeZoneName ?? ""}`.trim();
}
/** "IST", "UTC" or "GMT+5:30": the zone the times are shown in. */
export function zoneLabel(opts: Opts = {}, at = Date.now() / 1000): string {
  return parts(at, opts, { timeZoneName: "short" }).timeZoneName ?? "";
}

const relative = new Intl.RelativeTimeFormat(LOCALE, { numeric: "always" });
/** "4 minutes ago", "in 2 hours", "just now"; the date itself after 7 days. */
export function formatRelative(t: number | null | undefined, now = Date.now() / 1000, opts: Opts = {}): string {
  if (!valid(t) || !Number.isFinite(now)) return NONE;
  const s = now - t;
  const a = Math.abs(s), sign = s >= 0 ? -1 : 1;
  if (a < 45) return "just now";
  if (a >= 7 * 86_400) return formatDate(t, opts);
  if (a < 3_600) return relative.format(sign * Math.max(1, Math.floor(a / 60)), "minute");
  if (a < 86_400) return relative.format(sign * Math.floor(a / 3_600), "hour");
  return relative.format(sign * Math.floor(a / 86_400), "day");
}

/** "3 min 12 s", "45 s", "1 h 5 min", "2 d 3 h": the two largest units that are not zero. */
export function formatDuration(seconds: number | null | undefined): string {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds < 0 || seconds > 1e10) return NONE;
  let s = Math.floor(seconds);
  const d = Math.floor(s / 86_400); s -= d * 86_400;
  const h = Math.floor(s / 3_600); s -= h * 3_600;
  const m = Math.floor(s / 60); s -= m * 60;
  if (d) return h ? `${d} d ${h} h` : `${d} d`;
  if (h) return m ? `${h} h ${m} min` : `${h} h`;
  if (m) return s ? `${m} min ${s} s` : `${m} min`;
  return `${s} s`;
}

/** "22 Dec 2026, 10:00 PM to 11:00 PM"; the date again when the end is on another day. */
export function formatRange(start: number | null | undefined, end: number | null | undefined, opts: Opts = {}): string {
  if (!valid(start) || !valid(end)) return NONE;
  const a = parts(start, opts, { ...DATE, ...TIME }), b = parts(end, opts, { ...DATE, ...TIME });
  const h12 = is12(opts);
  return dateOf(a) === dateOf(b)
    ? `${dateOf(a)}, ${clock(a, false, h12)} to ${clock(b, false, h12)}`
    : `${dateOf(a)}, ${clock(a, false, h12)} to ${dateOf(b)}, ${clock(b, false, h12)}`;
}

/** An epoch for `<time datetime>`: "2026-12-22T16:59:28.000Z". */
export const isoOf = (t: number | null | undefined) => (valid(t) ? new Date(t * 1000).toISOString() : undefined);
