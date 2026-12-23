// How long the audit log and the activity log are kept, and the archive that a prune needs first.
// It lives on the admin's Settings page; the audit log page links to it.
import { useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { formatDateTime } from "./auditTime";
import type { Integrity } from "./auditlog";
import { Alert, useAction } from "./ui";

export async function download(format: "csv" | "json", body: Record<string, unknown>) {
  const r = await fetch("/api/v1/audit/export", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ format, ...body }) });
  if (!r.ok) {
    let message = r.statusText;
    try { message = (await r.json()).error ?? message; } catch { /* plain text */ }
    throw new Error(message);
  }
  const blob = await r.blob();
  const name = /filename="([^"]+)"/.exec(r.headers.get("content-disposition") ?? "")?.[1] ?? `millgate-audit.${format}`;
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

export function Retention({ integ, reload, again }: { integ: Integrity; reload: () => Promise<void>; again: () => void }) {
  const action = useAction();
  const s = integ.settings;
  const [done, setDone] = useState(false);
  const exported = integ.exported_through_id > 0;
  return (
    <section className="panel retention" aria-labelledby="retention-title">
      <h2 id="retention-title">Retention and archiving</h2>
      <div className="al-panel-body">
        <p>The audit log is kept for ever unless you set a retention. Pruning removes only entries older than the retention that a complete JSON export has already reached, and says so in the log. The activity log is kept for {s.event_retention_days} days.</p>
        <p className="muted">
          {exported ? `A complete JSON export has reached entry ${integ.exported_through_id.toLocaleString("en-US")}${integ.exported_at ? ` on ${formatDateTime(integ.exported_at, { zoneName: true })}` : ""}.` : "No complete JSON export has been made yet: do that before setting a retention."}
        </p>
        <form onSubmit={(e) => {
          e.preventDefault();
          const d = new FormData(e.currentTarget);
          setDone(false);
          action.run(async () => {
            await api("/settings/logs", { event_retention_days: Number(d.get("events")), event_max_rows: Number(d.get("rows")), audit_retention_days: Number(d.get("audit")) });
            await reload();
            again();
            setDone(true);
          });
        }}>
          <div className="al-form">
            <label>Keep the audit log for (days)
              <input name="audit" type="number" min={0} max={36500} defaultValue={s.audit_retention_days} key={s.audit_retention_days} required />
              <small>0 keeps it for ever. Otherwise 30 or more.</small>
            </label>
            <label>Keep activity for (days)
              <input name="events" type="number" min={1} max={3650} defaultValue={s.event_retention_days} key={s.event_retention_days} required />
              <small>1 to 3650.</small>
            </label>
            <label>Keep at most this many activity rows
              <input name="rows" type="number" min={1000} max={100000000} defaultValue={s.event_max_rows} key={s.event_max_rows} required />
              <small>1,000 or more. The oldest go first.</small>
            </label>
          </div>
          <Alert>{action.error}</Alert>
          {done && <p className="notice" role="status">Saved. The change is in the audit log.</p>}
          <button type="submit" className="primary" disabled={action.busy}>Save retention</button>
        </form>
        <h3>Archive the whole log</h3>
        <p className="muted">An export holds up to 50,000 entries, and is an entry of the log itself. Only a complete JSON export counts as an archive, once your browser has received all of it: it carries the hashes. A CSV is for reading.</p>
        <ArchiveButtons integ={integ} reload={reload} again={again} />
      </div>
    </section>
  );
}

function ArchiveButtons({ integ, reload, again }: { integ: Integrity; reload: () => Promise<void>; again: () => void }) {
  const action = useAction();
  const run = (format: "csv" | "json", after = 0) => action.run(async () => { await download(format, after ? { after } : {}); await reload(); again(); });
  const more = integ.exported_through_id > 0 && integ.exported_through_id < integ.head_id;
  return (
    <div className="al-archive">
      <button type="button" disabled={action.busy} onClick={() => run("csv")}><Icon name="download" />Export all as CSV (to read)</button>
      <button type="button" disabled={action.busy} onClick={() => run("json")}><Icon name="download" />Export all as JSON (archive)</button>
      {more && <button type="button" disabled={action.busy} onClick={() => run("json", integ.exported_through_id)}><Icon name="download" />Continue after entry {integ.exported_through_id.toLocaleString("en-US")}</button>}
      <Alert>{action.error}</Alert>
    </div>
  );
}
