// Times for the audit log and the activity pages: a 12-hour clock in the reader's zone,
// English words, no library. Self-contained so that `node --test` can import it.
//
// The names and signatures match the shared `time.ts` another branch adds, so that one import
// line is all it takes to swap:
//   formatDateTime(secs, opts?)  "22 Dec 2026, 10:29 PM", with `seconds` and `zoneName`
//                                "22 Dec 2026, 10:29:28 PM IST"
//   formatTime(secs, opts?)      "10:29 PM"
//   formatRelative(secs, now?)   "4 minutes ago"
//   formatRange(from, to, opts?) "22 Dec 2026, 10:00 PM to 11:00 PM"
// `secs` is seconds since the epoch. `opts.zone` is an IANA zone ("UTC" for UTC), by default
// the reader's own. An unusable time gives "Unknown time" and never throws.
import {
  formatDate as sharedDate, formatDateTime as sharedDateTime, formatExact, formatTime as sharedTime,
  formatTimeSeconds as sharedTimeSeconds, NONE, zoneLabel,
} from "./time.ts"; // .ts: node runs this file in its tests

export interface TimeOpts {
  zone?: string;
  seconds?: boolean;
  /** Add the zone's short name: "IST", "GMT+5:30", "UTC". */
  zoneName?: boolean;
  /** The language of the zone's name. Months and AM/PM are always English. */
  locale?: string;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const UNKNOWN = "Unknown time";

const clocks = new Map<string, Intl.DateTimeFormat>();
function clock(zone: string | undefined): Intl.DateTimeFormat {
  const key = zone ?? "";
  let f = clocks.get(key);
  if (!f) {
    f = new Intl.DateTimeFormat("en-US", {
      timeZone: zone, hourCycle: "h23", year: "numeric", month: "numeric", day: "numeric",
      hour: "numeric", minute: "numeric", second: "numeric",
    });
    clocks.set(key, f);
  }
  return f;
}

export interface Wall { year: number; month: number; day: number; hour: number; minute: number; second: number }

/** The wall clock of `secs` in `zone`, or null for a time that is none. */
export function wall(secs: number, zone?: string): Wall | null {
  if (typeof secs !== "number" || !Number.isFinite(secs) || Math.abs(secs) > 8.64e12) return null;
  const out: Record<string, number> = {};
  try {
    for (const p of clock(zone).formatToParts(new Date(secs * 1000))) if (p.type !== "literal") out[p.type] = Number(p.value);
  } catch {
    return null; // an unknown zone
  }
  const { year, month, day, hour, minute, second } = out;
  if ([year, month, day, hour, minute, second].some((n) => n === undefined || Number.isNaN(n))) return null;
  return { year: year!, month: month!, day: day!, hour: hour! % 24, minute: minute!, second: second! };
}

const two = (n: number) => String(n).padStart(2, "0");
const dateText = (w: Wall) => `${w.day} ${MONTHS[w.month - 1]} ${w.year}`;

/** 0 is "12 AM" and 12 is "12 PM". */
export function twelve(hour: number): { hour: number; ampm: "AM" | "PM" } {
  return { hour: hour % 12 || 12, ampm: hour < 12 ? "AM" : "PM" };
}

const done = (text: string) => (text === NONE ? UNKNOWN : text);
/** A zone that does not exist makes the shared formatter throw: here it is an unknown time. */
const safe = (f: () => string): string => {
  try { return f(); } catch { return UNKNOWN; }
};

/** "10:29 PM". The shared formatter (time.ts), in the zone asked for, or in the reader's. */
export function formatTime(secs: number, o: TimeOpts = {}): string {
  return safe(() => formatTimeOf(secs, o));
}
function formatTimeOf(secs: number, o: TimeOpts): string {
  const opts = { timeZone: o.zone, hour12: true };
  const text = o.seconds ? sharedTimeSeconds(secs, opts) : sharedTime(secs, opts);
  return done(text) === UNKNOWN || !o.zoneName ? done(text) : `${text} ${zoneLabel(opts, secs)}`;
}

/** "22 Dec 2026, 10:29 PM". */
export function formatDateTime(secs: number, o: TimeOpts = {}): string {
  return safe(() => formatDateTimeOf(secs, o));
}
function formatDateTimeOf(secs: number, o: TimeOpts): string {
  const opts = { timeZone: o.zone, hour12: true };
  if (o.seconds && o.zoneName) return done(formatExact(secs, opts));
  if (o.seconds) {
    const text = sharedTimeSeconds(secs, opts);
    return text === NONE ? UNKNOWN : `${sharedDate(secs, opts)}, ${text}`;
  }
  const text = sharedDateTime(secs, opts);
  return text === NONE || !o.zoneName ? done(text) : `${text} ${zoneLabel(opts, secs)}`;
}

/** "22 Dec 2026". */
export function formatDate(secs: number, o: TimeOpts = {}): string {
  return safe(() => done(sharedDate(secs, { timeZone: o.zone })));
}

/** "just now", "4 minutes ago", "in 3 hours", "yesterday"; a date from a month on. */
export function formatRelative(secs: number, now: number = Date.now() / 1000): string {
  if (typeof secs !== "number" || !Number.isFinite(secs) || !Number.isFinite(now)) return UNKNOWN;
  const diff = Math.round(now - secs);
  const abs = Math.abs(diff);
  const say = (n: number, unit: string) => {
    const words = `${n} ${unit}${n === 1 ? "" : "s"}`;
    return diff >= 0 ? `${words} ago` : `in ${words}`;
  };
  // A clock a few seconds off is not the future: both ways, this is now.
  if (abs < 45) return "just now";
  if (abs < 90) return diff >= 0 ? "a minute ago" : "in a minute";
  if (abs < 45 * 60) return say(Math.round(abs / 60), "minute");
  if (abs < 90 * 60) return diff >= 0 ? "an hour ago" : "in an hour";
  if (abs < 22 * 3600) return say(Math.round(abs / 3600), "hour");
  if (abs < 36 * 3600) return diff >= 0 ? "yesterday" : "tomorrow";
  if (abs < 30 * 86400) return say(Math.round(abs / 86400), "day");
  return formatDate(secs);
}

/** "22 Dec 2026, 10:00 PM to 11:00 PM": the day once when both ends are in it. */
export function formatRange(from: number | undefined, to: number | undefined, o: TimeOpts = {}): string {
  const a = from === undefined ? null : wall(from, o.zone);
  const b = to === undefined ? null : wall(to, o.zone);
  if (a && b) {
    const sameDay = a.year === b.year && a.month === b.month && a.day === b.day;
    return `${formatDateTime(from!, o)} to ${sameDay ? formatTime(to!, o) : formatDateTime(to!, o)}`;
  }
  if (a) return `Since ${formatDateTime(from!, o)}`;
  if (b) return `Until ${formatDateTime(to!, o)}`;
  return "Any time";
}

// ---- Ranges the filters offer.

export const PRESETS = [
  { id: "15m", label: "Last 15 minutes", secs: 15 * 60 },
  { id: "1h", label: "Last hour", secs: 3600 },
  { id: "24h", label: "Last 24 hours", secs: 86400 },
  { id: "7d", label: "Last 7 days", secs: 7 * 86400 },
  { id: "30d", label: "Last 30 days", secs: 30 * 86400 },
  { id: "month", label: "This month", secs: 0 },
  { id: "custom", label: "Custom range", secs: 0 },
] as const;
export type RangeId = (typeof PRESETS)[number]["id"];
export const RANGE_IDS: readonly string[] = PRESETS.map((p) => p.id);
/** The longest span a custom range may cover. */
export const MAX_SPAN = 366 * 86400;

/** The offset of `zone` from UTC at `secs`, in seconds. */
function offset(secs: number, zone?: string): number {
  const w = wall(secs, zone);
  return w ? Date.UTC(w.year, w.month - 1, w.day, w.hour, w.minute, w.second) / 1000 - Math.floor(secs) : 0;
}

/** The instant at which the wall clock of `zone` shows this. A time that was skipped by a
 * change to summer time lands on the instant after the skip. */
export function wallToEpoch(year: number, month: number, day: number, hour: number, minute: number, zone?: string): number {
  const guess = Date.UTC(year, month - 1, day, hour, minute) / 1000;
  const first = guess - offset(guess, zone);
  const second = guess - offset(first, zone);
  const w = wall(second, zone);
  return w && w.hour === hour && w.minute === minute ? second : first;
}

/** The first moment of the month `secs` is in. */
export function monthStart(secs: number, zone?: string): number {
  const w = wall(secs, zone);
  return w ? wallToEpoch(w.year, w.month, 1, 0, 0, zone) : secs;
}

/** What a preset means now. A custom range is not one: its ends are in the URL. */
export function presetRange(id: string, now: number, zone?: string): { from?: number; to?: number } {
  if (id === "month") return { from: monthStart(now, zone) };
  const p = PRESETS.find((x) => x.id === id && x.secs > 0);
  return p ? { from: Math.floor(now) - p.secs } : {};
}

export interface Fields { date: string; hour: number; minute: number; ampm: "AM" | "PM" }

/** The fields of the custom range for a time. */
export function splitLocal(secs: number, zone?: string): Fields | null {
  const w = wall(secs, zone);
  if (!w) return null;
  const t = twelve(w.hour);
  return { date: `${w.year}-${two(w.month)}-${two(w.day)}`, hour: t.hour, minute: w.minute, ampm: t.ampm };
}

/** The time the fields of the custom range say, or null if they say none. */
export function composeLocal(f: Fields, zone?: string): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(f.date);
  if (!m || !Number.isInteger(f.hour) || !Number.isInteger(f.minute)) return null;
  const [year, month, day] = [Number(m[1]), Number(m[2]), Number(m[3])];
  if (f.hour < 1 || f.hour > 12 || f.minute < 0 || f.minute > 59 || month < 1 || month > 12 || day < 1) return null;
  if (day > new Date(Date.UTC(year, month, 0)).getUTCDate()) return null;
  const hour = (f.hour % 12) + (f.ampm === "PM" ? 12 : 0);
  return wallToEpoch(year, month, day, hour, f.minute, zone);
}

/** Why a custom range cannot be used, or null. */
export function validateRange(from: number | undefined, to: number | undefined): string | null {
  if (from === undefined || to === undefined) return "Give both a start and an end.";
  if (!Number.isFinite(from) || !Number.isFinite(to)) return "That is not a time.";
  if (to <= from) return "The end must be after the start.";
  if (to - from > MAX_SPAN) return "The range is longer than a year. Pick a shorter one.";
  return null;
}

/** "Today", "Yesterday", or "Mon, 21 Dec 2026": the day of `secs` as the reader names it. */
export function dayLabel(secs: number, now: number, zone?: string): string {
  const w = wall(secs, zone), n = wall(now, zone);
  if (!w || !n) return UNKNOWN;
  const key = (x: Wall) => x.year * 10000 + x.month * 100 + x.day;
  if (key(w) === key(n)) return "Today";
  const y = wall(now - 86400, zone);
  if (y && key(w) === key(y)) return "Yesterday";
  const day = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][new Date(Date.UTC(w.year, w.month - 1, w.day)).getUTCDay()];
  return `${day}, ${dateText(w)}`;
}
