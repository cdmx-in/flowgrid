// The logic of the Jenkins migration wizard, free of React so that `node --test` can run it.
// The types are the server's JSON, nothing more.
import { formatDateTime } from "./time.ts"; // .ts: node runs this file in its tests

export type Kind =
  | "freestyle" | "declarative_pipeline" | "scripted_pipeline" | "pipeline_scm"
  | "multibranch" | "folder" | "matrix" | "other";
export type Class = "ready" | "ready_with_notes" | "partial" | "manual";
export type JobStatus = "not_started" | "draft_ready" | "imported" | "needs_manual_work";
export type Severity = "info" | "warn" | "blocker" | "fatal";
export type Tone = "ok" | "note" | "warn" | "bad" | "muted" | "info";

export interface Scan {
  state: "running" | "done" | "failed";
  phase: "listing" | "analysing" | "saving" | "";
  done: number; total: number; requests: number; error: string;
  started_at: number; finished_at: number | null;
}
export interface JenkinsConnection {
  id: number; name: string; url: string; user: string; has_token: boolean; allow_plain_http: boolean;
  has_ca: boolean; jobs: number; imported: number; scan: Scan | null;
}
export interface Finding {
  code: string; severity: Severity; title: string; explain: string; suggestion: string;
  line: number | null; preview: string | null;
}
export interface JenkinsJob {
  id: number; path: string; kind: Kind; class: Class; status: JobStatus; disabled: boolean;
  scm_url: string; labels: string[]; suggested_labels: string[]; plugins: string[]; findings: Finding[];
  project_id: number | null; has_draft: boolean; draft_edited: boolean; placeholder_image: boolean;
}
export interface JobDetail extends JenkinsJob { draft: string; facts: { label: string; value: string }[] }
export interface Summary {
  version: string; scanned_at: number; jobs: number;
  kinds: Record<string, number>; classes: Record<string, number>; statuses: Record<string, number>;
  plugins: { name: string; jobs: number }[]; labels: { name: string; jobs: number }[];
  nodes: { name: string; labels: string[]; executors: number; online: boolean }[];
  jobs_with_credentials: number; jobs_with_secrets: number;
  top_findings: { code: string; jobs: number }[];
}
export interface JobsData { summary: Summary; jobs: JenkinsJob[] }
export interface TestResult {
  version: string; user: string; full_name: string; anonymous: boolean;
  permissions: { key: "jobs" | "nodes" | "plugins"; label: string; ok: boolean }[];
}
export type Action = "create" | "already_imported" | "name_taken" | "no_draft" | "invalid_draft" | "needs_acknowledgement";
export type Flag = "no_source" | "placeholder_image" | "possible_secret" | "secret_redacted";
export interface PlanItem {
  job_id: number; path: string; action: Action; project_name: string; repo_url: string; labels: string[];
  steps: number; flags: Flag[]; project_id: number | null; reason: string;
}
export interface Plan { dry_run: boolean; plan: string; will_create: number; created: number; items: PlanItem[] }

/** What the plan was made for: applying is only allowed for exactly this selection. */
/** `ack`: the jobs whose secret text the admin agreed to have removed when the preview was made. */
export interface Preview { plan: Plan; ids: number[]; ack: number[] }

// ---- words ----

export const kindLabel: Record<string, string> = {
  freestyle: "Freestyle", declarative_pipeline: "Declarative pipeline", scripted_pipeline: "Scripted pipeline",
  pipeline_scm: "Pipeline from SCM", multibranch: "Multibranch", folder: "Folder", matrix: "Matrix", other: "Other",
};
export const classLabel: Record<string, string> = {
  ready: "Ready", ready_with_notes: "Ready with notes", partial: "Partial", manual: "Manual",
};
export const classTone: Record<string, Tone> = { ready: "ok", ready_with_notes: "note", partial: "warn", manual: "bad" };
export const statusLabel: Record<string, string> = {
  not_started: "Not started", draft_ready: "Draft ready", imported: "Imported", needs_manual_work: "Needs manual work",
};
export const statusTone: Record<string, Tone> = { not_started: "muted", draft_ready: "info", imported: "ok", needs_manual_work: "bad" };
export const severityLabel: Record<Severity, string> = { info: "Info", warn: "Warning", blocker: "Blocker", fatal: "Cannot convert" };
export const severityTone: Record<Severity, Tone> = { info: "info", warn: "warn", blocker: "bad", fatal: "bad" };
const severityRank: Record<Severity, number> = { info: 0, warn: 1, blocker: 2, fatal: 3 };
export const actionLabel: Record<Action, string> = {
  create: "Create", already_imported: "Already imported", name_taken: "Name taken", no_draft: "No draft", invalid_draft: "Invalid draft",
  needs_acknowledgement: "Has secret text",
};
export const actionTone: Record<Action, Tone> = {
  create: "ok", already_imported: "muted", name_taken: "warn", no_draft: "bad", invalid_draft: "bad", needs_acknowledgement: "warn",
};
export const flagLabel: Record<Flag, string> = {
  no_source: "No source: add it later", placeholder_image: "Choose an image", possible_secret: "Possible secret in a script",
  secret_redacted: "Secret text removed",
};


const sentence = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** Words of a finding code that are not spelled like other words. */
const spelled: Record<string, string> = { scm: "SCM", https: "HTTPS", github: "GitHub", dockerfile: "Dockerfile" };

/** `unsupported_plugin:foo` is "Unsupported plugin: foo". */
export function findingLabel(code: string): string {
  const [group, ...rest] = code.split(":");
  const arg = rest.join(":");
  const words = sentence((group ?? "").split("_").map((w) => spelled[w] ?? w).join(" "));
  return arg ? `${words}: ${arg}` : words;
}

/** The part of a code before the colon: `credentials_binding:string` groups under `credentials_binding`. */
export const findingGroup = (code: string): string => code.split(":")[0] ?? code;

export const worst = (findings: Finding[]): Severity | null =>
  findings.reduce<Severity | null>((w, f) => (w === null || severityRank[f.severity] > severityRank[w] ? f.severity : w), null);

/** The marker the server adds after the 200 findings it lists for one job. */
export const MORE = "more_findings";
/** The findings that are listed, without the marker that says there are more. */
export const listed = (findings: Finding[]): Finding[] => findings.filter((f) => f.code !== MORE);
/** "3 findings", or "200+ findings" when the server cut the list. */
export function findingCount(findings: Finding[]): string {
  const n = listed(findings).length;
  return `${n}${n < findings.length ? "+" : ""} ${n === 1 ? "finding" : "findings"}`;
}

/** Worst first, then by line, so that the cause of a "manual" is on top. The "more" marker is always last. */
export const sortFindings = (findings: Finding[]): Finding[] =>
  [...findings].sort((a, b) => Number(a.code === MORE) - Number(b.code === MORE) || severityRank[b.severity] - severityRank[a.severity] || (a.line ?? 0) - (b.line ?? 0) || a.code.localeCompare(b.code));

/** The distinct findings of the loaded jobs with how many jobs have each, most common first. */
export function findingCodes(jobs: JenkinsJob[]): { code: string; jobs: number }[] {
  const count = new Map<string, number>();
  for (const j of jobs) for (const code of new Set(j.findings.map((f) => f.code))) count.set(code, (count.get(code) ?? 0) + 1);
  return [...count].map(([code, n]) => ({ code, jobs: n })).sort((a, b) => b.jobs - a.jobs || a.code.localeCompare(b.code));
}

export const hasCode = (job: JenkinsJob, group: string) => job.findings.some((f) => findingGroup(f.code) === group);
export const secretLines = (job: JenkinsJob) => job.findings.filter((f) => findingGroup(f.code) === "possible_secret");

// ---- filters ----

/** Each list is "any of these", and an empty list is "any". */
export interface Filters { cls: string[]; kind: string[]; status: string[]; code: string[]; search: string }
export const noFilters: Filters = { cls: [], kind: [], status: [], code: [], search: "" };
export const filtered = (f: Filters) => f.cls.length + f.kind.length + f.status.length + f.code.length > 0 || f.search.trim() !== "";
export const toggleIn = (list: string[], value: string) => (list.includes(value) ? list.filter((v) => v !== value) : [...list, value]);

/** Every word of the search must appear in the path, labels, plugins, repository or a finding code. */
export function matches(job: JenkinsJob, f: Filters): boolean {
  if (f.cls.length && !f.cls.includes(job.class)) return false;
  if (f.kind.length && !f.kind.includes(job.kind)) return false;
  if (f.status.length && !f.status.includes(job.status)) return false;
  if (f.code.length && !job.findings.some((x) => f.code.includes(x.code))) return false;
  const words = f.search.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return true;
  const hay = [job.path, job.scm_url, ...job.labels, ...job.suggested_labels, ...job.plugins, ...job.findings.map((x) => x.code)]
    .join("\n").toLowerCase();
  return words.every((w) => hay.includes(w));
}

export const filterJobs = (jobs: JenkinsJob[], f: Filters): JenkinsJob[] => jobs.filter((j) => matches(j, f));

export interface Opt { value: string; label: string; description?: string; count?: number }
export const countBy = (jobs: JenkinsJob[], key: (j: JenkinsJob) => string): Record<string, number> => {
  const out: Record<string, number> = {};
  for (const j of jobs) out[key(j)] = (out[key(j)] ?? 0) + 1;
  return out;
};
/** The options of a filter: every known value, with how many jobs have it. */
export const optionsOf = (labels: Record<string, string>, counts: Record<string, number>, hints: Record<string, string> = {}): Opt[] =>
  Object.entries(labels).map(([value, label]) => ({ value, label, count: counts[value] ?? 0, description: hints[value] }));
export const codeOptions = (jobs: JenkinsJob[]): Opt[] =>
  findingCodes(jobs).map((c) => ({ value: c.code, label: findingLabel(c.code), count: c.jobs }));
export const classHint: Record<string, string> = {
  ready: "Converts as it is", ready_with_notes: "Converts, with things to know", partial: "Part converts, the rest is manual", manual: "Needs a rewrite by hand",
};

// ---- sorting and pages ----

export type SortKey = "path" | "kind" | "class" | "findings" | "status";
export interface Sort { key: SortKey; dir: "asc" | "desc" }
const classRank: Record<string, number> = { ready: 0, ready_with_notes: 1, partial: 2, manual: 3 };
const statusRank: Record<string, number> = { not_started: 0, draft_ready: 1, imported: 2, needs_manual_work: 3 };

/** A sorted copy. Ties fall back to the path, so that the order never jumps about. */
export function sortBy(jobs: JenkinsJob[], s: Sort): JenkinsJob[] {
  const value = (j: JenkinsJob): string | number =>
    s.key === "path" ? j.path.toLowerCase() : s.key === "kind" ? (kindLabel[j.kind] ?? j.kind)
      : s.key === "class" ? (classRank[j.class] ?? 9) : s.key === "findings" ? listed(j.findings).length : (statusRank[j.status] ?? 9);
  const sign = s.dir === "asc" ? 1 : -1;
  return [...jobs].sort((a, b) => {
    const x = value(a), y = value(b);
    const c = typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y));
    return c * sign || a.path.toLowerCase().localeCompare(b.path.toLowerCase()) || a.id - b.id;
  });
}
/** A click on a header: the same column flips, a new one starts ascending (findings: most first). */
export const nextSort = (cur: Sort, key: SortKey): Sort =>
  cur.key === key ? { key, dir: cur.dir === "asc" ? "desc" : "asc" } : { key, dir: key === "findings" ? "desc" : "asc" };
export const ariaSort = (cur: Sort, key: SortKey): "ascending" | "descending" | "none" =>
  cur.key !== key ? "none" : cur.dir === "asc" ? "ascending" : "descending";

export const pageSizes = [25, 50, 100];
export const pageCount = (total: number, size: number) => Math.max(1, Math.ceil(total / Math.max(1, size)));
/** A page number that exists: 1 to the last, and 1 for anything that is not a number. */
export const clampPage = (page: number, total: number, size: number) =>
  Math.min(Math.max(1, Number.isFinite(page) ? Math.trunc(page) : 1), pageCount(total, size));
export const pageSlice = <T,>(list: T[], page: number, size: number): T[] => {
  const p = clampPage(page, list.length, size);
  return list.slice((p - 1) * size, p * size);
};
export function rangeLabel(page: number, size: number, total: number): string {
  if (total === 0) return "Showing 0 of 0";
  const p = clampPage(page, total, size);
  return `Showing ${(p - 1) * size + 1} to ${Math.min(total, p * size)} of ${total}`;
}

// ---- selection ----

/** What the importer takes: it has a draft, is not manual, and is not imported yet. */
export const importable = (j: JenkinsJob) => j.class !== "manual" && j.has_draft && j.status !== "imported";

/** Why a job cannot be picked, for the word next to its disabled checkbox. */
export function whyNot(j: JenkinsJob): string {
  if (j.status === "imported") return "Already imported";
  if (j.class === "manual") return "Needs manual work";
  if (!j.has_draft) return "No draft";
  return "";
}

export const toggle = (sel: Set<number>, id: number): Set<number> => {
  const next = new Set(sel);
  if (!next.delete(id)) next.add(id);
  return next;
};
/** Adds what is visible and importable. Earlier choices stay. */
export const selectVisible = (sel: Set<number>, visible: JenkinsJob[]): Set<number> =>
  new Set([...sel, ...visible.filter(importable).map((j) => j.id)]);
export const clearVisible = (sel: Set<number>, visible: JenkinsJob[]): Set<number> => {
  const gone = new Set(visible.map((j) => j.id));
  return new Set([...sel].filter((id) => !gone.has(id)));
};
/** Among what is visible and importable, picked becomes unpicked and the other way round. */
export const invertVisible = (sel: Set<number>, visible: JenkinsJob[]): Set<number> => {
  const next = new Set(sel);
  for (const j of visible.filter(importable)) if (!next.delete(j.id)) next.add(j.id);
  return next;
};
/** Drops ids that are gone or can no longer be imported, after a reload. */
export const prune = (sel: Set<number>, jobs: JenkinsJob[]): Set<number> => {
  const ok = new Set(jobs.filter(importable).map((j) => j.id));
  return new Set([...sel].filter((id) => ok.has(id)));
};
/** Of the rows on a page that can be picked: none, some or all of them are. */
export function pageState(sel: Set<number>, rows: JenkinsJob[]): "none" | "some" | "all" {
  const can = rows.filter(importable);
  const n = can.filter((j) => sel.has(j.id)).length;
  return n === 0 ? "none" : n === can.length ? "all" : "some";
}
/** Picks the pickable rows of a page, or, when all are picked, lets them all go. */
export const togglePage = (sel: Set<number>, rows: JenkinsJob[]): Set<number> =>
  pageState(sel, rows) === "all" ? clearVisible(sel, rows) : selectVisible(sel, rows);
export function selectionCounts(jobs: JenkinsJob[], sel: Set<number>) {
  const picked = jobs.filter((j) => sel.has(j.id));
  return {
    selected: picked.length,
    withSecrets: picked.filter((j) => secretLines(j).length > 0).length,
    withoutSource: picked.filter((j) => !j.scm_url).length,
    needImage: picked.filter((j) => j.placeholder_image).length,
  };
}
export const sameSet = (a: number[], b: number[]) => a.length === b.length && new Set(a).size === new Set([...a, ...b]).size;
export const sortedIds = (sel: Set<number>) => [...sel].sort((a, b) => a - b);

// ---- summaries ----

/** A whole percent, never more than 100, and 0 for an empty whole. */
export const pct = (n: number, total: number) => (total > 0 ? Math.min(100, Math.round((n * 100) / total)) : 0);
/** Of a count map, the biggest first, in the given order for ties. */
export const ranked = (counts: Record<string, number>): [string, number][] =>
  Object.entries(counts).filter(([, n]) => n > 0).sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
export const top = <T,>(list: T[], n: number): T[] => list.slice(0, n);
export const scanPercent = (s: Pick<Scan, "done" | "total" | "state">) => (s.state === "done" ? 100 : pct(s.done, s.total));
export const phaseLabel = (phase: Scan["phase"]) =>
  ({ listing: "Listing jobs", analysing: "Reading and analysing job configurations", saving: "Saving", "": "Starting" })[phase];

// ---- time ----

/** "22 Dec 2026, 4:05 PM": the shared form (time.ts), and "Not yet" for a time that is not there. */
export function when(seconds: number | null | undefined, opts: { timeZone?: string } = {}): string {
  return seconds && Number.isFinite(seconds) && seconds > 0 ? formatDateTime(seconds, opts) : "Not yet";
}

// ---- the plan ----

export function planCounts(items: PlanItem[]): Record<Action, number> {
  const out: Record<Action, number> = { create: 0, already_imported: 0, name_taken: 0, no_draft: 0, invalid_draft: 0, needs_acknowledgement: 0 };
  for (const i of items) out[i.action]++;
  return out;
}

/** The jobs whose secret text the admin agreed to remove: only those that are selected, in order. */
export const acknowledgeList = (ack: Set<number>, sel: Set<number>): number[] => sortedIds(sel).filter((id) => ack.has(id));
/** The items of a plan that wait for that agreement. */
export const needAck = (items: PlanItem[]): PlanItem[] => items.filter((i) => i.action === "needs_acknowledgement");
/** Ticks every job that is shown as waiting, or, when all of them are ticked, none of them. Other choices stay. */
export function toggleAllAck(ack: Set<number>, waiting: PlanItem[]): Set<number> {
  const all = waiting.every((i) => ack.has(i.job_id));
  const next = new Set(ack);
  for (const i of waiting) if (all) next.delete(i.job_id); else next.add(i.job_id);
  return next;
}
/** Whether the preview was made for exactly this selection and these agreements. */
export const previewMatches = (preview: Preview | undefined, sel: Set<number>, ack: Set<number>): boolean =>
  !!preview && sameSet(preview.ids, sortedIds(sel)) && sameSet(preview.ack, acknowledgeList(ack, sel));
/** Apply only what was previewed, and only if it would create something. Jobs that wait for an agreement are just not created. */
export const canApply = (preview: Preview | undefined, sel: Set<number>, ack: Set<number> = new Set()): boolean =>
  !!preview && preview.plan.dry_run && preview.plan.items.some((i) => i.action === "create") && previewMatches(preview, sel, ack);

// ---- report ----

/** A cell of a CSV file: quoted when needed, and never read as a formula by a spreadsheet. */
export function csvCell(value: string | number): string {
  let s = String(value);
  if (/^[=+\-@\t\r]/.test(s)) s = "'" + s;
  return /[",\n\r]/.test(s) ? `"${s.replaceAll('"', '""')}"` : s;
}
export const csvRow = (cells: (string | number)[]) => cells.map(csvCell).join(",");

export const reportUrl = (id: number, format: "markdown" | "csv") => `/api/v1/jenkins/connections/${id}/report?format=${format}`;
/** A file name that is safe on every system. */
export function reportName(name: string, format: "markdown" | "csv"): string {
  const base = name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40) || "jenkins";
  return `${base}-migration.${format === "csv" ? "csv" : "md"}`;
}

/** The distinct runner labels the imported jobs suggest. */
export const runnerLabels = (jobs: JenkinsJob[]): string[] =>
  [...new Set(jobs.filter((j) => j.project_id !== null).flatMap((j) => j.suggested_labels))].sort();

export function nextSteps(labels: string[]): { id: string; text: string }[] {
  return [
    { id: "runners", text: labels.length ? `Register runners with the labels ${labels.join(", ")}.` : "Register a runner, with the labels your projects ask for." },
    { id: "secrets", text: "Add the secrets. Jenkins never shows the values of its credentials, so enter each one again here, and rotate them while you are at it." },
    { id: "image", text: "Choose the image of every step that still has the placeholder, and give projects without a repository their source." },
    { id: "run", text: "Run the first build of each project." },
    { id: "compare", text: "Compare the result with the last Jenkins build of the same job." },
    { id: "trigger", text: "Keep the Jenkins trigger on: an imported project builds only when someone presses Run now, never on a push. For builds on push, commit the pipeline to the repository as .flowgrid.yml, then connect the project to that repository: Connect repository on its page, or several at once under Admin > Projects. Stop the Jenkins hook once a push has built there." },
    { id: "disable", text: "Disable the Jenkins job once Flowgrid does what it did. Keep it read-only for as long as its build history matters." },
  ];
}

/** Whether a connection can be scanned right now without asking for a token. */
export const needsToken = (c: Pick<JenkinsConnection, "has_token">, session: string) => !c.has_token && !session;

/** The page to resume at for a saved connection: scanned jobs go straight to the analysis. */
export function resumeStep(c: JenkinsConnection): 1 | 2 {
  return c.scan?.state === "done" && c.jobs > 0 ? 2 : 1;
}

export const CANCELLED = "cancelled by an admin";
/** What a stopped scan says: a cancel is not a failure to alarm anyone with. */
export const scanStopped = (scan: Pick<Scan, "error">): string =>
  scan.error === CANCELLED ? "The scan was cancelled by an admin." : `The scan failed: ${scan.error || "no reason was given"}`;
/** The word on the start button after a scan ended without finishing. */
export const startLabel = (scan: Pick<Scan, "state" | "error"> | null | undefined): string =>
  !scan ? "Start the scan" : scan.state === "done" || scan.error === CANCELLED ? "Scan again" : scan.state === "failed" ? "Retry the scan" : "Start the scan";

/** An unsaved connection over plain http is tested only after it is saved with the acknowledgement. */
export const testMode = (url: string, saved: boolean): "test" | "save-and-test" => (urlProblem(url) === "plain" && !saved ? "save-and-test" : "test");

/** `https` is required. Plain `http` needs the explicit acknowledgement. */
export function urlProblem(url: string): "" | "plain" | "invalid" {
  const u = url.trim();
  if (/^http:\/\//i.test(u)) return "plain";
  return /^https:\/\/[^\s/@?#]+([/?#]\S*)?$/i.test(u) ? "" : "invalid";
}
