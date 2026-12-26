// The pipeline as numbered steps: to read on a project's page, to change in the wizard. Errors and warnings are shown in a
// list above the steps, on the step, under the field and on the line. A state is an icon and words, never colour alone.
import { type FormEvent, Fragment, type KeyboardEvent, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { Project } from "./api";
import { sentence } from "./art";
import { failureChip, type Input, ON_FAILURE, type Stage, STAGES, type StepType, TYPES, typeOf } from "./catalog";
import { CodeBlock, CodeEditor, type Marks } from "./code";
import { ConfirmDialog, Dialog } from "./dialog";
import { Chip, type Tone } from "./entity-ui";
import { Icon } from "./icons";
import { Select } from "./select";
import {
  addStep, BLANK, type Block, type Field, type Form, innerComments, type Issue, issuesOf, leadOf, moveStep, namesOf, removeStep, scriptLine, secondsText, setStep,
  splitStep, stageHeadings, type StepFields, summary, type Unit, whenFields, whenList, whenText,
} from "./steps";
import { Link } from "./ui";

/** Not an image anyone has: what the Jenkins import writes where it cannot know (src/jenkins/draft.rs). */
const PLACEHOLDER = "replace-with-your-build-image";
/** A colour says what kind of step it is: a built-in one by its stage, a script the accent. */
const STAGE_TONES: Record<Stage, Tone> = { QA: "violet", Security: "teal", Notify: "rose" };
const stepIcon = (name: string) =>
  /test|spec/i.test(name) ? "check_circle" : /lint|check|scan|audit/i.test(name) ? "shield_check" : /deploy|release|publish|ship/i.test(name) ? "rocket"
    : /build|compile|package|make/i.test(name) ? "tools" : "play";

/** A step's icon on a tile in the colour of its kind: in the list of types, on its card and in the review. */
export function StepMark({ name, uses }: { name: string; uses: string }) {
  const type = typeOf(uses);
  return <span className={`ent-ico ent-t-${type ? STAGE_TONES[type.stage] : "accent"}`} aria-hidden="true"><Icon name={type?.icon ?? stepIcon(name)} /></span>;
}

/** A message of the server, starting with a capital. One that starts with a name from the file or a script keeps it: case matters there. */
const prose = (message: string) => (/^[a-z]+ (?!is (read|set) )/.test(message) ? sentence(message) : message);

/** What is wrong with a field, under it. Drawn only once the browser holds the field to be wrong (pipeline.css). */
export const Wrong = ({ children }: { children: string }) => <small className="pw-wrong" aria-hidden="true"><Icon name="x_circle" />{children}</small>;

/** A form's `onInvalidCapture`: the browser still checks, but says nothing in a bubble (`Wrong` does), and the first field gets the focus. */
export function noBubble(e: FormEvent<HTMLFormElement>) {
  e.preventDefault();
  const field = e.target as HTMLElement;
  if (field !== e.currentTarget.querySelector("input:invalid, textarea:invalid")) return;
  // The bubble was also how a screen reader heard why: the words under the field are tied to it until it changes.
  const wrong = field.closest("label, .pl-header")?.querySelector(".pw-wrong");
  if (wrong) {
    wrong.id ||= `pw-wrong-${++said}`;
    field.setAttribute("aria-describedby", wrong.id);
    field.addEventListener("input", () => field.removeAttribute("aria-describedby"), { once: true });
  }
  // Left and entered again, so that a field that had the focus already is read anew.
  field.blur();
  field.focus();
}
let said = 0;

/** A project built from a forge: there are no steps to change here. */
export const RepoSource = () => (
  <div className="pl-source">
    <span className="ent-ico ent-t-teal" aria-hidden="true"><Icon name="file_code" /></span>
    <div>
      <strong>Steps come from <code>.flowgrid.yml</code> in the repository</strong>
      <p>Flowgrid reads the file at each commit it builds. Change the steps there.</p>
    </div>
  </div>
);

/** What a project connected in place ran while it was added by URL: to copy into the repository. */
const FormerSteps = ({ text }: { text: string }) => (
  <section className="pl" aria-label="Stored steps">
    <p className="muted">The steps this project ran before it was connected. They no longer run: to keep them, add this file to the repository.</p>
    <CodeBlock name=".flowgrid.yml" lang="yaml" text={text} />
  </section>
);

/** The lines of a text with something wrong, for the code to mark. */
export const fileMarks = (issues: Issue[]): Marks => {
  const marks: Marks = new Map();
  // Errors come first in the list, so the first mark of a line is the one that stays.
  for (const i of issues) if (i.line && !marks.has(i.line)) marks.set(i.line, { kind: i.kind, text: prose(i.message) });
  return marks;
};

/** The marks of one step's commands: its issues' lines of the file, as lines of its script. */
function commandMarks(source: string, step: { line?: number; end_line?: number }, issues: Issue[]): Marks {
  return fileMarks(issues.filter((i) => i.field === "run").map((i) => ({ ...i, line: i.line ? scriptLine(source, step, i.line) : null })));
}

function Note({ issue, id }: { issue: Issue; id?: string }) {
  return (
    <p className={`pl-note ${issue.kind}`} id={id}>
      <Icon name={issue.kind === "error" ? "x_circle" : "alert_triangle"} />
      <span><b className="sr">{issue.kind}: </b>{prose(issue.message)}</span>
    </p>
  );
}

/**
 * The problems of the whole pipeline: the count, and each one, which goes to its step and field. `below`: the steps are
 * drawn under it, each with its own, so only those that belong to no drawn step are listed.
 */
export function Problems({ steps, issues, onPick, below }: { steps: number; issues: Issue[]; onPick: (issue: Issue) => void; below?: boolean }) {
  const [all, setAll] = useState(false);
  const listed = below ? issues.filter((i) => i.step === null || i.step >= steps) : issues;
  const few = listed.length <= 6;
  return (
    <div className={issues.length ? "pl-problems" : "pl-problems fine"}>
      <p className="pl-count" role="status" aria-live="polite">
        <Icon name={issues.some((i) => i.kind === "error") ? "x_circle" : issues.length ? "alert_triangle" : "check_circle"} />{summary(steps, issues)}
      </p>
      {listed.length > 0 && (
        <ul>
          {(all || few ? listed : listed.slice(0, 5)).map((issue, n) => (
            <li key={n}>
              <button type="button" className={`pl-problem ${issue.kind}`} onClick={() => onPick(issue)}>
                <Icon name={issue.kind === "error" ? "x_circle" : "alert_triangle"} />
                <span>
                  <b>{issue.step !== null ? `Step ${issue.step + 1}` : issue.line ? `Line ${issue.line}` : "Pipeline"}<span className="sr">, {issue.kind}</span></b>{" "}
                  {prose(issue.message)}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {!few && <button type="button" className="pl-more" aria-expanded={all} onClick={() => setAll(!all)}>{all ? "Show fewer" : `Show ${listed.length - 5} more`}</button>}
    </div>
  );
}

export function ViewSwitch({ view, onView }: { view: "steps" | "yaml"; onView: (view: "steps" | "yaml") => void }) {
  return (
    <div className="pl-switch" role="group" aria-label="View">
      <button type="button" aria-pressed={view === "steps"} onClick={() => onView("steps")}><Icon name="rows" />Steps</button>
      <button type="button" aria-pressed={view === "yaml"} onClick={() => onView("yaml")}><Icon name="file_code" />YAML</button>
    </div>
  );
}

/** One step of the list: its number on the rail, a head with name, facts, state and actions, and the body under it. */
function Step({ i, name, image, uses, onFailure, timeout, when, keeps, issues, checked, open, onToggle, actions, children }: {
  i: number; name: string; image: string; uses: string; onFailure?: string; timeout: string; when: string; keeps?: boolean; issues: Issue[]; checked: boolean;
  open: boolean; onToggle: () => void; actions?: ReactNode; children: ReactNode;
}) {
  const errors = issues.filter((x) => x.kind === "error").length;
  const warnings = issues.length - errors;
  const type = typeOf(uses);
  // The one line under the name: what runs it, then what is not the default.
  const facts: [string, ReactNode][] = [
    ["what", uses ? (type ? (type.name === name ? "Built-in step" : type.name) : uses)
      : image === PLACEHOLDER ? <span className="pl-todo"><Icon name="alert_triangle" />Choose an image</span>
      : <span className="pl-image">{image || "No image"}</span>],
    ["timeout", timeout && `${timeout} timeout`],
    ["failure", failureChip(onFailure)],
    ["when", when && `Only ${when}`],
    ["files", keeps && "keeps files"],
  ];
  return (
    <li className={`pl-step${errors ? " error" : warnings ? " warning" : ""}`} id={`pl-s${i}`}>
      <span className="pl-node" aria-hidden="true">{i + 1}</span>
      <div className="pl-card">
        <div className="pl-head">
          <button type="button" className="pl-toggle" aria-expanded={open} aria-controls={`pl-s${i}-body`} onClick={onToggle}>
            <Icon name={open ? "chevron_down" : "chevron_right"} />
            <StepMark name={name} uses={uses} />
            <span className="pl-title">
              <strong><span className="sr">Step {i + 1}: </span>{name || "Unnamed step"}</strong>
              <span className="pl-meta">{facts.map(([key, fact]) => fact && <span key={key}>{fact}</span>)}</span>
            </span>
          </button>
          <div className="pl-chips">
            {errors > 0 && <Chip tone="bad" icon="x_circle">{errors} {errors === 1 ? "error" : "errors"}</Chip>}
            {warnings > 0 && <Chip tone="accent" icon="alert_triangle">{warnings} {warnings === 1 ? "warning" : "warnings"}</Chip>}
            {checked && !issues.length && <Chip tone="ok" icon="check_circle">Ready</Chip>}
          </div>
          {actions && <div className="pl-actions" role="group" aria-label={`Actions of step ${i + 1}`}>{actions}</div>}
        </div>
        <div className="pl-stepbody" id={`pl-s${i}-body`} hidden={!open}>{children}</div>
      </div>
    </li>
  );
}

/** Which steps are folded. All start open. */
function useFolded() {
  const [folded, setFolded] = useState<ReadonlySet<number>>(new Set());
  const set = (key: number, fold: boolean) => setFolded((old) => {
    const next = new Set(old);
    if (fold) next.add(key); else next.delete(key);
    return next;
  });
  return [folded, set] as const;
}

/** Brings step `i`, or one of its fields, into sight and focus, once it is drawn. */
function reveal(i: number, field?: Field | null) {
  requestAnimationFrame(() => {
    const step = document.getElementById(`pl-s${i}`);
    const at = (field && document.getElementById(`pl-s${i}-${field}`)) || step?.querySelector<HTMLElement>(".pl-toggle");
    step?.scrollIntoView({ block: "nearest" });
    at?.focus();
  });
}

const StageHeading = ({ name }: { name: string }) => <li className="pl-stage"><h3>{name}</h3></li>;

/** What a built-in step is given, to read. */
function Given({ uses, inputs, headers }: { uses: string; inputs: Record<string, string>; headers: Record<string, string> }) {
  const type = typeOf(uses);
  const rows: [string, string][] = [
    // By the names the form gives: "Code scan", not "code".
    ...Object.entries(inputs).map(([k, v]): [string, string] => {
      const f = type?.inputs.find((x) => x.key === k);
      const word = f?.yesNo !== undefined ? (v === "true" ? "Yes" : "No") : f?.options?.find(([value]) => value === v)?.[1];
      return [f?.label ?? k, word ?? v];
    }),
    ...Object.entries(headers).map(([k, v]): [string, string] => [`Header ${k}`, v]),
  ];
  return (
    <>
      {type && <p className="muted pl-hint">{type.about}</p>}
      {rows.length > 0 && <dl className="review">{rows.map(([k, v]) => <Fragment key={k}><dt>{k}</dt><dd><code>{v}</code></dd></Fragment>)}</dl>}
    </>
  );
}

/** The pipeline of a project's page: the steps to read, or the file. */
export function ProjectPipeline({ p }: { p: Project }) {
  const [view, setView] = useState<"steps" | "yaml">("steps");
  const [folded, fold] = useFolded();
  const check = p.check;
  const issues = useMemo(() => issuesOf(check), [check]);
  const steps = check?.steps.every((s) => s.run !== undefined) ? check.steps : [];
  const may = p.role === "admin" || p.role === "maintainer";
  if (p.github) return <><RepoSource />{p.former_pipeline && <FormerSteps text={p.former_pipeline} />}</>;
  const steppable = steps.length > 0;
  const headings = stageHeadings(steps.map((s) => s.stage));
  const shown = steppable ? view : "yaml";
  return (
    <section className="pl" aria-label="Pipeline">
      <div className="pl-bar">
        {steppable && <ViewSwitch view={view} onView={setView} />}
        {may && <Link to={`/projects/${p.id}/edit?step=1`} className="btn"><Icon name="pencil" />Edit pipeline</Link>}
      </div>
      {check && <Problems steps={steps.length} issues={issues} below={shown === "steps"} onPick={(issue) => {
        if (issue.step === null || !steppable) return setView("yaml");
        setView("steps");
        fold(issue.step, false);
        reveal(issue.step);
      }} />}
      {shown === "steps" ? (
        <ol className="pl-steps">
          {steps.map((s, i) => {
            const own = issues.filter((x) => x.step === i);
            return (
              <Fragment key={i}>
                {headings[i] && <StageHeading name={headings[i]} />}
                <Step i={i} name={s.name} image={s.image} uses={s.uses ?? ""} onFailure={s.on_failure} timeout={secondsText(s.timeout_secs)} keeps={!!s.artifacts?.length} issues={own} checked={!check?.problem}
                  when={whenText(whenFields(s.when))}
                  open={!folded.has(i)} onToggle={() => fold(i, !folded.has(i))}
                  actions={may && <Link to={`/projects/${p.id}/edit?step=${i + 1}`} className="btn"><Icon name="pencil" />Edit<span className="sr"> step {i + 1}</span></Link>}>
                  {s.uses ? <Given uses={s.uses} inputs={s.with ?? {}} headers={s.headers ?? {}} />
                    : <CodeBlock name="Commands" what={`commands of step ${i + 1}`} lang="shell" text={s.run!} marks={commandMarks(p.pipeline, s, own)} />}
                  {!!s.artifacts?.length && <p className="muted pl-keeps">Files kept: {s.artifacts.map((path, n) => <code key={n}>{path}</code>)}</p>}
                  {own.map((issue, n) => <Note key={n} issue={issue} />)}
                </Step>
              </Fragment>
            );
          })}
        </ol>
      ) : <CodeBlock name=".flowgrid.yml" lang="yaml" text={p.pipeline} marks={fileMarks(issues)} />}
    </section>
  );
}

const UNIT_NAMES = [{ value: "s", label: "seconds" }, { value: "m", label: "minutes" }, { value: "h", label: "hours" }];

/** A timeout as a number and a unit. Text that is neither (from the file) is shown as it is, to be put right. */
function Timeout({ id, value, onChange, disabled, described, invalid }: {
  id: string; value: string; onChange: (value: string) => void; disabled: boolean; described?: string; invalid?: boolean;
}) {
  const m = /^(\d*)([smh])$/.exec(value);
  const [unit, setUnit] = useState<Unit>((m?.[2] as Unit) ?? "m");
  if (value && !m) {
    return (
      <label>Timeout
        <input id={id} value={value} disabled={disabled} aria-invalid={invalid} aria-describedby={described} onChange={(e) => onChange(e.target.value)} />
      </label>
    );
  }
  return (
    <div className="pl-timeout">
      <label>Timeout
        <input id={id} inputMode="numeric" placeholder="Server limit" value={m?.[1] ?? ""} disabled={disabled} maxLength={6} aria-invalid={invalid}
          aria-describedby={described} onChange={(e) => { const n = e.target.value; if (/^\d*$/.test(n)) onChange(n && `${n}${m?.[2] ?? unit}`); }} />
      </label>
      <Select aria-label="Timeout unit" value={m?.[2] ?? unit} options={UNIT_NAMES} disabled={disabled}
        onChange={(v) => { setUnit(v as Unit); if (m?.[1]) onChange(`${m[1]}${v}`); }} />
    </div>
  );
}

/** One input of a built-in step. `strict`: the browser checks it, in the dialog; the editor leaves that to the server. */
function InputField({ f, value, onChange, strict }: { f: Input; value: string; onChange: (value: string) => void; strict?: boolean }) {
  if (f.yesNo !== undefined) {
    return (
      <label className="check">
        <input type="checkbox" checked={value ? value === "true" : f.yesNo} onChange={(e) => onChange(e.target.checked === f.yesNo ? "" : String(e.target.checked))} />
        <span>{f.label}{f.hint && <small> {f.hint}</small>}</span>
      </label>
    );
  }
  const label = f.required ? f.label : `${f.label}, optional`;
  const common = { value, placeholder: f.placeholder, spellCheck: false, autoCapitalize: "off", required: strict && f.required };
  const options = f.options?.map(([value, label]) => ({ value, label }));
  return (
    <label>{label}
      {!options ? (f.area ? <textarea {...common} rows={3} onChange={(e) => onChange(e.target.value)} />
        : <input {...common} type={strict ? f.type : undefined} pattern={strict ? f.pattern : undefined} onChange={(e) => onChange(e.target.value)} />)
        : f.multiple ? <Select multiple block clearable placeholder={f.placeholder} options={options} value={value ? value.split(",") : []} onChange={(v) => onChange(v.join(","))} />
          : <Select block clearable placeholder={f.placeholder} options={options} value={value} onChange={onChange} />}
      {f.hint && <small>{f.hint}</small>}
      {strict && (f.required || f.pattern) && <Wrong>{f.wrong ?? "This is required."}</Wrong>}
    </label>
  );
}

function Headers({ rows, onChange, strict }: { rows: [string, string][]; onChange: (rows: [string, string][]) => void; strict?: boolean }) {
  const set = (n: number, row: [string, string]) => onChange(rows.map((r, i) => (i === n ? row : r)));
  return (
    <fieldset className="pl-headers">
      <legend>Headers</legend>
      <p className="muted pl-hint">Stored as plain text in the pipeline: anyone who can see the project can read them.</p>
      {rows.map(([name, value], n) => (
        <div className="pl-header" key={n}>
          <input aria-label={`Name of header ${n + 1}`} placeholder="Name" value={name} maxLength={64} spellCheck={false} autoCapitalize="off"
            required={strict} pattern={strict ? "[A-Za-z0-9_\\-]+" : undefined} onChange={(e) => set(n, [e.target.value, value])} />
          <input aria-label={`Value of header ${n + 1}`} placeholder="Value" value={value} maxLength={1024} spellCheck={false} onChange={(e) => set(n, [name, e.target.value])} />
          <button type="button" className="pl-icon pl-remove" title="Remove" aria-label={`Remove header ${n + 1}`} onClick={() => onChange(rows.filter((_, i) => i !== n))}><Icon name="trash" /></button>
          {strict && <Wrong>A header needs a name of letters, digits, - and _.</Wrong>}
        </div>
      ))}
      <button type="button" disabled={rows.length >= 16} onClick={() => onChange([...rows, ["", ""]])}><Icon name="plus" />Add header</button>
    </fieldset>
  );
}

/** The inputs of a built-in step: what its type takes, anything else the file gives it (to be taken out), and headers. */
function Inputs({ step, onChange, strict }: { step: StepFields; onChange: (fields: Partial<StepFields>) => void; strict?: boolean }) {
  const type = typeOf(step.uses);
  const known = type?.inputs ?? [];
  const inputs: Input[] = [...known, ...Object.keys(step.with).filter((k) => !known.some((f) => f.key === k)).map((key) => ({ key, label: key }))];
  return (
    <>
      {type && <p className="muted pl-hint">{type.about}{type.note && ` ${type.note}`}</p>}
      {inputs.length > 0 && (
        <div className="pair pl-pair">
          {inputs.map((f) => <InputField key={f.key} f={f} strict={strict} value={step.with[f.key] ?? ""} onChange={(v) => onChange({ with: { ...step.with, [f.key]: v } })} />)}
        </div>
      )}
      {(type?.headers || step.headers.length > 0) && <Headers rows={step.headers} strict={strict} onChange={(headers) => onChange({ headers })} />}
    </>
  );
}

/** `artifacts:`, one path on a line. */
function Keeps({ value, onChange, ...rest }: {
  value: string[]; onChange: (value: string[]) => void; id?: string; disabled?: boolean; "aria-invalid"?: boolean; "aria-describedby"?: string;
}) {
  return (
    <label>Files to keep, one path per line, optional
      <textarea {...rest} rows={Math.min(Math.max(value.length, 2), 8)} value={value.join("\n")} placeholder="Such as dist or *.log" spellCheck={false} autoCapitalize="off"
        onChange={(e) => onChange(e.target.value.split("\n"))} />
    </label>
  );
}

function OnFailure({ value, onChange, disabled }: { value: string; onChange: (value: string) => void; disabled?: boolean }) {
  return (
    <label>If this step fails
      <Select block disabled={disabled} value={value || "stop"} options={ON_FAILURE} onChange={(v) => onChange(v === "stop" ? "" : v)} />
    </label>
  );
}

const TRIGGERS = [
  { value: "push", label: "Push to a branch" }, { value: "tag", label: "Tag" },
  { value: "pull_request", label: "Pull request" }, { value: "manual", label: "Started by hand" },
];
const PATTERNS = [
  ["branch", "Branches", "main, release/*"],
  ["tag", "Tags", "v*"],
  ["paths", "Changed paths", "src/**, *.toml"],
] as const;

/** When the step runs: fixed filters, all of which must hold. Folded away for a step that always runs. */
function Conditions({ id, when, disabled, wrong, described, onChange }: {
  id: string; when: StepFields["when"]; disabled: boolean; wrong: boolean; described: { "aria-invalid"?: boolean; "aria-describedby"?: string };
  onChange: (when: StepFields["when"]) => void;
}) {
  const [shown, setShown] = useState(() => !!whenText(when));
  return (
    <details className="pl-when" open={shown || wrong} onToggle={(e) => setShown(e.currentTarget.open)}>
      <summary><Icon name="chevron_right" />Run conditions<span>{whenText(when) ? `Only ${whenText(when)}` : "Runs every time"}</span></summary>
      <p className="muted pl-hint">All that is filled in must hold; a branch or a tag is enough for those two. Separate several with commas. <code>*</code> stands for any text.</p>
      <div className="pl-fields">
        {PATTERNS.map(([key, label, example], n) => (
          <label key={key}>{label}, optional<input id={n ? undefined : id} value={when[key] ?? ""} placeholder={`Such as ${example}`} disabled={disabled} maxLength={1024}
            spellCheck={false} autoCapitalize="off" {...described} onChange={(e) => onChange({ ...when, [key]: e.target.value })} /></label>
        ))}
        <label>Triggers, optional
          <Select multiple block clearable placeholder="Any" disabled={disabled} options={TRIGGERS} value={whenList(when.trigger)}
            onChange={(v) => onChange({ ...when, trigger: v.join(", ") })} />
        </label>
      </div>
    </details>
  );
}

/** A script step and a browser test are the ones that can be given secrets. */
const takesSecrets = (uses: string) => !uses || uses === "browser-test";

/** The secrets a step is given, typed as names. `known`: those the project has, where that can be told. */
export function StepSecrets({ id, value, onChange, known, disabled, described, invalid }: {
  id?: string; value: string[]; onChange: (value: string[]) => void; known?: string[]; disabled?: boolean; described?: string; invalid?: boolean;
}) {
  const [text, setText] = useState(value.join(", "));
  // What is typed stays as typed while it means these names; another change of the file replaces it.
  const shown = namesOf(text).join() === value.join() ? text : value.join(", ");
  const unset = known ? value.filter((name) => !known.includes(name)) : [];
  return (
    <>
      <label>Secrets, optional
        <input id={id} value={shown} placeholder="NPM_TOKEN, DEPLOY_KEY" disabled={disabled} spellCheck={false} autoCapitalize="off" autoComplete="off"
          aria-invalid={invalid} aria-describedby={described} onChange={(e) => { setText(e.target.value); onChange(namesOf(e.target.value)); }} />
        <small>Names of the project's secrets. The step gets each as a variable of the same name.</small>
      </label>
      {unset.length > 0 && (
        <p className="pl-note warning" role="status"><Icon name="alert_triangle" /><span>Not set in this project: {unset.join(", ")}. The step fails until {unset.length === 1 ? "it is" : "they are"}.</span></p>
      )}
    </>
  );
}

/** The first sentence of a type's description: the rest is said by its form. */
const oneLine = (about: string) => `${about.split(". ")[0]!.replace(/\.$/, "")}.`;

/** The arrows go from type to type, as Tab does. */
function arrows(e: KeyboardEvent<HTMLDivElement>) {
  const all = [...e.currentTarget.querySelectorAll<HTMLButtonElement>(".pl-type")];
  const at = all.indexOf(e.target as HTMLButtonElement);
  const to = ({ ArrowDown: at + 1, ArrowRight: at + 1, ArrowUp: at - 1, ArrowLeft: at - 1, Home: 0, End: all.length - 1 } as Record<string, number>)[e.key];
  if (at < 0 || to === undefined || e.altKey || e.ctrlKey || e.metaKey) return;
  e.preventDefault();
  all[(to + all.length) % all.length]!.focus();
}

/** The dialog keeps the scroll of the list of types when the form takes its place: the form starts at its top. */
const fromTop = (form: HTMLFormElement | null) => { form?.parentElement?.scrollTo(0, 0); };

/** A new step: first its type, under its stage, then its name and what it needs. */
function AddStep({ open, number, image, known, onClose, onAdd }: {
  open: boolean; number: number; image: string; known?: string[]; onClose: () => void; onAdd: (fields: StepFields) => void;
}) {
  const [draft, setDraft] = useState<StepFields>();
  const [dirty, setDirty] = useState(false);
  const [wrong, setWrong] = useState("");
  // The type that was chosen: "Back" returns the focus to it.
  const [last, setLast] = useState("");
  const type = draft && typeOf(draft.uses);
  const back = () => { setDraft(undefined); setDirty(false); setWrong(""); };
  const close = () => { back(); setLast(""); onClose(); };
  const set = (fields: Partial<StepFields>) => { setDraft((d) => d && { ...d, ...fields }); setDirty(true); setWrong(""); };
  const pick = (t?: StepType) => {
    setLast(t?.uses ?? "");
    setDraft(t ? { ...BLANK, name: t.name, stage: t.stage, uses: t.uses }
      : { ...BLANK, name: `step ${number}`, image, run: 'echo "replace with your commands"\n' });
  };
  const choice = (t?: StepType) => {
    const uses = t?.uses ?? "";
    return (
      <button type="button" key={uses} className="pl-type" autoFocus={uses === last} data-autofocus={uses === last ? "" : undefined} onClick={() => pick(t)}>
        <StepMark name="" uses={uses} />
        <span><strong>{t?.name ?? "Script"}</strong><small>{t ? oneLine(t.about) : "Your own commands, in the image you choose."}</small></span>
      </button>
    );
  };
  // Outside the page's own <form>: a form cannot hold another.
  return createPortal(
    <Dialog open={open} onClose={close} size="lg" title={draft ? `New step: ${type?.name ?? "Script"}` : "Add step"} dirty={dirty} error={wrong}
      footer={<>
        {draft && <button type="button" className="pl-back" onClick={back}><Icon name="chevron_left" />Back</button>}
        <button type="button" onClick={close}>Cancel</button>
        {draft && <button type="submit" form="pl-add" className="primary">Add step</button>}
      </>}>
      {!draft ? (
        <div className="stack" onKeyDown={arrows}>
          {choice()}
          {STAGES.map((stage) => (
            <section className="pl-types" key={stage} aria-label={stage}>
              <h3>{stage}</h3>
              {TYPES.filter((t) => t.stage === stage).map(choice)}
            </section>
          ))}
        </div>
      ) : (
        <form ref={fromTop} id="pl-add" className="stack pl-new" onInvalidCapture={noBubble} onSubmit={(e) => {
          e.preventDefault();
          e.stopPropagation(); // React's events go by its own tree: the page's form is not to hear of it.
          if (new Set(draft.headers.map(([name]) => name)).size < draft.headers.length) return setWrong("Two headers have the same name.");
          onAdd(draft);
          close();
        }} onKeyDown={(e) => { if (e.key === "Escape" && e.target instanceof HTMLTextAreaElement) e.preventDefault(); }}>
          <div className="pair pl-pair">
            <label>Name<input autoFocus value={draft.name} required maxLength={64} onChange={(e) => set({ name: e.target.value })} /><Wrong>Enter a name.</Wrong></label>
            <label>Stage, optional<input value={draft.stage} maxLength={32} onChange={(e) => set({ stage: e.target.value })} /></label>
          </div>
          {draft.uses ? <Inputs step={draft} strict onChange={set} /> : (
            <>
              <label>Image<input value={draft.image} required maxLength={256} placeholder="Such as alpine:3" spellCheck={false} autoCapitalize="off"
                onChange={(e) => set({ image: e.target.value })} /><Wrong>Enter the image the step runs in.</Wrong></label>
              <CodeEditor name="Commands" lang="shell" label="Commands" value={draft.run.replace(/\n$/, "")} onChange={(v) => set({ run: `${v}\n` })} />
            </>
          )}
          <div className="pl-settings">
            <Timeout id="pl-add-timeout" value={draft.timeout} disabled={false} onChange={(timeout) => set({ timeout })} />
            <OnFailure value={draft.on_failure} onChange={(on_failure) => set({ on_failure })} />
          </div>
          <Keeps value={draft.artifacts} onChange={(artifacts) => set({ artifacts })} />
          {takesSecrets(draft.uses) && <StepSecrets value={draft.secrets} known={known} onChange={(secrets) => set({ secrets })} />}
        </form>
      )}
    </Dialog>,
    document.body,
  );
}

function StepForm({ i, block, count, issues, checked, open, onToggle, source, known, onChange, onMove, onRemove, onSplit }: {
  i: number; block: Block; count: number; issues: Issue[]; checked: boolean; open: boolean; onToggle: () => void; source: string; known?: string[];
  onChange: (fields: Partial<Block>) => void; onMove: (by: 1 | -1) => void; onRemove: () => void; onSplit: (at: number) => void;
}) {
  const commands = useRef<HTMLTextAreaElement>(null);
  // A box that was never entered has its cursor at the end, which nobody chose: split then only explains itself.
  const entered = useRef(false);
  const locked = !!block.locked;
  const builtin = !!block.uses;
  // A step that may not have them, and has them in the file, shows them to be taken out.
  const secrets = takesSecrets(block.uses) || block.secrets.length > 0;
  const of = (field: Field | null) => issues.filter((x) => x.field === field);
  // What has no field of its own here is said at the top.
  const placed: (Field | null)[] = ["name", "stage", "timeout", "on_failure", "when", "artifacts", ...(builtin ? [] : ["image", "run"] as const), ...(secrets ? ["secrets"] as const : [])];
  const props = (field: Field) => ({
    "aria-invalid": of(field).some((x) => x.kind === "error") || undefined,
    "aria-describedby": of(field).map((_, n) => `pl-s${i}-${field}-${n}`).join(" ") || undefined,
  });
  const notes = (field: Field) => of(field).map((issue, n) => <Note key={n} id={`pl-s${i}-${field}-${n}`} issue={issue} />);
  const run = props("run");
  return (
    <Step i={i} name={block.name} image={block.image} uses={block.uses} onFailure={block.on_failure} timeout={block.timeout} when={whenText(block.when)} keeps={block.artifacts.some((a) => a.trim())}
      issues={issues} checked={checked} open={open} onToggle={onToggle}
      actions={<>
        <button type="button" className="pl-icon" title="Move up" aria-label={`Move step ${i + 1} up`} disabled={i === 0} onClick={() => onMove(-1)}><Icon name="arrow_up" /></button>
        <button type="button" className="pl-icon" title="Move down" aria-label={`Move step ${i + 1} down`} disabled={i === count - 1} onClick={() => onMove(1)}><Icon name="arrow_down" /></button>
        {!builtin && <button type="button" className="pl-icon" title="Split at the cursor" aria-label={`Split step ${i + 1} at the cursor`} disabled={locked || !open || count >= 32}
          onClick={() => onSplit(entered.current && commands.current ? block.run.slice(0, commands.current.selectionStart).split("\n").length - 1 : 0)}><Icon name="scissors" /></button>}
        <button type="button" className="pl-icon pl-remove" title="Remove" aria-label={`Remove step ${i + 1}`} disabled={count === 1} onClick={onRemove}><Icon name="trash" /></button>
      </>}>
      {locked && <p className="pl-note warning"><Icon name="lock" /><span>This step has <code>{block.locked}</code>, which the form cannot keep. Change it in the YAML view.</span></p>}
      {issues.filter((x) => !placed.includes(x.field)).map((issue, n) => <Note key={n} issue={issue} />)}
      <div className="pl-fields">
        <div>
          <label>Name<input id={`pl-s${i}-name`} value={block.name} disabled={locked} maxLength={64} {...props("name")} onChange={(e) => onChange({ name: e.target.value })} /></label>
          {notes("name")}
        </div>
        {!builtin && <div>
          <label>Image<input id={`pl-s${i}-image`} value={block.image === PLACEHOLDER ? "" : block.image} placeholder="Choose an image, such as alpine:3" disabled={locked}
            maxLength={256} spellCheck={false} autoCapitalize="off" {...props("image")} onChange={(e) => onChange({ image: e.target.value })} /></label>
          {notes("image")}
        </div>}
      </div>
      <div className="pl-settings">
        <div>
          <label>Stage, optional<input id={`pl-s${i}-stage`} value={block.stage} disabled={locked} maxLength={32} {...props("stage")} onChange={(e) => onChange({ stage: e.target.value })} /></label>
          {notes("stage")}
        </div>
        <div>
          <Timeout id={`pl-s${i}-timeout`} value={block.timeout} disabled={locked} onChange={(timeout) => onChange({ timeout })}
            invalid={props("timeout")["aria-invalid"]} described={props("timeout")["aria-describedby"]} />
          {notes("timeout")}
        </div>
        <div>
          <OnFailure value={block.on_failure} disabled={locked} onChange={(on_failure) => onChange({ on_failure })} />
          {notes("on_failure")}
        </div>
      </div>
      <Conditions id={`pl-s${i}-when`} when={block.when} disabled={locked} wrong={of("when").length > 0} described={props("when")}
        onChange={(when) => onChange({ when })} />
      {notes("when")}
      {secrets && (
        <div className="pl-fields">
          <div>
            <StepSecrets id={`pl-s${i}-secrets`} value={block.secrets} known={known} disabled={locked} onChange={(secrets) => onChange({ secrets })}
              invalid={props("secrets")["aria-invalid"]} described={props("secrets")["aria-describedby"]} />
            {notes("secrets")}
          </div>
        </div>
      )}
      {(builtin || Object.keys(block.with).length > 0 || block.headers.length > 0) && (
        <fieldset className="pl-commands pl-inputs" disabled={locked}>
          <legend className="sr">Inputs of step {i + 1}</legend>
          <Inputs step={block} onChange={onChange} />
        </fieldset>
      )}
      {!builtin && (
        <>
          <fieldset className="pl-commands" disabled={locked} onFocus={() => { entered.current = true; }}>
            <legend className="sr">Commands of step {i + 1}</legend>
            {/* The newline that ends the block is not drawn as an empty line; each change puts it back. */}
            <CodeEditor id={`pl-s${i}-run`} name="Commands" what={`commands of step ${i + 1}`} lang="shell" label={`Commands of step ${i + 1}`} value={block.run.replace(/\n$/, "")} box={commands}
              onChange={(value) => onChange({ run: `${value}\n` })} marks={commandMarks(source, { line: block.start + 1, end_line: block.end }, issues)}
              invalid={run["aria-invalid"]} describedBy={run["aria-describedby"]} />
          </fieldset>
          {notes("run")}
        </>
      )}
      <div className="pl-keep">
        <Keeps id={`pl-s${i}-artifacts`} value={block.artifacts} disabled={locked} {...props("artifacts")} onChange={(artifacts) => onChange({ artifacts })} />
        {notes("artifacts")}
      </div>
    </Step>
  );
}

/** A place to go: step `step` and its field, asked again by a new `n`. */
export interface Target { step: number; field: Field | null; n: number }

/** The steps as forms. Each change rewrites only the lines of its step (steps.ts). `structure`: steps moved, came or went. */
export function StepsEditor({ form, issues, checked, target, known, onChange }: {
  form: Form; issues: Issue[]; checked: boolean; target?: Target; known?: string[]; onChange: (form: Form, structure: boolean) => void;
}) {
  const [folded, fold] = useFolded();
  const [asking, setAsking] = useState<{ kind: "remove"; step: number } | { kind: "split"; step: number; at: number }>();
  const [adding, setAdding] = useState(false);
  const n = form.blocks.length;
  const headings = stageHeadings(form.blocks.map((b) => b.stage));
  const image = [...form.blocks].reverse().find((b) => !b.uses)?.image ?? "";
  useEffect(() => {
    const block = target && form.blocks[target.step];
    if (!block) return;
    fold(block.key, false);
    reveal(target.step, target.field);
  }, [target?.n]);
  const asked = asking && form.blocks[asking.step];
  const allFolded = form.blocks.every((b) => folded.has(b.key));
  const lost = asking?.kind === "remove" && asked ? asked.start - leadOf(form, asking.step) + innerComments(form, asking.step).length : 0;
  const splittable = asking?.kind === "split" && asked && asking.at > 0 && asked.run.split("\n").slice(asking.at).join("").trim() !== "";
  return (
    <>
      {n > 1 && (
        <div className="pl-tools">
          <button type="button" className="ghost" onClick={() => form.blocks.forEach((b) => fold(b.key, !allFolded))}>
            <Icon name={allFolded ? "chevron_down" : "chevron_up"} />{allFolded ? "Expand all" : "Collapse all"}
          </button>
        </div>
      )}
      <ol className="pl-steps">
        {form.blocks.map((block, i) => (
          <Fragment key={block.key}>
            {headings[i] && <StageHeading name={headings[i]} />}
            <StepForm i={i} block={block} count={n} source={form.source} known={known} checked={checked} issues={issues.filter((x) => x.step === i)}
              open={!folded.has(block.key)} onToggle={() => fold(block.key, !folded.has(block.key))}
              onChange={(fields) => onChange(setStep(form, i, fields), false)}
              onMove={(by) => { onChange(moveStep(form, i, by), true); reveal(i + by); }}
              onRemove={() => setAsking({ kind: "remove", step: i })} onSplit={(at) => setAsking({ kind: "split", step: i, at })} />
          </Fragment>
        ))}
      </ol>
      <button type="button" className="pl-add" disabled={n >= 32} onClick={() => setAdding(true)}><Icon name="plus" />Add step</button>
      <AddStep open={adding} number={n + 1} known={known} image={image === PLACEHOLDER ? "" : image} onClose={() => setAdding(false)}
        onAdd={(fields) => { onChange(addStep(form, fields), true); reveal(n, "name"); }} />
      <ConfirmDialog open={asking?.kind === "remove"} onClose={() => setAsking(undefined)} title={`Remove the step ${asked?.name || "without a name"}?`} tone="danger" confirm="Remove"
        onConfirm={() => { if (asking) { onChange(removeStep(form, asking.step), true); reveal(Math.min(asking.step, n - 2)); } setAsking(undefined); }}>
        <p>{asked?.uses ? "It leaves" : "Its commands leave"} the pipeline{lost ? `, and ${lost === 1 ? "1 comment line" : `${lost} comment lines`} of it` : ""}. Nothing is stored until you save.</p>
      </ConfirmDialog>
      <ConfirmDialog open={asking?.kind === "split"} onClose={() => setAsking(undefined)} title="Split this step?" confirm={splittable ? "Split" : "OK"}
        onConfirm={() => { if (asking?.kind === "split" && splittable) onChange(splitStep(form, asking.step, asking.at), true); setAsking(undefined); }}>
        {splittable && asking?.kind === "split"
          ? <p>Line {asking.at + 1} and what follows becomes a new step. Steps do not share a shell: a <code>cd</code> or a variable set above that line is gone below it.</p>
          : <p>Put the cursor in the commands, on the line where the second step should start, then press split again.</p>}
      </ConfirmDialog>
    </>
  );
}
