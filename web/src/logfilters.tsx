// The toolbar of the audit log and the activity pages: search, the selects, the time range
// with its custom form, and the filters that are set as chips. It only reads and writes
// `Filters`; the page puts them in the address and asks the server.
import { type ReactNode, useEffect, useMemo, useState } from "react";
import { AuditSelect, type SelectOption } from "./auditselect";
import { DateTimeInput, joinValue, splitValue } from "./fields";
import { Icon } from "./icons";
import {
  CATEGORIES, ERROR_KINDS, VIAS, anyFilter, chips, partyName, resultCount, sentenceCase, words,
  type FilterKey, type Filters, without,
} from "./auditlib";
import { MAX_SPAN, PRESETS, composeLocal, formatRange, splitLocal, validateRange, type Fields } from "./auditTime";

export interface Facets {
  actions: { id: string; category: string; tone: string; icon: string; label: string }[];
  categories: string[]; outcomes: string[]; vias: string[]; error_kinds: string[];
  actors: { kind: string; id: number | null; name: string; display?: string | null }[];
  projects: { id: number; name: string }[];
}

/** Which controls a page offers. The members' Activity tab has fewer: they see one project. */
export interface Features {
  facets: boolean; actor: boolean; via: boolean; errorKind: boolean; action: boolean;
  project: boolean; outcome: boolean; from: boolean; views: boolean;
  /** The page is one project's: its name is not in every line. */
  here?: boolean;
}

export const actorKey = (a: { kind: string; id: number | null }) => (a.id === null ? a.kind : `${a.kind}:${a.id}`);
const actorText = (a: Facets["actors"][number]) =>
  a.kind === "system" ? "System" : a.kind === "anonymous" ? "Someone not signed in" : `${partyName(a) || "(no name)"} (${a.kind})`;

/** What a filter's value is called, for a chip. */
export function sayFilter(facets: Facets | null, f: Filters) {
  return (key: FilterKey, value: string): string => {
    switch (key) {
      case "category": case "outcome": return sentenceCase(value);
      case "via": case "error_kind": return words(value);
      case "action": return facets?.actions.find((a) => a.id === value)?.label ?? value;
      case "actor": return facets?.actors.find((a) => actorKey(a) === value) ? actorText(facets.actors.find((a) => actorKey(a) === value)!) : value;
      case "project": return facets?.projects.find((p) => String(p.id) === value)?.name ?? `#${value}`;
      case "range": return value === "custom" ? formatRange(f.from, f.to) : PRESETS.find((p) => p.id === value)?.label ?? value;
      default: return value;
    }
  };
}

const only = (value: string, label: string): SelectOption => ({ value, label });

function Moment({ legend, fields, set }: { legend: string; fields: Fields; set: (f: Fields) => void }) {
  return (
    <DateTimeInput label={legend} value={joinValue(fields)}
      onChange={(v) => set(v ? splitValue(v) : { ...fields, date: "" })} />
  );
}

function CustomRange({ f, apply, close }: { f: Filters; apply: (from: number, to: number) => void; close: () => void }) {
  const now = Math.floor(Date.now() / 1000);
  const [start, setStart] = useState<Fields>(() => splitLocal(f.from ?? now - 3600)!);
  const [end, setEnd] = useState<Fields>(() => splitLocal(f.to ?? now)!);
  const from = composeLocal(start), to = composeLocal(end);
  const problem = from === null || to === null ? "Give a date and a time for both ends." : validateRange(from, to);
  const zone = useMemo(() => Intl.DateTimeFormat().resolvedOptions().timeZone, []);
  return (
    <form className="al-custom" onSubmit={(e) => { e.preventDefault(); if (!problem && from !== null && to !== null) apply(from, to); }}>
      <Moment legend="Start" fields={start} set={setStart} />
      <Moment legend="End" fields={end} set={setEnd} />
      <p className={problem ? "al-custom-note al-bad" : "al-custom-note"} role={problem ? "alert" : "status"}>
        {problem ?? (from !== null && to !== null ? `${formatRange(from, to)} (${zone})` : "")}
      </p>
      <span className="al-custom-actions">
        <button type="submit" className="primary" disabled={!!problem}>Apply</button>
        <button type="button" onClick={close}>Cancel</button>
      </span>
      <p className="muted al-custom-hint">Up to {Math.round(MAX_SPAN / 86400)} days, in your time zone, on a 12-hour clock.</p>
    </form>
  );
}

export interface ToolbarProps {
  f: Filters;
  set: (next: Filters) => void;
  facets: Facets | null;
  features: Features;
  total: number | null;
  capped: boolean;
  /** Menus and buttons at the right: columns, density, export. */
  extra?: ReactNode;
}

export function Toolbar({ f, set, facets, features, total, capped, extra }: ToolbarProps) {
  const patch = (p: Partial<Filters>) => set({ ...f, ...p, page: 1, cursor: "", dir: "next" });
  const [draft, setDraft] = useState(f.q);
  const [custom, setCustom] = useState(false);
  // Open: every filter is drawn. Shut: the two rarely needed are behind "More filters", and on a phone all of them are behind "Filters".
  const [open, setOpen] = useState(false);
  useEffect(() => setDraft(f.q), [f.q]);
  useEffect(() => {
    if (draft.trim() === f.q) return;
    const t = setTimeout(() => patch({ q: draft.trim() }), 350);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [draft]);
  const say = sayFilter(facets, f);
  const active = chips(f, say);
  const picked = active.filter((c) => c.key !== "q").length;
  // Something for "More filters" to show on a wide screen. One that is set is drawn anyway.
  const rare = (features.via && !f.via) || (features.errorKind && !f.error_kind);
  // What each dropdown offers: the empty choice first, then what the server says there is, and the
  // value of a link that names something the server did not list.
  const options = useMemo(() => {
    const known = (list: SelectOption[], value: string, label: string) =>
      value && !list.some((o) => o.value === value) ? [...list, only(value, label)] : list;
    return {
      time: [only("", "Any time"), ...PRESETS.map((p) => only(p.id, p.label))],
      category: [only("", "All categories"), ...(facets?.categories ?? CATEGORIES).map((c) => only(c, sentenceCase(c)))],
      action: known([only("", "All actions"), ...(facets?.actions ?? []).map((a) => ({ value: a.id, label: a.label, group: sentenceCase(a.category) }))], f.action, f.action),
      outcome: [only("", "Any outcome"), ...(facets?.outcomes ?? ["success", "denied", "failed"]).map((o) => only(o, sentenceCase(o)))],
      // Under a name, the address: it is shown, and the search of the list finds it.
      actor: known([only("", "Anyone"), ...(facets?.actors ?? []).map((a) => ({ value: actorKey(a), label: actorText(a), description: a.display ? a.name : undefined }))], f.actor, f.actor),
      project: known([only("", "All projects"), ...(facets?.projects ?? []).map((p) => only(String(p.id), p.name))], f.project, `#${f.project}`),
      via: [only("", "Any way"), ...(facets?.vias ?? VIAS).filter((v) => v !== "none").map((v) => only(v, v === "sso" ? "SSO" : words(v)))],
      error: [only("", "Any error"), ...(facets?.error_kinds ?? ERROR_KINDS).map((v) => only(v, words(v)))],
    };
  }, [facets, f.action, f.actor, f.project]);

  return (
    <div className={open ? "al-toolbar is-open" : "al-toolbar"} role="search" aria-label="Filter the log">
      <div className="al-toolbar-main">
        <label className="al-search">
          <span className="sr">Search the log</span>
          <Icon name="search" />
          <input type="search" value={draft} placeholder="Search the log" maxLength={200}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter") patch({ q: draft.trim() }); }} />
        </label>
        <AuditSelect label="Time" value={custom ? "custom" : f.range} options={options.time} onChange={(v) => {
          if (v === "custom") { setCustom(true); return; }
          setCustom(false);
          patch({ range: v, from: undefined, to: undefined });
        }} />
        {f.range === "custom" && !custom && <button type="button" className="al-link" onClick={() => setCustom(true)}>Edit range</button>}
        <span className="al-toolbar-extra">{extra}</span>
      </div>
      {custom && (
        <CustomRange f={f} close={() => setCustom(false)} apply={(from, to) => { setCustom(false); patch({ range: "custom", from, to }); }} />
      )}
      <div className="al-toolbar-selects">
        <AuditSelect label="Category" value={f.category} options={options.category} onChange={(v) => patch({ category: v })} />
        {features.action && <AuditSelect searchable label="Action" value={f.action} options={options.action} onChange={(v) => patch({ action: v })} />}
        {features.outcome && <AuditSelect label="Outcome" value={f.outcome} options={options.outcome} onChange={(v) => patch({ outcome: v })} />}
        {features.actor && <AuditSelect searchable label="Actor" value={f.actor} options={options.actor} onChange={(v) => patch({ actor: v })} />}
        {features.project && <AuditSelect searchable label="Project" value={f.project} options={options.project} onChange={(v) => patch({ project: v })} />}
        <button type="button" className={rare ? "al-more" : "al-more al-narrow-only"} aria-expanded={open} onClick={() => setOpen(!open)}>
          <Icon name="filter" /><span className="al-wide">{open ? "Less" : "More"}</span><span className="al-narrow">Filters{picked ? ` (${picked})` : ""}</span>
        </button>
        {features.via && (open || f.via) && <AuditSelect label="Signed in by" value={f.via} options={options.via} onChange={(v) => patch({ via: v })} />}
        {features.errorKind && (open || f.error_kind) && <AuditSelect label="Error" value={f.error_kind} options={options.error} onChange={(v) => patch({ error_kind: v })} />}
      </div>
      <div className={active.length ? "al-chips" : "al-chips al-none"} aria-label="Filters that are set">
        <span className="al-count" role="status">{resultCount(total, capped)}</span>
        {active.map((c) => (
          <button type="button" key={c.key} className="al-chip" onClick={() => set(without(f, c.key))} aria-label={`Remove filter ${c.label}`}>
            {c.label}<Icon name="x" />
          </button>
        ))}
        <button type="button" className="al-sort-card" onClick={() => set({ ...f, sort: f.sort === "desc" ? "asc" : "desc", page: 1, cursor: "", dir: "next" })}>
          <Icon name={f.sort === "desc" ? "arrow_down" : "arrow_up"} />{f.sort === "desc" ? "Newest first" : "Oldest first"}
        </button>
        {anyFilter(f) && <button type="button" className="al-link" onClick={() => set({ ...f, q: "", category: "", action: "", outcome: "", actor: "", target: "", project: "", via: "", error_kind: "", range: "", from: undefined, to: undefined, page: 1, cursor: "", dir: "next" })}>Clear all</button>}
      </div>
    </div>
  );
}
