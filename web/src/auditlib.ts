// The logic of the audit log and activity pages, free of React and the DOM so that
// `node --test` can run it: values, diffs, filters and their URL, pages, who is "You".

// ---- What the server sends.

export type Tone = "success" | "info" | "warning" | "danger" | "neutral";
export const TONES: readonly Tone[] = ["success", "info", "warning", "danger", "neutral"];

export interface Party {
  kind: string; id: number | null; name: string; exists: boolean; current: string | null;
  /** The name an account has given itself; `name` stays the address the log recorded. A user's only. */
  display?: string | null;
}
export interface Actor extends Party { role: string; is_admin: boolean; via: string; credential_id: number | null }
export type MessagePart =
  | { type: "text"; text: string }
  | { type: "entity"; kind: string; id: number | null; label: string; link: string | null; exists: boolean; current: string | null; display?: string | null }
  | { type: "value"; kind: string; text: string };

/** A row of the audit log or of the event log. The audit-only fields are absent from events. */
export interface LogRow {
  id: number; at: number; at_iso: string; action: string; known: boolean; category: string;
  tone: string; icon: string; actor: Actor; target: Party | null; project: Party | null;
  client_address: string | null; location?: string | null; request_id: string; message: string; message_parts: MessagePart[];
  outcome?: string; error_kind?: string; user_agent?: string; note?: string; change_count?: number;
  changes_omitted?: number; fields?: string[];
  count?: number; last_at?: number; value?: string; duration_secs?: number | null;
}

export interface Change {
  field: string; label: string; format: string; before: string | null; after: string | null;
  is_secret: boolean; before_truncated: boolean; after_truncated: boolean;
}

export interface Paged {
  entries: LogRow[]; next: string | null; prev: string | null; total: number | null;
  total_capped: boolean; page: number; size: number; new_count: number | null;
}

/** The actor acted on their own account (signed in, signed out): a target column would only repeat the actor. */
export const selfTarget = ({ actor, target }: Pick<LogRow, "actor" | "target">) =>
  actor.kind === "user" && target?.kind === "user" && target.exists && actor.id !== null && target.id === actor.id;

// ---- Tones and icons.

export const ICON_NAMES = [
  "user", "user_plus", "user_off", "users", "shield", "shield_alert", "shield_check", "key", "lock",
  "log_in", "log_out", "folder", "folder_plus", "file_code", "settings", "server", "pause", "play", "ban",
  "rocket", "check_circle", "x_circle", "clock", "alert_triangle", "info", "plug", "github", "download", "eye",
  "refresh", "activity", "hash", "history", "wifi", "wifi_off", "trash", "circle", "scissors", "skip",
] as const;

export const toneOf = (t: string): Tone => (TONES as readonly string[]).includes(t) ? (t as Tone) : "neutral";
export const iconOf = (name: string): string => (ICON_NAMES as readonly string[]).includes(name) ? name : "circle";

export const OUTCOMES = ["success", "denied", "failed"] as const;
export const OUTCOME_TONE: Record<string, Tone> = { success: "success", denied: "warning", failed: "danger" };
export const OUTCOME_ICON: Record<string, string> = { success: "check_circle", denied: "ban", failed: "x_circle" };
export const outcomeTone = (o: string): Tone => OUTCOME_TONE[o] ?? "neutral";
export const sentenceCase = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
const CAPITALS: Record<string, string> = { api: "API", sso: "SSO" };
/** A name from the server as it reads inside a line: "session", "SSO", "API token". */
export const spelled = (s: string) => s.split("_").map((w) => CAPITALS[w] ?? w).join(" ");
export const words = (s: string) => sentenceCase(spelled(s));
/** An action's name as words, without its category: "auth.signed_in" is "Signed in", "jenkins.scan.started" is "Scan started". */
export const actionTitle = (action: string) => { const [first = "", ...rest] = action.split("."); return words((rest.length ? rest.join(" ") : first).trim()); };

// ---- Who, in words.

/** What a party is called: an account's own name if it has one, else what the log recorded. */
export const partyName = (p: Pick<Party, "name" | "display">) => p.display || p.name;
/** For a tooltip: the name and the address, where they are two things. */
export const partyTitle = (p: Pick<Party, "name" | "display">) => (p.display ? `${p.display} (${p.name})` : p.name);

/** "You" for the reader, a name for another, "System" and "Runner build-01". */
export function actorLabel(a: Pick<Actor, "kind" | "id" | "name" | "display">, me?: number | null): string {
  if (a.kind === "user" && a.id !== null && a.id === me) return "You";
  if (a.kind === "system") return "System";
  if (a.kind === "anonymous") return "Someone";
  if (a.kind === "runner") return a.name ? `Runner ${a.name}` : "A runner";
  return partyName(a) || "A user";
}

/** "Chrome 159 on Linux" from a user agent. */
export function browserOf(ua: string | undefined): string {
  if (!ua) return "";
  const os = /Windows/.test(ua) ? "Windows" : /Android/.test(ua) ? "Android" : /iPhone|iPad/.test(ua) ? "iOS"
    : /Mac OS X|Macintosh/.test(ua) ? "macOS" : /CrOS/.test(ua) ? "ChromeOS" : /Linux/.test(ua) ? "Linux" : "";
  const pick = (re: RegExp, name: string) => { const m = re.exec(ua); return m ? `${name} ${m[1]!.split(".")[0]}` : ""; };
  const browser = pick(/Edg(?:e|A|iOS)?\/([\d.]+)/, "Edge") || pick(/OPR\/([\d.]+)/, "Opera") || pick(/Firefox\/([\d.]+)/, "Firefox")
    || pick(/(?:Chrome|CriOS|HeadlessChrome)\/([\d.]+)/, "Chrome") || (/Safari\//.test(ua) ? pick(/Version\/([\d.]+)/, "Safari") : "")
    || pick(/^curl\/([\d.]+)/, "curl") || pick(/^([\w-]+)\/[\d.]+/, "").trim();
  const name = /^([\w-]+)\/([\d.]+)/.exec(ua);
  const fallback = browser || (name ? `${name[1]} ${name[2]!.split(".")[0]}` : ua.slice(0, 40));
  return os ? `${fallback} on ${os}` : fallback;
}

// ---- Values.

export function humanDuration(secs: number): string {
  const s0 = Math.max(0, Math.floor(secs));
  const [h, m, s] = [Math.floor(s0 / 3600), Math.floor((s0 % 3600) / 60), s0 % 60];
  if (h > 0) return m > 0 ? `${h} h ${m} min` : `${h} h`;
  if (m > 0) return s > 0 ? `${m} min ${s} s` : `${m} min`;
  return `${s} s`;
}

export function humanBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / 1024 / 1024).toFixed(1)} MiB`;
}

export interface Shown { kind: string; text: string; items?: string[] }

/** A stored value as the field's type says it is shown. `null` is "none". */
export function typedValue(format: string, raw: string | null): Shown {
  if (raw === null) return { kind: "none", text: "(none)" };
  switch (format) {
    case "bool": return { kind: "bool", text: raw === "true" ? "On" : "Off" };
    case "role": return { kind: "role", text: raw };
    case "duration": return { kind: "text", text: Number.isFinite(Number(raw)) && raw !== "" ? humanDuration(Number(raw)) : raw };
    case "bytes": return { kind: "text", text: Number.isFinite(Number(raw)) && raw !== "" ? humanBytes(Number(raw)) : raw };
    case "number": return { kind: "text", text: Number.isFinite(Number(raw)) && raw !== "" ? Number(raw).toLocaleString("en-US") : raw };
    case "list": {
      const items = raw === "" ? [] : raw.split("\n");
      return { kind: "list", text: items.join(", ") || "(empty)", items };
    }
    case "secret": return { kind: "secret", text: "•••• changed" };
    case "long_text": return { kind: "long", text: raw };
    case "diff": return { kind: "long", text: raw };
    default: return { kind: "text", text: raw };
  }
}

/** What a list gained and lost: kept and added in the order of `after`, removed in the order of `before`. */
export function listDiff(before: string | null, after: string | null) {
  const a = before ? before.split("\n") : [];
  const b = after ? after.split("\n") : [];
  return { kept: b.filter((x) => a.includes(x)), added: b.filter((x) => !a.includes(x)), removed: a.filter((x) => !b.includes(x)) };
}

// ---- Differences of text.

export interface DiffLine { kind: "same" | "del" | "add"; text: string; a?: number; b?: number; words?: Span[] }
export interface Span { text: string; changed: boolean }

/** The cells the table of a longest common run may fill. A larger text is shown as replaced. */
// ponytail: a quadratic table, so a pair of texts over ~2000 changed lines each is shown whole.
const CELLS = 4_000_000;

function lcs<T>(a: T[], b: T[]): [number, number][] | null {
  if (a.length * b.length > CELLS) return null;
  const w = b.length + 1;
  const t = new Uint32Array((a.length + 1) * w);
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      t[i * w + j] = a[i] === b[j] ? t[(i + 1) * w + j + 1]! + 1 : Math.max(t[(i + 1) * w + j]!, t[i * w + j + 1]!);
    }
  }
  const out: [number, number][] = [];
  let i = 0, j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) { out.push([i++, j++]); }
    else if (t[(i + 1) * w + j]! >= t[i * w + j + 1]!) i++;
    else j++;
  }
  return out;
}

const linesOf = (s: string) => { const l = s.split("\n"); if (l.length > 1 && l[l.length - 1] === "") l.pop(); return s === "" ? [] : l; };

/** A unified line diff, with the line numbers of both sides. */
export function lineDiff(before: string, after: string): DiffLine[] {
  const a = linesOf(before), b = linesOf(after);
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const ma = a.slice(head, a.length - tail), mb = b.slice(head, b.length - tail);
  const out: DiffLine[] = [];
  for (let i = 0; i < head; i++) out.push({ kind: "same", text: a[i]!, a: i + 1, b: i + 1 });
  const common = lcs(ma, mb);
  let i = 0, j = 0;
  const del = () => { out.push({ kind: "del", text: ma[i]!, a: head + ++i }); };
  const add = () => { out.push({ kind: "add", text: mb[j]!, b: head + ++j }); };
  for (const [ci, cj] of common ?? []) {
    while (i < ci) del();
    while (j < cj) add();
    out.push({ kind: "same", text: ma[i]!, a: head + i + 1, b: head + j + 1 });
    i++; j++;
  }
  while (i < ma.length) del();
  while (j < mb.length) add();
  for (let k = 0; k < tail; k++) out.push({ kind: "same", text: a[a.length - tail + k]!, a: a.length - tail + k + 1, b: b.length - tail + k + 1 });
  return out;
}

const tokens = (s: string) => s.match(/\s+|[\p{L}\p{N}_]+|[^\s\p{L}\p{N}_]/gu) ?? [];

function spans(parts: string[], keep: Set<number>): Span[] {
  const out: Span[] = [];
  parts.forEach((text, i) => {
    const changed = !keep.has(i);
    const last = out[out.length - 1];
    if (last && last.changed === changed) last.text += text; else out.push({ text, changed });
  });
  return out;
}

/** The words that differ between two lines: `old` marks what was removed, `new` what was added. */
export function wordDiff(before: string, after: string): { old: Span[]; new: Span[] } {
  const a = tokens(before), b = tokens(after);
  const common = lcs(a, b);
  if (!common) return { old: [{ text: before, changed: true }], new: [{ text: after, changed: true }] };
  return { old: spans(a, new Set(common.map((c) => c[0]))), new: spans(b, new Set(common.map((c) => c[1]))) };
}

/** `lineDiff`, with the words marked in the lines of a block that was changed line for line. */
export function diffWithWords(before: string, after: string): DiffLine[] {
  return pairWords(lineDiff(before, after));
}

/** Marks the words that differ in each pair of a removed and an added line that stand together. */
export function pairWords(lines: DiffLine[]): DiffLine[] {
  for (let i = 0; i < lines.length; ) {
    if (lines[i]!.kind === "same") { i++; continue; }
    let d = i;
    while (d < lines.length && lines[d]!.kind === "del") d++;
    let e = d;
    while (e < lines.length && lines[e]!.kind === "add") e++;
    const dels = d - i, adds = e - d;
    for (let k = 0; k < Math.min(dels, adds); k++) {
      const w = wordDiff(lines[i + k]!.text, lines[d + k]!.text);
      lines[i + k]!.words = w.old;
      lines[d + k]!.words = w.new;
    }
    i = Math.max(e, i + 1);
  }
  return lines;
}

/** A row of a stored diff: a line, or a gap where lines that did not change are not kept. */
export type StoredRow = DiffLine | { kind: "gap"; skipped: number | null };

/**
 * The unified diff the log stores for a long text (`@@ -a,b +c,d @@` and lines that start with a
 * space, `-` or `+`), as rows with the line numbers of both sides and, between hunks, a gap that
 * says how many lines are not there. Anything else in it is left out.
 */
export function parseStoredDiff(stored: string): { rows: StoredRow[]; added: number; removed: number } {
  const rows: StoredRow[] = [];
  let oldNo = 1, newNo = 1, ends = 1, added = 0, removed = 0, block: DiffLine[] = [];
  const flush = () => { pairWords(block); block = []; };
  for (const line of stored.split("\n")) {
    const head = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (head) {
      flush();
      const at = Number(head[1]);
      // The lines between the last hunk and this one: unchanged, and not kept. After a hunk that
      // was cut short there is no telling, so no count.
      const skipped = at - ends;
      rows.push({ kind: "gap", skipped: skipped > 0 ? skipped : null });
      oldNo = at;
      newNo = Number(head[2]);
      continue;
    }
    const mark = line.charAt(0);
    if (!rows.length || !" -+".includes(mark) || line === "") continue;
    const text = line.slice(1);
    if (mark === " ") { flush(); rows.push({ kind: "same", text, a: oldNo++, b: newNo++ }); ends = oldNo; }
    else if (mark === "-") { const l: DiffLine = { kind: "del", text, a: oldNo++ }; block.push(l); rows.push(l); removed++; ends = oldNo; }
    else { const l: DiffLine = { kind: "add", text, b: newNo++ }; block.push(l); rows.push(l); added++; }
  }
  flush();
  return { rows, added, removed };
}

export type Segment = { fold: false; lines: DiffLine[] } | { fold: true; lines: DiffLine[] };

/** Runs of unchanged lines longer than `2 * context + 1` are folded, with `context` lines kept either side. */
export function fold(lines: DiffLine[], context = 3): Segment[] {
  const show = lines.map((l) => l.kind !== "same");
  const near = show.slice();
  show.forEach((s, i) => { if (s) for (let k = Math.max(0, i - context); k <= Math.min(lines.length - 1, i + context); k++) near[k] = true; });
  const out: Segment[] = [];
  let i = 0;
  while (i < lines.length) {
    let j = i;
    while (j < lines.length && near[j] === near[i]) j++;
    out.push({ fold: !near[i], lines: lines.slice(i, j) });
    i = j;
  }
  // A fold of one or two lines is no saving: show them, with the lines beside them.
  const merged: Segment[] = [];
  for (const s of out) {
    const open = s.fold && s.lines.length < 3 ? { fold: false as const, lines: s.lines } : s;
    const last = merged[merged.length - 1];
    if (last && !last.fold && !open.fold) last.lines = last.lines.concat(open.lines);
    else merged.push({ ...open });
  }
  return merged;
}

// ---- Filters and their URL.

export const SIZES = [10, 25, 50, 100] as const;
export const DEFAULT_SIZE = 25;
export const CAP = 10_000;
export const CATEGORIES = ["auth", "users", "projects", "runners", "runs", "integrations", "settings", "security", "system"];
export const VIAS = ["none", "session", "sso", "api_token", "runner", "system"];
export const ERROR_KINDS = ["wrong_password", "unknown_user", "locked_out", "forbidden", "not_found", "invalid_input", "conflict", "upstream_error", "internal"];
const RANGES = ["15m", "1h", "24h", "7d", "30d", "month", "custom"];
const MAX_SPAN = 366 * 86400;

export interface Filters {
  q: string; category: string; action: string; outcome: string; actor: string; target: string;
  project: string; via: string; error_kind: string;
  /** A preset, "custom", or "" for any time. */
  range: string; from?: number; to?: number;
  sort: "desc" | "asc"; size: number; page: number; cursor: string; dir: "next" | "prev";
}

export const EMPTY: Filters = {
  q: "", category: "", action: "", outcome: "", actor: "", target: "", project: "", via: "", error_kind: "",
  range: "", sort: "desc", size: DEFAULT_SIZE, page: 1, cursor: "", dir: "next",
};

const pick = (v: string | null, ok: (s: string) => boolean) => (v !== null && ok(v) ? v : "");
const int = (v: string | null) => (v !== null && /^\d{1,13}$/.test(v) ? Number(v) : undefined);

/** Reads the query string of the address, whatever is in it. What is not valid is dropped. */
export function parseFilters(search: string): Filters {
  let p: URLSearchParams;
  try { p = new URLSearchParams(search); } catch { return { ...EMPTY }; }
  const f: Filters = { ...EMPTY };
  f.q = (p.get("q") ?? "").replace(/[\u0000-\u001f\u007f]/g, " ").trim().slice(0, 200);
  f.category = pick(p.get("category"), (s) => CATEGORIES.includes(s));
  f.outcome = pick(p.get("outcome"), (s) => (OUTCOMES as readonly string[]).includes(s));
  f.via = pick(p.get("via"), (s) => VIAS.includes(s));
  f.error_kind = pick(p.get("error_kind"), (s) => ERROR_KINDS.includes(s));
  f.action = pick(p.get("action"), (s) => /^[a-z][a-z0-9_.]{0,99}$/.test(s));
  f.actor = pick(p.get("actor"), (s) => /^((user|runner):\d{1,12}|system|anonymous)$/.test(s));
  f.target = pick(p.get("target"), (s) => /^[a-z_]{2,30}:\d{1,12}$/.test(s));
  f.project = pick(p.get("project"), (s) => /^[1-9]\d{0,11}$/.test(s));
  const range = p.get("range");
  if (range !== null && RANGES.includes(range) && range !== "custom") f.range = range;
  if (range === "custom") {
    const [from, to] = [int(p.get("from")), int(p.get("to"))];
    if (from !== undefined && to !== undefined && to > from && to - from <= MAX_SPAN) Object.assign(f, { range: "custom", from, to });
  }
  f.sort = p.get("sort") === "asc" ? "asc" : "desc";
  const size = int(p.get("size"));
  f.size = (SIZES as readonly number[]).includes(size ?? 0) ? size! : DEFAULT_SIZE;
  f.cursor = pick(p.get("cursor"), (s) => /^\d{1,13}\.\d{1,13}$/.test(s));
  f.dir = p.get("dir") === "prev" ? "prev" : "next";
  if (f.cursor) f.page = 1;
  else {
    const page = int(p.get("page")) ?? 1;
    f.page = Math.min(Math.max(1, page), Math.max(1, Math.floor(CAP / f.size)));
  }
  return f;
}

/** The query string of the address for these filters. What is the default is left out. */
export function toSearch(f: Filters): string {
  const p = new URLSearchParams();
  for (const k of ["q", "category", "action", "outcome", "actor", "target", "project", "via", "error_kind"] as const) if (f[k]) p.set(k, f[k]);
  if (f.range) p.set("range", f.range);
  if (f.range === "custom" && f.from !== undefined && f.to !== undefined) { p.set("from", String(f.from)); p.set("to", String(f.to)); }
  if (f.sort !== "desc") p.set("sort", f.sort);
  if (f.size !== DEFAULT_SIZE) p.set("size", String(f.size));
  if (f.cursor) { p.set("cursor", f.cursor); if (f.dir === "prev") p.set("dir", "prev"); }
  else if (f.page > 1) p.set("page", String(f.page));
  const s = p.toString();
  return s ? `?${s}` : "";
}

/** The question for the server. `range` is what the time filter means now. */
export function toApiQuery(f: Filters, range: { from?: number; to?: number }, extra: Record<string, string> = {}): string {
  const p = new URLSearchParams();
  p.set("limit", String(f.size));
  for (const k of ["q", "category", "action", "outcome", "actor", "target", "project", "via", "error_kind"] as const) if (f[k]) p.set(k, f[k]);
  if (range.from !== undefined) p.set("from", String(range.from));
  if (range.to !== undefined) p.set("to", String(range.to));
  if (f.sort === "asc") p.set("sort", "asc");
  if (f.cursor) { p.set("cursor", f.cursor); p.set("direction", f.dir); }
  else if (f.page > 1) p.set("page", String(f.page));
  for (const [k, v] of Object.entries(extra)) p.set(k, v);
  return p.toString();
}

export type FilterKey = "q" | "category" | "action" | "outcome" | "actor" | "target" | "project" | "via" | "error_kind" | "range";
const LABELS: Record<FilterKey, string> = { q: "Search", category: "Category", action: "Action", outcome: "Outcome", actor: "Actor", target: "Target", project: "Project", via: "Signed in by", error_kind: "Error", range: "Time" };

/** The filters that are set, as chips, with words for their values from `say`. */
export function chips(f: Filters, say: (key: FilterKey, value: string) => string = (_, v) => v): { key: FilterKey; label: string }[] {
  const out: { key: FilterKey; label: string }[] = [];
  for (const k of Object.keys(LABELS) as FilterKey[]) {
    const v = f[k] as string;
    if (v) out.push({ key: k, label: `${LABELS[k]}: ${say(k, v)}` });
  }
  return out;
}

/** The filters without one of them. Back to the first page, as every change of a filter is. */
export function without(f: Filters, key: FilterKey): Filters {
  const next: Filters = { ...f, [key]: "", page: 1, cursor: "", dir: "next" };
  if (key === "range") { delete next.from; delete next.to; }
  return next;
}

export const anyFilter = (f: Filters) => chips(f).length > 0;

// ---- Pages.

export const isNumbered = (total: number | null, capped: boolean) => total !== null && !capped && total <= CAP;
export const pageCount = (total: number, size: number) => Math.max(1, Math.ceil(total / size));

/** The first and last row number of a page, 1-based, of `total`. */
export function rowsOf(page: number, size: number, total: number): { first: number; last: number } {
  if (total <= 0) return { first: 0, last: 0 };
  const first = Math.min((page - 1) * size + 1, total);
  return { first, last: Math.min(page * size, total) };
}

/** The numbers a pager shows: first, last, and the pages around the current one. */
export function pageItems(page: number, pages: number): (number | "gap")[] {
  if (pages <= 7) return Array.from({ length: pages }, (_, i) => i + 1);
  const set = new Set([1, 2, pages - 1, pages, page - 1, page, page + 1]);
  const nums = [...set].filter((n) => n >= 1 && n <= pages).sort((a, b) => a - b);
  const out: (number | "gap")[] = [];
  nums.forEach((n, i) => { if (i > 0 && n - nums[i - 1]! > 1) out.push("gap"); out.push(n); });
  return out;
}

const n = (x: number) => x.toLocaleString("en-US");

/** "Showing 26 to 50 of 1,284", or "of 10,000+" when the list is longer than can be counted. */
export function showing(page: number, size: number, total: number | null, capped: boolean, shown: number): string {
  if (total === null) return shown === 0 ? "No entries" : `Showing ${n(shown)} ${shown === 1 ? "entry" : "entries"}`;
  if (total === 0) return "No entries";
  const { first, last } = rowsOf(page, size, total);
  return `Showing ${n(first)} to ${n(last)} of ${n(total)}${capped ? "+" : ""}`;
}

export const resultCount = (total: number | null, capped: boolean) =>
  total === null ? "" : `${n(total)}${capped ? "+" : ""} ${total === 1 && !capped ? "result" : "results"}`;

// ---- Where the pages are.

export interface NavItem { to: string; label: string; icon: string }

/** The sidebar entries of these pages. Only an admin has any. */
export const auditNav = (isAdmin: boolean): NavItem[] =>
  isAdmin ? [{ to: "/mgmt/activity", label: "Activity", icon: "activity" }, { to: "/mgmt/audit", label: "Audit log", icon: "shield_check" }] : [];

export type LogRoute =
  | { page: "audit"; id?: number }
  | { page: "activity"; id?: number }
  | { page: "project-activity"; project: string; id?: number }
  | { page: "redirect"; to: string }
  | { page: "none" };

/** Which of these pages a path is, for this reader; `null` if it is none of them. The server
 * refuses the data to anyone else, so this only decides what is drawn. */
export function logRoute(path: string, isAdmin: boolean): LogRoute | null {
  if (path === "/settings/audit") return isAdmin ? { page: "redirect", to: "/mgmt/audit" } : { page: "none" };
  const admin = /^\/mgmt\/(audit|activity)(?:\/(\d{1,12}))?$/.exec(path);
  if (admin) {
    if (!isAdmin) return { page: "none" };
    const id = admin[2] ? Number(admin[2]) : undefined;
    return admin[1] === "audit" ? { page: "audit", id } : { page: "activity", id };
  }
  const project = /^\/projects\/(\d{1,12})\/activity(?:\/(\d{1,12}))?$/.exec(path);
  if (project) return { page: "project-activity", project: project[1]!, id: project[2] ? Number(project[2]) : undefined };
  return null;
}

/** Where the chain stands for an entry: what the dialog says of its integrity. */
export function chainState(
  row: { id: number },
  chain: { status: string; verified_id: number; broken_id: number | null } | null,
): { state: "verified" | "broken" | "unverified"; text: string } {
  if (!chain) return { state: "unverified", text: "Not checked yet." };
  if (chain.status === "broken" && chain.broken_id !== null && row.id >= chain.broken_id) return { state: "broken", text: `The chain is broken at entry ${chain.broken_id}: this entry cannot be trusted.` };
  if (row.id <= chain.verified_id) return { state: "verified", text: "No break was found when the chain was last checked: its hash and its place in it were as written." };
  return { state: "unverified", text: "Not checked yet. It is newer than the last check." };
}

/** The filters as the export asks for them: a JSON body with the names of the query. */
export function toApiBody(f: Filters, range: { from?: number; to?: number }): Record<string, string | number> {
  const body: Record<string, string | number> = {};
  for (const k of ["q", "category", "action", "outcome", "actor", "target", "project", "via", "error_kind"] as const) {
    if (!f[k]) continue;
    body[k] = k === "project" ? Number(f[k]) : f[k];
  }
  if (range.from !== undefined) body.from = range.from;
  if (range.to !== undefined) body.to = range.to;
  return body;
}
