import { Fragment, memo, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, ApiError, type Run, type State, type Step, type Timing } from "./api";
import { Pill, sentence } from "./art";
import { failureChip } from "./catalog";
import { ConfirmDialog } from "./dialog";
import { CancelButton } from "./jobs";
import { Chip, Section, When } from "./entity-ui";
import { Explain } from "./explain";
import { append, type Block } from "./log";
import { useRemember } from "./entities";
import { bytes } from "./format";
import { Icon } from "./icons";
import { began } from "./jobs-logic";
import { stageHeadings } from "./steps";
import { formatDuration } from "./time";
import { RunAgain, RunFindings } from "./security";
import { TimingPanel } from "./timing";
import { Alert, EntityLink, Loading, nth, Title, useAction, useData } from "./ui";

/** The built-in steps are stored in lower case: every run's checkout and all of a security check's. A repository's own names stay as written. */
export const titled = (run: Run): Run => ({
  ...run,
  steps: run.steps.map((s) => (run.gate || (s.idx === 0 && s.name === "checkout") ? { ...s, name: sentence(s.name) } : s)),
});

const FAILED: State[] = ["failure", "timed_out", "lost"];

/** Opens a step's log, for a link that leads to it. */
export const reveal = (idx: number) => {
  const step = document.getElementById(`step-${idx}`);
  if (step instanceof HTMLDetailsElement) step.open = true;
};

/** The run and its logs, kept live over the event stream while the run is. */
function useRun(id: string) {
  const [run, setRun] = useState<Run>();
  const [logs, setLogs] = useState<Block[][]>([]);
  // Per step, how much of its log the server left out of what this page was sent.
  const [cut, setCut] = useState<number[]>([]);
  const [error, setError] = useState("");
  const [status, setStatus] = useState(0);
  const [again, setAgain] = useState(0);
  useEffect(() => {
    let stopped = false;
    let source: EventSource | undefined;
    let timer: ReturnType<typeof setTimeout>;
    let offsets = "";
    const add = (step: number, text: string) => setLogs((all) => {
      const next = all.slice();
      for (let i = 0; i <= step; i++) next[i] ??= [];
      next[step] = append(next[step]!, text);
      return next;
    });
    const addCut = (step: number, skipped: number) => setCut((all) => {
      const next = all.slice();
      for (let i = 0; i <= step; i++) next[i] ??= 0;
      next[step]! += skipped;
      return next;
    });
    const load = async () => {
      source?.close();
      try {
        const got = await api<Run>(`/runs/${id}` + (offsets ? `?offsets=${offsets}` : ""));
        if (stopped) return;
        offsets = got.offsets;
        setRun(titled(got));
        setError("");
        got.steps.forEach((s, i) => {
          add(i, s.log);
          if (s.skipped > 0) addCut(i, s.skipped);
        });
        if (!got.live) return;
        const query = new URLSearchParams({ signature: got.signature, offsets });
        const stream = (source = new EventSource(`/api/v1/runs/${id}/events?${query}`));
        stream.addEventListener("log", (e) => {
          const chunk = JSON.parse(e.data) as { step: number; text: string };
          offsets = e.lastEventId || offsets;
          add(chunk.step, chunk.text);
        });
        // Something other than log text changed.
        stream.addEventListener("reload", load);
        stream.onerror = () => {
          // The browser retries by itself unless the server refused, as it does after logout.
          if (stream.readyState === EventSource.CLOSED) timer = setTimeout(load, 2000);
        };
      } catch (e) {
        if (stopped) return;
        setError((e as Error).message);
        setStatus(e instanceof ApiError ? e.status : 0);
        // Gone, or no longer ours to see: asking again will not change that.
        if (e instanceof ApiError && (e.status === 403 || e.status === 404)) return setRun(undefined);
        timer = setTimeout(load, 3000);
      }
    };
    setLogs([]);
    setCut([]);
    load();
    return () => { stopped = true; source?.close(); clearTimeout(timer); };
  }, [id, again]);
  return { run, logs, cut, error, status, refresh: () => setAgain((n) => n + 1) };
}

const LogBlock = memo(({ text, start, lines }: Block) => {
  const rows = lines + (text.endsWith("\n") ? 0 : 1);
  return (
    <div className="block" style={{ "--lines": rows } as React.CSSProperties}>
      <span className="gutter" aria-hidden="true">
        {Array.from({ length: rows }, (_, i) => start + i).join("\n")}
      </span>
      {/* Text, never markup: the log is whatever the repository's code printed. */}
      <span className="text">{text}</span>
    </div>
  );
});

interface LogProps { runId: string; step: Step; blocks: Block[]; cut: number; live: boolean; gate: boolean; seconds: number | null }

export function Log({ runId, step, blocks, cut, live, gate, seconds }: LogProps) {
  const box = useRef<HTMLPreElement>(null);
  const follow = useRef(true);
  const [wrap, setWrap] = useState(() => globalThis.matchMedia?.("(max-width: 40rem)").matches ?? false);
  const [copied, setCopied] = useState(false);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && live && follow.current) el.scrollTop = el.scrollHeight;
  }, [blocks, live]);
  const running = step.state === "running";
  // Closed unless there is something to watch or to mend. It never closes under someone reading it.
  const wanted = running || (FAILED.includes(step.state) && blocks.length > 0);
  const [open, setOpen] = useState(() => wanted || globalThis.location?.hash === `#step-${step.idx}`);
  useEffect(() => { if (wanted) setOpen(true); }, [wanted]);
  // What the step does about a failure is news only once it failed. Every security check step continues: saying so tells nothing.
  const chip = gate || !FAILED.includes(step.state) ? "" : failureChip(step.on_failure);
  return (
    <details className={"step s-" + step.state} id={`step-${step.idx}`} open={open} onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>
        <h2>{step.name}</h2>
        <Pill state={step.state} />
        {chip && <Chip icon="skip">{chip}</Chip>}
        {!!step.exit_code && <span className="muted">Exit {step.exit_code}</span>}
        {seconds !== null && <span className="muted took">{formatDuration(seconds)}</span>}
      </summary>
      {blocks.length > 0 && (
        <div className="tools">
          <button type="button" className="ghost" aria-pressed={wrap} onClick={() => setWrap(!wrap)}>Wrap lines</button>
          {navigator.clipboard && (
            <button type="button" className="ghost" onClick={() =>
              navigator.clipboard.writeText(blocks.map((b) => b.text).join("")).then(() => setCopied(true))}>
              {copied ? "Copied" : "Copy log"}
            </button>
          )}
        </div>
      )}
      {cut > 0 && (
        <p className="notice" role="status">
          Showing the newest part of this log. {bytes(cut)} of older output is left out.{" "}
          <a href={`/api/v1/runs/${runId}/steps/${step.idx}/log`} download>Download the whole log</a>
        </p>
      )}
      <pre ref={box} tabIndex={0} aria-label={`Log of ${step.name}`} className={"log" + (wrap ? " wrapped" : "")}
        onScroll={(e) => {
          const el = e.currentTarget;
          follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
        }}>
        {blocks.map((b, i) => <LogBlock key={i} {...b} />)}
        {blocks.length === 0 && <span className="quiet">{step.skip_reason ? `Not part of this run: ${step.skip_reason}.` : quiet(step.state)}</span>}
        {running && <span className="cursor" aria-hidden="true" />}
      </pre>
    </details>
  );
}

const quiet = (state: State) =>
  state === "pending" ? "Waiting for earlier steps."
  : state === "running" ? "Running. No output yet."
  : state === "queued" ? "Not started yet."
  : state === "skipped" ? "Skipped."
  : "No output.";

/** The archives the run's steps kept: to download and, for a maintainer, to remove. */
function Files({ run, done }: { run: Run; done: () => void }) {
  const [asking, setAsking] = useState<Step>();
  const action = useAction();
  const asked = run.steps.filter((s) => s.artifacts.length > 0);
  if (!asked.length) return null;
  const kept = asked.filter((s) => s.artifact);
  // Ended, and nothing to show for what it was to keep.
  const none = asked.filter((s) => !s.artifact && !["pending", "queued", "running", "skipped"].includes(s.state));
  const may = run.role === "admin" || run.role === "maintainer";
  return (
    <Section icon="download" title="Files">
      {kept.length > 0 && (
        <ul className="rows">
          {kept.map((s) => (
            <li key={s.idx} className="file">
              <div>
                <strong>{s.name}</strong>
                <span>
                  .tar.gz, {bytes(s.artifact!.size)}
                  {s.artifact!.expires_at !== null && <>, kept until <When at={s.artifact!.expires_at} /></>}
                </span>
                <span>SHA-256 <code>{s.artifact!.sha256}</code></span>
              </div>
              <a className="btn" href={`/api/v1/runs/${run.id}/steps/${s.idx}/artifact`} download>
                <Icon name="download" />Download<span className="sr"> the files of {s.name}</span>
              </a>
              {may && (
                <button type="button" className="danger" onClick={() => { action.reset(); setAsking(s); }}>
                  <Icon name="trash" />Remove<span className="sr"> the files of {s.name}</span>
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {kept.length === 0 && none.length === 0 && <p className="muted">A step's files are here once it ends.</p>}
      {none.length > 0 && (
        <p className="muted">
          Nothing is kept for {none.map((s) => s.name).join(", ")}: no file matched, keeping them failed (the step's log says so), or they were removed.
        </p>
      )}
      <ConfirmDialog open={!!asking} title={`Remove the files of ${asking?.name ?? ""}?`} tone="danger" confirm="Remove files" busy={action.busy} error={action.error}
        onClose={() => setAsking(undefined)}
        onConfirm={() => void action.run(async () => {
          await api(`/runs/${run.id}/steps/${asking!.idx}/artifact/delete`, {});
          setAsking(undefined);
          done();
        })}>
        <p>They cannot be brought back. To get them again, run the pipeline again.</p>
      </ConfirmDialog>
    </Section>
  );
}

export function RunPage({ id }: { id: string }) {
  const { run, logs, cut, error, status, refresh } = useRun(id);
  // The title and the breadcrumbs say "Run #7 of api-server", not 3.
  useRemember("project", run?.project_id, run?.project);
  useRemember("run", id, run && `Run #${run.number}`, run && { type: "project", id: run.project_id });
  const timing = useData<Timing>(`/runs/${id}/timing`, run?.live ? 5000 : 0);
  if (!run) return <Loading error={error} status={status} />;
  const headings = stageHeadings(run.steps.map((s) => s.stage));
  return (
    <>
      <Title aside={run.role !== "viewer" && (run.live ? !run.cancelling && (
        <CancelButton job={{ id: Number(id), number: run.number, project: run.project }} done={refresh} text="Cancel run" />
      ) : run.gate && <RunAgain check={run} />)}>Run {run.number} of <EntityLink type="project" id={run.project_id}>{run.project}</EntityLink></Title>
      <Alert>{error}</Alert>
      <p className="meta" aria-live="polite">
        <Pill state={run.state} />
        {run.gate && <Chip tone="teal" icon="shield_check">Security check</Chip>}
        {run.cancelling && <span>Cancelling…</span>}
        <span>{sentence(run.trigger)}</span>
        <span>{run.started_at === null ? "Created" : "Started"} <When at={began(run)} /></span>
        {run.commit && <span>Commit <code title={run.commit}>{run.commit.slice(0, 10)}</code></span>}
        {run.author && <span>By {run.author}</span>}
      </p>
      {run.message && <p className="message">{run.message}</p>}
      {run.note && <p className={FAILED.includes(run.state) ? "alert" : "notice"} role="status">{sentence(run.note)}</p>}
      {run.steps.length > 0 && (
        <ol className="race" aria-label="Steps">
          {run.steps.map((s, i) => (
            <li key={s.idx} style={nth(i)} className={"s-" + s.state}>
              <a href={`#step-${s.idx}`} onClick={() => reveal(s.idx)}>
                <strong>{s.name}</strong>
                <Pill state={s.state} />
              </a>
            </li>
          ))}
        </ol>
      )}
      {run.gate && <RunFindings key={run.id} run={run} />}
      {run.ai && !run.gate && FAILED.includes(run.state) && (
        <Explain key={run.id} runId={run.id} about="failure" label="Why did it fail?" />
      )}
      <Files run={run} done={refresh} />
      {/* Over with every step skipped: nothing ran, so there is nothing to time. */}
      {(run.live || run.steps.some((s) => s.state !== "skipped")) && <TimingPanel run={run} data={timing.data} error={timing.error} />}
      {run.steps.map((s, i) => (
        <Fragment key={s.idx}>
          {headings[i] && <h2>{headings[i]}</h2>}
          <Log runId={id} step={s} blocks={logs[i] ?? []} cut={cut[i] ?? 0} live={run.live} gate={!!run.gate}
            seconds={timing.data?.steps.find((t) => t.idx === s.idx)?.seconds ?? null} />
        </Fragment>
      ))}
    </>
  );
}
