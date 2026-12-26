// Settings > Log shipping > Set up: a guided way through connecting, preparing OpenSearch, choosing
// what to ship, checking it, and turning it on. It can be left and resumed. It remembers what
// was entered, except any password or key.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, type Me } from "./api";
import {
  type AuthKind, checkInstance, checkUrl, clampStep, curlCommands, devTools, firstUndone, forgetRemembered,
  emptyOnce, type Form, formChanges, loadRemembered, onceBody, type Once, type Remembered, rememberedFrom, type Removed,
  type Report, type Sent, saveRemembered, STEPS, toForm, troubleshooting, type View,
} from "./shipping";
import { OnceCredentials, Prepare } from "./shipping-prepare";
import { type Choice, ShipSelect } from "./shipping-select";
import { Checks, Code, FailureBox, Mark, Spin, Why } from "./shipping-ui";
import { PAGE } from "./shipping-status";
import { Alert, guardLeaving, Link, Loading, Title, useAction, useData } from "./ui";

export interface Ctx {
  view: View;
  form: Form;
  set: (patch: Partial<Form>) => void;
  dirty: boolean;
  /** Saves what differs. Resolves to the new view, or nothing if the server refused it. */
  save: () => Promise<View | undefined>;
  refresh: () => Promise<View>;
  go: (step: number) => void;
  setupUser: string;
  setSetupUser: (name: string) => void;
  /** Credentials for the buttons of a step: in memory, never stored or remembered. */
  once: Once;
  setOnce: (once: Once) => void;
}

const storage = (): Storage | undefined => { try { return localStorage; } catch { return undefined; } };

export function ShippingWizard({ me }: { me: Me }) {
  const { data, error } = useData<View>("/shipping");
  if (!data) return <Loading error={error} />;
  return <Wizard me={me} first={data} />;
}

const authChoices: Choice<AuthKind>[] = [
  { value: "basic", label: "User name and password", description: "The usual way on OpenSearch 2.x." },
  { value: "api_key", label: "API key", description: "Sent as an Authorization: ApiKey header." },
  { value: "none", label: "No sign-in", description: "For a cluster that needs none, such as one on this machine." },
];

function Wizard({ me, first }: { me: Me; first: View }) {
  const [view, setView] = useState(first);
  const [remembered] = useState<Remembered>(() => loadRemembered(storage()));
  const [form, setForm] = useState<Form>(() => toForm(first.settings, remembered));
  const fromUrl = new URLSearchParams(location.search).get("step");
  const [step, setStep] = useState(() => clampStep(fromUrl ?? remembered.step));
  const [reached, setReached] = useState(() => Math.max(remembered.reached, step));
  const [setupUser, setSetupUser] = useState(remembered.setup_user);
  const [once, setOnce] = useState<Once>(() => emptyOnce(remembered.setup_user));
  const heading = useRef<HTMLHeadingElement>(null);
  const saving = useAction();
  const dirty = Object.keys(formChanges(form, view.settings)).length > 0;

  useEffect(() => guardLeaving(dirty), [dirty]);
  useEffect(() => { saveRemembered(storage(), rememberedFrom(form, step, reached, setupUser)); }, [form, step, reached, setupUser]);
  useEffect(() => { history.replaceState(null, "", `${location.pathname}?step=${step}`); }, [step]);
  useEffect(() => heading.current?.focus({ preventScroll: true }), [step]);

  const set = useCallback((patch: Partial<Form>) => setForm((f) => ({ ...f, ...patch })), []);
  const refresh = useCallback(async () => { const v = await api<View>("/shipping"); setView(v); return v; }, []);
  const save = async () => {
    const changes = formChanges(form, view.settings);
    if (!Object.keys(changes).length) return view;
    let saved: View | undefined;
    await saving.run(async () => {
      saved = await api<View>("/shipping/settings", changes);
      setView(saved);
      // The typed secret has been sent: keep nothing of it.
      setForm((f) => ({ ...f, secret: "" }));
    });
    return saved;
  };
  const go = (n: number) => { const to = clampStep(n); setStep(to); setReached((r) => Math.max(r, to)); };
  const ctx: Ctx = { view, form, set, dirty, save, refresh, go, setupUser, setSetupUser, once, setOnce };

  const where = STEPS[step]!;
  const resume = firstUndone({
    connected: !!view.status.cluster, template: false, chosen: form.ship_step_logs || form.ship_audit_events || form.ship_run_events,
    verified: view.settings.enabled,
  });
  return (
    <>
      <Title aside={<Link to={PAGE} className="button-link">Back to log shipping</Link>}>Set up log shipping</Title>
      <ol className="stepper" aria-label="Steps">
        {STEPS.map((s, i) => (
          <li key={s.id}>
            <button type="button" aria-label={`Step ${i + 1}: ${s.name}`} aria-current={i === step ? "step" : undefined} disabled={i > reached} onClick={() => go(i)}>
              <b>{i + 1}</b><span className="step-name">{s.name}</span>
            </button>
          </li>
        ))}
      </ol>
      <section className="panel wiz" aria-labelledby="step-title">
        <h3 id="step-title" ref={heading} tabIndex={-1}>{step + 1}. {where.name}</h3>
        <Alert>{saving.error}</Alert>
        {step === 0 && <What c={ctx} resume={resume} />}
        {step === 1 && <Connect c={ctx} busy={saving.busy} />}
        {step === 2 && <Prepare c={ctx} />}
        {step === 3 && <Permissions c={ctx} />}
        {step === 4 && <Choose c={ctx} busy={saving.busy} />}
        {step === 5 && <Verify c={ctx} />}
        {step === 6 && <Done c={ctx} />}
        <div className="actions wiz-nav">
          {step > 0 && <button type="button" onClick={() => go(step - 1)}>Back</button>}
          {/* Past Connect every step reads the cluster: with no saved address each one could only fail. */}
          {step < STEPS.length - 1 && step !== 5 && <button type="button" className="primary" disabled={step === 1 && !view.settings.url} onClick={() => go(step + 1)}>Continue</button>}
        </div>
      </section>
    </>
  );
}

// ---------------------------------------------------------------------------------------
// 1

function What({ c, resume }: { c: Ctx; resume: number }) {
  return (
    <>
      <p>Flowgrid can send its logs to OpenSearch, so that you can search them with everything else. You choose what goes, and none of it goes until the last step.</p>
      <ul className="kinds-help">
        <li><strong>Step logs.</strong> Every line of every step of every run, as the runners send it.</li>
        <li><strong>Audit events.</strong> Who changed what in Flowgrid: users, access, projects, runners.</li>
        <li><strong>Run events.</strong> A document when a run is created, starts and ends, with project, branch, commit, duration, runner and result.</li>
      </ul>
      <div className="notice warn">
        <strong>Build logs can contain secrets.</strong> A build that prints a token, a password or a customer record puts it in the log, and shipping
        sends it out of Flowgrid to OpenSearch. Ship only to a cluster that the people who read your logs may read, and check who can read the index.
        <strong> OpenSearch has no per-project permissions here: anyone who can read <code>{c.form.index_prefix}-*</code> can read the logs of every project, private repositories included.</strong>
      </div>
      <p className="muted">
        Flowgrid's own process logs (what the server prints) are not shipped by this: Fluent Bit or Docker's logging driver is the right tool for them.
        Flowgrid does not delete or change its own log files, and clearing old documents in OpenSearch is OpenSearch's job (the optional retention policy in step 3 does it).
      </p>
      <Why>
        Logs in OpenSearch can be searched across projects and kept for a set time, and they survive the log files of the Flowgrid server.
        The wizard connects to the cluster, prepares it (an index template, an optional retention policy), lets you choose what to send, proves that a document gets through,
        and only then turns shipping on.
      </Why>
      {c.view.settings.url && resume > 1 && (
        <p className="notice">This server already has settings. <button type="button" onClick={() => c.go(resume)}>Continue where it stopped</button></p>
      )}
    </>
  );
}

// ---------------------------------------------------------------------------------------
// 2

function Connect({ c, busy }: { c: Ctx; busy: boolean }) {
  const { form: f, set, view } = c;
  const test = useAction();
  const [report, setReport] = useState<Report>();
  const urlProblem = f.url ? checkUrl(f.url) : null;
  const nameProblem = checkInstance(f.instance);
  // A server that has been set up before has already settled on its name.
  const [named, setNamed] = useState(!!view.settings.url);
  const run = () => test.run(async () => {
    setReport(undefined);
    if (c.dirty && !(await c.save())) return;
    const r = await api<Report>("/shipping/test", {});
    setReport(r);
    await c.refresh();
  });
  const stored = view.settings.secret_set
    ? `A ${f.auth_kind === "api_key" ? "key" : "password"} is saved${view.settings.secret_hint ? ` (ends in ${view.settings.secret_hint})` : ""}. Leave this empty to keep it.`
    : "";
  return (
    <>
      <p>Tell Flowgrid where the cluster is and how to sign in. Nothing is sent to it yet except the test.</p>
      <label>Address of the cluster
        <input type="url" value={f.url} onChange={(e) => set({ url: e.target.value })} placeholder="https://opensearch.example:9200"
          autoComplete="off" spellCheck={false} aria-invalid={!!urlProblem} aria-describedby="url-help" maxLength={256} />
        <small id="url-help" className={urlProblem ? "bad-text" : undefined}>
          {urlProblem ?? "https, with a port if it is not 443. Plain http is accepted for localhost only. No user name or password in the address."}
        </small>
      </label>
      <ShipSelect label="Sign in with" value={f.auth_kind} onChange={(auth_kind) => set({ auth_kind })} options={authChoices}
        hint="Use an account that can only write logs: step 4 shows how to make one." />
      {f.auth_kind === "basic" && (
        <div className="pair">
          <label>User name<input value={f.username} onChange={(e) => set({ username: e.target.value })} autoComplete="off" maxLength={256} /></label>
          <label>Password
            <input type="password" value={f.secret} onChange={(e) => set({ secret: e.target.value })} autoComplete="new-password" maxLength={1024} />
            <small>{stored || "Stored encrypted. It is never shown again."}</small>
          </label>
        </div>
      )}
      {f.auth_kind === "api_key" && (
        <label>API key
          <input type="password" value={f.secret} onChange={(e) => set({ secret: e.target.value })} autoComplete="new-password" maxLength={1024} />
          <small>{stored || "Sent as an Authorization: ApiKey header. Stored encrypted, and never shown again."} OpenSearch's own API keys need version 3.7 or later: on 2.x use a user name and password.</small>
        </label>
      )}
      <label>CA certificate, only for a private CA
        <textarea rows={4} value={f.ca_pem} onChange={(e) => set({ ca_pem: e.target.value })} spellCheck={false} placeholder="-----BEGIN CERTIFICATE-----"
          aria-describedby="ca-help" />
        <small id="ca-help">Paste the certificate that signed the cluster's certificate, in PEM. Flowgrid trusts the usual public CAs as well. There is no switch to skip the check.</small>
      </label>
      <label>Name of this Flowgrid server
        <input value={f.instance} onChange={(e) => set({ instance: e.target.value })} maxLength={64} aria-invalid={!!nameProblem} aria-describedby="instance-help" />
        <small id="instance-help" className={nameProblem ? "bad-text" : undefined}>
          {nameProblem ?? "Made up for this server, so that no two share one by default. Keep it, or use a name you will recognise, such as the host name. It is in every document and its id: changing it later gives new documents new ids, and the old ones stay as they are."}
        </small>
      </label>
      {!named && (
        <label className="check wide">
          <input type="checkbox" checked={named} onChange={(e) => setNamed(e.target.checked)} />
          <span>Use <code>{f.instance}</code> as the name of this server.</span>
        </label>
      )}
      <div className="ship-actions">
        <button type="button" className="primary" disabled={busy || test.busy || !f.url || !!urlProblem || !!nameProblem || !named} onClick={run}>
          {c.dirty ? "Save and test connection" : "Test connection"}
        </button>
      </div>
      <div aria-live="polite" className="result-area">
        <Alert>{test.error}</Alert>
        {test.busy && <Spin>Testing the connection…</Spin>}
        {report && <ReportView report={report} />}
      </div>
      <Why>
        Flowgrid needs to reach the cluster, trust its certificate and sign in before anything else can work. The test reads the cluster's name, version
        and health, and checks what it can without writing anything. What needs a write cannot be checked without writing: that is what the test event in step 6 is for.
      </Why>
    </>
  );
}

function ReportView({ report }: { report: Report }) {
  return (
    <div className="report">
      {report.ok
        ? <p><Mark tone="ok">Connected</Mark> <strong>{report.cluster_name}</strong>, OpenSearch {report.version}, cluster status {report.health}.</p>
        : report.failure && <FailureBox failure={report.failure} />}
      <dl className="facts">
        {report.version && <><dt>Version</dt><dd>{report.distribution || "?"} {report.version}</dd></>}
        {report.tls && <><dt>TLS</dt><dd>{report.tls}</dd></>}
        {report.authentication && <><dt>Authentication</dt><dd>{report.authentication}</dd></>}
        <dt>Took</dt><dd>{report.elapsed_ms} ms</dd>
      </dl>
      {report.checks.length > 0 && <Checks checks={report.checks} />}
    </div>
  );
}

// ---------------------------------------------------------------------------------------
// 3 is in shipping-prepare.tsx

// ---------------------------------------------------------------------------------------
// 4

function Permissions({ c }: { c: Ctx }) {
  const prefix = c.form.index_prefix;
  return (
    <>
      <p>
        The account Flowgrid writes with needs very little: to see that the cluster is up, to make the indices named <code>{prefix}-</code> and a year, and to
        add documents to them. It cannot read, search or delete. Create it once, with an admin account of OpenSearch.
      </p>
      <p className="notice">The passwords below are placeholders. Choose a long one, and put it in step 2.</p>
      <Code label="For OpenSearch Dashboards, Dev Tools" text={devTools(prefix)} tall />
      <Code label="The same with curl" text={curlCommands(prefix, c.form.url)} tall />
      <Why>
        Writing logs does not need the rights of an admin. A leaked password of this account can add documents to <code>{prefix}-2*</code>, and overwrite one that has the same <code>_id</code>
        (the <code>index</code> action group cannot be limited to creating documents); it cannot read, search or delete anything. The pattern starts with a year so that it reaches
        the indices Flowgrid makes and no other whose name begins with the prefix. Creating the index template, the retention policy and the first index, and looking for the
        test event, need more: that is why steps 3 and 6 can use other credentials, once, without Flowgrid keeping them. <code>index</code> already includes <code>indices:data/write/bulk*</code>, which a bulk request needs.
      </Why>
    </>
  );
}

// ---------------------------------------------------------------------------------------
// 5

const kinds = [
  { key: "ship_step_logs", sample: "step_log", name: "Step logs", one: "step log", text: "Every line of a step's output, one document per line. Large: this is most of what is shipped." },
  { key: "ship_audit_events", sample: "audit", name: "Audit events", one: "audit event", text: "Who did what in Flowgrid. Small." },
  { key: "ship_run_events", sample: "run_event", name: "Run events", one: "run event", text: "Created, started and finished, with the result and the time it took. Small." },
] as const;

function Choose({ c, busy }: { c: Ctx; busy: boolean }) {
  const { form: f, set, view } = c;
  const [shown, setShown] = useState<(typeof kinds)[number]["sample"]>("step_log");
  const sample = view.samples[shown];
  const any = f.ship_step_logs || f.ship_audit_events || f.ship_run_events;
  const saved = useAction();
  return (
    <>
      <fieldset className="kinds-field">
        <legend>What to send</legend>
        {kinds.map((k) => (
          <label key={k.key} className="check wide">
            <input type="checkbox" checked={f[k.key]} onChange={(e) => set({ [k.key]: e.target.checked })} />
            <span><strong>{k.name}.</strong> <span className="muted">{k.text}</span></span>
          </label>
        ))}
      </fieldset>
      <label className="check wide">
        <input type="checkbox" checked={f.ship_existing} onChange={(e) => set({ ship_existing: e.target.checked })} />
        <span><strong>Also send what is already recorded.</strong> <span className="muted">Only the first time shipping is turned on. Without it, only what happens after is sent.</span></span>
      </label>
      <div className="notice warn">Step logs can hold secrets that builds printed. They are sent as they are. OpenSearch has no per-project permissions here: anyone who can read <code>{f.index_prefix}-*</code> reads the logs of every project, private repositories included.</div>

      <h4>A document, as it would be sent</h4>
      <div className="seg" role="group" aria-label="Kind of document">
        {kinds.map((k) => <button key={k.sample} type="button" aria-pressed={shown === k.sample} onClick={() => setShown(k.sample)}>{k.name}</button>)}
      </div>
      <p className="muted">Index <code>{sample.index}</code>, <code>_id</code> <code>{sample.id}</code></p>
      <Code label={`Sample ${kinds.find((k) => k.sample === shown)!.one} document`} text={JSON.stringify(sample.document, null, 2)} />

      <details className="why">
        <summary>Batching, compression and the link to Dashboards</summary>
        <div className="why-body">
          <div className="pair">
            <label>Documents per batch<input type="number" min={1} max={5000} value={f.batch_documents} onChange={(e) => set({ batch_documents: Number(e.target.value) })} /><small>1 to 5000. Default 500.</small></label>
            <label>Bytes per batch<input type="number" min={16384} max={10485760} step={1024} value={f.batch_bytes} onChange={(e) => set({ batch_bytes: Number(e.target.value) })} /><small>16 KiB to 10 MiB. Default 5 MiB.</small></label>
            <label>Send at least every (seconds)<input type="number" min={1} max={60} value={f.flush_seconds} onChange={(e) => set({ flush_seconds: Number(e.target.value) })} /><small>1 to 60. Default 2.</small></label>
          </div>
          <label className="check wide">
            <input type="checkbox" checked={f.gzip} onChange={(e) => set({ gzip: e.target.checked })} />
            <span><strong>Compress what is sent (gzip).</strong> <span className="muted">Less traffic, a little more work. Turn it off if the cluster refuses it.</span></span>
          </label>
          <label>OpenSearch Dashboards address, optional
            <input type="url" value={f.dashboards_url} onChange={(e) => set({ dashboards_url: e.target.value })} placeholder="https://dashboards.example" maxLength={256} />
            <small>https only. Makes an Open in Dashboards link on the status page.</small>
          </label>
        </div>
      </details>
      <div className="ship-actions">
        <button type="button" className="primary" disabled={busy || saved.busy || !c.dirty} onClick={() => saved.run(async () => { await c.save(); })}>Save choices</button>
        {!any && <span className="muted">Choose at least one kind.</span>}
        {!c.dirty && any && <span className="muted">Saved.</span>}
      </div>
      <Why>
        You may not want everything: audit and run events are small and rarely sensitive, step logs are large and can be. Each can be turned on or off later.
        The sample is made by the same code that makes the real documents, with example values.
      </Why>
    </>
  );
}

// ---------------------------------------------------------------------------------------
// 6

function Verify({ c }: { c: Ctx }) {
  const act = useAction();
  const [sent, setSent] = useState<Sent>();
  const [removed, setRemoved] = useState<Removed>();
  const [skip, setSkip] = useState(false);
  const written = sent?.outcome === "found" || sent?.outcome === "sent_not_verified" || sent?.outcome === "sent_not_found";
  const verified = sent?.outcome === "found";
  const s = c.view.settings;
  const ready = !!s.url && (s.ship_step_logs || s.ship_audit_events || s.ship_run_events);
  const send = () => act.run(async () => {
    setSent(undefined); setRemoved(undefined);
    if (c.dirty && !(await c.save())) return;
    setSent(await api<Sent>("/shipping/test-event", onceBody(c.once)));
  });
  const remove = () => act.run(async () => setRemoved(await api<Removed>("/shipping/test-event/remove", { id: sent!.id, ...onceBody(c.once) })));
  const turnOn = () => act.run(async () => { await api("/shipping/switch", { enabled: true }); await c.refresh(); c.go(6); });
  return (
    <>
      <p>Flowgrid writes one clearly labelled document the way it will write the real ones, as the account of step 2, then looks for it.</p>
      <OnceCredentials c={c}>
        The account Flowgrid writes with can create indices and add documents, and nothing else: it cannot search, so it cannot look for the test event, and it cannot delete it.
        To look for it and to remove it, give an account that may. It is used for those two buttons only, then forgotten: not saved, not in the audit log, not kept in this browser.
        Without one, the test event is written and reported as not verified.
      </OnceCredentials>
      <div className="ship-actions">
        <button type="button" className="primary" disabled={act.busy} onClick={send}>Send test event</button>
        {sent && written && !removed && <button type="button" disabled={act.busy} onClick={remove}>Remove test event</button>}
      </div>
      <div aria-live="polite" className="result-area">
        <Alert>{act.error}</Alert>
        {act.busy && <Spin>Working…</Spin>}
        {sent?.outcome === "found" && <p><Mark tone="ok">Found</Mark> The test event reached <code>{sent.index}</code> and was found after {sent.found_after?.toFixed(1)} seconds.</p>}
        {sent?.outcome === "sent_not_found" && <p><Mark tone="warn">Written, not found</Mark> It was written, but a search did not find it in time. The index refreshes every few seconds: try again.</p>}
        {sent?.outcome === "sent_not_verified" && sent.failure && (
          <><p><Mark tone="warn">Written, not verified</Mark> The document was accepted, but the account used to look for it cannot search, so it could not be found again. That is fine for shipping: give an account that may search, above, to see it found.</p>
            <FailureBox failure={sent.failure} /></>
        )}
        {sent?.outcome === "failed" && sent.failure && <FailureBox failure={sent.failure} />}
        {removed?.outcome === "removed" && <p><Mark tone="ok">Removed</Mark> The test event is deleted.</p>}
        {removed?.outcome === "already_gone" && <p><Mark tone="off">Already gone</Mark></p>}
        {removed?.outcome === "unknown" && <p><Mark tone="warn">Not removed</Mark> Flowgrid no longer knows this test event (the server restarted). Delete the document with this id in Dashboards: <code>{sent?.id}</code></p>}
        {removed?.failure && <FailureBox failure={removed.failure} />}
      </div>
      <h4>Turn on shipping</h4>
      {s.enabled ? (
        <p><Mark tone="ok">On</Mark> Shipping is on. <button type="button" onClick={() => c.go(6)}>See where it stands</button></p>
      ) : (
        <>
          {!ready && <p className="notice">Set the address in step 2 and choose what to ship in step 5 first.</p>}
          {ready && !verified && (
            <label className="check wide">
              <input type="checkbox" checked={skip} onChange={(e) => setSkip(e.target.checked)} />
              <span>{written ? "I accept that the test event was not verified." : "Turn it on without a test event that was found."}</span>
            </label>
          )}
          <div className="ship-actions">
            <button type="button" className="primary" disabled={act.busy || !ready || (!verified && !skip)} onClick={turnOn}>Turn on shipping</button>
          </div>
        </>
      )}
      <Why>
        A test connection cannot tell whether the account may write, and a template cannot tell whether a document fits it. The test event does both for real,
        and it is the same code path as the shipping. Turning on is a separate step so that nothing leaves Flowgrid before you have seen this work.
      </Why>
    </>
  );
}

// ---------------------------------------------------------------------------------------
// 7

function Done({ c }: { c: Ctx }) {
  const { view } = c;
  const refreshed = useRef(false);
  useEffect(() => { if (!refreshed.current) { refreshed.current = true; c.refresh(); } });
  const s = view.settings;
  const err = view.status.last_error;
  return (
    <>
      <p>
        {s.enabled
          ? <><Mark tone="ok">On</Mark> Shipping is {s.paused ? "paused" : "on"} to <code>{s.url}</code>.</>
          : <><Mark tone="off">Off</Mark> Shipping is off. Go back to step 6 to turn it on.</>}
      </p>
      <ul className="done-links">
        <li><Link to={PAGE}>See the status of log shipping</Link>: last success, what is waiting, what was skipped.</li>
        {s.dashboards_url && <li><a href={s.dashboards_url} target="_blank" rel="noopener noreferrer">Open in OpenSearch Dashboards</a></li>}
      </ul>
      <h4>Finding the logs in Dashboards</h4>
      <ol>
        <li>Open Dashboards, then Management, Dashboards Management, Index patterns, and create one named <code>{s.index_prefix}-*</code> with the time field <code>@timestamp</code>.</li>
        <li>Open Discover, choose that index pattern, and filter with <code>event_type:step_log</code>, <code>audit</code> or <code>run_event</code>. To follow one run, filter <code>run_id</code>.</li>
        <li>Step log lines are in <code>line</code>, in order by <code>line_offset</code> within a <code>step_index</code>.</li>
      </ol>
      {err && <FailureBox failure={err} title={`The last error was ${err.kind.replaceAll("_", " ")}`} />}
      <details className="why" open={!!err}>
        <summary>If something goes wrong: what each error means</summary>
        <div className="trouble why-body">
          {Object.entries(troubleshooting).map(([kind, t]) => (
            <details key={kind} open={err?.kind === kind} className="why">
              <summary>{t.title}</summary>
              <ul>{t.steps.map((line) => <li key={line}>{line}</li>)}</ul>
            </details>
          ))}
        </div>
      </details>
      <p className="muted">The wizard remembers the address, the user name, the names and where you were in this browser, never a password or a key.</p>
      <div className="ship-actions"><button type="button" onClick={() => forgetRemembered(storage())}>Forget what it remembered</button></div>
    </>
  );
}
