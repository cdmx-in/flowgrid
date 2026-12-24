// Editing the pipeline file one step at a time, by replacing only the lines of that step: everything else in the file
// (comments, `cache`, `clone`, other steps) stays byte for byte. The server's parser says where each step is and what it
// means. Pure, so that node tests it.
import { yamlParts } from "./highlight.ts";

/** The filters of a step's `when:`, in the order they are written. */
export const WHEN_KEYS = ["branch", "tag", "trigger", "paths"] as const;
export type WhenKey = (typeof WHEN_KEYS)[number];

/** A step as `/pipeline/validate` answers it. `line` and `end_line`: the 1-based, inclusive lines of its list item. */
export interface ServerStep {
  name: string; image: string; timeout_secs: number | null; run?: string; line?: number; end_line?: number;
  stage?: string; on_failure?: string; uses?: string; with?: Record<string, string>; headers?: Record<string, string>;
  when?: Partial<Record<WhenKey, string[]>>;
  /** `when` is written in a way the form cannot hold. */
  when_odd?: boolean;
  secrets?: string[];
  artifacts?: string[];
}

/**
 * A script step has `image` and `run`; a built-in one has `uses` (catalog.ts). `headers` is a list, so that names can be typed.
 * `artifacts` are the lines of its box, empty ones too while it is being typed in.
 */
export interface StepFields {
  name: string; image: string; run: string; timeout: string;
  stage: string; on_failure: string; uses: string; with: Record<string, string>; headers: [string, string][]; secrets: string[]; artifacts: string[];
  /** Each filter as typed: names with commas between them. */
  when: Partial<Record<WhenKey, string>>;
}
export const BLANK: StepFields = { name: "", image: "", run: "", timeout: "", stage: "", on_failure: "", uses: "", with: {}, headers: [], secrets: [], artifacts: [], when: {} };

/** "a, b" as the list it is written as. */
export const whenList = (text = "") => text.split(",").map((v) => v.trim()).filter(Boolean);
/** What the form holds of a filter the server read. */
export const whenFields = (when: ServerStep["when"] = {}): StepFields["when"] =>
  Object.fromEntries(Object.entries(when).map(([k, v]) => [k, v.join(", ")]));
/** A step's conditions in a few words: "branch main or tag v*; changes in src/**". "" for a step that always runs. */
export function whenText(when: StepFields["when"] = {}): string {
  const [branch, tag, trigger, paths] = WHEN_KEYS.map((k) => whenList(when[k]).join(", "));
  return [[branch && `branch ${branch}`, tag && `tag ${tag}`].filter(Boolean).join(" or "), trigger && `on ${trigger}`, paths && `changes in ${paths}`]
    .filter(Boolean).join("; ");
}
/** The paths that are written: the box's lines without the empty ones. */
const paths = (lines: string[]) => lines.map((l) => l.trim()).filter(Boolean);
/**
 * A step and where it is: the lines `start` to `end` (0-based, `end` not included). `key` follows it when it moves.
 * `locked`: it holds something a rewrite would lose, so only the YAML view changes it.
 */
export interface Block extends StepFields { key: number; start: number; end: number; locked?: string }
export interface Form { source: string; blocks: Block[] }

const UNITS = { s: 1, m: 60, h: 3600 } as const;
export type Unit = keyof typeof UNITS;

/** 600 is "10m": the largest unit that says it exactly. */
export function secondsText(secs: number | null): string {
  if (!secs) return "";
  const unit: Unit = secs % 3600 === 0 ? "h" : secs % 60 === 0 ? "m" : "s";
  return `${secs / UNITS[unit]}${unit}`;
}
export function textSeconds(text: string): number | null {
  const m = /^(\d+)([smh])$/.exec(text);
  return (m && Number(m[1]) * UNITS[m[2] as Unit]) || null; // the server refuses 0 too
}

const split = (source: string) => source.split(/\r?\n/);
const indentOf = (line: string) => line.length - line.trimStart().length;
const dashOf = (line: string | undefined) => /^( *)-(\s|$)/.exec(line ?? "")?.[1];
/** A comment that can belong to a step's list item at `indent`: deeper ones may be lines of the commands. */
const loose = (line: string, indent: number) => line.trimStart().startsWith("#") && indentOf(line) <= indent + 2;

/** `on_failure: stop` says what nothing says: the form holds "" for both. */
const failure = (on = "") => (on === "stop" ? "" : on);
const unquote = (text: string) => text.replace(/^["']|["']$/g, "");
const keyAt = (lines: string[], key: string, column: number) => lines.findIndex((l) => indentOf(l) === column && l.startsWith(`${key}:`, column));

let keys = 0;
const nextKey = () => ++keys;

/**
 * Whether the file has something under `key` that the server did not read as text (a list, `null`): a rewrite would drop it.
 * `column` is where the step's keys stand.
 */
function unread(lines: string[], key: string, column: number): boolean {
  const at = keyAt(lines, key, column);
  if (at < 0) return false;
  const value = lines[at]!.slice(column + key.length + 1).replace(/(^|\s)#.*$/, "").trim();
  if (value && !/^(""|''|[|>][-+0-9]*)$/.test(value)) return true;
  const next = lines.slice(at + 1).find((l) => l.trim() && !l.trimStart().startsWith("#"));
  return !!next && indentOf(next) > column;
}

/**
 * The names under `with:` or `headers:`. `null` where that is not a plain block of texts: the server has then not read
 * all of it, and a rewrite would drop the rest.
 */
function namesUnder(lines: string[], key: string, column: number): string[] | null {
  const at = keyAt(lines, key, column);
  if (at < 0) return [];
  if (!/^(#.*)?$/.test(lines[at]!.slice(column + key.length + 1).trim())) return null;
  const names: string[] = [];
  let indent = 0; // of the entries
  for (const line of lines.slice(at + 1)) {
    const text = line.trim(), deep = indentOf(line);
    if (!text || (indent && deep > indent) || (text.startsWith("#") && !(indent && deep > indent))) continue; // deeper: a value that runs on
    if (deep <= column && !text.startsWith("-")) break; // the next key of the step
    indent ||= deep;
    const entry = /^("[^"\\]*"|'[^']*'|[\w-]+)\s*:\s+([^\s#].*)$/.exec(text);
    if (deep < indent || !entry || /^([[{]|(~|null|Null|NULL)(\s+#|$))/.test(entry[2]!)) return null;
    names.push(unquote(entry[1]!));
  }
  return names;
}

/** What the server read under `key`, in the file's order. `odd`: the file holds something else. */
function mapping(lines: string[], key: "with" | "headers", column: number, read: Record<string, string> = {}) {
  const names = namesUnder(lines, key, column);
  const same = names?.length === Object.keys(read).length && names.every((n) => Object.hasOwn(read, n));
  return { odd: same ? undefined : key, entries: (same ? names! : Object.keys(read)).map((n): [string, string] => [n, read[n]!]) };
}

/** The names typed in the step form's Secrets field. */
export const namesOf = (text: string) => text.split(/[\s,]+/).filter(Boolean);

/**
 * The names under `secrets:` as the file writes them: plain words, in brackets on one line or one to a line. `null` where
 * it holds anything else, which a rewrite could drop.
 */
function listed(lines: string[], column: number): string[] | null {
  const at = keyAt(lines, "secrets", column);
  if (at < 0) return [];
  const value = lines[at]!.slice(column + "secrets:".length).replace(/(^|\s)#.*$/, "").trim();
  let items: string[] = [];
  if (value) {
    const inside = /^\[(.*)\]$/.exec(value)?.[1];
    if (inside === undefined) return null;
    if (inside.trim()) items = inside.replace(/,\s*$/, "").split(",").map((x) => x.trim());
  } else {
    for (const line of lines.slice(at + 1)) {
      const text = line.trim();
      if (!text || text.startsWith("#")) continue;
      if (indentOf(line) <= column && !text.startsWith("-")) break; // the next key of the step
      const item = /^-\s+(.*?)(\s+#.*)?$/.exec(text)?.[1];
      if (item === undefined) return null;
      items.push(item);
    }
  }
  return items.every((x) => /^("\w+"|'\w+'|\w+)$/.test(x)) ? items.map(unquote) : null;
}

/** The form of a file that parses. `null` where the steps are not a list in block style, which only the YAML view edits. */
export function fromServer(source: string, steps: ServerStep[]): Form | null {
  const lines = split(source);
  const blocks: Block[] = [];
  let floor = 0;
  let indent: string | undefined;
  for (const s of steps) {
    if (s.run === undefined || !s.line || !s.end_line) return null;
    const start = s.line - 1;
    let end = Math.min(s.end_line, lines.length);
    const dash = dashOf(lines[start]);
    if (dash === undefined || start < floor || end <= start || (indent !== undefined && dash !== indent)) return null;
    indent = dash;
    while (end > start + 1 && (!lines[end - 1]!.trim() || loose(lines[end - 1]!, dash.length))) end--;
    // With the dash of the item blanked, every key of the step stands in one column.
    const own = lines.slice(start, end).map((l, n) => (n ? l : l.replace(/^( *)-/, "$1 ")));
    const first = own.find((l) => l.trim() && !l.trimStart().startsWith("#")) ?? "";
    const column = indentOf(first);
    // The timeout as it is written ("600s" stays "600s", and a wrong one is not dropped), else as the server read it.
    const written = own.map((l) => new RegExp(`^ {${column}}timeout:\\s*("[^"]*"|'[^']*'|[^\\s#]*)`).exec(l)?.[1]).find(Boolean);
    // A step in braces has its keys anywhere in it.
    // The keys inside `when: {…}` on its own line are not the step's: the server has read those.
    const level = own.filter((l) => indentOf(l) <= column).map((l) => (indentOf(l) === column && l.startsWith("when:", column) ? "when:" : l));
    const keys = yamlParts(first.trimStart().startsWith("{") ? own : level, "key").map(unquote);
    const known = ["name", "stage", "on_failure", "uses", "with", "headers", "secrets", "timeout", "when", "artifacts", ...(s.uses ? [] : ["image", "run"])];
    const given = mapping(own, "with", column, s.with);
    const sent = mapping(own, "headers", column, s.headers);
    // A comma inside a name would be taken for two names.
    const unheld = s.when_odd || Object.values(s.when ?? {}).some((list) => list.some((v) => v.includes(",") || v !== v.trim()));
    const secrets = s.secrets ?? [];
    const odd = (unheld ? "when" : undefined) ?? given.odd ?? sent.odd ?? (JSON.stringify(listed(own, column)) === JSON.stringify(secrets) ? undefined : "secrets")
      ?? keys.find((k, n) => !known.includes(k) || keys.indexOf(k) !== n)
      ?? (["name", "image", "run", "stage", "on_failure", "uses"] as const).find((k) => !s[k] && unread(own, k, column))
      ?? (!written && unread(own, "timeout", column) ? "timeout" : undefined)
      ?? (!s.artifacts?.length && unread(own, "artifacts", column) ? "artifacts" : undefined);
    blocks.push({
      key: nextKey(), start, end, name: s.name, image: s.image, run: s.run, timeout: written === undefined ? secondsText(s.timeout_secs) : unquote(written),
      stage: s.stage ?? "", on_failure: failure(s.on_failure), uses: s.uses ?? "", with: Object.fromEntries(given.entries), headers: sent.entries,
      secrets, artifacts: s.artifacts ?? [], when: whenFields(s.when), locked: odd,
    });
    floor = end;
  }
  return blocks.length ? { source, blocks } : null;
}

/** A YAML double-quoted scalar: JSON's, with the characters YAML would read as a line break or refuse escaped too. */
export const quote = (text: string) =>
  JSON.stringify(text).replace(/[\u007f-\u009f\u2028\u2029\ufeff\ufffe\uffff]/g, (c) => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));

/** `run:` as a literal block where that says the text exactly, else as one quoted line. */
function runLines(run: string, indent: string): string[] {
  if (!run.trim() || /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u2028\u2029\ufeff\ufffe\uffff]|\p{Surrogate}/u.test(run)) return [`${indent}  run: ${quote(run)}`];
  // More than one newline at the end means nothing to a shell, and `|+` would take in the blank lines after the step too.
  const core = run.replace(/\n+$/, "");
  const body = core.split("\n");
  // A first line that starts with a space would be taken for the indent of the block, so the indent is said.
  const hint = /^[ \t]/.test(body.find((l) => l) ?? "") ? "2" : "";
  return [
    `${indent}  run: |${hint}${run === core ? "-" : ""}`,
    ...body.map((l) => (l ? `${indent}    ${l}` : "")),
  ];
}

/** A key of `with:` or `headers:`, or a name under `secrets:`, quoted where YAML would not take it for the same text. */
const yamlKey = (key: string) => (/^(?!(true|false|null)$)[A-Za-z][\w-]*$/i.test(key) ? key : quote(key));

/** The lines of one step. `comments` go above it. */
export function writeStep(s: StepFields, indent: string, comments: string[] = []): string[] {
  const under = (key: string, entries: [string, string][]) =>
    entries.length ? [`${indent}  ${key}:`, ...entries.map(([k, v]) => `${indent}    ${yamlKey(k)}: ${quote(v)}`)] : [];
  const when = WHEN_KEYS.flatMap((k) => {
    const list = whenList(s.when?.[k]);
    return list.length ? [`${indent}    ${k}: [${list.map(quote).join(", ")}]`] : [];
  });
  return [
    ...comments.map((c) => indent + c),
    `${indent}- name: ${quote(s.name)}`,
    ...(s.stage ? [`${indent}  stage: ${quote(s.stage)}`] : []),
    ...(when.length ? [`${indent}  when:`, ...when] : []),
    ...(s.uses ? [`${indent}  uses: ${quote(s.uses)}`] : [`${indent}  image: ${quote(s.image)}`, ...runLines(s.run, indent)]),
    // An input left empty is not given. A header row is, once anything is in it.
    ...under("with", Object.entries(s.with).filter(([, v]) => v)),
    ...under("headers", s.headers.filter(([k, v]) => k || v)),
    ...(s.secrets.length ? [`${indent}  secrets: [${s.secrets.map(yamlKey).join(", ")}]`] : []),
    ...(paths(s.artifacts).length ? [`${indent}  artifacts:`, ...paths(s.artifacts).map((p) => `${indent}    - ${quote(p)}`)] : []),
    ...(s.on_failure ? [`${indent}  on_failure: ${quote(s.on_failure)}`] : []),
    ...(s.timeout ? [`${indent}  timeout: ${quote(s.timeout)}`] : []),
  ];
}

/** Replaces the lines `from` to `to` with `parts` (text between steps, and steps), and finds every step again. */
function splice(form: Form, from: number, to: number, parts: (string[] | { block: Block; lines: string[]; lead?: number })[]): Form {
  const lines = split(form.source);
  const added: string[] = [];
  const moved: Block[] = [];
  for (const part of parts) {
    if (Array.isArray(part)) { added.push(...part); continue; }
    const start = from + added.length + (part.lead ?? 0);
    moved.push({ ...part.block, start, end: from + added.length + part.lines.length });
    added.push(...part.lines);
  }
  const delta = added.length - (to - from);
  lines.splice(from, to - from, ...added);
  const blocks = [
    ...form.blocks.filter((b) => b.end <= from),
    ...moved,
    ...form.blocks.filter((b) => b.start >= to).map((b) => ({ ...b, start: b.start + delta, end: b.end + delta })),
  ];
  return { source: lines.join("\n"), blocks };
}

const indentAt = (form: Form, i: number) => dashOf(split(form.source)[form.blocks[i]!.start]) ?? "";

/** The first line of a step with the comments written right above it, which go where it goes. */
export function leadOf(form: Form, i: number): number {
  const lines = split(form.source);
  const floor = i ? form.blocks[i - 1]!.end : 0;
  const indent = indentAt(form, i).length;
  let at = form.blocks[i]!.start;
  while (at > floor && loose(lines[at - 1]!, indent)) at--;
  return at;
}

/** Comments inside the lines of a step. A rewrite puts them above it, so that none is lost. */
export const innerComments = (form: Form, i: number) => yamlParts(split(form.source).slice(form.blocks[i]!.start, form.blocks[i]!.end), "c");

/** A blank line between steps, where the file already keeps them apart so. */
function gap(form: Form): string[] {
  const lines = split(form.source);
  return form.blocks.some((_, i) => i > 0 && lines[leadOf(form, i) - 1]?.trim() === "") ? [""] : [];
}

function rewrite(form: Form, i: number, steps: Block[]): Form {
  const block = form.blocks[i]!;
  if (block.locked) return form;
  const indent = indentAt(form, i);
  const comments = innerComments(form, i);
  return splice(form, block.start, block.end, steps.flatMap((s, n) => {
    const own = n ? [] : comments;
    return [...(n ? [gap(form)] : []), { block: s, lines: writeStep(s, indent, own), lead: own.length }];
  }));
}

export const setStep = (form: Form, i: number, fields: Partial<StepFields>) => rewrite(form, i, [{ ...form.blocks[i]!, ...fields }]);

/** Splits before line `at` of a script step's commands. The two do not share a shell. */
export function splitStep(form: Form, i: number, at: number): Form {
  const block = form.blocks[i]!;
  if (block.uses) return form;
  const run = block.run.split("\n");
  return rewrite(form, i, [
    { ...block, run: run.slice(0, at).join("\n") + "\n" },
    { ...block, key: nextKey(), name: `${block.name.slice(0, 56)} (2)`, run: run.slice(at).join("\n") },
  ]);
}

export function removeStep(form: Form, i: number): Form {
  return splice({ ...form, blocks: form.blocks.filter((_, n) => n !== i) }, leadOf(form, i), form.blocks[i]!.end, []);
}

export function moveStep(form: Form, i: number, by: 1 | -1): Form {
  const [a, b] = by > 0 ? [i, i + 1] : [i - 1, i];
  const first = form.blocks[a], second = form.blocks[b];
  if (!first || !second) return form;
  const lines = split(form.source);
  const unit = (n: number) => {
    const block = form.blocks[n]!, lead = leadOf(form, n);
    return { block, lines: lines.slice(lead, block.end), lead: block.start - lead };
  };
  const from = leadOf(form, a);
  return splice(form, from, second.end, [unit(b), lines.slice(first.end, leadOf(form, b)), unit(a)]);
}

/** A new step after the last one. */
export function addStep(form: Form, fields: Partial<StepFields>): Form {
  const last = form.blocks[form.blocks.length - 1]!;
  const block = { ...BLANK, ...fields, key: nextKey(), start: 0, end: 0 };
  return splice(form, last.end, last.end, [gap(form), { block, lines: writeStep(block, indentAt(form, form.blocks.length - 1)) }]);
}

/** Whether the server reads something else than the form meant: then the change is not saved. */
export function differs(form: Form, steps: ServerStep[]): boolean {
  const end = (s: string) => s.replace(/\n+$/, "");
  // As `writeStep` writes them: in any order, without the empty inputs and header rows.
  const same = (a: [string, string][], b: Record<string, string> = {}) => JSON.stringify(a.sort()) === JSON.stringify(Object.entries(b).sort());
  return steps.length !== form.blocks.length || steps.some((s, i) => {
    const b = form.blocks[i]!;
    return s.name !== b.name || s.image !== b.image || end(s.run ?? "") !== end(b.run) || s.timeout_secs !== textSeconds(b.timeout)
      || (s.stage ?? "") !== b.stage || failure(s.on_failure) !== b.on_failure || (s.uses ?? "") !== b.uses
      || !same(Object.entries(b.with).filter(([, v]) => v), Object.fromEntries(Object.entries(s.with ?? {}).filter(([, v]) => v)))
      || !same(b.headers.filter(([k, v]) => k || v), s.headers) || JSON.stringify(b.secrets) !== JSON.stringify(s.secrets ?? [])
      || WHEN_KEYS.some((k) => JSON.stringify(whenList(b.when?.[k])) !== JSON.stringify(s.when?.[k] ?? []))
      || JSON.stringify(paths(b.artifacts)) !== JSON.stringify(s.artifacts ?? []);
  });
}

/** The heading above each step: its stage where it is not the one before it, else "". */
export const stageHeadings = (stages: (string | undefined)[]): string[] =>
  stages.map((s = "", i) => (s === (stages[i - 1] ?? "") ? "" : s || "No stage"));

/** Which line of a step's commands a line of the file is: for marking it in the step's own code. */
export function scriptLine(source: string, step: { line?: number; end_line?: number }, fileLine: number): number | null {
  if (!step.line || !step.end_line) return null;
  const lines = split(source);
  const header = lines.slice(step.line - 1, step.end_line).findIndex((l) => /^\s*(-\s+)?run:/.test(l));
  if (header < 0) return null;
  const at = step.line + header; // the 1-based line of `run:`
  const n = /run:\s*[|>]/.test(lines[at - 1]!) ? fileLine - at : fileLine - at + 1;
  return n >= 1 ? n : null;
}

export type Field = "name" | "image" | "run" | "timeout" | "stage" | "on_failure" | "uses" | "with" | "headers" | "when" | "secrets" | "artifacts";
/** What `/pipeline/validate` answers, and `check` of a project. Step numbers count from 0, lines from 1. */
export interface Checked {
  problem: { line: number; message: string; step?: number | null; field?: Field | null } | null;
  warnings?: { step: number | null; field: Field | null; line: number | null; code: string; message: string }[];
  steps: ServerStep[];
}
export interface Issue { kind: "error" | "warning"; step: number | null; field: Field | null; line: number | null; message: string }

/** The errors (they block saving) and then the warnings (they do not), in one shape. */
export function issuesOf(c: Checked | null | undefined): Issue[] {
  if (!c) return [];
  const p = c.problem;
  return [
    ...(p ? [{ kind: "error" as const, step: p.step ?? null, field: p.field ?? null, line: p.line || null, message: p.message }] : []),
    ...(c.warnings ?? []).map((w) => ({ kind: "warning" as const, step: w.step, field: w.field, line: w.line, message: w.message })),
  ];
}

const count = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
/** "3 steps, 1 error, 2 warnings" */
export function summary(steps: number, issues: Issue[]): string {
  const errors = issues.filter((i) => i.kind === "error").length;
  const warnings = issues.length - errors;
  return [steps > 0 && count(steps, "step"), errors && count(errors, "error"), warnings && count(warnings, "warning"), !issues.length && "no problems found"].filter(Boolean).join(", ");
}
