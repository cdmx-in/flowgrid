import { useEffect, useRef, useState } from "react";
import { api, type Me, type Project, type Runner } from "./api";
import { CodeEditor, selectLine } from "./code";
import { takers } from "./editor";
import starter from "./starter.yml?raw";
import { useRemember } from "./entities";
import { Icon } from "./icons";
import { fileMarks, Problems, StepsEditor, type Target, ViewSwitch } from "./pipeline-ui";
import { type Checked, differs, type Form, fromServer, type Issue, issuesOf, secondsText, type ServerStep } from "./steps";
import { Alert, Empty, go, guardLeaving, labelList, Link, Loading, Title, useAction, useData, useQuery } from "./ui";

interface Fields { name: string; repo_url: string; labels: string; pipeline: string }

const stages = ["Source", "Runners", "Pipeline", "Review"];

/** An admin's switch for one project, saved as it is flipped. */
function AiSwitch({ id, on, setOn }: { id: number; on: boolean; setOn: (on: boolean) => void }) {
  const action = useAction();
  return (
    <>
      <Alert>{action.error}</Alert>
      <label className="check">
        <input type="checkbox" checked={on} disabled={action.busy} onChange={(e) => {
          const next = e.target.checked;
          action.run(async () => { await api(`/projects/${id}/settings`, { ai_allowed: next }); setOn(next); });
        }} />
        The AI assistant may be asked about this project's runs
      </label>
    </>
  );
}

/** Create (`p` absent, admins) or edit a project, one stage at a time. */
function Steps({ me, p }: { me: Me; p?: Project }) {
  const first: Fields = p ?? { name: "", repo_url: "", labels: "", pipeline: starter };
  // What the server has. Moves along as parts are saved.
  const [saved, setSaved] = useState<Fields>(first);
  const base = useRef(p?.pipeline_sha256 ?? "");
  const [now, setNow] = useState<Fields>(first);
  const [query] = useQuery();
  // Held here: the switch is only on the first stage, and keeps what was saved between stages.
  const [aiOn, setAiOn] = useState(!!p?.ai_allowed);
  const github = !!p?.github;
  const canScript = !github;
  // "Edit" of a step on the project's page comes here with `?step=N`: the pipeline stage, on that step.
  const wanted = canScript && p ? Number(query.step) || 0 : 0;
  const [at, setAt] = useState(wanted ? 2 : 0);
  const [reached, setReached] = useState(p ? stages.length - 1 : 0);
  const [checked, setChecked] = useState<{ source: string; result: Checked }>();
  const [form, setForm] = useState<Form | null>(null);
  const [view, setView] = useState<"steps" | "yaml">("steps");
  const [target, setTarget] = useState<Target | undefined>(wanted ? { step: wanted - 1, field: null, n: 1 } : undefined);
  /** The last form that the server read as it was meant: what "Undo" goes back to. */
  const good = useRef<Form | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const action = useAction();
  const canAdmin = me.admin;
  const set = (key: keyof Fields) => (value: string) => setNow((n) => ({ ...n, [key]: value }));
  const dirty = (Object.keys(now) as (keyof Fields)[]).some((k) => now[k] !== saved[k]);

  const check = (source: string) => api<Checked>(`${p ? `/projects/${p.id}` : ""}/pipeline/validate`, { source });
  const read = (source: string, result: Checked) => {
    setChecked({ source, result });
    const next = fromServer(source, result.steps);
    setForm((f) => (f?.source === source ? f : next));
    // A form being typed in stays: half a header name can make a file that the server reads no steps of.
    if (!next && form?.source !== source) setView("yaml");
  };
  useEffect(() => {
    if (!canScript) return;
    let stale = false;
    const source = now.pipeline;
    const timer = setTimeout(() => check(source).then((result) => { if (!stale) read(source, result); }, () => {}), 300);
    return () => { stale = true; clearTimeout(timer); };
  }, [now.pipeline]);
  useEffect(() => guardLeaving(dirty), [dirty]);

  // What was read and what the forms hold count only while they are of the text as it is now.
  const fresh = checked?.source === now.pipeline ? checked.result : undefined;
  const live = form?.source === now.pipeline ? form : null;
  const changed = !!(fresh && live && !fresh.problem && differs(live, fresh.steps));
  useEffect(() => { if (fresh && live && !fresh.problem && !changed) good.current = live; });
  const issues = issuesOf(checked?.result);
  const bad = checked?.result.problem;

  const show = (stage: number) => { setAt(stage); setReached((r) => Math.max(r, stage)); };
  /** Goes to where a problem is: the field of its step, else its line of the file. */
  const pick = (issue: Issue) => {
    setAt(2);
    const step = issue.step;
    if (step !== null && live) {
      setView("steps");
      setTarget((t) => ({ step, field: issue.field, n: (t?.n ?? 0) + 1 }));
    } else {
      setView("yaml");
      if (issue.line) requestAnimationFrame(() => selectLine(box.current, issue.line!));
    }
  };
  /** The server reads the text now: a problem stops the move, and so does a meaning that the forms did not intend. */
  const verify = async () => {
    if (!canScript) return true;
    const source = now.pipeline;
    const result = await check(source);
    read(source, result);
    if (result.problem) { pick(issuesOf(result)[0]!); return false; }
    return !(live && differs(live, result.steps));
  };
  const next = () => action.run(async () => { if (at !== 2 || await verify()) show(at + 1); });
  const change = (to: Form, structure: boolean) => {
    // The numbers of the steps in what was read last are not these any more.
    if (structure && to.source !== now.pipeline) setChecked(undefined);
    setForm(to);
    set("pipeline")(to.source);
  };
  const undo = () => (good.current ? change(good.current, true) : setView("yaml"));

  const save = (run: boolean) => action.run(async () => {
    if ((!p || now.pipeline !== saved.pipeline) && !(await verify())) return;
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
      <form className={at === 2 && canScript ? "pw" : "panel pw"} onSubmit={(e) => { e.preventDefault(); if (at < stages.length - 1) next(); }}>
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
          <p className="notice">The steps come from <code>.flowgrid.yml</code> in the repository. Change them there.</p>
        ) : (
          <div className="pl">
            <div className="pl-bar"><ViewSwitch view={view} onView={(v) => { setTarget(undefined); setView(v); }} /></div>
            {checked && <Problems steps={checked.result.steps.length} issues={issues} onPick={pick} />}
            {changed && (
              <div className="alert pl-differs" role="alert">
                <span>The server reads this differently from what the form shows, so it cannot be saved.</span>
                <button type="button" onClick={undo}>Undo the change</button>
              </div>
            )}
            {view === "yaml" ? (
              <>
                <CodeEditor name=".flowgrid.yml" lang="yaml" label="Pipeline" value={now.pipeline} onChange={set("pipeline")} box={box}
                  marks={fileMarks(issues)} invalid={!!bad} />
                <p className="muted pl-hint">Escape, then Tab, leaves the editor.</p>
              </>
            ) : live ? (
              <>
                <StepsEditor form={live} issues={issues} checked={!!checked && !bad} target={target} onChange={change} />
                <p className="muted pl-hint">Comments, cache and clone settings stay as written. The YAML view changes them.</p>
              </>
            ) : fresh ? (
              <p className="pl-note warning">
                <Icon name="alert_triangle" />
                <span>These steps cannot be shown as forms: {fresh.problem?.message ?? "they are written in a form that only the YAML view changes"}. Use the YAML view.</span>
              </p>
            ) : <Loading error="" />}
          </div>
        ))}
        {at === 3 && (
          <>
            <dl className="review">
              <dt>Name</dt><dd>{now.name}</dd>
              <dt>Repository</dt><dd>{now.repo_url}</dd>
              <dt>Runner labels</dt><dd>{now.labels ? labelList(now.labels) : "Any runner"}</dd>
              <dt>Pipeline</dt>
              <dd>{github ? "From .flowgrid.yml" : checked && <Outline steps={checked.result.steps} />}</dd>
            </dl>
            {canScript && checked && issues.length > 0 && <Problems steps={checked.result.steps.length} issues={issues} onPick={pick} />}
            {p && !dirty && <p className="muted">Nothing has changed.</p>}
          </>
        )}
        <div className="actions">
          {at > 0 && <button type="button" onClick={() => setAt(at - 1)}>Back</button>}
          {at < stages.length - 1 ? <button type="submit" className="primary" key="next" disabled={action.busy}>Next</button> : (
            <>
              <button type="button" key="save" disabled={action.busy || !!bad || changed || (!!p && !dirty)} onClick={() => save(false)}>
                {p ? "Save" : "Create"}
              </button>
              {!github && (
                <button type="button" className="primary" key="run" disabled={action.busy || !!bad || changed} onClick={() => save(true)}>
                  {p ? (dirty ? "Save and run" : "Run") : "Create and run"}
                </button>
              )}
            </>
          )}
        </div>
      </form>
      {/* Outside the form: it saves by itself, and must not count as unsaved work. */}
      {p && canAdmin && at === 0 && <AiSwitch id={p.id} on={aiOn} setOn={setAiOn} />}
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

const Outline = ({ steps }: { steps: ServerStep[] }) => (
  <ol className="outline">
    {steps.map((s, i) => <li key={i}><strong>{s.name}</strong> <code>{s.uses || s.image}</code>{s.timeout_secs ? ` ${secondsText(s.timeout_secs)}` : ""}</li>)}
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
