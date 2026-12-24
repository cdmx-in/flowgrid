// The logic of the Jobs page, free of React and the DOM so that `node --test` can run it.

export type JobState =
  | "queued" | "running" | "success" | "failure"
  | "timed_out" | "cancelled" | "lost" | "skipped";

/** One run of the list `GET /api/v1/runs`, as the server sends it. */
export interface Job {
  id: number; number: number; project_id: number; project: string; state: JobState;
  kind: "manual" | "branch" | "tag" | "pr"; ref_name: string; branch: string; sha: string;
  message: string; author: string; runner_id: number | null; runner: string | null;
  created_at: number; started_at: number | null; finished_at: number | null;
  error: string; waiting: string | null; cancelling: boolean; can_cancel: boolean;
  /** `""`: a build. "security": the server's own check. */
  gate: "" | "security";
}

/** `counts` is null on every page after the first, and when the request asked for `counts=0`. */
export interface JobsReply {
  items: Job[]; next: string | null; counts: Record<string, number> | null; search_capped: boolean;
}

/** Runs that have not ended, and the ones that have. */
export const ACTIVE: JobState[] = ["queued", "running"];
export const ENDED: JobState[] = ["success", "failure", "timed_out", "cancelled", "lost", "skipped"];

export type Tone = "ok" | "bad" | "run" | "queued" | "muted";

/** 16 by 16 line icons, drawn with a stroke. */
export const ICONS = {
  success: "M3 8.5 6.5 12 13 4.5",
  failure: "M4 4l8 8M12 4l-8 8",
  running: "M8 2a6 6 0 1 1-6 6",
  queued: "M5 3v10M11 3v10",
  timedOut: "M8 4v4.5l3 2M8 1.5a6.5 6.5 0 1 0 .01 0",
  cancelled: "M8 1.5a6.5 6.5 0 1 0 .01 0M3.5 12.5l9-9",
  lost: "M5.5 6a2.5 2.5 0 1 1 3.5 2.3c-.7.4-1 .9-1 1.7M8 12.5v.5",
  skipped: "M3 4l5 4-5 4M9 4l5 4-5 4",
  branch: "M5 2.5v11M5 9.5c0-3 6-1.5 6-5M5 2a1 1 0 1 0 .01 0M5 14a1 1 0 1 0 .01 0M11 3.5a1 1 0 1 0 .01 0",
  tag: "M2 8.5V3h5.5L14 9.5 8.5 15zM5 5.5h.01",
  pr: "M4.5 2.5v11M11.5 13.5V8c0-2-1.5-3-3-3M10 3.5 8.5 5 10 6.5M4.5 2a1 1 0 1 0 .01 0M4.5 14a1 1 0 1 0 .01 0M11.5 14a1 1 0 1 0 .01 0",
  hand: "M5 3l8 5-8 5z",
  pending: "M3 8h10",
} as const;

export interface StateView { label: string; tone: Tone; icon: string }

/** The word, the tone and the icon of every state of a run or a step: the one place, for every page. */
const VIEWS: Record<JobState | "pending", StateView> = {
  pending: { label: "Pending", tone: "muted", icon: ICONS.pending },
  queued: { label: "Queued", tone: "queued", icon: ICONS.queued },
  running: { label: "Running", tone: "run", icon: ICONS.running },
  success: { label: "Succeeded", tone: "ok", icon: ICONS.success },
  failure: { label: "Failed", tone: "bad", icon: ICONS.failure },
  timed_out: { label: "Timed out", tone: "bad", icon: ICONS.timedOut },
  cancelled: { label: "Cancelled", tone: "muted", icon: ICONS.cancelled },
  lost: { label: "Lost", tone: "bad", icon: ICONS.lost },
  skipped: { label: "Skipped", tone: "muted", icon: ICONS.skipped },
};

/** A state's word, tone and icon. A state this UI does not know is muted. */
export function stateView(state: string): StateView {
  return VIEWS[state as JobState] ?? { label: state.replace(/_/g, " "), tone: "muted", icon: ICONS.lost };
}

export interface Chip { key: string; label: string; states: JobState[] }

/** The state chips. A chip with no states is "All". */
export const CHIPS: Chip[] = [
  { key: "all", label: "All", states: [] },
  { key: "running", label: "Running", states: ["running"] },
  { key: "queued", label: "Queued", states: ["queued"] },
  { key: "failed", label: "Failed", states: ["failure", "timed_out", "lost"] },
  { key: "succeeded", label: "Succeeded", states: ["success"] },
  { key: "cancelled", label: "Cancelled", states: ["cancelled"] },
  { key: "skipped", label: "Skipped", states: ["skipped"] },
];

/** The colour of a chip: that of its states, and "all" for the chip of every state. */
export const chipTone = (chip: Chip): Tone | "all" => (chip.states.length ? stateView(chip.states[0]!).tone : "all");

export const chipOf = (key: string): Chip => CHIPS.find((c) => c.key === key) ?? CHIPS[0]!;

/** Runs in these states, or in any when none are named, by the server's counts. */
export function sumCounts(counts: Record<string, number>, states: readonly string[]): number {
  return (states.length ? states : Object.keys(counts)).reduce((sum, s) => sum + (counts[s] ?? 0), 0);
}

/** How many runs a chip shows. */
export const chipCount = (chip: Chip, counts: Record<string, number>): number => sumCounts(counts, chip.states);

/** No chip of the first seven holds skipped runs, which are rare: show theirs when there are some. */
export const visibleChips = (counts: Record<string, number>, selected: string): Chip[] =>
  CHIPS.filter((c) => c.key !== "skipped" || selected === "skipped" || (counts.skipped ?? 0) > 0);

/** What the header says: runs going and waiting right now. */
export function summary(counts: Record<string, number>) {
  return { running: counts.running ?? 0, queued: counts.queued ?? 0 };
}

export const KINDS = [
  { key: "", label: "Any trigger" },
  { key: "branch", label: "Push" },
  { key: "pr", label: "Pull request" },
  { key: "tag", label: "Tag" },
  { key: "manual", label: "Manual" },
] as const;

export const RANGES = [
  { key: "", label: "Any time", secs: 0 },
  { key: "1h", label: "Last hour", secs: 3600 },
  { key: "24h", label: "Last 24 hours", secs: 86400 },
  { key: "7d", label: "Last 7 days", secs: 7 * 86400 },
  { key: "30d", label: "Last 30 days", secs: 30 * 86400 },
] as const;

/** What the page filters by. All text, so that it lives in the address as it is. */
export interface Filters {
  state: string; project: string; kind: string; branch: string; runner: string; q: string; range: string;
}

export const NO_FILTERS: Filters = { state: "all", project: "", kind: "", branch: "", runner: "", q: "", range: "" };

const id = (text: string) => (/^[1-9][0-9]{0,15}$/.test(text) ? text : "");

/** The filters of an address's query. Anything it does not understand is no filter. */
export function parseFilters(search: string): Filters {
  const p = new URLSearchParams(search);
  const kind = p.get("kind") ?? "";
  const range = p.get("range") ?? "";
  return {
    state: CHIPS.some((c) => c.key === p.get("state")) ? p.get("state")! : "all",
    project: id(p.get("project") ?? ""),
    runner: id(p.get("runner") ?? ""),
    kind: KINDS.some((k) => k.key === kind) ? kind : "",
    range: RANGES.some((r) => r.key === range) ? range : "",
    branch: (p.get("branch") ?? "").slice(0, 100),
    q: (p.get("q") ?? "").slice(0, 100),
  };
}

/** The query of an address that shows these filters: empty for none, so that the plain page is `/jobs`. */
export function toSearch(f: Filters): string {
  const p = new URLSearchParams();
  for (const key of ["state", "project", "kind", "range", "runner", "branch", "q"] as const) {
    if (f[key] !== NO_FILTERS[key]) p.set(key, f[key]);
  }
  const text = p.toString();
  return text ? "?" + text : "";
}

export const isFiltered = (f: Filters) => toSearch(f) !== "";

/** Where a time range starts, to the minute so that the same view asks the same question. */
export function rangeFrom(range: string, now: number): number | null {
  const secs = RANGES.find((r) => r.key === range)?.secs ?? 0;
  return secs ? Math.floor((now - secs) / 60) * 60 : null;
}

/** The query of `GET /api/v1/runs`. `from` is fixed by the caller: a cursor belongs to its view. */
export function apiQuery(f: Filters, states: readonly string[], from: number | null, extra: Record<string, string> = {}): string {
  const p = new URLSearchParams();
  if (states.length) p.set("state", states.join(","));
  if (f.project) p.set("project", f.project);
  if (f.kind) p.set("kind", f.kind);
  if (f.branch.trim()) p.set("branch", f.branch.trim());
  if (f.runner) p.set("runner", f.runner);
  if (f.q.trim()) p.set("q", f.q.trim());
  if (from !== null) p.set("from", String(from));
  for (const [k, v] of Object.entries(extra)) p.set(k, v);
  return p.toString();
}

/** The states a feed asks for. With no chip chosen, active and finished runs are two lists. */
export const feedStates = (f: Filters, part: "active" | "ended" | "all"): readonly string[] =>
  f.state === "all" ? (part === "active" ? ACTIVE : part === "ended" ? ENDED : []) : chipOf(f.state).states;

export interface Timing { label: string; secs: number; ticking: boolean }

/**
 * How long a run has waited, is running, or took. The one place that decides it. The server
 * sends `started_at` and `finished_at` as null until the schema records them: with no start
 * there is no duration to show, only the time a waiting run has waited since it was made.
 */
export function timing(j: Pick<Job, "state" | "created_at" | "started_at" | "finished_at">, now: number): Timing | null {
  if (j.state === "queued") {
    return { label: "Waiting", secs: now - j.created_at, ticking: true };
  }
  if (j.state === "running") {
    return j.started_at === null ? null : { label: "Running", secs: now - j.started_at, ticking: true };
  }
  if (j.started_at !== null && j.finished_at !== null) {
    return { label: "Took", secs: j.finished_at - j.started_at, ticking: false };
  }
  return null;
}

/** When a run began, as far as the server knows: its start, else when it was made. */
export const began = (j: Pick<Job, "started_at" | "created_at">) => j.started_at ?? j.created_at;

export type TriggerIcon = "branch" | "tag" | "pr" | "hand";

/** What started a run, as an icon, the word to show and a longer one for the tooltip. */
export function trigger(j: Pick<Job, "kind" | "ref_name" | "branch">): { icon: TriggerIcon; text: string; title: string } {
  switch (j.kind) {
    case "branch": return { icon: "branch", text: j.ref_name || j.branch, title: `Push to branch ${j.ref_name || j.branch}` };
    case "tag": return { icon: "tag", text: j.ref_name, title: `Tag ${j.ref_name}` };
    case "pr": return { icon: "pr", text: `#${j.ref_name}`, title: `Pull request #${j.ref_name}${j.branch ? ` from ${j.branch}` : ""}` };
    default: return { icon: "hand", text: "Manual", title: "Started by hand" };
  }
}

export const shortSha = (sha: string) => sha.slice(0, 7);

/** The day a time falls on, `2026-12-22`, for a clock `offsetMin` minutes east of UTC. */
export function dayKey(ts: number, offsetMin: number): string {
  return new Date((ts + offsetMin * 60) * 1000).toISOString().slice(0, 10);
}

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function dayLabel(key: string, today: string): string {
  if (key === today) return "Today";
  const at = Date.parse(key + "T00:00:00Z");
  if (at === Date.parse(today + "T00:00:00Z") - 86400000) return "Yesterday";
  const d = new Date(at);
  const year = key.slice(0, 4) === today.slice(0, 4) ? "" : ` ${d.getUTCFullYear()}`;
  return `${DAYS[d.getUTCDay()]} ${d.getUTCDate()} ${MONTHS[d.getUTCMonth()]}${year}`;
}

export interface Day { key: string; label: string; items: Job[] }

/** Runs under the day they were made, newest day first, in the order they came. */
export function groupByDay(items: Job[], now: number, offsetMin: number): Day[] {
  const today = dayKey(now, offsetMin);
  const days: Day[] = [];
  for (const job of items) {
    const key = dayKey(job.created_at, offsetMin);
    const last = days[days.length - 1];
    if (last?.key === key) last.items.push(job);
    else days.push({ key, label: dayLabel(key, today), items: [job] });
  }
  return days;
}

/** The loaded runs, each replaced by its newer self where the fresh page has it. Nothing moves. */
export function patch(items: Job[], fresh: Job[]): Job[] {
  const by = new Map(fresh.map((j) => [j.id, j]));
  return items.map((j) => by.get(j.id) ?? j);
}

/**
 * How many runs of the fresh first page are not on screen: new ones, and old ones that have just
 * come to match the filters, such as a run cancelled while the list showed its state as queued.
 */
export function unseen(items: Job[], fresh: Job[]): number {
  const shown = new Set(items.map((j) => j.id));
  return fresh.filter((j) => !shown.has(j.id)).length;
}

/** Whether anything on the page counts seconds: only then does the page tick every second. */
export const ticks = (items: Job[], now: number) => items.some((j) => timing(j, now)?.ticking);
