// The logic of a data table, without a screen: filter, search, sort, page, select, export, and how
// all of it is kept in the URL and in the browser. Pure, so that node tests it. datatable.tsx draws it.

export type Cell = string | number | boolean | null | undefined | (string | number)[];
export type FilterType = "text" | "select" | "multi" | "boolean" | "date";
export interface FilterDef {
  type: FilterType;
  label: string;
  /** For select and multi: the choices. `value` is what is matched and what goes in the URL. */
  options?: { value: string; label: string }[];
}
export interface ColumnBase<T> {
  id: string;
  header: string;
  /** What the row has in this column, for sorting, filtering, searching and the export. An array is a set of values. */
  accessor: (row: T) => Cell;
  sortable?: boolean;
  /** Looked at by the search box. */
  searchable?: boolean;
  /** What the search box looks at, when it is not the accessor (the names of the projects, not their ids). */
  searchBy?: (row: T) => Cell;
  /** What a sort compares, when it is not the accessor (how many projects, not which). */
  sortBy?: (row: T) => Cell;
  filter?: FilterDef;
  /** A different value for the CSV file, when the accessor is not what a person reads. */
  csv?: (row: T) => Cell;
  /** Instead of one, several columns in the CSV file, when one column on screen holds two things (a name and an address). */
  csvColumns?: { header: string; value: (row: T) => Cell }[];
}

export const PAGE_SIZES = [10, 25, 50, 100] as const;
export interface Sort { id: string; dir: "asc" | "desc" }
export interface View {
  q: string;
  filters: Record<string, string>;
  sorts: Sort[];
  page: number;
  size: number;
}
export const emptyView = (size = 25): View => ({ q: "", filters: {}, sorts: [], page: 1, size });

const text = (v: Cell): string => (Array.isArray(v) ? v.join(" ") : v == null ? "" : String(v));
const fold = (s: string) => s.toLocaleLowerCase();

// ---- search and filters

export function matchesSearch<T>(row: T, columns: ColumnBase<T>[], q: string): boolean {
  const words = fold(q).split(/\s+/).filter(Boolean);
  if (!words.length) return true;
  const hay = fold(columns.filter((c) => c.searchable || c.searchBy).map((c) => text((c.searchBy ?? c.accessor)(row))).join("\n"));
  return words.every((w) => hay.includes(w));
}

/** The values of a filter that is a list: "a,b%2Cc" is ["a", "b,c"]. */
export const splitValues = (v: string): string[] => v.split(",").filter(Boolean).map((s) => { try { return decodeURIComponent(s); } catch { return s; } });
export const joinValues = (values: string[]) => values.map((v) => encodeURIComponent(v)).join(",");

/** Times are epoch seconds, as the API sends them (time.ts). */
const toEpoch = (v: Cell): number | null => {
  if (typeof v === "number") return v * 1000;
  if (typeof v === "string") { const t = Date.parse(v); return Number.isNaN(t) ? null : t; }
  return null;
};

export function matchesFilter<T>(row: T, column: ColumnBase<T>, value: string): boolean {
  if (!column.filter || !value) return true;
  const cell = column.accessor(row);
  const cells = Array.isArray(cell) ? cell.map(String) : [text(cell)];
  switch (column.filter.type) {
    case "text": return fold(cells.join(" ")).includes(fold(value));
    case "select": return cells.includes(value);
    case "multi": { const want = splitValues(value); return want.length === 0 || want.some((w) => cells.includes(w)); }
    case "boolean": return (value === "true" || value === "false") && (value === "true") === Boolean(cell);
    case "date": {
      // "2026-01-01..2026-02-01", either end may be empty.
      const [from, to] = value.split("..");
      const t = toEpoch(cell);
      if (t === null) return false;
      const lo = from ? Date.parse(from) : -Infinity, hi = to ? Date.parse(to) + 86_400_000 - 1 : Infinity;
      return t >= lo && t <= hi;
    }
  }
}

export function applyView<T>(rows: T[], columns: ColumnBase<T>[], view: Pick<View, "q" | "filters">): T[] {
  const active = columns.filter((c) => c.filter && view.filters[c.id]);
  return rows.filter((row) => matchesSearch(row, columns, view.q) && active.every((c) => matchesFilter(row, c, view.filters[c.id]!)));
}

export const activeFilterCount = (view: Pick<View, "q" | "filters">) => Object.values(view.filters).filter(Boolean).length + (view.q.trim() ? 1 : 0);

// ---- sort

const empty = (v: Cell) => v == null || v === "" || (Array.isArray(v) && v.length === 0);
const compare = (a: Cell, b: Cell): number => {
  if (typeof a === "number" && typeof b === "number") return a - b;
  if (typeof a === "boolean" && typeof b === "boolean") return Number(a) - Number(b);
  return text(a).localeCompare(text(b), undefined, { numeric: true, sensitivity: "base" });
};

/** Stable: rows that tie on every key keep the order they came in. Empty values go last, whichever way it is sorted. */
export function sortRows<T>(rows: T[], columns: ColumnBase<T>[], sorts: Sort[]): T[] {
  const keys = sorts.map((s) => ({ col: columns.find((c) => c.id === s.id), sign: s.dir === "desc" ? -1 : 1 })).filter((k) => k.col);
  if (!keys.length) return rows.slice();
  return rows
    .map((row, index) => ({ row, index }))
    .sort((x, y) => {
      for (const { col, sign } of keys) {
        const by = col!.sortBy ?? col!.accessor;
        const a = by(x.row), b = by(y.row);
        const ae = empty(a), be = empty(b);
        if (ae || be) { if (ae !== be) return ae ? 1 : -1; continue; }
        const c = compare(a, b);
        if (c) return c * sign;
      }
      return x.index - y.index;
    })
    .map((x) => x.row);
}

/** A click on a header: asc, then desc, then off. With `add` (shift) it is one more key, up to three. */
export function toggleSort(sorts: Sort[], id: string, add: boolean): Sort[] {
  const at = sorts.findIndex((s) => s.id === id);
  const next = (s?: Sort): Sort | null => (!s ? { id, dir: "asc" } : s.dir === "asc" ? { id, dir: "desc" } : null);
  if (!add) {
    if (sorts.length === 1 && at === 0) { const n = next(sorts[0]); return n ? [n] : []; }
    return [{ id, dir: "asc" }];
  }
  const n = next(sorts[at]);
  if (at < 0) return sorts.length >= 3 ? sorts : [...sorts, n!];
  return n ? sorts.map((s, i) => (i === at ? n : s)) : sorts.filter((_, i) => i !== at);
}

// ---- pages

export interface Page { page: number; pages: number; size: number; offset: number; from: number; to: number; total: number }
/** The page asked for, kept inside what exists. `from` and `to` are for "Showing 1 to 25 of 83". */
export function paginate(total: number, page: number, size: number): Page {
  const pages = Math.max(1, Math.ceil(total / size));
  const p = Math.min(Math.max(1, Math.trunc(page) || 1), pages);
  const offset = (p - 1) * size;
  return { page: p, pages, size, offset, from: total ? offset + 1 : 0, to: Math.min(total, offset + size), total };
}

// ---- selection

/** The rows picked: these ids, or everything that matches the filters ("select all 83"). */
export interface Selection { ids: string[]; all: boolean }
export const noSelection: Selection = { ids: [], all: false };
export const countSelected = (s: Selection, matching: number) => (s.all ? matching : s.ids.length);
export const isSelected = (s: Selection, id: string) => s.all || s.ids.includes(id);
export function toggleRow(s: Selection, id: string, matching: string[]): Selection {
  // One row taken out of "everything" is everything else, by id.
  if (s.all) return { ids: matching.filter((m) => m !== id), all: false };
  return { ids: s.ids.includes(id) ? s.ids.filter((x) => x !== id) : [...s.ids, id], all: false };
}
export function togglePage(s: Selection, pageIds: string[], on: boolean): Selection {
  if (s.all) return on ? s : noSelection;
  const rest = s.ids.filter((id) => !pageIds.includes(id));
  return { ids: on ? [...rest, ...pageIds] : rest, all: false };
}
export const selectAllMatching = (): Selection => ({ ids: [], all: true });
/** The ids a bulk action works on. */
export const chosen = (s: Selection, matching: string[]): string[] => {
  if (s.all) return matching;
  const have = new Set(matching);
  return s.ids.filter((id) => have.has(id));
};

/**
 * What to do to show a row that was just made or linked to. It is done once: `handled` is the id that was done already, so
 * that a poll or a change of page afterwards does not pull the table back. "page": go to the page it is on. "scroll": it is here.
 */
export function highlightPlan(ids: string[], id: string | undefined, size: number, page: number, handled: string): { action: "none" | "page" | "scroll"; page?: number } {
  if (!id || id === handled) return { action: "none" };
  const at = ids.indexOf(id);
  if (at < 0) return { action: "none" };
  const want = Math.floor(at / size) + 1;
  return want === page ? { action: "scroll" } : { action: "page", page: want };
}
export const pageState = (s: Selection, pageIds: string[]): "none" | "some" | "all" => {
  const n = pageIds.filter((id) => isSelected(s, id)).length;
  return n === 0 ? "none" : n === pageIds.length ? "all" : "some";
};

// ---- export

/** A cell that starts with = + - @ tab or return is a formula to a spreadsheet: it gets a quote in front, as text. */
export function csvCell(v: Cell): string {
  const raw = Array.isArray(v) ? v.join("; ") : v == null ? "" : String(v);
  const safe = typeof v !== "number" && /^[=+\-@\t\r]/.test(raw) ? `'${raw}` : raw;
  return /[",;\n\r]/.test(safe) || /^\s|\s$/.test(safe) ? `"${safe.replace(/"/g, '""')}"` : safe;
}
export function toCsv<T>(columns: ColumnBase<T>[], rows: T[]): string {
  const line = (cells: Cell[]) => cells.map(csvCell).join(",");
  // The BOM tells a spreadsheet that the file is UTF-8, so that names with accents and other scripts survive.
  const out = columns.flatMap((c) => c.csvColumns ?? [{ header: c.header, value: c.csv ?? c.accessor }]);
  return "\ufeff" + [line(out.map((c) => c.header)), ...rows.map((r) => line(out.map((c) => c.value(r))))].join("\r\n") + "\r\n";
}

// ---- the view in the URL

const MAX_Q = 200;
/** The view as query values. A value that is the default is `undefined`, so that it is left out of the address. */
export function encodeView<T>(view: View, columns: ColumnBase<T>[], defaults: View): Record<string, string | undefined> {
  const out: Record<string, string | undefined> = {
    q: view.q || undefined,
    sort: view.sorts.length ? view.sorts.map((s) => (s.dir === "desc" ? "-" : "") + s.id).join(",") : undefined,
    page: view.page > 1 ? String(view.page) : undefined,
    size: view.size !== defaults.size ? String(view.size) : undefined,
  };
  for (const c of columns) if (c.filter) out[`f.${c.id}`] = view.filters[c.id] || undefined;
  return out;
}
/** The view in the address. Anything that does not make sense (unknown column, a size that is not offered, a page of "x") is ignored. */
export function decodeView<T>(query: Record<string, string>, columns: ColumnBase<T>[], defaults: View): View {
  const view: View = { ...defaults, filters: {}, sorts: [...defaults.sorts] };
  view.q = (query.q ?? "").slice(0, MAX_Q);
  if (query.sort !== undefined) {
    const seen = new Set<string>();
    view.sorts = query.sort.split(",").slice(0, 10).flatMap((part) => {
      const id = part.replace(/^-/, "");
      const col = columns.find((c) => c.id === id && c.sortable);
      if (!col || seen.has(id)) return [];
      seen.add(id);
      return [{ id, dir: part.startsWith("-") ? "desc" as const : "asc" as const }];
    }).slice(0, 3);
  }
  for (const c of columns) {
    const raw = query[`f.${c.id}`];
    if (!c.filter || !raw || raw.length > 500) continue;
    const f = c.filter;
    if (f.type === "select" && !f.options?.some((o) => o.value === raw)) continue;
    if (f.type === "multi") { const ok = splitValues(raw).filter((v) => f.options?.some((o) => o.value === v)); if (!ok.length) continue; view.filters[c.id] = joinValues(ok); continue; }
    if (f.type === "boolean" && raw !== "true" && raw !== "false") continue;
    if (f.type === "date" && !/^(\d{4}-\d{2}-\d{2})?\.\.(\d{4}-\d{2}-\d{2})?$/.test(raw)) continue;
    view.filters[c.id] = raw;
  }
  const page = Number.parseInt(query.page ?? "", 10);
  view.page = Number.isFinite(page) && page >= 1 && page <= 1_000_000 ? page : 1;
  const size = Number.parseInt(query.size ?? "", 10);
  view.size = (PAGE_SIZES as readonly number[]).includes(size) ? size : defaults.size;
  return view;
}

// ---- preferences kept in the browser

export interface Prefs { hidden: string[]; density: "comfortable" | "compact"; size: number; sorts: Sort[] }
/** What was stored, made safe to use: a column that is gone, a size that is not offered, or a value of the wrong kind is dropped. */
export function sanitizePrefs<T>(raw: unknown, columns: ColumnBase<T>[], defaults: Prefs): Prefs {
  if (typeof raw === "string") { try { raw = JSON.parse(raw); } catch { return defaults; } }
  if (!raw || typeof raw !== "object") return defaults;
  const r = raw as Record<string, unknown>;
  const ids = new Set(columns.map((c) => c.id));
  const hidden = Array.isArray(r.hidden) ? r.hidden.filter((x): x is string => typeof x === "string" && ids.has(x)) : defaults.hidden;
  const sorts = Array.isArray(r.sorts)
    ? r.sorts.flatMap((s): Sort[] => {
        const k = s as Sort | null;
        return k && typeof k === "object" && typeof k.id === "string" && (k.dir === "asc" || k.dir === "desc") && columns.some((c) => c.id === k.id && c.sortable) ? [{ id: k.id, dir: k.dir }] : [];
      }).slice(0, 3)
    : defaults.sorts;
  return {
    hidden,
    density: r.density === "compact" || r.density === "comfortable" ? r.density : defaults.density,
    size: (PAGE_SIZES as readonly number[]).includes(r.size as number) ? (r.size as number) : defaults.size,
    sorts,
  };
}
