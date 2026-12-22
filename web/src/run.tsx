import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, ApiError, type Run, type State, type Step } from "./api";
import { Pill } from "./art";
import { append, type Block } from "./log";
import { Alert, Link, Loading, nth, Title, useAction } from "./ui";

/** The run and its logs, kept live over the event stream while the run is. */
function useRun(id: string) {
  const [run, setRun] = useState<Run>();
  const [logs, setLogs] = useState<Block[][]>([]);
  const [error, setError] = useState("");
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
    const load = async () => {
      source?.close();
      try {
        const got = await api<Run>(`/runs/${id}` + (offsets ? `?offsets=${offsets}` : ""));
        if (stopped) return;
        offsets = got.offsets;
        setRun(got);
        setError("");
        got.steps.forEach((s, i) => add(i, s.log));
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
        // Gone, or no longer ours to see: asking again will not change that.
        if (e instanceof ApiError && (e.status === 403 || e.status === 404)) return setRun(undefined);
        timer = setTimeout(load, 3000);
      }
    };
    setLogs([]);
    load();
    return () => { stopped = true; source?.close(); clearTimeout(timer); };
  }, [id, again]);
  return { run, logs, error, refresh: () => setAgain((n) => n + 1) };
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

function Log({ step, blocks, live }: { step: Step; blocks: Block[]; live: boolean }) {
  const box = useRef<HTMLPreElement>(null);
  const follow = useRef(true);
  const [wrap, setWrap] = useState(false);
  const [copied, setCopied] = useState(false);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && live && follow.current) el.scrollTop = el.scrollHeight;
  }, [blocks, live]);
  const running = step.state === "running";
  return (
    <details className={"step s-" + step.state} id={`step-${step.idx}`} open>
      <summary>
        <h2>{step.name}</h2>
        <Pill state={step.state} />
        {step.exit_code !== null && <span className="muted">exit {step.exit_code}</span>}
      </summary>
      {blocks.length > 0 && (
        <div className="tools">
          <button type="button" aria-pressed={wrap} onClick={() => setWrap(!wrap)}>Wrap lines</button>
          {navigator.clipboard && (
            <button type="button" onClick={() =>
              navigator.clipboard.writeText(blocks.map((b) => b.text).join("")).then(() => setCopied(true))}>
              {copied ? "Copied" : "Copy log"}
            </button>
          )}
        </div>
      )}
      <pre ref={box} tabIndex={0} aria-label={`Log of ${step.name}`} className={"log" + (wrap ? " wrapped" : "")}
        onScroll={(e) => {
          const el = e.currentTarget;
          follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
        }}>
        {blocks.map((b, i) => <LogBlock key={i} {...b} />)}
        {blocks.length === 0 && <span className="quiet">{quiet(step.state)}</span>}
        {running && <span className="cursor" aria-hidden="true" />}
      </pre>
    </details>
  );
}

const quiet = (state: State) =>
  state === "pending" ? "Waiting for earlier steps."
  : state === "running" ? "Running. No output yet."
  : state === "skipped" ? "Skipped."
  : "No output.";

export function RunPage({ id }: { id: string }) {
  const { run, logs, error, refresh } = useRun(id);
  const action = useAction();
  if (!run) return <Loading error={error} />;
  return (
    <>
      <Title aside={run.live && !run.cancelling && run.role !== "viewer" && (
        <button className="danger" disabled={action.busy} onClick={() => action.run(async () => {
          await api(`/runs/${id}/cancel`, {});
          refresh();
        })}>Cancel run</button>
      )}>Run {run.number} of <Link to={`/projects/${run.project_id}`}>{run.project}</Link></Title>
      <Alert>{action.error || error}</Alert>
      <p className="meta" aria-live="polite">
        <Pill state={run.state} />
        {run.cancelling && <span>cancelling…</span>}
        <span>{run.trigger}</span>
        {run.commit && <span>commit <code title={run.commit}>{run.commit.slice(0, 10)}</code></span>}
        {run.author && <span>by {run.author}</span>}
      </p>
      {run.message && <p className="message">{run.message}</p>}
      {run.note && <p className="notice" role="status">{run.note}</p>}
      {run.steps.length > 0 && (
        <ol className="race" aria-label="Steps">
          {run.steps.map((s, i) => (
            <li key={s.idx} style={nth(i)} className={"s-" + s.state}>
              <a href={`#step-${s.idx}`}>
                <strong>{s.name}</strong>
                <Pill state={s.state} />
              </a>
            </li>
          ))}
        </ol>
      )}
      {run.steps.map((s, i) => <Log key={s.idx} step={s} blocks={logs[i] ?? []} live={run.live} />)}
    </>
  );
}
