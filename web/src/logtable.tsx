// The table of the audit log and of the activity pages: the filters, the rows, the pages and,
// when a row is open, its dialog. The state is the address: filters in the query string, the
// open entry in the path, so that a link shows what its sender saw.
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type Me } from "./api";
import { AuditSelect } from "./auditselect";
import { Icon } from "./icons";
import {
  EMPTY, SIZES, anyFilter, isNumbered, pageCount, pageItems, parseFilters, showing, toApiQuery, toSearch, words,
  type Filters, type LogRow, type Paged,
} from "./auditlib";
import { dayLabel, presetRange } from "./auditTime";
import { Badge, Menu, Pill, Sentence, When, Who, Avatar, moveTo, useNow, useSearch } from "./logbits";
import { Toolbar, actorKey, type Facets, type Features } from "./logfilters";
import { EntryDialog, type Chain } from "./entrydialog";

export type Col = "time" | "actor" | "action" | "target" | "outcome" | "project" | "from";
const LABELS: Record<Col, string> = { time: "Time", actor: "Actor", action: "Action", target: "Target", outcome: "Outcome", project: "Project", from: "From" };
const EMBEDDED: Record<Col, string> = { ...LABELS, time: "When", from: "IP address" };

export interface LogTableProps {
  kind: "audit" | "events";
  /** The list, as the API calls it: "/audit", "/events", "/projects/3/events". */
  path: string;
  /** Where the page is, without an entry: "/mgmt/audit". An entry is `${base}/${id}`. */
  base: string;
  /** One entry, as the API calls it. */
  detail: (id: number) => string;
  me: Me;
  openId?: number;
  features: Features;
  facetsPath?: string;
  chain?: Chain | null;
  /** More for the right of the toolbar, given what the table is showing. */
  extra?: (ctx: { f: Filters; range: { from?: number; to?: number } }) => ReactNode;
  /** Changes when something outside the table wants it to read again. */
  refresh?: number;
  noun: string;
  /** Inside another page: the filters are fixed (`preset`), nothing is written to the address (the page's
   * own state holds the page and the open entry), only `columns` show, and a row opens a centred dialog. */
  embed?: { preset: Partial<Filters>; columns: Col[]; empty: string };
}

const store = {
  read<T>(key: string, fallback: T): T {
    try { const v = localStorage.getItem(key); return v ? (JSON.parse(v) as T) : fallback; } catch { return fallback; }
  },
  write(key: string, value: unknown) { try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* private mode */ } },
};

function rangeOf(f: Filters): { from?: number; to?: number } {
  if (f.range === "custom") return { from: f.from, to: f.to };
  return f.range ? presetRange(f.range, Date.now() / 1000) : {};
}

function useColumns(kind: string, features: Features) {
  const all: Col[] = useMemo(() => ["time", "actor", "action", "target", ...(features.outcome ? (["outcome"] as Col[]) : []), ...(features.project ? (["project"] as Col[]) : []), ...(features.from ? (["from"] as Col[]) : [])], [features]);
  // On a screen too narrow for every column, the project and the address start hidden.
  const [hidden, setHidden] = useState<Col[]>(() => store.read<Col[]>(`fg-log-hidden-${kind}`, innerWidth < 1500 ? ["project", "from"] : []));
  const shown = all.filter((c) => !hidden.includes(c));
  const toggle = (c: Col) => {
    const next = hidden.includes(c) ? hidden.filter((h) => h !== c) : [...hidden, c];
    setHidden(next);
    store.write(`fg-log-hidden-${kind}`, next);
  };
  return { all, shown, toggle };
}

export function LogTable(props: LogTableProps) {
  const { kind, path, base, detail, me, features, chain = null, noun, embed } = props;
  const urlSearch = useSearch();
  const [own, setOwn] = useState<Filters>(() => ({ ...EMPTY, ...embed?.preset }));
  const [ownOpen, setOwnOpen] = useState<number>();
  const search = embed ? toSearch(own) : urlSearch;
  const openId = embed ? ownOpen : props.openId;
  const f = useMemo(() => parseFilters(search), [search]);
  const now = useNow();
  const [data, setData] = useState<Paged | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [facets, setFacets] = useState<Facets | null>(null);
  const [fresh, setFresh] = useState(0);
  const [tick, setTick] = useState(0);
  const [density, setDensity] = useState<"comfortable" | "compact">(() => store.read("fg-log-density", "comfortable"));
  const cols = useColumns(kind, features);
  const top = useRef<HTMLDivElement>(null);
  const pending = useRef<"first" | "last" | null>(null);
  const [capped, setCapped] = useState(false);

  const set = useCallback((next: Filters) => (embed ? setOwn(next) : moveTo(location.pathname + toSearch(next), true)), []);
  const show = (id: number, replace = false) => (embed ? setOwnOpen(id) : moveTo(`${base}/${id}${search}`, replace));
  const setPaged = (next: Filters) => {
    set(next);
    requestAnimationFrame(() => top.current?.scrollIntoView({ block: "start" }));
  };

  useEffect(() => {
    if (!features.facets || !props.facetsPath) return;
    api<Facets>(props.facetsPath).then(setFacets, () => setFacets(null));
  }, [features.facets, props.facetsPath, props.refresh]);

  // Read the list. A new address, or a push from outside, reads it again.
  useEffect(() => {
    let live = true;
    setLoading(true);
    api<Paged>(`${path}?${toApiQuery(f, rangeOf(f))}`).then(
      (d) => {
        if (!live) return;
        setData(d); setError(""); setFresh(0);
        if (d.total !== null) setCapped(d.total_capped);
      },
      (e: Error) => { if (live) setError(e.message); },
    ).finally(() => { if (live) setLoading(false); });
    return () => { live = false; };
    // The address is the whole question; `f` is made from it.
  }, [path, search, tick, props.refresh]); // eslint-disable-line react-hooks/exhaustive-deps

  // A page past the end, after the list got shorter: the last one there is.
  useEffect(() => {
    if (data && data.entries.length === 0 && f.page > 1 && data.total !== null) set({ ...f, page: pageCount(data.total, f.size) });
  }, [data]); // eslint-disable-line react-hooks/exhaustive-deps

  // What is new since this page was read, counted every ten seconds while it is looked at.
  useEffect(() => {
    if (!data || f.page !== 1 || f.cursor || f.sort !== "desc") return;
    const newest = data.entries[0]?.id ?? 0;
    const t = setInterval(() => {
      if (document.hidden) return;
      api<Paged>(`${path}?${toApiQuery(f, rangeOf(f), { newer_than: String(newest) })}`).then((d) => setFresh(d.new_count ?? 0), () => undefined);
    }, 10_000);
    return () => clearInterval(t);
  }, [data, path, search]); // eslint-disable-line react-hooks/exhaustive-deps

  const rows = data?.entries ?? [];
  const index = openId === undefined ? -1 : rows.findIndex((r) => r.id === openId);

  // After stepping past the end of a page: the dialog goes on with the first or last row of the next.
  useEffect(() => {
    if (!pending.current || !data || loading) return;
    const want = pending.current === "first" ? data.entries[0] : data.entries[data.entries.length - 1];
    pending.current = null;
    if (want) show(want.id, true);
  }, [data, loading]); // eslint-disable-line react-hooks/exhaustive-deps

  const open = (id: number) => show(id);
  const close = () => {
    if (embed) setOwnOpen(undefined);
    else if (history.state?.al) history.back();
    else moveTo(base + search, true);
    requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-row="${openId}"]`)?.focus());
  };
  const step = (by: 1 | -1) => {
    const next = rows[index + by];
    if (next) { show(next.id, true); return; }
    if (!data) return;
    // Past the edge of the page: the page after it, if there is one.
    if (by === 1 && data.next) { pending.current = "first"; setPaged(f.cursor || !isNumbered(data.total, data.total_capped) ? { ...f, page: 1, cursor: data.next, dir: "next" } : { ...f, page: f.page + 1 }); }
    if (by === -1 && data.prev) { pending.current = "last"; setPaged(f.cursor || !isNumbered(data.total, data.total_capped) ? { ...f, page: 1, cursor: data.prev, dir: "prev" } : { ...f, page: Math.max(1, f.page - 1) }); }
    if (by === -1 && !data.prev && f.page > 1 && isNumbered(data.total, data.total_capped)) { pending.current = "last"; setPaged({ ...f, page: f.page - 1 }); }
  };

  const pick = (key: "actor" | "target" | "project", value: string) => set({ ...f, [key]: value, page: 1, cursor: "", dir: "next" });
  const groups = useMemo(() => {
    const out: { key: string; label: string; rows: LogRow[] }[] = [];
    for (const r of rows) {
      const label = dayLabel(r.at, now);
      const last = out[out.length - 1];
      if (last && last.label === label) last.rows.push(r); else out.push({ key: `${label}-${r.id}`, label, rows: [r] });
    }
    return out;
  }, [rows, now]);

  const empty = !loading && !error && rows.length === 0;
  const filtered = !embed && anyFilter(f);
  const columns = embed?.columns ?? cols.shown;
  const labels = embed ? EMBEDDED : LABELS;
  const numbered = data ? isNumbered(data.total, data.total_capped) : false;
  const total = data?.total ?? null;

  return (
    <section className={`al al-${kind}`} aria-label={`${noun} log`}>
      <div ref={top} className="al-anchor" />
      {!embed && <Toolbar f={f} set={set} facets={facets} features={features} total={f.cursor ? null : total} capped={capped}
        extra={<>
          {props.extra?.({ f, range: rangeOf(f) })}
          <Menu icon="columns" label="Columns">
            <p className="al-menu-title">Show columns</p>
            {cols.all.map((c) => (
              <label key={c} className="al-check">
                <input type="checkbox" checked={cols.shown.includes(c)} disabled={c === "time" || c === "action"} onChange={() => cols.toggle(c)} />
                {LABELS[c]}
              </label>
            ))}
            <p className="al-menu-title">Row height</p>
            {(["comfortable", "compact"] as const).map((d) => (
              <label key={d} className="al-check">
                <input type="radio" name={`density-${kind}`} checked={density === d} onChange={() => { setDensity(d); store.write("fg-log-density", d); }} />
                {d === "compact" ? "Compact" : "Comfortable"}
              </label>
            ))}
          </Menu>
        </>} />}

      {!embed && features.views && (f.actor || f.target) && <ViewCard f={f} set={set} rows={rows} facets={facets} total={f.cursor ? null : total} noun={noun} me={me.id} />}

      {fresh > 0 && f.page === 1 && !f.cursor && (
        <button type="button" className="al-new" onClick={() => setTick((t) => t + 1)}>
          <Icon name="refresh" />{fresh >= 100 ? "100+" : fresh} new {fresh === 1 ? "entry" : "entries"}. Show {fresh === 1 ? "it" : "them"}
        </button>
      )}

      {error && (
        <div className="al-state al-state-bad" role="alert">
          <Icon name="alert_triangle" />
          <div><strong>Could not load the {noun.toLowerCase()} log.</strong><p>{error}</p></div>
          <button type="button" onClick={() => { setLoading(true); setTick((t) => t + 1); }}>Try again</button>
        </div>
      )}

      {!error && (
        <table className={`al-table al-${density}${loading ? " is-loading" : ""}`} aria-busy={loading}>
          <caption className="sr">
            {noun} log, {f.sort === "desc" ? "newest" : "oldest"} first. Press Enter on a row to open its details.
          </caption>
          <thead>
            <tr>
              {columns.map((c) => (
                <th key={c} scope="col" className={`c-${c}`} aria-sort={c === "time" ? (f.sort === "desc" ? "descending" : "ascending") : undefined}>
                  {c === "time" ? (
                    <button type="button" className="al-sort" onClick={() => setPaged({ ...f, sort: f.sort === "desc" ? "asc" : "desc", page: 1, cursor: "", dir: "next" })}
                      title={f.sort === "desc" ? "Newest first. Show the oldest first" : "Oldest first. Show the newest first"}>
                      {labels.time} <Icon name={f.sort === "desc" ? "arrow_down" : "arrow_up"} />
                    </button>
                  ) : labels[c]}
                </th>
              ))}
            </tr>
          </thead>
          {loading && rows.length === 0 && (
            <tbody className="al-skeleton" aria-hidden="true">
              {Array.from({ length: Math.min(f.size, 8) }, (_, i) => <tr key={i}><td colSpan={columns.length}><span className="al-bar" /></td></tr>)}
            </tbody>
          )}
          {groups.map((g) => (
            <tbody key={g.key}>
              <tr className="al-day"><th scope="rowgroup" colSpan={columns.length}>{g.label}</th></tr>
              {g.rows.map((r) => (
                <Row key={r.id} row={r} cols={columns} labels={labels} me={me.id} now={now} selected={r.id === openId}
                  onOpen={() => open(r.id)} onPick={features.views && !embed ? pick : undefined} noun={noun} />
              ))}
            </tbody>
          ))}
        </table>
      )}

      {empty && (
        <div className="al-state">
          <Icon name={filtered ? "search" : "history"} />
          <div>
            <strong>{embed ? embed.empty : filtered ? "No entries match these filters." : `Nothing has been recorded in the ${noun.toLowerCase()} log yet.`}</strong>
            <p>{filtered ? "Widen the time range or remove a filter." : "Entries appear here as things happen."}</p>
          </div>
          {filtered && <button type="button" onClick={() => set({ ...EMPTY, size: f.size })}>Clear all filters</button>}
        </div>
      )}

      {data && !error && rows.length > 0 && <Pager f={f} set={setPaged} data={data} numbered={numbered} capped={capped} />}

      {openId !== undefined && (
        <EntryDialog
          kind={kind} id={openId} path={detail(openId)} me={me.id} chain={chain} base={base}
          row={rows[index] ?? null} canPrev={index > 0 || !!data?.prev || (numbered && f.page > 1)}
          canNext={(index >= 0 && index < rows.length - 1) || !!data?.next} link={`${location.origin}${base}/${openId}${search}`}
          onPrev={() => step(-1)} onNext={() => step(1)} onClose={close} views={features.views} modal={!!embed}
        />
      )}
    </section>
  );
}

function Row({ row, cols, labels, me, now, selected, onOpen, onPick, noun }: {
  row: LogRow; cols: Col[]; labels: Record<Col, string>; me: number; now: number; selected: boolean; onOpen: () => void;
  onPick?: (key: "actor" | "target" | "project", value: string) => void; noun: string;
}) {
  const cell = (c: Col): ReactNode => {
    switch (c) {
      case "time": return <When at={row.at} now={now} />;
      case "actor": return <Who row={row} me={me} />;
      case "action": return (
        <span className="al-action">
          <Badge tone={row.tone} icon={row.icon} />
          <span className="al-action-text">
            <Sentence row={row} me={me} onPick={onPick} />
            {!row.known && <span className="muted al-hint">Unrecognised action</span>}
            {row.changes_omitted ? <span className="muted al-hint">{row.changes_omitted} more changes not recorded</span> : null}
          </span>
        </span>
      );
      case "target": return row.target ? (
        <span className="al-target">
          {onPick && row.target.id !== null
            ? <button type="button" className={`al-ent${row.target.exists ? "" : " al-gone"}`} onClick={(e) => { e.stopPropagation(); onPick("target", `${row.target!.kind}:${row.target!.id}`); }}>{row.target.name || `#${row.target.id}`}</button>
            : <span className={`al-ent${row.target.exists ? "" : " al-gone"}`}>{row.target.name || `#${row.target.id ?? "?"}`}</span>}
          <span className="muted al-hint">{words(row.target.kind)}{row.target.exists ? "" : ", deleted"}</span>
        </span>
      ) : <span className="muted">—</span>;
      case "outcome": return row.outcome ? <Pill outcome={row.outcome} /> : <span className="muted">—</span>;
      case "project": return row.project ? (
        onPick && row.project.id !== null
          ? <button type="button" className="al-chipbtn" onClick={(e) => { e.stopPropagation(); onPick("project", String(row.project!.id)); }}><Icon name="folder" />{row.project.name}</button>
          : <span className="al-chipbtn"><Icon name="folder" />{row.project.name}</span>
      ) : <span className="muted">—</span>;
      case "from": return row.client_address ? <code className="al-addr">{row.client_address}</code> : <span className="muted">—</span>;
    }
  };
  return (
    <tr
      className={`al-row tone-${row.tone}${selected ? " is-open" : ""}`} tabIndex={0} data-row={row.id} title="Open the details" aria-label={`${noun} entry ${row.id}: ${row.message}. Press Enter for the details.`}
      onClick={onOpen}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onOpen(); }
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          e.preventDefault();
          const sib = (e.key === "ArrowDown" ? nextRow : prevRow)(e.currentTarget);
          sib?.focus();
        }
      }}
    >
      {cols.map((c) => <td key={c} data-label={labels[c]} className={`c-${c}`}>{cell(c)}</td>)}
    </tr>
  );
}

const rowsIn = (from: HTMLElement) => Array.from(from.closest("table")?.querySelectorAll<HTMLElement>("tr.al-row") ?? []);
const nextRow = (el: HTMLElement) => { const l = rowsIn(el); return l[l.indexOf(el) + 1]; };
const prevRow = (el: HTMLElement) => { const l = rowsIn(el); return l[l.indexOf(el) - 1]; };

/** "Everything Priya did" or "The history of project api-server", with the way back. */
function ViewCard({ f, set, rows, facets, total, noun, me }: { f: Filters; set: (f: Filters) => void; rows: LogRow[]; facets: Facets | null; total: number | null; noun: string; me: number }) {
  let title = "", sub = "", avatar: ReactNode = null;
  if (f.actor) {
    const a = facets?.actors.find((x) => actorKey(x) === f.actor) ?? rows.find((r) => actorKey(r.actor) === f.actor)?.actor;
    const name = a ? (a.kind === "system" ? "System" : a.kind === "anonymous" ? "Someone who was not signed in" : a.kind === "runner" ? `Runner ${a.name}` : a.name) : f.actor;
    const you = a && "id" in a && a.kind === "user" && a.id === me;
    title = you ? "Everything you did" : `Everything ${name} did`;
    sub = `The actor view: every entry where ${you ? "you are" : "they are"} the one who acted.`;
    avatar = <Avatar name={a?.name ?? name} kind={a?.kind ?? "user"} />;
  } else if (f.target) {
    const [kind] = f.target.split(":");
    const t = rows.find((r) => r.target && `${r.target.kind}:${r.target.id}` === f.target)?.target;
    title = `The history of ${words(kind ?? "").toLowerCase()} ${t ? t.current ?? t.name : f.target}`;
    sub = `The target view: every entry where this ${(kind ?? "").replaceAll("_", " ")} is what was acted on.${t && !t.exists ? " It no longer exists." : ""}`;
    avatar = <span className="al-avatar av-run" aria-hidden="true"><Icon name="history" /></span>;
  }
  return (
    <div className="al-view">
      {avatar}
      <div className="al-view-text">
        <h2>{title}</h2>
        <p className="muted">{sub} {total !== null ? `${total.toLocaleString("en-US")} ${total === 1 ? "entry" : "entries"} with the other filters applied.` : ""}</p>
      </div>
      <button type="button" onClick={() => set({ ...f, actor: "", target: "", page: 1, cursor: "", dir: "next" })}>Back to the full {noun.toLowerCase()} log</button>
    </div>
  );
}

const SIZE_OPTIONS = SIZES.map((s) => ({ value: String(s), label: String(s) }));

function Pager({ f, set, data, numbered, capped }: { f: Filters; set: (f: Filters) => void; data: Paged; numbered: boolean; capped: boolean }) {
  const pages = data.total !== null ? pageCount(data.total, f.size) : 0;
  const text = showing(data.page, f.size, f.cursor ? null : data.total, capped, data.entries.length);
  const announce = numbered ? `Page ${data.page} of ${pages}. ${text}.` : text;
  const go = (page: number) => set({ ...f, page, cursor: "", dir: "next" });
  const seek = (cursor: string, dir: "next" | "prev") => set({ ...f, page: 1, cursor, dir });
  const hasPrev = numbered ? data.page > 1 : !!data.prev;
  const hasNext = numbered ? data.page < pages : !!data.next;
  return (
    <nav className="al-pager" aria-label="Pages">
      <AuditSelect compact label="Rows per page" value={String(f.size)} options={SIZE_OPTIONS}
        onChange={(v) => set({ ...f, size: Number(v), page: 1, cursor: "", dir: "next" })} />
      <p className="al-showing">{text}{!numbered && !f.cursor && capped ? ". Use Previous and Next beyond that." : ""}</p>
      <div className="al-pages">
        <button type="button" disabled={!hasPrev} onClick={() => (numbered ? go(data.page - 1) : seek(data.prev!, "prev"))}>
          <Icon name="chevron_left" />Previous
        </button>
        {numbered && (
          <ol className="al-numbers">
            {pageItems(data.page, pages).map((p, i) => (
              <li key={`${p}-${i}`}>
                {p === "gap" ? <span className="al-gap" aria-hidden="true">…</span> : (
                  <button type="button" className={p === data.page ? "is-current" : undefined} aria-current={p === data.page ? "page" : undefined}
                    aria-label={`Page ${p}`} onClick={() => go(p)}>{p}</button>
                )}
              </li>
            ))}
          </ol>
        )}
        <button type="button" disabled={!hasNext} onClick={() => (numbered ? go(data.page + 1) : seek(data.next!, "next"))}>
          Next<Icon name="chevron_right" />
        </button>
      </div>
      <p className="sr" role="status" aria-live="polite">{announce}</p>
    </nav>
  );
}
