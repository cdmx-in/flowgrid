// Settings > Log shipping: is it working, how far behind is it, and the few things to do about it.
import { type ReactNode, useState } from "react";
import { api, type Me } from "./api";
import { ago, countText, formatBytes, stateLabel, type View } from "./shipping";
import { formatDateTime } from "./time";
import { ShipConfirm } from "./shipping-select";
import { FailureBox, Mark } from "./shipping-ui";
import { Alert, Empty, Link, Loading, Title, useAction, useData } from "./ui";

export const PAGE = "/mgmt/integrations/log-shipping";
export const SETUP = `${PAGE}/setup`;

function Stat({ label, children, note }: { label: string; children: ReactNode; note?: string }) {
  return (
    <div className="stat">
      <dt>{label}</dt>
      <dd>{children}</dd>
      {note && <dd className="muted note">{note}</dd>}
    </div>
  );
}

const tone = { dot: "ok", ring: "off", bars: "warn", warn: "warn", cross: "bad" } as const;

export function LogShipping({ me }: { me: Me }) {
  const { data, error, reload } = useData<View>("/shipping", 5000);
  const action = useAction();
  const [reset, setReset] = useState(false);
  if (!data) return <Loading error={error} />;
  const { settings: s, status } = data;
  const now = Date.now() / 1000;
  const failing = !!status.last_error;
  const label = stateLabel(status.state, failing);
  const kinds = [
    ["Step logs", s.ship_step_logs], ["Audit events", s.ship_audit_events], ["Run events", s.ship_run_events],
  ] as const;
  const post = (path: string, body: unknown) => action.run(async () => { await api(path, body); await reload(); });
  const fresh = !s.url && !s.enabled;
  return (
    <>
      <Title aside={!fresh && <Link to={SETUP} className="button-link">Run the wizard again</Link>}>Log shipping</Title>
      <Alert>{action.error || error}</Alert>
      {fresh ? (
        <Empty title="Log shipping is not set up">
          Send the logs of your builds, the audit trail and run events to OpenSearch. It stays off until you turn it on in the last step of the wizard.
          <br /><Link to={SETUP} className="button-link primary">Set up log shipping</Link>
        </Empty>
      ) : (
        <>
          <section className="panel ship-status" aria-label="Status">
            <div className="ship-head">
              <Mark tone={tone[label.shape]}>{label.word}</Mark>
              <span className="grow wrap">
                {s.url ? <><code>{s.url}</code>{status.cluster && <span className="muted"> · {status.cluster}</span>}</> : "No cluster address yet"}
              </span>
            </div>
            <div className="ship-actions">
              {status.state === "on" && <button type="button" disabled={action.busy} onClick={() => post("/shipping/switch", { paused: true })}>Pause</button>}
              {status.state === "paused" && <button type="button" className="primary" disabled={action.busy} onClick={() => post("/shipping/switch", { paused: false })}>Resume</button>}
              {s.enabled
                ? <button type="button" disabled={action.busy} onClick={() => post("/shipping/switch", { enabled: false })}>Turn off</button>
                : <button type="button" className="primary" disabled={action.busy} onClick={() => post("/shipping/switch", { enabled: true })}>Turn on</button>}
              <button type="button" className="danger" disabled={action.busy} onClick={() => setReset(true)}>Reset checkpoints</button>
            </div>
            {reset && (
              <ShipConfirm title="Ship everything again?" confirm="Ship everything again" danger busy={action.busy}
                onConfirm={() => post("/shipping/reset", { confirm: true }).then(() => setReset(false))} onCancel={() => setReset(false)}>
                <p>
                  Resetting the checkpoints sends everything MillGate has recorded again, from the very beginning: every step log line, audit event and run event,
                  including what happened before shipping was first turned on, whatever you chose for that then. Documents already in OpenSearch with the same id are
                  not duplicated, but if you changed the index prefix, the instance name or the rotation since they were sent, they are written again under the
                  new names and you will have them twice. Nothing is deleted from OpenSearch.
                </p>
              </ShipConfirm>
            )}
          </section>

          {status.last_error && (
            <div aria-live="polite">
              <FailureBox failure={status.last_error} title={`Last error, ${ago(status.last_error_at, now)}: ${status.last_error.kind.replaceAll("_", " ")}`} />
            </div>
          )}
          {status.state === "not_configured" && <p className="notice">Shipping is turned on, but there is no address or nothing is chosen to ship. <Link to={SETUP}>Open the wizard</Link>.</p>}

          <dl className="ship-grid">
            <Stat label="Last success" note={status.last_success_at ? formatDateTime(status.last_success_at) : undefined}>
              {ago(status.last_success_at, now)}
            </Stat>
            <Stat label="Waiting to be sent" note={`${formatBytes(status.pending_log_bytes)} of log lines in ${status.pending_steps} step${status.pending_steps === 1 ? "" : "s"}`}>
              {countText(status.pending_events)} event{status.pending_events === 1 ? "" : "s"}
            </Stat>
            <Stat label="Documents shipped">{status.documents_shipped.toLocaleString()}</Stat>
            <Stat label="Retried since start" note="Sent again after a busy or failed answer">{status.retried.toLocaleString()}</Stat>
            <Stat label="Skipped" note={status.last_skip ? `Last: ${status.last_skip}` : "Refused for good by the cluster"}>
              {status.documents_skipped.toLocaleString()}
            </Stat>
            <Stat label="Writing to" note={`Step logs go to the index of their run's day, month or year (${s.rotation})`}>
              <code>{status.current_index}</code>
            </Stat>
          </dl>

          <h3>What is shipped</h3>
          <ul className="kinds">
            {kinds.map(([name, on]) => <li key={name}><Mark tone={on ? "ok" : "off"}>{on ? "Shipped" : "Not shipped"}</Mark> {name}</li>)}
          </ul>
          <p className="muted">
            Step logs can contain secrets that a build printed. They leave MillGate when shipped, and OpenSearch has no per-project permissions here: anyone who can read <code>{s.index_prefix}-*</code> reads the logs of every project, private repositories included. MillGate's own logs are not part of this:
            use Fluent Bit or Docker's logging driver for them. Cleaning up in OpenSearch is OpenSearch's job; MillGate's log files are not touched.
          </p>
          {s.dashboards_url && <p><a href={s.dashboards_url} target="_blank" rel="noopener noreferrer">Open in OpenSearch Dashboards</a></p>}
        </>
      )}
    </>
  );
}
