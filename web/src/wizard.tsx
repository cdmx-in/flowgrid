import { type KeyboardEvent, useEffect, useRef, useState } from "react";
import { api, type Me, type Project, type Runner } from "./api";
import { addStep, insertion, lineRange, takers } from "./editor";
import starter from "./starter.yml?raw";
import { useRemember } from "./entities";
import { Alert, Empty, go, guardLeaving, labelList, Link, Loading, Title, useAction, useData } from "./ui";

/** A text box with line numbers. The one line the parser refused is marked. */
export function Editor({ value, onChange, bad, box }: {
  value: string; onChange?: (value: string) => void; bad?: number;
  box?: React.RefObject<HTMLTextAreaElement | null>;
}) {
  const nums = useRef<HTMLDivElement>(null);
  // Escape hands Tab back to the browser, so that the keyboard is never trapped.
  const free = useRef(false);
  const key = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Escape") { free.current = true; return; }
    if (!onChange || e.shiftKey || e.ctrlKey || e.metaKey || e.altKey || (e.key === "Tab" && free.current)) return;
    free.current = false;
    const el = e.currentTarget;
    const text = insertion(e.key, el.value, el.selectionStart);
    if (text === null) return;
    e.preventDefault();
    el.setRangeText(text, el.selectionStart, el.selectionEnd, "end");
    onChange(el.value);
  };
  const lines = value.split("\n").length;
  return (
    <div className="editor">
      <div className="nums" ref={nums} aria-hidden="true">
        {Array.from({ length: lines }, (_, i) => <span key={i} className={i + 1 === bad ? "bad" : undefined}>{i + 1}</span>)}
      </div>
      <textarea ref={box} aria-label="Pipeline" aria-invalid={!!bad} wrap="off" spellCheck={false} autoCapitalize="off"
        rows={Math.min(Math.max(lines, 6), 28)} value={value} readOnly={!onChange} onKeyDown={key}
        onChange={(e) => onChange?.(e.target.value)}
        onScroll={(e) => { if (nums.current) nums.current.scrollTop = e.currentTarget.scrollTop; }} />
    </div>
  );
}

interface Checked {
  problem: { line: number; message: string } | null;
  steps: { name: string; image: string; timeout_secs: number | null }[];
}
interface Fields { name: string; repo_url: string; labels: string; pipeline: string }

const stages = ["Source", "Runners", "Pipeline", "Review"];

/** Create (`p` absent, admins) or edit a project, one stage at a time. */
function Steps({ me, p }: { me: Me; p?: Project }) {
  const first: Fields = p ?? { name: "", repo_url: "", labels: "", pipeline: starter };
  // What the server has. Moves along as parts are saved.
  const [saved, setSaved] = useState<Fields>(first);
  const base = useRef(p?.pipeline_sha256 ?? "");
  const [now, setNow] = useState<Fields>(first);
  const [at, setAt] = useState(0);
  const [reached, setReached] = useState(p ? stages.length - 1 : 0);
  const [checked, setChecked] = useState<Checked>();
  const box = useRef<HTMLTextAreaElement>(null);
  const action = useAction();
  const github = !!p?.github;
  const canScript = !github;
  const canAdmin = me.admin;
  const set = (key: keyof Fields) => (value: string) => setNow((n) => ({ ...n, [key]: value }));
  const dirty = (Object.keys(now) as (keyof Fields)[]).some((k) => now[k] !== saved[k]);

  const check = (source: string) => api<Checked>(`${p ? `/projects/${p.id}` : ""}/pipeline/validate`, { source });
  useEffect(() => {
    if (!canScript) return;
    let stale = false;
    const timer = setTimeout(() => check(now.pipeline).then((c) => { if (!stale) setChecked(c); }, () => {}), 500);
    return () => { stale = true; clearTimeout(timer); };
  }, [now.pipeline]);
  useEffect(() => guardLeaving(dirty), [dirty]);

  const show = (stage: number) => { setAt(stage); setReached((r) => Math.max(r, stage)); };
  const next = () => action.run(async () => {
    if (at === 2 && canScript) {
      const result = await check(now.pipeline);
      setChecked(result);
      if (result.problem) return select(result.problem.line);
    }
    show(at + 1);
  });
  const select = (line: number) => {
    box.current?.focus();
    box.current?.setSelectionRange(...lineRange(now.pipeline, line));
  };

  const save = (run: boolean) => action.run(async () => {
    let id = p?.id;
    if (!id) {
      id = (await api<{ id: number }>("/projects", now)).id;
    } else {
      const changed = Object.fromEntries((["name", "repo_url", "labels"] as const)
        .filter((k) => now[k] !== saved[k]).map((k) => [k, now[k]]));
      if (Object.keys(changed).length) {
        await api(`/projects/${id}/settings`, changed);
        setSaved((s) => ({ ...s, ...changed }));
      }
      if (now.pipeline !== saved.pipeline) {
        base.current = (await api<{ sha256: string }>(`/projects/${id}/pipeline`,
          { source: now.pipeline, base: base.current })).sha256;
        setSaved((s) => ({ ...s, pipeline: now.pipeline }));
      }
    }
    guardLeaving(false);
    // ponytail: a refused start lands on the project page, which has the same button and says why.
    const made = run ? await api<{ id: number }>(`/projects/${id}/runs`, {}).catch(() => null) : null;
    go(made ? `/runs/${made.id}` : `/projects/${id}`);
  });

  const bad = checked?.problem;
  return (
    <>
      <Title aside={p && <Link to={`/projects/${p.id}`} className="btn ghost">Back to the project</Link>}>{p ? `Edit ${p.name}` : "New project"}</Title>
      <ol className="stepper">
        {stages.map((name, i) => (
          <li key={name}>
            <button type="button" aria-current={i === at ? "step" : undefined} disabled={i > reached}
              onClick={() => setAt(i)}><b>{i + 1}</b><span className="step-name">{name}</span></button>
          </li>
        ))}
      </ol>
      <form className="panel" onSubmit={(e) => { e.preventDefault(); if (at < stages.length - 1) next(); }}>
        <Alert>{action.error}</Alert>
        {at === 0 && (
          <>
            <label>Name<input value={now.name} onChange={(e) => set("name")(e.target.value)} required maxLength={64}
              readOnly={!canAdmin || github} autoFocus /></label>
            <label>Repository URL<input value={now.repo_url} onChange={(e) => set("repo_url")(e.target.value)} type="url" required
              maxLength={512} pattern="https://[^@\s]+" title="An https address without a user name or password" placeholder="https://"
              readOnly={!canAdmin || github} /></label>
            <p className="muted">
              {github ? "Name and repository come from the forge."
                : !canAdmin ? "Only an admin changes these."
                : <>The server does not contact the repository: the first run's checkout does. For private GitHub repositories and builds on push, use <a href="/mgmt/integrations/github">Integrations, GitHub</a>.</>}
            </p>
          </>
        )}
        {at === 1 && (
          <>
            <label>Runner labels, optional<input value={now.labels} onChange={(e) => set("labels")(e.target.value)}
              maxLength={512} readOnly={!canAdmin} placeholder="linux,gpu" autoFocus />
              <small>Only a runner that has all of them takes this project's runs. Separate with commas.</small></label>
            {!canAdmin && <p className="muted">Only an admin chooses where this project runs.</p>}
            {me.admin && <Takers labels={now.labels} id={p?.id ?? 0} />}
          </>
        )}
        {at === 2 && (github ? (
          <p className="notice">The steps come from <code>.millgate.yml</code> in the repository. Change them there.</p>
        ) : (
          <>
            <Editor value={now.pipeline} onChange={set("pipeline")} bad={bad?.line} box={box} />
            <div className="tools">
              <span className="muted">Escape, then Tab, leaves the editor.</span>
              <button type="button" onClick={() => set("pipeline")(addStep(now.pipeline, starter))}>Add step</button>
            </div>
            <div aria-live="polite">
              {bad ? (
                <button type="button" className="danger problem" onClick={() => select(bad.line)}>Line {bad.line}: {bad.message}</button>
              ) : checked && <Outline steps={checked.steps} />}
            </div>
          </>
        ))}
        {at === 3 && (
          <>
            <dl className="review">
              <dt>Name</dt><dd>{now.name}</dd>
              <dt>Repository</dt><dd>{now.repo_url}</dd>
              <dt>Runner labels</dt><dd>{now.labels ? labelList(now.labels) : "Any runner"}</dd>
              <dt>Pipeline</dt>
              <dd>{github ? "From .millgate.yml" : bad ? `Line ${bad.line}: ${bad.message}` : checked && <Outline steps={checked.steps} />}</dd>
            </dl>
            {p && !dirty && <p className="muted">Nothing has changed.</p>}
          </>
        )}
        <div className="actions">
          {at > 0 && <button type="button" onClick={() => setAt(at - 1)}>Back</button>}
          {at < stages.length - 1 ? <button type="submit" className="primary" key="next" disabled={action.busy}>Next</button> : (
            <>
              <button type="button" key="save" disabled={action.busy || !!bad || (!!p && !dirty)} onClick={() => save(false)}>
                {p ? "Save" : "Create"}
              </button>
              {!github && (
                <button type="button" className="primary" key="run" disabled={action.busy || !!bad} onClick={() => save(true)}>
                  {p ? (dirty ? "Save and run" : "Run") : "Create and run"}
                </button>
              )}
            </>
          )}
        </div>
      </form>
    </>
  );
}

/** Admins only: the runners page is theirs. */
function Takers({ labels, id }: { labels: string; id: number }) {
  const { data } = useData<Runner[]>("/runners", 5000);
  if (!data) return null;
  const n = takers(data, labels, id);
  return (
    <p className={n ? "muted" : "notice"} role="status">
      {n ? `${n} online runner${n === 1 ? "" : "s"} would take it now.` : "No online runner would take it now. Its runs would wait."}
    </p>
  );
}

const Outline = ({ steps }: { steps: Checked["steps"] }) => (
  <ol className="outline">
    {steps.map((s, i) => <li key={i}><strong>{s.name}</strong> <code>{s.image}</code>{s.timeout_secs ? ` ${s.timeout_secs}s` : ""}</li>)}
  </ol>
);

export const NewProject = ({ me }: { me: Me }) => <Steps me={me} />;

export function EditProject({ me, id }: { me: Me; id: string }) {
  // Loaded once: a reload must not overwrite what is being typed.
  const { data: p, error, status } = useData<Project>(`/projects/${id}`);
  useRemember("project", id, p?.name);
  if (!p) return <Loading error={error} status={status} />;
  const may = p.role === "admin" || (p.role === "maintainer" && !p.github);
  return may ? <Steps me={me} p={p} /> : <Empty title="Nothing here to edit"><Link to={`/projects/${id}`}>Back to the project</Link></Empty>;
}
