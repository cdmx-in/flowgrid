// What the security check found: the Security tab of a project, the part of a check's own page, and the
// exceptions a maintainer makes. Every name and title here was written about a repository nobody trusts: text only.
import { useState } from "react";
import { api, type Check, type Finding, type Findings, type Project, type Role, type Run } from "./api";
import { Pill, sentence } from "./art";
import { DataTable, type DataColumn } from "./datatable";
import { ConfirmDialog, Dialog } from "./dialog";
import { Chip, Section, type Tone } from "./entity-ui";
import { Select } from "./select";
import { Time } from "./timeview";
import { Alert, Empty, go, Link, Loading, useAction, useData } from "./ui";

const TOOL = { gitleaks: "Secrets", trivy: "Dependencies", semgrep: "Code" } as const;
const SEVERITY: Record<Finding["severity"], Tone> = { critical: "bad", high: "bad", medium: "warn", low: "muted" };
const RANK: Record<Finding["severity"], number> = { critical: 0, high: 1, medium: 2, low: 3 };
const DAYS = ["7", "30", "90", "365"].map((value) => ({ value, label: value === "365" ? "A year" : `${value} days` }));

const state = (f: Finding) => [f.blocks && "blocks", f.new && "new", f.excepted && "excepted"].filter((v): v is string => !!v);
const VERDICT = { real: "Real", false_alarm: "False alarm", unsure: "Not sure" } as const;
/** A path from a report can be 500 characters: its end, the file and line, is what says where. */
const short = (path: string) => (path.length > 90 ? `…${path.slice(-89).replace(/^[^/]*(?=\/)/, "")}` : path);
const at = (f: Finding) => `${short(f.path)}${f.line > 0 ? `:${f.line}` : ""}`;
const live = (state: Check["state"]) => state === "queued" || state === "running";
/** What the newest check of the default branch is doing, when it has no result to show. */
const LATEST: Partial<Record<Check["state"], string>> = { queued: "is waiting for a runner", running: "is running", cancelled: "was cancelled", timed_out: "ran out of time", lost: "was lost with its runner" };
const advised = (f: Finding) => (!f.ai ? "none" : f.ai.would_pr ? "pr" : f.ai.verdict === null ? "rotate" : "no");
const ADVICE: Record<string, string> = { pr: "Would open a PR", no: "No PR", rotate: "Rotate it", none: "Not asked" };

const columnsWith = (read: (f: Finding) => void): DataColumn<Finding>[] => [
  ...columns,
  { id: "advice", header: "What to do", accessor: advised, sortable: true,
    filter: { type: "select", label: "What to do", options: Object.entries(ADVICE).map(([value, label]) => ({ value, label })) },
    render: (f) => !f.ai ? <span className="muted">Not asked</span> : (
      <span className="chips finding-chips">
        <Chip tone={f.ai.would_pr ? "violet" : f.ai.verdict === null ? "warn" : "muted"}>{ADVICE[advised(f)]}</Chip>
        <button type="button" className="ghost" onClick={() => read(f)}>Why</button>
        {f.ai.right !== null && <span className="muted">{f.ai.right ? "Marked right" : "Marked wrong"}</span>}
      </span>
    ) },
];

/** What the model said, what the server makes of it, and a maintainer's answer to it. */
function AdviceDialog({ project, finding, may, onClose, onSaved }: { project: number; finding: Finding | null; may: boolean; onClose: () => void; onSaved: () => Promise<unknown> }) {
  const action = useAction();
  const ai = finding?.ai;
  const close = () => { action.reset(); onClose(); };
  const answer = (right: boolean) => action.run(async () => {
    await api(`/projects/${project}/findings/${finding!.id}/rating`, { right });
    await onSaved();
  });
  return (
    <Dialog open={!!ai} onClose={close} title="What to do" size="lg" busy={action.busy} error={action.error}
      footer={<>
        {may && ai?.verdict && <>
          <button type="button" disabled={action.busy} aria-pressed={ai.right === true} onClick={() => answer(true)}>The answer was right</button>
          <button type="button" disabled={action.busy} aria-pressed={ai.right === false} onClick={() => answer(false)}>The answer was wrong</button>
        </>}
        <button type="button" onClick={close}>Close</button>
      </>}>
      {ai && finding && (
        <div className="stack">
          <p><strong>{finding.title || finding.rule}</strong> in <code>{finding.path}{finding.line > 0 && `:${finding.line}`}</code></p>
          <p>{ai.why}</p>
          {ai.verdict && (
            <dl className="advice">
              <dt>The model says</dt><dd>{VERDICT[ai.verdict]}</dd>
              <dt>Reason</dt><dd>{ai.reason}</dd>
              {ai.fix && <><dt>How to fix it</dt><dd>{ai.fix}</dd></>}
              {ai.line > 0 && <><dt>Line it quoted</dt><dd>{ai.line}</dd></>}
              {ai.model && <><dt>Model</dt><dd><code>{ai.model}</code></dd></>}
            </dl>
          )}
          {ai.verdict && <p className="muted">A model can be wrong, and a file can be written to mislead it. Nothing here changes whether the check passes.</p>}
        </div>
      )}
    </Dialog>
  );
}

const columns: DataColumn<Finding>[] = [
  { id: "title", header: "Finding", accessor: (f) => f.title || f.rule, searchable: true, searchBy: (f) => `${f.title} ${f.rule}`, sortable: true, hideable: false,
    render: (f) => <span className="finding"><strong title={f.title}>{f.title || f.rule}</strong><code className="finding-at" title={f.path}>{at(f)}</code><code title={f.rule}>{f.rule}</code></span> },
  { id: "severity", header: "Severity", accessor: (f) => f.severity, sortBy: (f) => RANK[f.severity], sortable: true,
    filter: { type: "select", label: "Severity", options: Object.keys(RANK).map((v) => ({ value: v, label: sentence(v) })) },
    render: (f) => <Chip tone={SEVERITY[f.severity]}>{sentence(f.severity)}</Chip> },
  { id: "tool", header: "Kind", accessor: (f) => f.tool, sortable: true, priority: 2,
    filter: { type: "select", label: "Kind", options: Object.entries(TOOL).map(([value, label]) => ({ value, label })) },
    render: (f) => TOOL[f.tool] },
  { id: "where", header: "Where", accessor: (f) => `${f.path}:${f.line}`, searchable: true, sortable: true, priority: 2,
    render: (f) => <code className="finding-where" title={f.path}>{at(f)}{f.count > 1 && ` (${f.count} times)`}</code> },
  { id: "state", header: "State", accessor: state,
    filter: { type: "multi", label: "State", options: [{ value: "blocks", label: "Blocks" }, { value: "new", label: "New" }, { value: "excepted", label: "Excepted" }] },
    render: (f) => (
      <span className="chips finding-chips">
        {f.blocks && <Chip tone="bad" icon="ban">Blocks</Chip>}
        {f.new ? <Chip tone="violet">New</Chip> : <span className="muted">Known</span>}
        {f.excepted && <span className="finding-excepted" title={f.excepted.reason}><Chip tone="ok" icon="shield_check">Excepted</Chip> until <Time at={f.excepted.until} />{f.excepted.by && ` by ${f.excepted.by}`}: {f.excepted.reason}</span>}
      </span>
    ) },
];

function ExceptionDialog({ project, finding, onClose, onSaved }: { project: number; finding: Finding | null; onClose: () => void; onSaved: () => Promise<unknown> }) {
  const [reason, setReason] = useState("");
  const [days, setDays] = useState("30");
  const action = useAction();
  const close = () => { setReason(""); setDays("30"); action.reset(); onClose(); };
  return (
    <Dialog open={!!finding} onClose={close} title="Make an exception" busy={action.busy} dirty={!!reason} error={action.error}
      footer={<>
        <button type="button" disabled={action.busy} onClick={close}>Cancel</button>
        <button type="button" className="primary" disabled={action.busy || reason.trim().length < 3} onClick={() => action.run(async () => {
          await api(`/projects/${project}/findings/${finding!.id}/exception`, { reason, days: Number(days) });
          await onSaved();
          close();
        })}>Make the exception</button>
      </>}>
      <div className="stack">
        <p><strong>{finding?.title || finding?.rule}</strong> in <code>{finding?.path}</code></p>
        <p className="muted">It stops blocking until the date. A check that already ended keeps its result: run it again.</p>
        <label>Why it is let through<textarea data-autofocus rows={3} maxLength={500} value={reason} onChange={(e) => setReason(e.target.value)} /></label>
        <Select label="For" value={days} options={DAYS} onChange={setDays} />
      </div>
    </Dialog>
  );
}

/** The findings of one check, with what a maintainer may do about each. */
function FindingList({ data, project, role, reload }: { data: Findings; project: number; role: Role; reload: () => Promise<unknown> }) {
  const [excepting, setExcepting] = useState<Finding | null>(null);
  const [reading, setReading] = useState<number>();
  const action = useAction();
  if (!data.check) return null;
  const may = role === "maintainer" || role === "admin";
  const n = data.check.unscanned;
  // Above an empty list too: "nothing found" is not about a file that was not read.
  const partly = n > 0 && <p className="notice">{n === 1 ? "1 file was" : `${n} files were`} not fully scanned (a syntax error, for one), so a finding in {n === 1 ? "it" : "them"} may be missing.</p>;
  if (data.total === 0) {
    if (data.check.judged_at) return <>{partly}<Empty title="Nothing found">The scanners reported no finding for this commit.</Empty></>;
    return live(data.check.state)
      ? <Empty title="No findings yet">The scanners have not finished.</Empty>
      : <Empty title="Not checked">The check did not finish, so this is not a clean result.</Empty>;
  }
  return (
    <>
      <Alert>{action.error}</Alert>
      {partly}
      {data.total > data.findings.length && <p className="notice">Showing {data.findings.length} of {data.total} findings: the new and the worst.</p>}
      <DataTable tableKey="findings" rows={data.findings} rowId={(f) => String(f.id)} rowLabel={(f) => `${f.rule} in ${f.path}`} columns={columnsWith((f) => setReading(f.id))}
        noun={["finding", "findings"]} csvName="flowgrid-findings"
        rowActions={may ? (f) => [f.excepted
          ? { id: "remove", label: "Remove the exception", run: () => action.run(async () => { await api(`/projects/${project}/findings/${f.id}/exception/remove`, {}); await reload(); }) }
          : { id: "except", label: "Make an exception", run: () => setExcepting(f) }] : undefined} />
      <ExceptionDialog project={project} finding={excepting} onClose={() => setExcepting(null)} onSaved={reload} />
      <AdviceDialog project={project} finding={data.findings.find((f) => f.id === reading) ?? null} may={may} onClose={() => setReading(undefined)} onSaved={reload} />
    </>
  );
}

/** Starts a second run of an ended check, and goes to it. */
export function RunAgain({ check }: { check: { id: number; state: Check["state"] } }) {
  const action = useAction();
  if (live(check.state)) return null;
  return (
    <>
      <button type="button" disabled={action.busy} onClick={() => action.run(async () => go(`/runs/${(await api<{ id: number }>(`/runs/${check.id}/rerun`, {})).id}`))}>Run the check again</button>
      {action.error && <span className="alert" role="alert">{action.error}</span>}
    </>
  );
}

const CheckLine = ({ check }: { check: Check }) => (
  <p className="meta">
    <Pill state={check.state} />
    <Link to={`/runs/${check.id}`}>Run {check.number}</Link>
    <span>Commit <code title={check.sha}>{check.sha.slice(0, 10)}</code></span>
    <span><Time at={check.judged_at ?? check.created_at} relative /></span>
    {check.error && <span>{check.error}</span>}
  </p>
);

/** The Security tab of a project that follows a forge: the switch, and what the default branch has. */
export function SecurityTab({ p }: { p: Project }) {
  const { data, error, status, reload } = useData<Findings>(`/projects/${p.id}/findings`, 5000);
  const action = useAction();
  const [off, setOff] = useState(false);
  const [on, setOn] = useState<boolean>();
  const enabled = on ?? p.security_gate;
  const admin = p.role === "admin";
  const set = (next: boolean) => action.run(async () => {
    await api(`/projects/${p.id}/settings`, { security_gate: next });
    setOn(next);
    setOff(false);
  });
  if (!data) return <Loading error={error} status={status} />;
  return (
    <Section icon="shield_check" tone="teal" title="Security check"
      aside={enabled && admin && <button type="button" disabled={action.busy} onClick={() => setOff(true)}>Turn off</button>}>
      <Alert>{!off && action.error}</Alert>
      <p>
        Every new commit gets a run of the server's own: secrets, dependencies and code are scanned, whatever the repository's
        pipeline says. The commit's <code>flowgrid/security</code> status turns red for a new secret, a new high or critical
        finding, or a scanner that did not finish.
      </p>
      <p className="muted">
        Where the AI assistant is on for this project, it is also shown the code around a finding (no leaked secret, and no
        file one was found in) and says whether it would open a pull request. It opens none and changes no result.
      </p>
      {!enabled && (
        <>
          <p className="notice">Off. It needs a runner registered for security checks, or the runs wait.</p>
          {admin
            ? <p><button type="button" className="primary" disabled={action.busy} onClick={() => set(true)}>Turn on the security check</button></p>
            : <p className="muted">An admin can turn it on.</p>}
        </>
      )}
      {data.latest && (
        <p className="notice" role="status">
          The newest check of the default branch, <Link to={`/runs/${data.latest.id}`}>run {data.latest.number}</Link>, {LATEST[data.latest.state] ?? "failed"}
          {data.latest.error && `: ${data.latest.error}`}. {data.check ? "The findings below are from the check before it." : "There are no findings to show yet."}
        </p>
      )}
      {data.check ? (
        <>
          <CheckLine check={data.check} />
          {!!data.ratings?.rated && <p className="muted">AI answers a person has rated: {data.ratings.rated}. Of them right: {data.ratings.right}.</p>}
          {enabled && p.role !== "viewer" && <p><RunAgain check={data.check} /></p>}
          <FindingList data={data} project={p.id} role={p.role} reload={reload} />
        </>
      ) : enabled && !data.latest && <Empty title="No check yet">The first check of the default branch starts at the next poll.</Empty>}
      <ConfirmDialog open={off} onClose={() => setOff(false)} title="Turn off the security check?" tone="danger" confirm="Turn off" busy={action.busy} error={action.error} onConfirm={() => set(false)}>
        <p>New commits get no check and no <code>flowgrid/security</code> status. A branch rule that requires that status will wait for it for ever.</p>
      </ConfirmDialog>
    </Section>
  );
}

/** On the page of a check: what its scanners found. */
export function RunFindings({ run }: { run: Run }) {
  // The model is asked after the check has ended, so the page keeps looking.
  const { data, error, status, reload } = useData<Findings>(`/runs/${run.id}/findings`, run.live ? 3000 : 10000);
  if (!data) return <Loading error={error} status={status} />;
  return (
    <Section icon="shield_check" tone="teal" title="Findings">
      <FindingList data={data} project={run.project_id} role={run.role} reload={reload} />
    </Section>
  );
}
