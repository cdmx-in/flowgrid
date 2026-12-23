// Step 3 of the wizard: the index names, and the buttons that make the template, the retention
// policy and the first index. Each reads the cluster first and says whether it is done.
import { type ReactNode, useEffect, useState } from "react";
import { api } from "./api";
import {
  type Applied, checkPrefix, onceBody, type Inspection, indexName, type Made, PRESET_DAYS, retentionPreset, retentionRange,
  ROTATIONS, rotationAdvice, SHARD_ADVICE,
} from "./shipping";
import { type Choice, ShipConfirm, ShipSelect } from "./shipping-select";
import { Changes, Code, FailureBox, Mark, PieceMark, Spin, Why } from "./shipping-ui";
import type { Ctx } from "./shipping-wizard";
import { Alert, useAction } from "./ui";

type Piece = "template" | "retention" | "index";

const onceKinds: Choice<"basic" | "api_key">[] = [
  { value: "basic", label: "User name and password" },
  { value: "api_key", label: "API key" },
];

/** The fields for credentials that are used for one step and then forgotten. */
export function OnceCredentials({ c, children }: { c: Ctx; children: ReactNode }) {
  const { once, setOnce } = c;
  return (
    <details className="why" open={once.use}>
      <summary>Use different credentials for this step</summary>
      <div className="why-body">
        <p>{children}</p>
        <label className="check"><input type="checkbox" checked={once.use} onChange={(e) => setOnce({ ...once, use: e.target.checked })} />Use these credentials for the buttons of this step</label>
        <ShipSelect label="Kind" value={once.kind} onChange={(kind) => setOnce({ ...once, kind })} options={onceKinds} />
        {once.kind === "basic" ? (
          <div className="pair">
            <label>User name<input value={once.username} onChange={(e) => { setOnce({ ...once, username: e.target.value }); c.setSetupUser(e.target.value); }} autoComplete="off" /></label>
            <label>Password<input type="password" value={once.password} onChange={(e) => setOnce({ ...once, password: e.target.value })} autoComplete="new-password" /></label>
          </div>
        ) : (
          <label>API key<input type="password" value={once.key} onChange={(e) => setOnce({ ...once, key: e.target.value })} autoComplete="new-password" /></label>
        )}
      </div>
    </details>
  );
}
const retentionChoices: Choice<string>[] = [
  ...PRESET_DAYS.map((d) => ({ value: String(d), label: `${d} days` })),
  { value: "custom", label: "Another number of days", description: "Type it below." },
];

export function Prepare({ c }: { c: Ctx }) {
  const { form: f, set } = c;
  const action = useAction();
  const [look, setLook] = useState<Inspection>();
  const [notes, setNotes] = useState<Partial<Record<Piece, ReactNode>>>({});
  const [preview, setPreview] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const prefixProblem = checkPrefix(f.index_prefix);
  const now = new Date();
  const range = retentionRange(f.retention_days, f.rotation);
  const preset = retentionPreset(f.retention_days);

  /** The one-time credentials of this step, when the admin chose to give some. */
  const credentials = () => onceBody(c.once);
  const note = (piece: Piece, text: ReactNode) => setNotes((n) => ({ ...n, [piece]: text }));
  const inspect = () => action.run(async () => {
    if (prefixProblem) return;
    if (c.dirty && !(await c.save())) return;
    setLook(await api<Inspection>("/shipping/inspect", credentials()));
  });
  // On entering: what exists already, so that reopening shows where things stand.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { inspect(); }, []);

  const apply = (piece: Piece, path: string, body: object, done: (r: Applied & Made) => ReactNode) => action.run(async () => {
    if (c.dirty && !(await c.save())) return;
    const r = await api<Applied & Made>(path, { ...credentials(), ...body });
    note(piece, r.failure ? <FailureBox failure={r.failure} /> : <p role="status">{done(r)}</p>);
    setLook(await api<Inspection>("/shipping/inspect", credentials()));
  });

  const t = look?.template;
  const r = look?.retention;
  const updateTemplate = t?.state === "outdated" || t?.state === "foreign";
  const updatePolicy = r?.state === "outdated" || r?.state === "foreign";
  const busy = action.busy;
  const created = (x: Applied) => `${x.outcome === "created" ? "Created" : x.outcome === "updated" ? "Updated to" : "Version"} version ${x.plan?.version ?? ""}`.replace("Version version", "Version");

  return (
    <>
      <p>Choose how the indices are named, then let Flowgrid make what the cluster needs. Each button first reads the cluster, so pressing it again changes nothing.</p>

      <h4>Index names</h4>
      <label>Prefix
        <input value={f.index_prefix} onChange={(e) => set({ index_prefix: e.target.value })} maxLength={100} aria-invalid={!!prefixProblem} aria-describedby="prefix-help" autoComplete="off" spellCheck={false} />
        <small id="prefix-help" className={prefixProblem ? "bad-text" : undefined}>{prefixProblem ?? "Lowercase letters, digits, - _ and . Every index is named prefix-time."}</small>
      </label>
      <fieldset className="rotation">
        <legend>How often a new index starts</legend>
        {ROTATIONS.map((rot) => (
          <label key={rot} className="choice">
            <input type="radio" name="rotation" checked={f.rotation === rot} onChange={() => set({ rotation: rot })} />
            <span>
              <strong>{rotationAdvice[rot].label}</strong> <code>{indexName(f.index_prefix || "prefix", rot, now)}</code>
              <small>{rotationAdvice[rot].text}</small>
            </span>
          </label>
        ))}
      </fieldset>
      <p className="muted">
        Changing this later only affects documents shipped from then on: the ones already shipped stay in their old indices. A document goes to the index of its own time,
        in UTC. A step log line has no time of its own, so it goes to the index of the time its run was created. {SHARD_ADVICE}
      </p>
      <details className="why">
        <summary>Index settings and retention</summary>
        <div className="why-body">
          <div className="pair">
            <label>Primary shards<input type="number" min={1} max={20} value={f.index_shards} onChange={(e) => set({ index_shards: Number(e.target.value) })} /><small>1 to 20. Default 1.</small></label>
            <label>Replicas<input type="number" min={0} max={5} value={f.index_replicas} onChange={(e) => set({ index_replicas: Number(e.target.value) })} /><small>0 to 5. Default 1. Use 0 on a single node.</small></label>
            <label>Refresh every (seconds)<input type="number" min={1} max={60} value={f.refresh_seconds} onChange={(e) => set({ refresh_seconds: Number(e.target.value) })} /><small>1 to 60. How soon a new document can be searched. Default 5.</small></label>
            <ShipSelect label="Keep documents at least" value={preset} onChange={(p) => set({ retention_days: p === "custom" ? f.retention_days : Number(p) })}
              options={retentionChoices} hint="For the optional retention policy. Default 30 days." />
            {preset === "custom" && (
              <label>Days<input type="number" min={1} max={3650} value={f.retention_days} onChange={(e) => set({ retention_days: Number(e.target.value) })} /><small>1 to 3650.</small></label>
            )}
          </div>
        </div>
      </details>

      <h4>What the cluster needs</h4>
      <OnceCredentials c={c}>
        Making an index template, a retention policy or an index needs more rights than writing logs does. If the account from step 2 only writes logs, give an account
        with more rights here. It is sent with these requests, used, and forgotten: not saved in the database, not written to the audit log, not kept in this browser.
      </OnceCredentials>

      <div className="ship-actions">
        <button type="button" disabled={busy || !!prefixProblem} onClick={inspect}>{look ? "Read the cluster again" : "Read the cluster"}</button>
      </div>
      <div aria-live="polite">
        <Alert>{action.error}</Alert>
        {busy && <Spin>Working…</Spin>}
        {look && !look.reachable && look.failure && <FailureBox failure={look.failure} title="The cluster could not be read" />}
      </div>

      {look && look.strangers.length > 0 && (
        <div className="notice warn" role="status">
          <strong>Indices that Flowgrid did not name already match the pattern <code>{f.index_prefix}-2*</code>:</strong>{" "}
          {look.strangers.map((n, i) => <span key={n}>{i > 0 && ", "}<code>{n}</code></span>)}.
          The template would be given to any index made later with a name like these, and the retention policy would delete it when it ages.
          If they are not Flowgrid's, choose another prefix.
        </div>
      )}
      {look && look.reachable && !look.strangers_known && (
        <p className="muted">The cluster would not list the indices that match the pattern, so whether something else is named like them is not known.</p>
      )}
      <ul className="pieces">
        <li className="piece">
          <div className="piece-head"><h5>Index template</h5>{t && <PieceMark state={t.state} />}</div>
          <p>Gives every index named <code>{f.index_prefix}-</code> and a year, such as <code>{f.index_prefix}-2026.12</code>, its field types and settings. It never changes an index that already exists.</p>
          {t?.state === "foreign" && <p className="notice warn">A template with this name exists and Flowgrid did not make it. Updating replaces it.</p>}
          {t?.failure && <FailureBox failure={t.failure} soft title="Could not be read with these credentials" />}
          <div className="ship-actions">
            <button type="button" onClick={() => setPreview(!preview)} aria-expanded={preview}>{preview ? "Hide the template" : "Preview index template"}</button>
            <button type="button" className="primary" disabled={busy || !!prefixProblem || !t || t.state === "up_to_date"}
              onClick={() => apply("template", "/shipping/template", { update: updateTemplate }, (x) => x.outcome === "unchanged" ? "Already up to date: nothing was sent." : `${created(x)}.`)}>
              {updateTemplate ? "Update index template" : t?.state === "up_to_date" ? "Template is up to date" : "Create index template"}
            </button>
          </div>
          {notes.template}
          {preview && t && (
            <>
              <Changes plan={t.plan} />
              <Code label={`PUT ${t.plan.path} (${t.plan.action === "create" ? "new" : "version " + t.plan.version})`} text={t.plan.body} />
            </>
          )}
        </li>

        <li className="piece">
          <div className="piece-head"><h5>Retention policy <span className="muted">optional</span></h5>{r && <PieceMark state={r.state} />}</div>
          <p>Deletes data in OpenSearch after it gets old. {range.text} OpenSearch counts from the day an index was created, and an index takes writes for a whole {f.rotation === "daily" ? "day" : f.rotation === "monthly" ? "month" : "year"}: that is why it is a range, and not a single number of days.</p>
          {r?.state === "outdated" && <p className="notice warn">The policy on the cluster differs from these settings (the rotation or the days changed). Updating makes it follow them.</p>}
          {r?.failure && <FailureBox failure={r.failure} soft title="Could not be read with these credentials" />}
          <div className="ship-actions">
            <button type="button" disabled={busy || !!prefixProblem || !r || r.state === "up_to_date"} onClick={() => setConfirming(true)}>
              {updatePolicy ? "Update retention policy" : r?.state === "up_to_date" ? "Policy is up to date" : "Create retention policy"}
            </button>
          </div>
          {confirming && r && (
            <ShipConfirm title="This policy deletes data" confirm={updatePolicy ? "Update the policy" : "Create the policy"} busy={busy}
              check="I understand that this deletes data in OpenSearch" onCancel={() => setConfirming(false)}
              onConfirm={() => apply("retention", "/shipping/retention", { confirm: true, update: updatePolicy }, (x) => x.outcome === "unchanged" ? "Already up to date: nothing was sent." : `${x.outcome === "created" ? "Created" : "Updated"}. ${range.text}`).then(() => setConfirming(false))}>
              <p>Indices named <code>{f.index_prefix}-2*</code> will be deleted from OpenSearch {range.max} days after they were created, whether or not anything reads them. {range.text} It attaches to indices made from now on.</p>
              <Code label={`PUT ${r.plan.path}`} text={r.plan.body} />
            </ShipConfirm>
          )}
          {notes.retention}
        </li>

        <li className="piece">
          <div className="piece-head"><h5>First index</h5>
            {look && <Mark tone={look.index.exists ? "ok" : look.index.exists === false ? "todo" : "off"}>{look.index.exists ? "Exists" : look.index.exists === false ? "Not created" : "Could not be read"}</Mark>}
          </div>
          <p>Makes <code>{look?.index.name ?? indexName(f.index_prefix, f.rotation, now)}</code> now, so that it has the template's settings and the retention policy before the first document arrives. Flowgrid makes the later ones itself.</p>
          <div className="ship-actions">
            <button type="button" disabled={busy || !!prefixProblem || !look || look.index.exists === true}
              onClick={() => apply("index", "/shipping/index", {}, (x) => x.outcome === "exists" ? "It exists already." : `Created ${x.index}.`)}>
              Create first index
            </button>
          </div>
          {notes.index}
        </li>
      </ul>
      <Why>
        Without a template, OpenSearch would guess the type of every field from the first document, and guess wrong for some (an id as text, a line as a keyword).
        Without the retention policy nothing ever deletes the logs: that is fine if you manage that elsewhere. The template says <code>dynamic: false</code>: a field it does not know is kept in the document
        and not indexed, so that a newer Flowgrid that adds a field is never refused by an older template.
      </Why>
    </>
  );
}
