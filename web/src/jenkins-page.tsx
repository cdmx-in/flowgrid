// Migrate from Jenkins: connect, discover, analyse, select, import, report. Admin only: the
// server refuses everything here to anyone else. Untrusted text (job names, scripts, Jenkins'
// own words) is only ever rendered as React text.
import { type FormEvent, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import "./jenkins.css";
import { api, type Me } from "./api";
import { sentence } from "./art";
import {
  type Action, acknowledgeList, actionLabel, actionTone, ariaSort, canApply, classHint, classLabel, classTone, clampPage, codeOptions, countBy,
  type Filters, filtered, filterJobs, findingCount, findingLabel, type Finding, flagLabel, importable, invertVisible, type JenkinsConnection,
  type JenkinsJob, type JobDetail, type JobsData, kindLabel, needsToken, nextSort, nextSteps, noFilters, optionsOf, pageCount,
  pageSizes, pageSlice, pageState, pct, phaseLabel, type Plan, planCounts, type Preview, prune, ranked, rangeLabel, reportName,
  reportUrl, resumeStep, runnerLabels, type Scan, scanPercent, scanStopped, selectionCounts, selectVisible, severityLabel, severityTone, sortBy,
  type Sort, type SortKey, sortedIds, sortFindings, statusLabel, startLabel, statusTone, testMode, type TestResult, toggle, toggleAllAck, toggleIn, togglePage,
  type Tone, top, urlProblem, when, whyNot, worst, clearVisible, listed, needAck, previewMatches,
} from "./jenkins";
import { MigrateDrawer, useMigrateConfirm } from "./migrate-dialog";
import { MigrateSelect } from "./migrate-select";
import { Alert, Empty, guardLeaving, Loading, Title, useAction, useData } from "./ui";
import { CodeEditor, selectLine } from "./code";
import { fileMarks } from "./pipeline-ui";
import { type Checked, issuesOf } from "./steps";

// ---- small parts ----

// Shapes for every state, so that colour is never the only sign. 16 by 16, stroked.
const glyphs: Record<string, string> = {
  tick: "M3 8.5 6.5 12 13 4.5",
  tickline: "M3 7 6 10 12 3.5M3 13.5h10",
  triangle: "M8 2.5 14 13H2zM8 6.5v3M8 11.5v.01",
  cross: "M4 4l8 8M12 4l-8 8",
  box: "M3 3h10v10H3zM6 6l4 4M10 6l-4 4",
  dot: "M8 8h.01",
  info: "M8 7.5v4M8 4.5v.01M8 1.5a6.5 6.5 0 1 0 .01 0",
  pencil: "M3 13l.8-3L11 2.8 13.2 5 6 12.2z",
  plus: "M8 3v10M3 8h10",
};
const classGlyph = { ready: "tick", ready_with_notes: "tickline", partial: "triangle", manual: "box" } as const;
const statusGlyph = { not_started: "dot", draft_ready: "pencil", imported: "tick", needs_manual_work: "box" } as const;
const severityGlyph = { info: "info", warn: "triangle", blocker: "box", fatal: "cross" } as const;
const actionGlyph: Record<Action, string> = {
  create: "plus", already_imported: "tick", name_taken: "triangle", no_draft: "box", invalid_draft: "cross", needs_acknowledgement: "triangle",
};

function Tag({ tone, glyph, children }: { tone: Tone; glyph: string; children: ReactNode }) {
  return (
    <span className={"tag tone-" + tone}>
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d={glyphs[glyph]} /></svg>
      {children}
    </span>
  );
}
const ClassTag = ({ c }: { c: string }) => (
  <Tag tone={classTone[c] ?? "muted"} glyph={classGlyph[c as keyof typeof classGlyph] ?? "dot"}>{classLabel[c] ?? c}</Tag>
);
const StatusTag = ({ s }: { s: string }) => (
  <Tag tone={statusTone[s] ?? "muted"} glyph={statusGlyph[s as keyof typeof statusGlyph] ?? "dot"}>{statusLabel[s] ?? s}</Tag>
);

const plural = (n: number, one: string, many = one + "s") => `${n} ${n === 1 ? one : many}`;

/** Each finding with what it means and what to do instead. A line number is a line of the draft. */
function Findings({ findings, onLine }: { findings: Finding[]; onLine?: (line: number) => void }) {
  if (!findings.length) return <p className="muted">Nothing to note: nothing in this job needs attention.</p>;
  return (
    <ul className="findings">
      {sortFindings(findings).map((f, i) => (
        <li key={i} className={"tone-" + severityTone[f.severity]}>
          <p className="head">
            <Tag tone={severityTone[f.severity]} glyph={severityGlyph[f.severity]}>{severityLabel[f.severity]}</Tag>
            <strong>{f.title || findingLabel(f.code)}</strong>
            <code>{f.code}</code>
            {f.line !== null && (onLine
              ? <button type="button" className="link" onClick={() => onLine(f.line!)}>Line {f.line}</button>
              : <span className="muted">Line {f.line}</span>)}
          </p>
          {f.preview && <p className="muted">Starts with <code>{f.preview}</code>. The value is not shown. Move it to a Flowgrid secret.</p>}
          {f.explain && <p>{f.explain}</p>}
          {f.suggestion && <p className="suggest"><span>Instead</span> {f.suggestion}</p>}
        </li>
      ))}
    </ul>
  );
}

function FindingChips({ job }: { job: JenkinsJob }) {
  if (!job.findings.length) return <span className="muted">None</span>;
  const shown = sortFindings(job.findings).slice(0, 1);
  const sev = worst(job.findings)!;
  return (
    <span className="chips">
      <Tag tone={severityTone[sev]} glyph={severityGlyph[sev]}>{findingCount(job.findings)}</Tag>
      {shown.map((f, i) => <span key={i} className="chip">{findingLabel(f.code)}</span>)}
    </span>
  );
}

// ---- the jobs table: toolbar, sortable headers, rows, pagination ----

interface TableProps {
  jobs: JenkinsJob[];
  filters: Filters;
  setFilters: (f: Filters) => void;
  open: (id: number) => void;
  /** Set where jobs are picked: adds the checkbox column and the bulk buttons. */
  pick?: { sel: Set<number>; setSel: (s: Set<number>) => void };
}

const columns: { key: SortKey | null; label: string }[] = [
  { key: "path", label: "Job" }, { key: "kind", label: "Type" }, { key: "class", label: "Conversion" },
  { key: "findings", label: "Findings" }, { key: "status", label: "Status" },
];

function JobsTable({ jobs, filters, setFilters, open, pick }: TableProps) {
  const [sort, setSort] = useState<Sort>({ key: "path", dir: "asc" });
  const [page, setPage] = useState(1);
  const [size, setSize] = useState(25);
  const matching = useMemo(() => sortBy(filterJobs(jobs, filters), sort), [jobs, filters, sort]);
  const at = clampPage(page, matching.length, size);
  const rows = pageSlice(matching, at, size);
  const pages = pageCount(matching.length, size);
  const key = JSON.stringify(filters);
  useEffect(() => setPage(1), [key]);
  const options = useMemo(() => ({
    cls: optionsOf(classLabel, countBy(jobs, (j) => j.class), classHint),
    kind: optionsOf(kindLabel, countBy(jobs, (j) => j.kind)),
    status: optionsOf(statusLabel, countBy(jobs, (j) => j.status)),
    code: codeOptions(jobs).slice(0, 200),
  }), [jobs]);
  const on = <K extends keyof Filters>(name: K) => (value: Filters[K]) => setFilters({ ...filters, [name]: value });
  const state = pick ? pageState(pick.sel, rows) : "none";
  const canPick = rows.some(importable);
  const counts = pick ? selectionCounts(jobs, pick.sel) : undefined;
  return (
    <section aria-label="Jobs">
      <div className="toolbar">
        <label className="search">
          <input type="search" aria-label="Search" value={filters.search} onChange={(e) => on("search")(e.target.value)} maxLength={100}
            placeholder="Search path, label, plugin, repository" />
        </label>
        <MigrateSelect multiple label="Conversion" value={filters.cls} onChange={on("cls")} options={options.cls} />
        <MigrateSelect multiple label="Type" value={filters.kind} onChange={on("kind")} options={options.kind} />
        <MigrateSelect multiple label="Status" value={filters.status} onChange={on("status")} options={options.status} />
        <MigrateSelect multiple searchable label="Finding" value={filters.code} onChange={on("code")} options={options.code} />
        <div className="count" role="status">
          <span>{plural(matching.length, "job")}{matching.length !== jobs.length && ` of ${jobs.length}`}</span>
          {filtered(filters) && <button type="button" onClick={() => setFilters(noFilters)}>Clear filters</button>}
        </div>
      </div>
      {pick && (
        <div className="bulk">
          <button type="button" onClick={() => pick.setSel(selectVisible(pick.sel, matching))}>Select all {matching.length === jobs.length ? "" : "matching "}jobs</button>
          <button type="button" onClick={() => pick.setSel(clearVisible(pick.sel, matching))}>Clear {matching.length === jobs.length ? "" : "matching "}selection</button>
          <button type="button" onClick={() => pick.setSel(invertVisible(pick.sel, matching))}>Invert</button>
          <span className="muted" role="status">
            {counts!.selected} selected{counts!.withSecrets > 0 && `, ${counts!.withSecrets} with a possible secret`}
          </span>
        </div>
      )}
      <div className="tablewrap">
        <table className={"jtable" + (pick ? " picking" : "")}>
          <caption className="sr">Jenkins jobs, sorted by {columns.find((c) => c.key === sort.key)?.label.toLowerCase()}, {plural(matching.length, "job")}</caption>
          <thead>
            <tr>
              {pick && (
                <th scope="col" className="pickcol">
                  <input type="checkbox" aria-label="Select the jobs on this page that can be imported" disabled={!canPick}
                    checked={state === "all"} ref={(el) => { if (el) el.indeterminate = state === "some"; }}
                    onChange={() => pick.setSel(togglePage(pick.sel, rows))} />
                </th>
              )}
              {columns.map((c) => c.key ? (
                <th key={c.label} scope="col" aria-sort={ariaSort(sort, c.key)}>
                  <button type="button" className="sorter" onClick={() => setSort(nextSort(sort, c.key!))}>
                    {c.label}
                    <svg viewBox="0 0 16 16" aria-hidden="true"><path d={sort.key === c.key ? (sort.dir === "asc" ? "M4 10l4-4 4 4" : "M4 6l4 4 4-4") : "M5 6.5 8 3.5l3 3M5 9.5l3 3 3-3"} /></svg>
                  </button>
                </th>
              ) : <th key={c.label} scope="col" className="nosort">{c.label}</th>)}
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && (
              <tr className="none"><td colSpan={columns.length + (pick ? 1 : 0)}>
                {jobs.length === 0 ? "This Jenkins shows no job to this user." : "No job matches. Change or clear the filters."}
              </td></tr>
            )}
            {rows.map((j) => (
              <tr key={j.id} className={"clickable" + (pick?.sel.has(j.id) ? " picked" : "")}
                onClick={(e) => { if (!(e.target as HTMLElement).closest("input,button,a,label")) open(j.id); }}>
                {pick && (
                  <td className="pickcol">
                    <input type="checkbox" checked={pick.sel.has(j.id)} disabled={!importable(j)} aria-label={`Import ${j.path}`}
                      onChange={() => pick.setSel(toggle(pick.sel, j.id))} />
                  </td>
                )}
                <th scope="row" className="name">
                  <button type="button" className="link" onClick={() => open(j.id)}>
                    <span className="wrap">{j.path}</span>
                  </button>
                  {j.disabled && <span className="muted"> disabled in Jenkins</span>}
                  {/* The Status column says the other two itself. */}
                  {pick && !importable(j) && j.status !== "imported" && j.status !== "needs_manual_work" && <span className="muted why">{whyNot(j)}</span>}
                  {j.labels.length > 0 && <span className="muted why wrap">Labels: {j.labels.join(", ")}</span>}
                </th>
                <td className="kind">{kindLabel[j.kind] ?? j.kind}</td>
                <td><ClassTag c={j.class} /></td>
                <td className="found"><FindingChips job={j} /></td>
                <td><StatusTag s={j.status} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <div className="pager">
        <span className="muted" role="status">{rangeLabel(at, size, matching.length)}</span>
        <MigrateSelect label="Rows per page" value={String(size)} onChange={(v) => { setSize(Number(v)); setPage(1); }}
          options={pageSizes.map((n) => ({ value: String(n), label: String(n) }))} />
        <div className="pages">
          <button type="button" disabled={at <= 1} onClick={() => setPage(at - 1)}>Previous</button>
          <PageBox page={at} pages={pages} set={setPage} />
          <button type="button" disabled={at >= pages} onClick={() => setPage(at + 1)}>Next</button>
        </div>
      </div>
    </section>
  );
}

/** A page number to type: it applies on Enter or when the box is left. */
function PageBox({ page, pages, set }: { page: number; pages: number; set: (p: number) => void }) {
  const [text, setText] = useState(String(page));
  useEffect(() => setText(String(page)), [page]);
  const apply = () => { const n = clampPage(parseInt(text, 10), pages, 1); setText(String(n)); set(n); };
  return (
    <span className="pagebox">
      <label className="sr" htmlFor="jk-page">Page number</label>
      <input id="jk-page" type="text" inputMode="numeric" value={text} maxLength={5} size={3}
        onChange={(e) => setText(e.target.value.replace(/\D/g, ""))} onBlur={apply}
        onKeyDown={(e) => { if (e.key === "Enter") apply(); }} />
      <span className="muted">of {pages}</span>
    </span>
  );
}

// ---- the page ----

type Open = { id: number | null; step: number };

export function JenkinsPage({ me }: { me: Me }) {
  const list = useData<JenkinsConnection[]>("/jenkins/connections");
  const [open, setOpen] = useState<Open | null>(null);
  const [ask, asking] = useMigrateConfirm();
  // Nothing saved yet: go straight to connecting.
  useEffect(() => { if (list.data && list.data.length === 0 && !open) setOpen({ id: null, step: 0 }); }, [list.data, open]);
  const remove = useAction();
  return (
    <div className="jenkins">
      <Title>Jenkins import</Title>
      {!list.data ? <Loading error={list.error} /> : open ? (
        <Wizard start={open} connections={list.data} reload={list.reload}
          leave={() => { setOpen(null); list.reload(); }} />
      ) : (
        <>
          <p className="lead">
            Connect to a Jenkins server, read every job, and see what converts to a <code>.flowgrid.yml</code> and what needs hands.
            Nothing is changed in Jenkins: Flowgrid only reads.
          </p>
          <Alert>{list.error || remove.error}</Alert>
          <ul className="conns">
            {list.data.map((c) => (
              <li key={c.id} className="jcard">
                <div>
                  <h2>{c.name}</h2>
                  <p className="wrap muted">{c.url} as <code>{c.user}</code></p>
                  <p className="muted">
                    {c.has_token ? "Token stored sealed" : "Token not stored"}
                    {c.allow_plain_http && " · plain http allowed"}
                    {c.has_ca && " · own CA certificate"}
                    {" · "}{plural(c.jobs, "job")}{c.imported > 0 && `, ${c.imported} imported`}
                    {c.scan?.state === "running" && " · scanning now"}
                    {c.scan?.state === "failed" && " · last scan failed"}
                    {c.scan?.state === "done" && ` · scanned ${when(c.scan.finished_at)}`}
                  </p>
                </div>
                <div className="actions">
                  <button type="button" className="primary" onClick={() => setOpen({ id: c.id, step: resumeStep(c) })}>
                    {c.scan?.state === "done" ? "Open the analysis" : "Continue"}
                  </button>
                  <button type="button" className="danger" disabled={remove.busy} onClick={async () => {
                    const yes = await ask({
                      title: `Remove ${c.name}?`, action: "Remove", danger: true,
                      message: "The connection, its stored token and its analysis are deleted. Projects already created from it stay.",
                    });
                    if (yes) remove.run(async () => { await api(`/jenkins/connections/${c.id}/remove`, {}); await list.reload(); });
                  }}>Remove</button>
                </div>
              </li>
            ))}
          </ul>
          <button type="button" onClick={() => setOpen({ id: null, step: 0 })}>Connect another Jenkins</button>
        </>
      )}
      {asking}
    </div>
  );
}

const stages = ["Connect", "Discover", "Analyse", "Select and preview", "Import", "Report"];

function Wizard({ start, connections, reload, leave }: {
  start: Open; connections: JenkinsConnection[]; reload: () => Promise<void>; leave: () => void;
}) {
  const [connId, setConnId] = useState(start.id);
  const [at, setAt] = useState(start.step);
  const [reached, setReached] = useState(start.step);
  // The token of a connection that does not store it. Memory only: gone with the page.
  const [session, setSession] = useState("");
  const [data, setData] = useState<JobsData>();
  const [dataError, setDataError] = useState("");
  const [sel, setSel] = useState<Set<number>>(new Set());
  const [preview, setPreview] = useState<Preview>();
  // The jobs whose secret text the admin agreed to have removed. Changing it makes a preview stale.
  const [ack, setAck] = useState<Set<number>>(new Set());
  const [result, setResult] = useState<Plan>();
  const conn = connections.find((c) => c.id === connId);

  const load = useCallback(async () => {
    if (connId === null) return;
    try {
      const d = await api<JobsData>(`/jenkins/connections/${connId}/jobs`);
      setData(d);
      setSel((s) => prune(s, d.jobs));
      setDataError("");
    } catch (e) {
      setDataError((e as Error).message);
    }
  }, [connId]);
  useEffect(() => { if (at >= 2) load(); }, [at, load]);

  const show = (stage: number) => { setAt(stage); setReached((r) => Math.max(r, stage)); };
  const needData = at >= 2 && !data;
  return (
    <>
      <ol className="stepper">
        {stages.map((name, i) => (
          <li key={name}>
            <button type="button" aria-current={i === at ? "step" : undefined} disabled={i > reached || (i > 0 && !conn)}
              onClick={() => show(i)}><b>{i + 1}</b><span className="step-name">{name}</span></button>
          </li>
        ))}
      </ol>
      {at === 0 && (
        <Connect key={connId ?? "new"} conn={conn} session={session}
          onSaved={async (id, token) => { setSession(token); await reload(); setConnId(id); show(1); }} />
      )}
      {at === 1 && conn && (
        <Discover conn={conn} session={session} setSession={setSession} data={data} onDone={load} reload={reload} next={() => show(2)} back={() => show(0)} />
      )}
      {needData && <Loading error={dataError} />}
      {at >= 2 && data && conn && (
        <>
          <Alert>{dataError}</Alert>
          {at === 2 && <Analyse data={data} saved={load} next={() => show(3)} back={() => show(1)} />}
          {at === 3 && <Select data={data} sel={sel} setSel={setSel} saved={load} next={() => { setPreview(undefined); show(4); }} back={() => show(2)} />}
          {at === 4 && (
            <Import conn={conn} data={data} sel={sel} ack={ack} setAck={setAck} preview={preview} setPreview={setPreview} back={() => show(3)}
              done={async (plan) => { setResult(plan); setPreview(undefined); setAck(new Set()); await load(); await reload(); show(5); }} />
          )}
          {at === 5 && <Report conn={conn} data={data} result={result} back={() => show(3)} leave={leave} />}
        </>
      )}
      {at < 2 && connections.length > 0 && <p><button type="button" className="link" onClick={leave}>Back to the Jenkins connections</button></p>}
    </>
  );
}

// ---- 1 connect ----

interface Form { name: string; url: string; user: string; token: string; store: boolean; ca_pem: string; plain: boolean }

function Connect({ conn, session, onSaved }: { conn?: JenkinsConnection; session: string; onSaved: (id: number, token: string) => Promise<void> }) {
  const [f, setF] = useState<Form>({
    name: conn?.name ?? "", url: conn?.url ?? "https://", user: conn?.user ?? "", token: "",
    store: conn ? conn.has_token : true, ca_pem: "", plain: conn?.allow_plain_http ?? false,
  });
  const [tested, setTested] = useState<TestResult>();
  // Set once the connection is saved, which "Save and test" does before it tests.
  const [savedId, setSavedId] = useState<number | undefined>(conn?.id);
  // A token that is not stored: memory only, until the page is left.
  const kept = useRef("");
  const save = useAction();
  const test = useAction();
  const set = <K extends keyof Form>(key: K) => (value: Form[K]) => { setF((o) => ({ ...o, [key]: value })); setTested(undefined); };
  const saved = savedId !== undefined;
  const problem = urlProblem(f.url);
  const plainOk = problem !== "plain" || f.plain;
  const stored = conn ? conn.has_token : saved && f.store;
  const typed = f.token || kept.current || session;
  const ready = problem !== "invalid" && plainOk && !!f.user.trim() && (!!typed || stored);
  const mode = testMode(f.url, saved);
  const address = { url: f.url.trim(), user: f.user.trim(), ca_pem: f.ca_pem, allow_plain_http: f.plain };
  // Saves, and forgets the typed token: a stored one lives on the server, another one in `kept`.
  const persist = async () => {
    const made = await api<{ id: number }>("/jenkins/connections", {
      id: savedId, name: f.name.trim(), ...address, token: f.token, store_token: f.store,
    });
    if (!f.store && f.token) kept.current = f.token;
    setSavedId(made.id);
    setF((o) => ({ ...o, token: "" }));
    return made.id;
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    save.run(async () => {
      const id = await persist();
      await onSaved(id, f.store ? "" : kept.current || session);
    });
  };
  const saveAndTest = () => save.run(async () => {
    setTested(undefined);
    const id = await persist();
    const token = f.store ? "" : kept.current || session;
    setTested(await api<TestResult>("/jenkins/test", { connection_id: id, ...address, token }));
  });
  const testNow = () => test.run(async () => {
    setTested(undefined);
    setTested(await api<TestResult>("/jenkins/test", { connection_id: savedId, ...address, token: f.token || kept.current || session }));
  });
  return (
    <form className="panel" onSubmit={submit} autoComplete="off">
      <Alert>{save.error}</Alert>
      <p className="muted">Flowgrid reads your Jenkins with GET requests only. It never starts a build or changes a setting. Use a user that can read jobs, and an API token (user menu, Configure, API token), not the password.</p>
      <div className="pair">
        <label>Name<input value={f.name} onChange={(e) => set("name")(e.target.value)} required maxLength={64} autoFocus placeholder="Our Jenkins" /></label>
        <label>Jenkins address
          <input value={f.url} onChange={(e) => set("url")(e.target.value)} type="url" required maxLength={512} readOnly={saved}
            placeholder="https://jenkins.example.internal" aria-invalid={problem === "invalid"} />
          <small>{saved ? "The address of a saved connection does not change. Add another connection for another server." : "https is required."}</small>
        </label>
      </div>
      {problem === "invalid" && f.url.trim().length > 8 && <p className="alert" role="alert">The address must start with https:// and name a host.</p>}
      {(problem === "plain" || conn?.allow_plain_http) && (
        <div className="notice caution" role="group" aria-label="Plain http">
          <p><strong>Plain http sends your user name and token unencrypted.</strong> Anyone on the network path can read them. Use it only for a trial on a trusted network. The choice is saved with the connection and written to the audit log.</p>
          <label className="check"><input type="checkbox" checked={f.plain} onChange={(e) => set("plain")(e.target.checked)} disabled={saved} />
            Allow plain http. My credentials are sent unencrypted</label>
        </div>
      )}
      <div className="pair">
        <label>User name<input value={f.user} onChange={(e) => set("user")(e.target.value)} required maxLength={128} autoComplete="off" /></label>
        <label>API token
          <input type="password" value={f.token} onChange={(e) => set("token")(e.target.value)} autoComplete="new-password" autoCorrect="off" spellCheck={false}
            maxLength={512} required={!stored && !kept.current && !session} placeholder={stored ? "Leave empty to keep the stored token" : ""} />
          <small>{stored ? "Token stored sealed. It is never shown again." : conn ? "Token not stored." : "It is never shown again."}</small>
        </label>
      </div>
      <label className="check stored"><input type="checkbox" checked={f.store} onChange={(e) => set("store")(e.target.checked)} />
        <span>Store the token on this server, sealed with the master key
          <small>{f.store ? "Scans can run later without asking again." : "Not stored: the token stays in this page's memory for this session only, and you enter it again after reloading."}</small></span>
      </label>
      <label>CA certificate, optional
        <textarea value={f.ca_pem} onChange={(e) => set("ca_pem")(e.target.value)} rows={4} maxLength={65536} spellCheck={false}
          placeholder="-----BEGIN CERTIFICATE-----" />
        <small>Paste the PEM of a private CA that signed the server's certificate. Verification cannot be turned off.{conn?.has_ca && " A certificate is stored: leave this empty to keep it."}</small>
      </label>
      {tested && <TestReport result={tested} />}
      <Alert>{test.error}</Alert>
      {mode === "save-and-test" && <p className="muted">A plain http address is tested only after it is saved with the acknowledgement above.</p>}
      <div className="actions">
        {mode === "save-and-test" ? (
          <button type="button" disabled={save.busy || !ready || !f.name.trim()} onClick={saveAndTest}>{save.busy ? "Saving" : "Save and test"}</button>
        ) : (
          <button type="button" disabled={test.busy || !ready} onClick={testNow}>{test.busy ? "Testing" : "Test connection"}</button>
        )}
        <button type="submit" className="primary" disabled={save.busy || !ready || !f.name.trim()}>{save.busy ? "Saving" : "Save and continue"}</button>
      </div>
    </form>
  );
}

function TestReport({ result }: { result: TestResult }) {
  return (
    <div className="test" role="status">
      <h3>Connected</h3>
      <dl className="facts">
        <div><dt>Jenkins</dt><dd>{result.version || "Version not reported"}</dd></div>
        <div><dt>Signed in as</dt><dd>{result.anonymous ? "Nobody: anonymous access. Check the user name and token." : result.full_name || result.user}</dd></div>
      </dl>
      <ul className="perms">
        {result.permissions.map((p) => (
          <li key={p.key}>
            <Tag tone={p.ok ? "ok" : "bad"} glyph={p.ok ? "tick" : "cross"}>{p.ok ? "Can read" : "Cannot read"}</Tag> {p.label}
          </li>
        ))}
      </ul>
    </div>
  );
}

// ---- 2 discover ----

function Discover({ conn, session, setSession, data, onDone, reload, next, back }: {
  conn: JenkinsConnection; session: string; setSession: (t: string) => void; data?: JobsData;
  onDone: () => void; reload: () => Promise<void>; next: () => void; back: () => void;
}) {
  const [scan, setScan] = useState<Scan | null | undefined>(conn.scan);
  const [error, setError] = useState("");
  const action = useAction();
  const cancel = useAction();
  const poll = useCallback(async () => {
    try { setScan(await api<Scan | null>(`/jenkins/connections/${conn.id}/scan`)); setError(""); } catch (e) { setError((e as Error).message); }
  }, [conn.id]);
  useEffect(() => { poll(); }, [poll]);
  const running = scan?.state === "running";
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => document.hidden || poll(), 1000);
    return () => clearInterval(timer);
  }, [running, poll]);
  const finished = scan?.state === "done" ? scan.finished_at : null;
  useEffect(() => { if (finished) { onDone(); reload(); } }, [finished]);
  const [ask, setAsk] = useState("");
  const wait = needsToken(conn, session);
  const begin = () => action.run(async () => {
    await api(`/jenkins/connections/${conn.id}/scan`, session ? { token: session } : {});
    await poll();
  });
  // A scan that ended by itself a moment ago answers 409: the poll then shows how it ended.
  const stop = () => cancel.run(async () => {
    try { await api(`/jenkins/connections/${conn.id}/scan/cancel`, {}); } catch (e) { if ((e as { status?: number }).status !== 409) throw e; }
    await poll();
  });
  return (
    <div className="panel">
      <Alert>{action.error || cancel.error || error}</Alert>
      <h2>Discover</h2>
      <p className="muted">Flowgrid lists every folder and job, then reads each job's configuration, plugins and nodes. It reads only, in sequence, with a request budget, and never runs anything it reads.</p>
      {wait && (
        <form className="inline" onSubmit={(e) => { e.preventDefault(); setSession(ask); setAsk(""); }}>
          <label className="grow">API token for this session
            <input type="password" value={ask} onChange={(e) => setAsk(e.target.value)} autoComplete="new-password" autoCorrect="off" spellCheck={false} required maxLength={512} />
            <small>This connection does not store its token. It stays in this page's memory only.</small>
          </label>
          <button type="submit">Use for this session</button>
        </form>
      )}
      {scan && <Progress scan={scan} />}
      {scan?.state === "failed" && <p className="alert" role="alert">{scanStopped(scan)}</p>}
      {scan?.state === "done" && data && <Counts data={data} />}
      {scan === null && !wait && <p className="notice">No scan yet. Start one to read the jobs.</p>}
      <div className="actions">
        <button type="button" onClick={back}>Back</button>
        <button type="button" className={scan?.state === "done" ? undefined : "primary"} disabled={action.busy || running || wait} onClick={begin}>
          {startLabel(scan)}
        </button>
        {running && <button type="button" disabled={cancel.busy} onClick={stop}>{cancel.busy ? "Cancelling" : "Cancel scan"}</button>}
        <button type="button" className={scan?.state === "done" ? "primary" : undefined} disabled={scan?.state !== "done"} onClick={next}>Continue to the analysis</button>
      </div>
    </div>
  );
}

function Progress({ scan }: { scan: Scan }) {
  const label = scan.state === "running" ? phaseLabel(scan.phase) : scan.state === "done" ? "Scan complete" : "Scan stopped";
  return (
    <div className="progress" role="status" aria-live="polite">
      <p><strong>{label}</strong>
        <span className="muted"> {scan.total > 0 ? `${scan.done} of ${plural(scan.total, "job")}` : `${scan.done} found`} · {plural(scan.requests, "request")}</span></p>
      {scan.state !== "failed" && <progress max={100} value={scan.total > 0 || scan.state === "done" ? scanPercent(scan) : undefined} aria-label="Scan progress" />}
      <p className="muted">Started {when(scan.started_at)}{scan.finished_at ? `, finished ${when(scan.finished_at)}` : ""}</p>
    </div>
  );
}

function Counts({ data }: { data: JobsData }) {
  const kinds = ranked(data.summary.kinds);
  return (
    <div>
      <h3>{plural(data.summary.jobs, "job")} found</h3>
      <ul className="stats cols">
        {kinds.map(([k, n]) => <li key={k}><b>{n}</b> {kindLabel[k] ?? k}</li>)}
      </ul>
    </div>
  );
}

// ---- 3 analyse ----

function Analyse({ data, saved, next, back }: { data: JobsData; saved: () => void; next: () => void; back: () => void }) {
  const [filters, setFilters] = useState<Filters>(noFilters);
  const [focus, setFocus] = useState<number | null>(null);
  const s = data.summary;
  const total = s.jobs || data.jobs.length;
  const ready = (s.classes.ready ?? 0) + (s.classes.ready_with_notes ?? 0);
  return (
    <>
      <p className="muted">Jenkins {s.version || "(version not reported)"}, read {when(s.scanned_at)}.</p>
      <div className="grid cards">
        <Card title="Conversion">
          <ul className="bars">
            {Object.entries(classLabel).map(([k, v]) => (
              <li key={k}>
                <span><ClassTag c={k} /></span>
                <progress max={total} value={s.classes[k] ?? 0} aria-label={v} />
                <b>{s.classes[k] ?? 0}</b>
              </li>
            ))}
          </ul>
          <p className="muted">{pct(ready, total)}% convert with no more than notes.</p>
        </Card>
        <Card title="Types">
          <ul className="stats">{ranked(s.kinds).map(([k, n]) => <li key={k}><b>{n}</b> {kindLabel[k] ?? k}</li>)}</ul>
        </Card>
        <Card title="Status">
          <ul className="stats">{ranked(s.statuses).map(([k, n]) => <li key={k}><b>{n}</b> {statusLabel[k] ?? k}</li>)}</ul>
        </Card>
        <Card title="Look at first">
          <ul className="stats">
            <li><b>{s.jobs_with_credentials}</b> {s.jobs_with_credentials === 1 ? "job uses" : "jobs use"} credentials</li>
            <li><b>{s.jobs_with_secrets}</b> {s.jobs_with_secrets === 1 ? "job has" : "jobs have"} a script that looks like it holds a secret</li>
          </ul>
          <p className="muted">Jenkins never shows credential values, so they are entered again by hand.</p>
        </Card>
      </div>
      {s.top_findings.length > 0 && (
        <section>
          <h2>Most common reasons</h2>
          <ul className="chips wrapchips">
            {top(s.top_findings, 12).map((t) => (
              <li key={t.code}>
                <button type="button" className="chip" aria-pressed={filters.code.includes(t.code)}
                  onClick={() => setFilters({ ...filters, code: toggleIn(filters.code, t.code) })}>
                  {findingLabel(t.code)} <b>{t.jobs}</b>
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
      <div className="grid two">
        <details className="jcard" open={s.plugins.length > 0 && s.plugins.length <= 12}>
          <summary><strong>Plugins used</strong> <span className="muted">{plural(s.plugins.length, "plugin")}</span></summary>
          {s.plugins.length === 0 ? <p className="muted">No plugin is used by a job.</p> : (
            <ul className="stats compact cols" tabIndex={0} aria-label="Plugins used">{top(s.plugins, 30).map((p) => <li key={p.name}><b>{p.jobs}</b> <code>{p.name}</code></li>)}</ul>
          )}
        </details>
        <details className="jcard" open={s.labels.length > 0 && s.labels.length <= 12}>
          <summary><strong>Node labels</strong> <span className="muted">{plural(s.labels.length, "label")}, {plural(s.nodes.length, "node")}</span></summary>
          {s.labels.length === 0 ? <p className="muted">No job asks for a label.</p> : (
            <ul className="stats compact cols" tabIndex={0} aria-label="Node labels used">{top(s.labels, 30).map((l) => <li key={l.name}><b>{l.jobs}</b> <code>{l.name}</code></li>)}</ul>
          )}
          {s.nodes.length > 0 && (
            <>
              <h3>Nodes</h3>
              <ul className="nodes" tabIndex={0} aria-label="Nodes">
                {top(s.nodes, 30).map((n) => (
                  <li key={n.name}><Tag tone={n.online ? "ok" : "muted"} glyph={n.online ? "tick" : "dot"}>{n.online ? "Online" : "Offline"}</Tag>
                    {" "}<span className="wrap">{n.name}</span>
                    <span className="muted"> {plural(n.executors, "executor")}{n.labels.length > 0 && `, ${n.labels.join(", ")}`}</span></li>
                ))}
              </ul>
            </>
          )}
        </details>
      </div>
      <h2>Jobs</h2>
      {data.jobs.length === 0 ? (
        <Empty title="No jobs found">This Jenkins shows no job to this user. Check the permissions on the connection page.</Empty>
      ) : (
        <JobsTable jobs={data.jobs} filters={filters} setFilters={setFilters} open={setFocus} />
      )}
      {focus !== null && <JobDrawer key={focus} id={focus} close={() => setFocus(null)} saved={saved} />}
      <div className="actions">
        <button type="button" onClick={back}>Back</button>
        <button type="button" className="primary" disabled={data.jobs.length === 0} onClick={next}>Choose jobs to import</button>
      </div>
    </>
  );
}

const Card = ({ title, children }: { title: string; children: ReactNode }) => (
  <section className="jcard"><h2>{title}</h2>{children}</section>
);

// ---- 4 select and preview ----

function Select({ data, sel, setSel, saved, next, back }: {
  data: JobsData; sel: Set<number>; setSel: (s: Set<number>) => void; saved: () => void; next: () => void; back: () => void;
}) {
  const [filters, setFilters] = useState<Filters>(noFilters);
  const [focus, setFocus] = useState<number | null>(null);
  const can = data.jobs.filter(importable).length;
  return (
    <>
      <p className="muted">{plural(can, "job")} can be imported. Tick the jobs to create as projects. Open a job to read its draft first: it is only a starting point, and you can edit it.</p>
      <JobsTable jobs={data.jobs} filters={filters} setFilters={setFilters} open={setFocus} pick={{ sel, setSel }} />
      {focus !== null && <JobDrawer key={focus} id={focus} close={() => setFocus(null)} saved={saved} />}
      <div className="actions">
        <button type="button" onClick={back}>Back</button>
        <button type="button" className="primary" disabled={sel.size === 0} onClick={next}>{sel.size > 0 ? `Preview the import of ${sel.size}` : "Preview the import"}</button>
      </div>
    </>
  );
}

/** A job in a drawer: what Flowgrid understood, and its draft, editable and checked as you type. */
function JobDrawer({ id, close, saved }: { id: number; close: () => void; saved: () => void }) {
  const { data: job, error } = useData<JobDetail>(`/jenkins/jobs/${id}`);
  const [text, setText] = useState("");
  const [base, setBase] = useState("");
  const [checked, setChecked] = useState<Checked>();
  const box = useRef<HTMLTextAreaElement>(null);
  const action = useAction();
  const [done, setDone] = useState(false);
  const [ask, asking] = useMigrateConfirm();
  useEffect(() => { if (job) { setText(job.draft); setBase(job.draft); } }, [job]);
  const dirty = !!job && text !== base;
  useEffect(() => guardLeaving(dirty), [dirty]);
  useEffect(() => {
    if (!job?.has_draft) return;
    let stale = false;
    const timer = setTimeout(() => api<Checked>("/pipeline/validate", { source: text }).then((c) => { if (!stale) setChecked(c); }, () => {}), 500);
    return () => { stale = true; clearTimeout(timer); };
  }, [text, job?.has_draft]);
  const bad = checked?.problem;
  const select = (line: number) => selectLine(box.current, line);
  const request = async () => {
    const yes = !dirty || await ask({
      title: "Discard your changes?", action: "Discard", danger: true,
      message: "The draft has changes that are not saved. The import uses the saved draft only.",
    });
    if (yes) { guardLeaving(false); close(); }
  };
  const footer = (
    <>
      {job?.has_draft && (
        <button type="button" className="primary" disabled={action.busy || !dirty || !!bad} onClick={() => action.run(async () => {
          await api(`/jenkins/jobs/${job.id}/draft`, { source: text });
          setBase(text);
          setDone(true);
          saved();
        })}>{action.busy ? "Saving" : "Save draft"}</button>
      )}
      <span className="muted" role="status">
        {dirty ? "Unsaved changes." : done ? "Saved." : ""}
      </span>
      <button type="button" onClick={request}>Close</button>
    </>
  );
  return (
    <>
      <MigrateDrawer title={job?.path ?? "Job"} onClose={request} footer={footer}>
        {!job ? <Loading error={error} /> : (
          <>
            <p className="meta2"><ClassTag c={job.class} /><StatusTag s={job.status} />{job.draft_edited && <span className="muted">Edited by you</span>}</p>
            <dl className="facts">
              {job.facts.map((f, i) => <div key={i}><dt>{f.label}</dt><dd className="wrap">{f.value}</dd></div>)}
            </dl>
            <h3>Draft <code>.flowgrid.yml</code></h3>
            {!job.has_draft ? (
              <p className="notice">No draft: a faithful conversion is not possible for this job. The findings say why and what to do instead.</p>
            ) : (
              <>
                {job.placeholder_image && <p className="notice caution">The image is a placeholder. Choose the image the build needs before the first run.</p>}
                <CodeEditor name=".flowgrid.yml" lang="yaml" label="Pipeline" value={text} onChange={(v) => { setText(v); setDone(false); }} box={box}
                  marks={fileMarks(issuesOf(checked))} invalid={!!bad} />
                <div aria-live="polite">
                  {bad ? <button type="button" className="alert problem" onClick={() => select(bad.line)}>Line {bad.line}: {bad.message}</button>
                    : checked && (
                      <>
                        <p className="valid"><Tag tone="ok" glyph="tick">Valid</Tag> {plural(checked.steps.length, "step")}</p>
                        <ol className="outline">
                          {checked.steps.map((s, i) => <li key={i}><strong>{s.name}</strong> <code>{s.image}</code>{s.timeout_secs ? ` ${s.timeout_secs}s` : ""}</li>)}
                        </ol>
                      </>
                    )}
                </div>
                <Alert>{action.error}</Alert>
              </>
            )}
            <h3>Findings{job.findings.length > 0 && ` (${listed(job.findings).length}${listed(job.findings).length < job.findings.length ? "+" : ""})`}</h3>
            <Findings findings={job.findings} onLine={job.has_draft ? select : undefined} />
          </>
        )}
      </MigrateDrawer>
      {asking}
    </>
  );
}

// ---- 5 import ----

function Import({ conn, data, sel, ack, setAck, preview, setPreview, back, done }: {
  conn: JenkinsConnection; data: JobsData; sel: Set<number>; ack: Set<number>; setAck: (a: Set<number>) => void;
  preview?: Preview; setPreview: (p?: Preview) => void; back: () => void; done: (p: Plan) => Promise<void>;
}) {
  const action = useAction();
  const ids = sortedIds(sel);
  const agreed = acknowledgeList(ack, sel);
  const path = `/jenkins/connections/${conn.id}/import`;
  const ready = canApply(preview, sel, ack);
  const stale = !!preview && !previewMatches(preview, sel, ack);
  const counts = preview ? planCounts(preview.plan.items) : undefined;
  const waiting = preview ? needAck(preview.plan.items) : [];
  const chosen = selectionCounts(data.jobs, sel);
  const tick = (id: number) => setAck(toggle(ack, id));
  return (
    <div className="panel">
      <Alert>{action.error}</Alert>
      <h2>Import {plural(ids.length, "job")}</h2>
      <p className="muted">First a preview of exactly what would be created. Nothing is written until you apply. Importing the same jobs again changes nothing and says "already imported".</p>
      {/* The preview says it again, with the way to agree. */}
      {chosen.withSecrets > 0 && !preview && (
        <p className="notice caution">{plural(chosen.withSecrets, "selected job")} may hold a secret in a script. {chosen.withSecrets === 1 ? "It is" : "They are"} not created unless you agree to it after the preview.</p>
      )}
      <div className="actions start">
        <button type="button" className={stale ? "primary" : undefined} disabled={action.busy || ids.length === 0} onClick={() => action.run(async () => {
          setPreview(undefined);
          setPreview({ plan: await api<Plan>(path, { jobs: ids, dry_run: true, acknowledge_secrets: agreed }), ids, ack: agreed });
        })}>{preview ? "Preview again" : "Preview"}</button>
      </div>
      {preview && counts && (
        <div role="status" aria-live="polite">
          <h3>This would create {plural(counts.create, "project")}</h3>
          <ul className="stats">
            {(Object.keys(counts) as Action[]).filter((a) => counts[a] > 0).map((a) => (
              <li key={a}><Tag tone={actionTone[a]} glyph={actionGlyph[a]}>{actionLabel[a]}</Tag> <b>{counts[a]}</b></li>
            ))}
          </ul>
          {waiting.length > 0 && (
            <div className="notice caution">
              <p><strong>{plural(waiting.length, "job")} {waiting.length === 1 ? "has" : "have"} what looks like a secret in {waiting.length === 1 ? "its" : "their"} script, so {waiting.length === 1 ? "it is" : "they are"} not created yet.</strong></p>
              <p>Flowgrid already took that text out of the draft and put <code>__REDACTED_SECRET__</code> in its place, so nobody who can see the project reads it. If you agree, the project is created with the placeholder, and its build cannot work until the real value is given to it. Rotate the credential: it was written in a script. Then preview again.</p>
              <label className="check"><input type="checkbox" checked={waiting.every((i) => ack.has(i.job_id))} onChange={() => setAck(toggleAllAck(ack, waiting))} />
                Tick all {waiting.length} shown below</label>
            </div>
          )}
          <ul className="plan">
            {preview.plan.items.map((i) => (
              <li key={i.job_id}>
                <p className="head"><Tag tone={actionTone[i.action]} glyph={actionGlyph[i.action]}>{actionLabel[i.action]}</Tag>
                  <strong className="wrap">{i.project_name || i.path}</strong></p>
                {i.project_name && i.project_name !== i.path && <p className="wrap muted">From {i.path}</p>}
                <p className="wrap">{i.repo_url && <><code>{i.repo_url}</code> · </>}
                  {i.action === "create" ? plural(i.steps, "step") : i.repo_url ? "nothing is created" : "Nothing is created"}
                  {i.labels.length > 0 && <> · labels <code>{i.labels.join(", ")}</code></>}</p>
                {i.flags.length > 0 && <p className="flags">{i.flags.map((f) => <span key={f} className="chip">{flagLabel[f]}</span>)}</p>}
                {/* Waiting for your word: the flag above and the box below say why. */}
                {i.reason && i.action !== "needs_acknowledgement" && <p className="muted wrap">{sentence(i.reason)}</p>}
                {i.action === "needs_acknowledgement" && (
                  <label className="check ack"><input type="checkbox" checked={ack.has(i.job_id)} onChange={() => tick(i.job_id)} />
                    <span>Import it with the secret text removed from the pipeline<span className="sr"> ({i.path})</span></span></label>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
      {stale && <p className="notice" role="status">The selection or your choices changed since the preview. Preview again before applying.</p>}
      <div className="actions">
        <button type="button" onClick={back}>Back</button>
        <button type="button" className="primary" disabled={action.busy || !ready} onClick={() => action.run(async () => {
          if (!preview) return;
          try {
            await done(await api<Plan>(path, { jobs: preview.ids, dry_run: false, plan: preview.plan.plan, acknowledge_secrets: preview.ack }));
          } catch (e) {
            if ((e as { status?: number }).status === 409) {
              setPreview(undefined);
              throw new Error("Something changed since the preview, so nothing was created. Preview again to see the new plan.");
            }
            throw e;
          }
        })}>{action.busy ? "Creating" : `Create ${counts ? plural(counts.create, "project") : "projects"}`}</button>
      </div>
    </div>
  );
}

// ---- 6 report ----

function Report({ conn, data, result, back, leave }: { conn: JenkinsConnection; data: JobsData; result?: Plan; back: () => void; leave: () => void }) {
  const made = data.jobs.filter((j) => j.project_id !== null);
  const manual = data.jobs.filter((j) => j.class === "manual" || j.class === "partial" || j.status === "needs_manual_work");
  const reasons = ranked(manual.flatMap((j) => [...new Set(j.findings.filter((f) => f.severity === "blocker" || f.severity === "fatal").map((f) => f.code))])
    .reduce<Record<string, number>>((m, c) => ({ ...m, [c]: (m[c] ?? 0) + 1 }), {}));
  const labels = runnerLabels(data.jobs);
  const steps = nextSteps(labels);
  const [done, setDone] = useState<Set<string>>(new Set());
  const open = made.filter((j) => j.placeholder_image || !j.scm_url);
  const held = result ? needAck(result.items) : [];
  return (
    <>
      <section className="panel">
        <h2>Report</h2>
        {result && !result.dry_run && <p role="status"><strong>{plural(result.created, "project")} created.</strong> It was one audited action, and each project is in the audit log.</p>}
        <div className="actions start">
          <a className="button" href={reportUrl(conn.id, "markdown")} download={reportName(conn.name, "markdown")}>Download Markdown report</a>
          <a className="button" href={reportUrl(conn.id, "csv")} download={reportName(conn.name, "csv")}>Download CSV</a>
        </div>
      </section>
      <div className="grid two">
        <section className="jcard">
          <h2>Created</h2>
          {made.length === 0 ? <p className="muted">No project has been created from this Jenkins yet.</p> : (
            <ul className="made" tabIndex={0} aria-label="Created projects">
              {made.map((j) => (
                <li key={j.id}>
                  <a href={`/projects/${j.project_id}`} className="wrap">{j.path}</a>
                  {j.placeholder_image && <span className="chip">Choose an image</span>}
                  {!j.scm_url && <span className="chip">No source yet</span>}
                </li>
              ))}
            </ul>
          )}
          {open.length > 0 && <p className="muted">{plural(open.length, "created project")} still need an image or a repository.</p>}
        </section>
        <section className="jcard">
          <h2>Needs manual work</h2>
          {held.length > 0 && (
            <>
              <p><strong>{plural(held.length, "job")} not created: secret text in the script.</strong> Import {held.length === 1 ? "it" : "them"} again and agree to have the text removed, or move the secret out of the Jenkins job first.</p>
              <ul className="made all">{held.map((i) => <li key={i.job_id}><span className="wrap">{i.path}</span></li>)}</ul>
            </>
          )}
          {manual.length === 0 && held.length === 0 ? <p className="muted">Every job converts.</p> : manual.length === 0 ? null : (
            <>
              <p>{plural(manual.length, "job")} are partial or manual. Most common reasons:</p>
              <ul className="stats compact">
                {top(reasons, 6).map(([code, n]) => <li key={code}><b>{n}</b> {findingLabel(code)}</li>)}
              </ul>
              <h3>Start with these</h3>
              <ul className="made all">
                {top(manual, 8).map((j) => <li key={j.id}><span className="wrap">{j.path}</span><ClassTag c={j.class} /></li>)}
              </ul>
              {manual.length > 8 && <p className="muted">And {manual.length - 8} more in the report.</p>}
            </>
          )}
        </section>
      </div>
      <section className="panel">
        <h2>Next steps</h2>
        <ul className="checklist">
          {steps.map((s) => (
            <li key={s.id}>
              <label className="check"><input type="checkbox" checked={done.has(s.id)} onChange={() => setDone((d) => { const n = new Set(d); if (!n.delete(s.id)) n.add(s.id); return n; })} />{s.text}</label>
            </li>
          ))}
        </ul>
        <p className="muted">{done.size} of {steps.length} done. This list is for you: it is not saved.</p>
      </section>
      <div className="actions">
        <button type="button" onClick={back}>Back to the jobs</button>
        <button type="button" className="primary" onClick={leave}>Finish</button>
      </div>
    </>
  );
}
