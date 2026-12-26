// The Jobs page: every run the signed-in user may see, across projects. The server decides
// what that is; nothing here narrows or widens it. The logic is in jobs-logic.ts.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, type Me, type ProjectRow } from "./api";
import {
  ACTIVE, ENDED, ICONS, KINDS, RANGES, apiQuery, began, chipCount, feedStates,
  chipTone, isFiltered, unseen, parseFilters, patch, rangeFrom, shortSha, stateView, sumCounts,
  summary, ticks, timing, toSearch, trigger, visibleChips, NO_FILTERS,
  type Filters, type Job, type JobsReply,
} from "./jobs-logic";
import { sentence } from "./art";
import { ConfirmDialog } from "./dialog";
import { When } from "./entity-ui";
import { Select } from "./select";
import { formatDuration } from "./time";
import { Alert, Empty, Link, Title, useAction, useData } from "./ui";

const nowSecs = () => Math.floor(Date.now() / 1000);
/** The server's window for a search, in runs. Said here only to tell the reader. */
const SEARCH_WINDOW = "5,000";

/** Seconds since 1970, every second while `fast` and the tab is shown, else every half minute. */
function useNow(fast: boolean) {
  const [now, setNow] = useState(nowSecs);
  useEffect(() => {
    const tick = () => { if (!document.hidden) setNow(nowSecs()); };
    const timer = setInterval(tick, fast ? 1000 : 30_000);
    document.addEventListener("visibilitychange", tick);
    return () => { clearInterval(timer); document.removeEventListener("visibilitychange", tick); };
  }, [fast]);
  return now;
}

interface FeedState {
  items: Job[]; next: string | null; counts?: Record<string, number>; capped: boolean;
  status: "idle" | "loading" | "ready" | "error"; error: string;
  loadingMore: boolean; moreError: string;
  /** Runs newer than the top of the list that arrived while it was read, and whether there may be more. */
  fresh: number; freshMore: boolean;
}

const IDLE: FeedState = {
  items: [], next: null, capped: false, status: "idle", error: "", loadingMore: false, moreError: "", fresh: 0, freshMore: false,
};

/**
 * One list of runs for one query. It reloads when the query changes, checks again every five
 * seconds while the tab is shown and nothing is selected, and never moves a row by itself:
 * runs that arrive wait behind `fresh` until the reader asks. A list that is not `pageable`
 * is short and live, and simply shows the latest.
 */
function useFeed(query: string, enabled: boolean, pageable: boolean) {
  const [s, setS] = useState(IDLE);
  const current = useRef("");
  current.current = enabled ? query : "";
  const next = useRef<string | null>(null);
  next.current = s.next;

  const reload = useCallback(async () => {
    setS({ ...IDLE, status: "loading" });
    try {
      const r = await api<JobsReply>(`/runs?${query}`);
      if (current.current !== query) return;
      setS({ ...IDLE, status: "ready", items: r.items, next: r.next, counts: r.counts ?? undefined, capped: r.search_capped });
    } catch (e) {
      if (current.current === query) setS({ ...IDLE, status: "error", error: (e as Error).message });
    }
  }, [query]);

  const refresh = useCallback(async () => {
    try {
      const r = await api<JobsReply>(`/runs?${query}`);
      if (current.current !== query) return;
      setS((p) => {
        if (p.status !== "ready") return p;
        const base = { ...p, counts: r.counts ?? p.counts, capped: r.search_capped, error: "" };
        if (!pageable || p.items.length === 0) return { ...base, items: r.items, next: p.items.length ? p.next : r.next, fresh: 0, freshMore: false };
        const fresh = unseen(p.items, r.items);
        return { ...base, items: patch(p.items, r.items), fresh, freshMore: fresh === r.items.length && r.next !== null };
      });
    } catch (e) {
      if (current.current === query) setS((p) => (p.status === "ready" ? { ...p, error: (e as Error).message } : p));
    }
  }, [query, pageable]);

  const loadMore = useCallback(async () => {
    const before = next.current;
    if (!before) return;
    setS((p) => ({ ...p, loadingMore: true, moreError: "" }));
    try {
      const r = await api<JobsReply>(`/runs?${query}&before=${encodeURIComponent(before)}`);
      if (current.current !== query) return;
      setS((p) => {
        const seen = new Set(p.items.map((j) => j.id));
        return { ...p, loadingMore: false, items: [...p.items, ...r.items.filter((j) => !seen.has(j.id))], next: r.next };
      });
    } catch (e) {
      if (current.current === query) setS((p) => ({ ...p, loadingMore: false, moreError: (e as Error).message }));
    }
  }, [query]);

  useEffect(() => {
    if (enabled) void reload();
    else setS(IDLE);
  }, [enabled, reload]);

  useEffect(() => {
    if (!enabled) return;
    const check = () => {
      // A reader who has text selected is copying it: leave the page as it is.
      if (document.hidden || window.getSelection()?.toString()) return;
      void refresh();
    };
    const timer = setInterval(check, 5000);
    const shown = () => { if (!document.hidden) void refresh(); };
    document.addEventListener("visibilitychange", shown);
    return () => { clearInterval(timer); document.removeEventListener("visibilitychange", shown); };
  }, [enabled, refresh]);

  return { ...s, reload, refresh, loadMore };
}

const Glyph = ({ d, className = "" }: { d: string; className?: string }) => (
  <svg className={"jb-ico " + className} viewBox="0 0 16 16" aria-hidden="true"><path d={d} /></svg>
);

function StatePill({ job }: { job: Job }) {
  const v = stateView(job.state);
  return (
    <span className={`jb-pill t-${v.tone}${job.state === "running" ? " is-running" : ""}`}>
      <Glyph d={v.icon} />{v.label}
    </span>
  );
}

/** Cancels a run, after asking. The one way for every page that offers it. */
export function CancelButton({ job, done, text = "Cancel" }: { job: Pick<Job, "id" | "number" | "project">; done: () => unknown; text?: string }) {
  const action = useAction();
  const [asking, setAsking] = useState(false);
  const name = `run ${job.number} of ${job.project}`;
  return (
    <>
      <button type="button" className="danger" disabled={action.busy} aria-label={`Cancel ${name}`} onClick={() => setAsking(true)}>
        {action.busy ? "Cancelling…" : text}
      </button>
      {action.error && <span className="jb-fail" role="alert">{action.error}</span>}
      <ConfirmDialog open={asking} title={`Cancel ${name}?`} tone="danger" confirm="Cancel run" keep="Keep it running" busy={action.busy} error={action.error}
        onClose={() => setAsking(false)}
        onConfirm={() => void action.run(async () => { await api(`/runs/${job.id}/cancel`, {}); await done(); }).then(() => setAsking(false))}>
        <p>A queued run is cancelled at once. A running one is stopped when its runner next hears from the server.</p>
      </ConfirmDialog>
    </>
  );
}

function Row({ job, now, done }: { job: Job; now: number; done: () => Promise<unknown> }) {
  const t = trigger(job);
  const took = timing(job, now);
  const at = began(job);
  const note = job.waiting !== null ? { tone: "queued", text: `Waiting: ${job.waiting}` }
    : job.error ? { tone: job.state === "skipped" ? "muted" : "bad", text: sentence(job.error) } : null;
  return (
    <li className="jb-row" data-state={job.state}>
      <div className="jb-state">
        <span className="sr">Status: </span>
        <StatePill job={job} />
        {/* Beside the state, where nothing is cut: without it a failed check reads as a failed build. */}
        {job.gate && <span className="tag">Security check</span>}
        {job.cancelling && <span className="jb-cancelling">Cancelling…</span>}
      </div>
      <div className="jb-run">
        <Link to={`/projects/${job.project_id}`} className="jb-project"><span title={job.project}>{job.project}</span></Link>
        {/* A word joiner: the number never starts a line without the word before it. */}
        {"\u2060"}
        <Link to={`/runs/${job.id}`} className="jb-num"><span aria-hidden="true">#{job.number}</span><span className="sr">Run {job.number} of {job.project}</span></Link>
      </div>
      <div className="jb-what">
        <span className="sr">Commit: </span>
        <span className="jb-trigger" title={t.title}><Glyph d={ICONS[t.icon]} /><span className="wrap">{t.text}</span></span>
        {job.sha && <code className="jb-sha" title={job.sha}>{shortSha(job.sha)}</code>}
        {job.message && <span className="jb-msg" title={job.message}>{job.message}</span>}
        {job.author && <span className="jb-author" title={job.author}>{job.author}</span>}
      </div>
      {note && <p className={`jb-note t-${note.tone}`} title={note.text}>{note.text}</p>}
      <div className="jb-runner">
        <span className="sr">Runner: </span>
        {job.runner && job.runner_id !== null
          ? <Link to={`/jobs?runner=${job.runner_id}`} className="jb-runner-link"><span title={`Show the runs of ${job.runner}`}>{job.runner}</span></Link>
          : <span className="muted">{job.state === "queued" ? "No runner yet" : "No runner"}</span>}
      </div>
      <span className="jb-when">
        <span className="sr">{job.started_at === null ? "Created: " : "Started: "}</span><When at={at} />
      </span>
      <span className="jb-dur" title={took ? took.label : "Not recorded"}>
        <span className="sr">Time: </span>
        {took ? <><span className="jb-dur-label">{took.label}</span> {formatDuration(took.secs)}</> : <span className="muted"><span aria-hidden="true">–</span><span className="sr">Not recorded</span></span>}
      </span>
      <div className="jb-act">{job.can_cancel && <CancelButton job={job} done={done} />}</div>
    </li>
  );
}

function Group({ id, title, count, jobs, now, done }: { id: string; title?: string; count?: number; jobs: Job[]; now: number; done: () => Promise<unknown> }) {
  return (
    <section aria-labelledby={title ? id : undefined} aria-label={title ? undefined : "Runs"} className="jb-group">
      {title && <h2 id={id} className="jb-h">{title}{count !== undefined && <span className="jb-n">{count}</span>}</h2>}
      <ul className="jb-list">{jobs.map((j) => <Row key={j.id} job={j} now={now} done={done} />)}</ul>
    </section>
  );
}

function Skeleton() {
  return (
    <div className="jb-skeleton" role="status" aria-busy="true">
      <span className="sr">Loading runs…</span>
      {[0, 1, 2, 3, 4, 5].map((i) => <div key={i} className="jb-skel" aria-hidden="true" />)}
    </div>
  );
}

function Summary({ counts }: { counts?: Record<string, number> }) {
  if (!counts) return <p className="jb-summary muted">&nbsp;</p>;
  const { running, queued } = summary(counts);
  return (
    <p className="jb-summary">
      <span className={"jb-live" + (running ? " is-live" : "")}><span className="jb-dot t-run" aria-hidden="true" />Running <strong>{running}</strong></span>
      <span className="jb-live"><span className="jb-dot t-queued" aria-hidden="true" />Queued <strong>{queued}</strong></span>
    </p>
  );
}

export function JobsPage({ me }: { me: Me }) {
  // The view is the filters and the moment they were set: a time range is fixed to it, so
  // that the cursors of a list stay good for as long as the list does.
  const [view, setView] = useState(() => ({ filters: parseFilters(location.search), anchor: nowSecs() }));
  const { filters } = view;
  const projects = useData<ProjectRow[]>("/projects");

  const show = (filters: Filters) => {
    history.replaceState(null, "", "/jobs" + toSearch(filters));
    setView({ filters, anchor: nowSecs() });
  };
  const change = (next: Partial<Filters>) => show({ ...filters, ...next });
  useEffect(() => {
    // The address changed under us: the Jobs link again, or Back.
    const sync = () => {
      if (location.pathname === "/jobs") setView({ filters: parseFilters(location.search), anchor: nowSecs() });
    };
    addEventListener("popstate", sync);
    return () => removeEventListener("popstate", sync);
  }, []);

  // Text boxes act after a pause, and follow the address when it changes by other means.
  const [text, setText] = useState({ q: filters.q, branch: filters.branch });
  useEffect(() => setText({ q: filters.q, branch: filters.branch }), [filters.q, filters.branch]);
  useEffect(() => {
    if (text.q === filters.q && text.branch === filters.branch) return;
    const timer = setTimeout(() => change(text), 300);
    return () => clearTimeout(timer);
  }, [text]); // eslint-disable-line react-hooks/exhaustive-deps

  const from = rangeFrom(filters.range, view.anchor);
  const split = filters.state === "all";
  const active = useFeed(apiQuery(filters, feedStates(filters, "active"), from, { limit: "50" }), split, false);
  // With the active list above it, the list of finished runs leaves the counts to that one.
  const main = useFeed(apiQuery(filters, feedStates(filters, split ? "ended" : "all"), from, split ? { counts: "0" } : {}), true, true);
  const feeds = split ? [active, main] : [main];
  const counts = (split ? active.counts : undefined) ?? main.counts;
  // While a new filter loads, the chips and the header keep the numbers they had.
  const before = useRef<Record<string, number> | undefined>(undefined);
  if (counts) before.current = counts;
  const figures = counts ?? before.current;

  const now = useNow(ticks([...active.items, ...main.items], nowSecs()));
  const refreshAll = () => Promise.all(feeds.map((f) => f.refresh()));
  const reloadAll = () => feeds.forEach((f) => void f.reload());
  const showNew = () => { show(filters); scrollTo(0, 0); };

  const loading = feeds.some((f) => f.status === "idle" || f.status === "loading");
  const failed = feeds.find((f) => f.status === "error");
  const shown = feeds.reduce((n, f) => n + f.items.length, 0);
  const total = counts ? sumCounts(counts, []) : 0;
  const stale = feeds.find((f) => f.status === "ready" && f.error);
  const of = counts ? sumCounts(counts, split ? ENDED : feedStates(filters, "all")) : 0;
  const filtered = isFiltered(filters);
  const noProjects = projects.data?.length === 0;
  const known = !filters.project || (projects.data?.some((p) => String(p.id) === filters.project) ?? true);

  // The column of the Cancel button takes room only while a run can be cancelled.
  const acts = [...active.items, ...main.items].some((j) => j.can_cancel);

  return (
    <div className={acts ? "jb has-act" : "jb"}>
      <Title aside={<Summary counts={figures} />}>Jobs</Title>

      <div className="jb-chips" role="group" aria-label="Filter by state">
        {visibleChips(figures ?? {}, filters.state).map((c) => (
          <button key={c.key} type="button" className={`jb-chip t-${chipTone(c)}`} aria-pressed={filters.state === c.key} onClick={() => change({ state: c.key })}>
            {c.states.length > 0 && <span className="jb-dot" aria-hidden="true" />}
            {c.label}
            {figures && c.key !== "running" && c.key !== "queued" && <span className={chipCount(c, figures) ? "jb-count" : "jb-count zero"}>{chipCount(c, figures)}</span>}
          </button>
        ))}
      </div>

      <div className="jb-bar">
        <Select label="Project" searchable value={filters.project} onChange={(project) => change({ project })}
          options={[
            { value: "", label: "All projects" },
            ...(known ? [] : [{ value: filters.project, label: `Project ${filters.project}` }]),
            ...(projects.data ?? []).map((p) => ({ value: String(p.id), label: p.name, description: p.repo_url })),
          ]} />
        <Select label="Trigger" value={filters.kind} onChange={(kind) => change({ kind })}
          options={KINDS.map((k) => ({ value: k.key, label: k.label }))} />
        <Select label="Time range" value={filters.range} onChange={(range) => change({ range })}
          options={RANGES.map((r) => ({ value: r.key, label: r.label }))} />
        <input type="text" aria-label="Branch or tag, exact" placeholder="Branch or tag" maxLength={100} autoComplete="off"
          value={text.branch} onChange={(e) => setText({ ...text, branch: e.target.value })} />
        <input type="search" aria-label="Search project, branch, commit message, author or commit id" placeholder="Search runs"
          maxLength={100} autoComplete="off" value={text.q} onChange={(e) => setText({ ...text, q: e.target.value })} />
        {filters.runner && (
          <button type="button" className="jb-tag" onClick={() => change({ runner: "" })} aria-label={`Remove the filter on runner ${filters.runner}`}>
            Runner {filters.runner}<Glyph d={ICONS.failure} />
          </button>
        )}
        {filtered && <button type="button" className="jb-clear" onClick={() => show(NO_FILTERS)}>Clear filters</button>}
      </div>
      {filters.q && main.capped && <p className="jb-hint">A search reads the newest {SEARCH_WINDOW} runs you can see.</p>}

      <Alert>{stale && `Could not refresh: ${stale.error}. Showing what was loaded.`}</Alert>

      <div aria-live="polite" className="jb-fresh">
        {main.fresh > 0 && (
          <button type="button" className="jb-new" onClick={showNew}>
            {main.fresh}{main.freshMore ? "+" : ""} new run{main.fresh === 1 && !main.freshMore ? "" : "s"}. Show
          </button>
        )}
      </div>

      {failed ? (
        <div className="jb-error" role="alert">
          <p>Could not load the runs: {failed.error}</p>
          <button type="button" onClick={reloadAll}>Try again</button>
        </div>
      ) : loading ? <Skeleton />
        : noProjects ? (
          <Empty title="No projects yet">
            {me.admin ? <>Add one with <Link to="/projects/new">New project</Link>, or <a href="/github">connect GitHub</a>. Their runs will appear here.</> : "Ask an admin for access. The runs of your projects will appear here."}
          </Empty>
        ) : total === 0 && !filtered ? (
          <Empty title="No runs yet">A run appears here when a project builds, or when someone presses Run now on a <Link to="/">project</Link>.</Empty>
        ) : shown === 0 ? (
          <Empty title="No runs match these filters">
            <button type="button" onClick={() => show(NO_FILTERS)}>Clear filters</button>
          </Empty>
        ) : (
          <>
            <div className="jb-head" aria-hidden="true">
              <span>Status</span><span>Run</span><span>Commit</span><span>Runner</span><span>Started</span><span>Time</span><span />
            </div>
            {split && active.items.length > 0 && <Group id="jb-active" title="Active" count={sumCounts(counts ?? {}, ACTIVE)} jobs={active.items} now={now} done={refreshAll} />}
            {split && active.next && <p className="jb-hint">Showing the newest {active.items.length} active runs. Choose Running or Queued to see them all.</p>}
            {/* One list, not one per day: each row says its date. Named only where it follows the active runs. */}
            {main.items.length > 0 && <Group id="jb-done" title={split && active.items.length > 0 ? "Finished" : undefined} jobs={main.items} now={now} done={refreshAll} />}
            <p className="jb-foot muted">
              Showing {main.items.length}{counts ? ` of ${of}` : ""}{split ? " finished" : ""} runs
            </p>
            {main.next && (
              <div className="jb-more">
                <button type="button" disabled={main.loadingMore} onClick={() => void main.loadMore()}>{main.loadingMore ? "Loading…" : "Load more"}</button>
                {main.moreError && <span className="jb-fail" role="alert">Could not load more: {main.moreError}</span>}
              </div>
            )}
          </>
        )}
    </div>
  );
}
