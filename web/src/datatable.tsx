// A table of rows with everything a list of things needs: search, filters, sorting, columns, pages,
// selection with bulk actions, row actions, CSV, and a view that lives in the address. The logic is in tablelogic.ts.
//
// To use it: give it `rows`, a `rowId`, and `columns`. A column is { id, header, accessor, render? } and, to taste,
// sortable, searchable, filter ({ type, label, options }), hideable, defaultHidden, align, priority (3 = first to go
// when the table does not fit). Row actions are `rowActions(row)`; bulk actions are `bulkActions`.
import { type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { MenuButton, type MenuEntry, usePlaced } from "./menu";
import { FilterSelect, Select } from "./select";
import {
  activeFilterCount, applyView, type Cell, type ColumnBase, chosen, decodeView, emptyView, encodeView, highlightPlan, isSelected, joinValues,
  noSelection, PAGE_SIZES, pageState, paginate, type Prefs, sanitizePrefs, type Selection, selectAllMatching, sortRows, splitValues, toCsv,
  toggleRow, toggleSort, togglePage, type View,
} from "./tablelogic";
import { Empty, Link, navigate, useQuery } from "./ui";

export interface DataColumn<T> extends ColumnBase<T> {
  render?: (row: T) => ReactNode;
  align?: "start" | "end" | "center";
  /** Can the person hide it. Default yes. */
  hideable?: boolean;
  defaultHidden?: boolean;
  /** 1 stays; 3 is the first to go when the screen is narrower than a table. */
  priority?: 1 | 2 | 3;
  /** Takes the room the other columns leave: those are as wide as what is in them. Default: the first column. */
  grow?: boolean;
  /** On a phone's card, where the first column is the heading: "badge" stands beside it, "line" has a line of its
   * own, "bare" is among the details without its name. Default: among the details, named. */
  card?: "badge" | "line" | "bare";
}
export interface BulkAction<T> { id: string; label: string; tone?: "danger"; run: (rows: T[]) => void }

export interface DataTableProps<T> {
  /** Names the table for what is kept in the browser: columns, page size, sort. */
  tableKey: string;
  rows: T[] | undefined;
  rowId: (row: T) => string;
  columns: DataColumn<T>[];
  /** `["user", "users"]` */
  noun: [string, string];
  error?: string;
  onRetry?: () => void;
  rowActions?: (row: T) => (MenuEntry | "divider")[];
  bulkActions?: BulkAction<T>[];
  /** A row that may not be picked (yourself). */
  selectable?: (row: T) => boolean;
  /** The page of a row. Its first cell is a real link (a middle click and "open in a new tab" work) and a click anywhere on the row goes there. */
  rowHref?: (row: T) => string;
  /** A click on a row, or Enter on its first cell, when it has no page of its own (a quick preview). */
  onRowClick?: (row: T) => void;
  /** What a row is called, for a screen reader: "Select ada.lovelace", "Actions for ada.lovelace". Default: its id. */
  rowLabel?: (row: T) => string;
  /** What is said when nothing exists yet, and the way to make the first one (never a primary button: the page has one). */
  emptyText?: ReactNode;
  emptyAction?: ReactNode;
  /** A row to show, once: the page it is on is opened and it fades in. `onHighlighted` says it was shown, so that the owner can forget it. */
  highlightId?: string;
  onHighlighted?: () => void;
  csvName?: string;
  /** A list that is for finding things, not for taking away: no Export button. */
  noExport?: boolean;
  /** More in the toolbar: next to Export. */
  toolbarExtra?: ReactNode;
  defaultSort?: View["sorts"];
}

const DEFAULT_PREFS = (columns: DataColumn<never>[], sorts: View["sorts"]): Prefs => ({
  hidden: columns.filter((c) => c.defaultHidden).map((c) => c.id), size: 25, sorts,
});

function usePrefs<T>(key: string, columns: DataColumn<T>[], sorts: View["sorts"]) {
  const defaults = DEFAULT_PREFS(columns as DataColumn<never>[], sorts);
  const [prefs, setPrefs] = useState<Prefs>(() => {
    let raw: string | null = null;
    try { raw = localStorage.getItem(`flowgrid.table.${key}`); } catch { /* storage refused */ }
    return sanitizePrefs(raw, columns, defaults);
  });
  const save = (next: Prefs) => {
    setPrefs(next);
    try { localStorage.setItem(`flowgrid.table.${key}`, JSON.stringify(next)); } catch { /* kept until the page is closed */ }
  };
  return [prefs, save] as const;
}

const cellText = (v: Cell) => (Array.isArray(v) ? v.join(", ") : v == null ? "" : String(v));

export function DataTable<T>(p: DataTableProps<T>) {
  const { tableKey, rows, rowId, columns, noun, error, onRetry, rowActions, bulkActions, selectable, rowHref, onRowClick, emptyText, emptyAction, highlightId, onHighlighted, csvName, noExport, toolbarExtra } = p;
  const label = (row: T) => p.rowLabel?.(row) ?? rowId(row);
  const [prefs, savePrefs] = usePrefs(tableKey, columns, p.defaultSort ?? []);
  const defaults: View = { ...emptyView(prefs.size), sorts: prefs.sorts };
  const [query, setQuery] = useQuery();
  const view = decodeView(query, columns, defaults);
  const setView = (next: View) => {
    setQuery(encodeView(next, columns, defaults));
    if (next.size !== prefs.size || JSON.stringify(next.sorts) !== JSON.stringify(prefs.sorts)) savePrefs({ ...prefs, size: next.size, sorts: next.sorts });
  };

  // The search box answers after a pause, so that typing does not rebuild the list at every key. The view it changes is the
  // one of the moment it answers, not of the moment of the key.
  const [typed, setTyped] = useState(view.q);
  const latest = useRef(view);
  latest.current = view;
  useEffect(() => setTyped(view.q), [view.q]);
  useEffect(() => {
    if (typed === latest.current.q) return;
    const t = setTimeout(() => setView({ ...latest.current, q: typed, page: 1 }), 250);
    return () => clearTimeout(t);
  }, [typed]);

  const all = rows ?? [];
  const matching = useMemo(() => sortRows(applyView(all, columns, view), columns, view.sorts), [rows, columns, view.q, JSON.stringify(view.filters), JSON.stringify(view.sorts)]);
  const page = paginate(matching.length, view.page, view.size);
  const pageRows = matching.slice(page.offset, page.offset + page.size);
  const matchingIds = matching.map(rowId);
  const pickable = (r: T) => (selectable ? selectable(r) : true);
  const pageIds = pageRows.filter(pickable).map(rowId);
  const pickableIds = matching.filter(pickable).map(rowId);
  const shown = columns.filter((c) => !prefs.hidden.includes(c.id));
  const filtersOn = activeFilterCount(view);

  // On a phone everything but the search is behind "Filters".
  const [showFilters, setShowFilters] = useState(false);
  const filterable = columns.some((c) => c.filter);
  const filtersPicked = Object.values(view.filters).filter(Boolean).length;

  const [selection, setSelection] = useState<Selection>(noSelection);
  const filterKey = view.q + JSON.stringify(view.filters);
  useEffect(() => setSelection(noSelection), [filterKey]);
  // A row that stopped being pickable (or went) is no longer counted, as a bulk action no longer gets it.
  const picked = chosen(selection, pickableIds).length;
  const state = pageState(selection, pageIds);
  const head = useRef<HTMLInputElement>(null);
  useEffect(() => { if (head.current) head.current.indeterminate = state === "some"; }, [state]);

  // A new row is shown, once: its page is opened and it is brought into view. A poll, or a change of page afterwards, leaves it be.
  const handled = useRef("");
  useEffect(() => {
    const plan = highlightPlan(matchingIds, highlightId, view.size, page.page, handled.current);
    if (plan.action === "page") setView({ ...view, page: plan.page! });
    else if (plan.action === "scroll") {
      handled.current = highlightId!;
      document.getElementById(`row-${tableKey}-${highlightId}`)?.scrollIntoView({ block: "center" });
      onHighlighted?.();
    }
  }, [highlightId, rows, page.page]);

  const loading = !rows && !error;
  const count = rows ? (filtersOn ? `${matching.length} of ${all.length} ${noun[1]} match` : `${all.length} ${all.length === 1 ? noun[0] : noun[1]}`) : "";

  const exportCsv = () => {
    const blob = new Blob([toCsv(shown, matching)], { type: "text/csv;charset=utf-8" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = `${csvName ?? tableKey}.csv`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  };
  const clear = () => { setTyped(""); setView({ ...view, q: "", filters: {}, page: 1 }); };
  const setFilter = (id: string, value: string) => setView({ ...view, filters: { ...view.filters, [id]: value }, page: 1 });
  const bulkRows = () => { const ids = new Set(chosen(selection, pickableIds)); return all.filter((r) => ids.has(rowId(r))); };
  const sortLabel = (id: string) => { const s = view.sorts.find((x) => x.id === id); return s ? (s.dir === "asc" ? "ascending" : "descending") : "none"; };

  // The least important columns go until the table fits its card, then names are cut shorter, and only then does it
  // scroll. Measured, because the width a table needs depends on what is in it, and the width it has on the sidebar.
  const card = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const box = card.current;
    if (!box) return;
    const table = box.querySelector("table")!;
    let seen = "";
    const size = () => `${box.clientWidth} ${table.offsetWidth}`;
    const fit = () => {
      delete box.dataset.drop;
      for (const drop of ["3", "3 tight", "3 2 tight", "3 2 tight x"]) {
        if (table.offsetWidth <= box.clientWidth) break;
        box.dataset.drop = drop;
      }
      seen = size();
    };
    fit();
    const watch = new ResizeObserver(() => { if (size() !== seen) fit(); });
    watch.observe(box);
    watch.observe(table);
    return () => watch.disconnect();
  });

  if (error) {
    return <Empty title={`Could not load the ${noun[1]}`}><span role="alert">{error}</span>{onRetry && <> <button type="button" onClick={onRetry}>Try again</button></>}</Empty>;
  }
  if (rows && rows.length === 0) {
    return <Empty title={`No ${noun[1]} yet`} action={emptyAction}>{emptyText}</Empty>;
  }

  const cellClass = (c: DataColumn<T>) => `col-p${c.defaultHidden ? 1 : c.priority ?? 1} ${c.align ?? ""}${c.grow ?? c === columns[0] ? " grow" : ""}${c === columns[0] ? " card-lead" : c.card ? ` card-${c.card}` : ""}`;

  return (
    <section ref={card} className="dt-wrap" aria-label={noun[1]}>
      <div className="dt-bar">
        <input type="search" className="dt-search" aria-label={`Search ${noun[1]}`} placeholder={`Search ${noun[1]}`} value={typed} onChange={(e) => setTyped(e.target.value)} />
        {filterable && (
          <button type="button" className="dt-toggle" aria-expanded={showFilters} onClick={() => setShowFilters(!showFilters)}>
            <svg className="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 5h16l-6 8v6l-4-2v-4z" /></svg>Filters{filtersPicked ? ` (${filtersPicked})` : ""}
          </button>
        )}
        <div className={filterable && !showFilters ? "dt-controls shut" : "dt-controls"}>
          <div className="dt-filters" role="group" aria-label="Filters">
            {columns.filter((c) => c.filter).map((c) => (
              <FilterControl key={c.id} column={c} value={view.filters[c.id] ?? ""} onChange={(v) => setFilter(c.id, v)} />
            ))}
          </div>
          <div className="dt-tools">
            <ColumnsMenu columns={columns} hidden={prefs.hidden} onChange={(hidden) => savePrefs({ ...prefs, hidden })} />
            {!noExport && (
              <button type="button" onClick={exportCsv} disabled={!matching.length}>
                <svg className="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 4v11M7 11l5 5 5-5M5 20h14" /></svg>Export CSV
              </button>
            )}
            {toolbarExtra}
          </div>
          <div className="dt-sortbar">
            <Select size="md" label="Sort by" value={view.sorts[0]?.id ?? ""} placeholder="Default order"
              options={[{ value: "", label: "Default order" }, ...columns.filter((c) => c.sortable).map((c) => ({ value: c.id, label: c.header }))]}
              onChange={(id) => setView({ ...view, sorts: id ? [{ id, dir: view.sorts[0]?.dir ?? "asc" }] : [] })} />
            <button type="button" disabled={!view.sorts[0]} onClick={() => setView({ ...view, sorts: view.sorts.map((s, i) => (i ? s : { ...s, dir: s.dir === "asc" ? "desc" : "asc" })) })}>
              {view.sorts[0]?.dir === "desc" ? "Descending" : "Ascending"}
            </button>
          </div>
        </div>
      </div>
      <div className="dt-meta">
        <p className={filtersOn ? "muted" : "sr"} role="status" aria-live="polite">{count}{filtersOn ? ` · ${filtersOn} ${filtersOn === 1 ? "filter" : "filters"} active` : ""}</p>
        {filtersOn > 0 && <button type="button" className="ghost" onClick={clear}><svg className="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18" /></svg>Clear filters</button>}
      </div>

      {picked > 0 && (
        <div className="dt-bulk" role="region" aria-label="Selected rows">
          <strong>{picked} selected</strong>
          {bulkActions?.map((a) => <button key={a.id} type="button" className={a.tone === "danger" ? "danger" : ""} onClick={() => a.run(bulkRows())}>{a.label}</button>)}
          <button type="button" className="ghost" onClick={() => setSelection(noSelection)}>Clear selection</button>
        </div>
      )}
      {state === "all" && !selection.all && pickableIds.length > pageIds.length && (
        <p className="dt-more">All {pageIds.length} on this page are selected. <button type="button" className="ghost" onClick={() => setSelection(selectAllMatching())}>Select all {pickableIds.length} matching</button></p>
      )}

      <div className="dt-scroll">
        <table className="dt" aria-busy={loading}>
          <caption className="sr">{noun[1]}</caption>
          <thead>
            <tr>
              {(bulkActions || selectable) && (
                <th scope="col" className="sel">
                  <input ref={head} type="checkbox" aria-label="Select this page" checked={state === "all"} onChange={(e) => setSelection(togglePage(selection, pageIds, e.target.checked))} disabled={!pageIds.length} />
                </th>
              )}
              {shown.map((c) => (
                <th key={c.id} scope="col" className={cellClass(c)} aria-sort={c.sortable ? ({ ascending: "ascending", descending: "descending", none: "none" } as const)[sortLabel(c.id) as "ascending"] : undefined}>
                  {c.sortable
                    ? <button type="button" className="ghost sort" title="Click to sort. Shift and click to add a second key." onClick={(e) => setView({ ...view, sorts: toggleSort(view.sorts, c.id, e.shiftKey), page: 1 })}>
                        {c.header}<span className="arrow" aria-hidden="true">{view.sorts.find((s) => s.id === c.id)?.dir === "asc" ? "↑" : view.sorts.find((s) => s.id === c.id)?.dir === "desc" ? "↓" : ""}</span>
                      </button>
                    : c.header}
                </th>
              ))}
              {rowActions && <th scope="col" className="act"><span className="sr">Actions</span></th>}
            </tr>
          </thead>
          <tbody>
            {loading && Array.from({ length: 6 }, (_, i) => (
              <tr key={i} className="skeleton" aria-hidden="true">
                {(bulkActions || selectable) && <td className="sel" />}
                {shown.map((c) => <td key={c.id} className={cellClass(c)}><span className="bone" /></td>)}
                {rowActions && <td className="act" />}
              </tr>
            ))}
            {pageRows.map((row) => {
              const id = rowId(row);
              const on = isSelected(selection, id) && pickable(row);
              return (
                <tr key={id} id={`row-${tableKey}-${id}`} className={(on ? "picked " : "") + (id === highlightId ? "hl " : "") + (onRowClick || rowHref ? "click" : "")}
                  onClick={(e) => {
                    if ((e.target as HTMLElement).closest("a, button, input, label, select")) return;
                    if (rowHref) navigate(rowHref(row)); else onRowClick?.(row);
                  }}>
                  {(bulkActions || selectable) && (
                    <td className="sel">
                      <input type="checkbox" aria-label={`Select ${label(row)}`} checked={on} disabled={!pickable(row)} onChange={() => setSelection(toggleRow(selection, id, pickableIds))} />
                    </td>
                  )}
                  {shown.map((c, i) => {
                    const body = c.render ? c.render(row) : cellText(c.accessor(row));
                    return (
                      <td key={c.id} data-label={c.header} className={cellClass(c)}>
                        {i === 0 && rowHref ? <Link to={rowHref(row)} className="row-open">{body}</Link>
                          : i === 0 && onRowClick ? <button type="button" className="row-open" onClick={() => onRowClick(row)}>{body}</button> : body}
                      </td>
                    );
                  })}
                  {rowActions && <td className="act" data-label="Actions"><MenuButton label={`Actions for ${label(row)}`} entries={rowActions(row)} /></td>}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {rows && matching.length === 0 && (
        <div className="dt-none"><Empty title={`No ${noun[1]} match`}><button type="button" onClick={clear}>Clear filters</button></Empty></div>
      )}

      {/* Every row fits even the smallest page: there is nothing to turn and no size to choose. */}
      {rows && matching.length > PAGE_SIZES[0] && (
        <nav className="dt-pages" aria-label="Pages">
          <p className="muted">Showing {page.from} to {page.to} of {page.total}</p>
          <span className="inline-label">Rows per page
            <Select size="sm" variant="chip" plain aria-label="Rows per page" value={String(view.size)} options={PAGE_SIZES.map((n) => ({ value: String(n), label: String(n) }))} onChange={(n) => setView({ ...view, size: Number(n), page: 1 })} />
          </span>
          {page.pages > 1 && <div className="dt-pager">
            <button type="button" disabled={page.page <= 1} onClick={() => setView({ ...view, page: 1 })}>First</button>
            <button type="button" disabled={page.page <= 1} onClick={() => setView({ ...view, page: page.page - 1 })}>Previous</button>
            <span aria-current="page"><span className="dt-word">Page </span>{page.page} of {page.pages}</span>
            <button type="button" disabled={page.page >= page.pages} onClick={() => setView({ ...view, page: page.page + 1 })}>Next</button>
            <button type="button" disabled={page.page >= page.pages} onClick={() => setView({ ...view, page: page.pages })}>Last</button>
          </div>}
        </nav>
      )}
    </section>
  );
}

function FilterControl<T>({ column, value, onChange }: { column: DataColumn<T>; value: string; onChange: (v: string) => void }) {
  const f = column.filter!;
  if (f.type === "date") {
    const [from = "", to = ""] = value.split("..");
    const set = (a: string, b: string) => onChange(a || b ? `${a}..${b}` : "");
    return (
      <div className="dates" role="group" aria-label={f.label}><span className="muted">{f.label}</span>
        <input type="date" aria-label={`${f.label}, from`} value={from} onChange={(e) => set(e.target.value, to)} />
        <span aria-hidden="true">to</span>
        <input type="date" aria-label={`${f.label}, to`} value={to} onChange={(e) => set(from, e.target.value)} />
      </div>
    );
  }
  if (f.type === "text") return <input type="search" aria-label={f.label} placeholder={f.label} value={value} onChange={(e) => onChange(e.target.value)} />;
  const options = f.type === "boolean" ? [{ value: "true", label: "Yes" }, { value: "false", label: "No" }] : f.options ?? [];
  if (f.type === "multi") return <FilterSelect multiple label={f.label} options={options} value={splitValues(value)} onChange={(v) => onChange(joinValues(v))} />;
  return <FilterSelect label={f.label} options={options} value={value} onChange={onChange} />;
}

function ColumnsMenu<T>({ columns, hidden, onChange }: { columns: DataColumn<T>[]; hidden: string[]; onChange: (h: string[]) => void }) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  usePlaced(open, button, panel);
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => { if (!wrap.current?.contains(e.target as Node)) setOpen(false); };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") { setOpen(false); button.current?.focus(); } };
    addEventListener("pointerdown", away); addEventListener("keydown", esc);
    return () => { removeEventListener("pointerdown", away); removeEventListener("keydown", esc); };
  }, [open]);
  const choices = columns.filter((c) => c.hideable !== false);
  return (
    <div className="menu-wrap" ref={wrap}>
      <button ref={button} type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
        <svg className="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 5h16v14H4zM9 5v14M15 5v14" /></svg>Columns
      </button>
      {open && (
        <div ref={panel} className="menu-panel small cols menu-drop" role="group" aria-label="Columns">
          {choices.map((c) => (
            <label key={c.id} className="check">
              <input type="checkbox" checked={!hidden.includes(c.id)} onChange={(e) => onChange(e.target.checked ? hidden.filter((h) => h !== c.id) : [...hidden, c.id])} />{c.header}
            </label>
          ))}
        </div>
      )}
    </div>
  );
}
