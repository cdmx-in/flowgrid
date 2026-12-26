// The audit log, for admins: who changed what, with the chain that vouches for it, and the export.
// How long it is kept is on the Settings page (retention.tsx).
import { useState } from "react";
import { api, type Me } from "./api";
import { Icon } from "./icons";
import { sentenceCase, toApiBody, type Filters } from "./auditlib";
import { formatDateTime } from "./auditTime";
import { download } from "./retention";
import { LogTable } from "./logtable";
import { Menu, moveTo } from "./logbits";
import { type Chain } from "./entrydialog";
import { Alert, Link, Loading, Title, useAction, useData } from "./ui";

export interface Integrity extends Chain {
  head_id: number; head_hash: string; anchor_id: number; verified_hash: string; verified_at: number | null; full_verified_at: number | null;
  broken_reason: string; exported_through_id: number; exported_at: number | null;
  settings: { event_retention_days: number; event_max_rows: number; audit_retention_days: number };
  checked: { checked: number; broken: { id: number; reason: string } | null } | null;
}

const FEATURES = { facets: true, actor: true, via: true, errorKind: true, action: true, project: true, outcome: true, from: true, views: true };

function Banner({ integ, reload, again }: { integ: Integrity; reload: () => Promise<void>; again: () => void }) {
  const action = useAction();
  const [said, setSaid] = useState("");
  const behind = integ.head_id - integ.verified_id;
  // A check of an empty log vouches for nothing: "checked up to entry 0" reads as a fault.
  const status = integ.status === "ok" && integ.verified_id === 0 ? "unverified" : integ.status;
  const tone = status === "ok" ? "success" : status === "broken" ? "danger" : "neutral";
  const at = integ.verified_at ? formatDateTime(integ.verified_at) : "";
  const fullAt = integ.full_verified_at ? formatDateTime(integ.full_verified_at) : "";
  const upTo = `entry ${integ.verified_id.toLocaleString("en-US")}${at ? `, ${at}` : ""}`;
  return (
    <section className={`al-banner tone-${tone}`} aria-label="Integrity of the log">
      <Icon name={status === "ok" ? "shield_check" : status === "broken" ? "shield_alert" : "shield"} />
      <div className="al-banner-text">
        {status === "ok" && (
          <p>
            <strong>No break was found.</strong>{" "}
            {/* One check did both: its time is said once. */}
            {fullAt && fullAt === at ? `The whole chain was checked, up to ${upTo}.`
              : `Checked up to ${upTo}. ${fullAt ? `The whole chain was last checked ${fullAt}.` : "The whole chain has not been checked yet: use Verify integrity."}`}
          </p>
        )}
        {integ.status === "broken" && (
          <p>
            <strong>The chain is broken at entry {integ.broken_id?.toLocaleString("en-US")}.</strong> {integ.broken_reason ? `${sentenceCase(integ.broken_reason)}. ` : ""}
            Entries before it were verified up to {integ.verified_id.toLocaleString("en-US")}. {integ.broken_id !== null && <button type="button" className="al-link" onClick={() => moveTo(`/mgmt/audit/${integ.broken_id}`)}>Open that entry</button>}
          </p>
        )}
        {status === "unverified" && <p><strong>The chain has not been checked yet.</strong> It is checked every ten minutes, and on demand.</p>}
        <p className="muted">
          {behind > 0 && integ.status !== "broken" ? `${behind.toLocaleString("en-US")} newer ${behind === 1 ? "entry is" : "entries are"} not checked yet. ` : ""}
          {integ.anchor_id > 0 ? `Entries up to ${integ.anchor_id.toLocaleString("en-US")} were pruned after an export; the chain starts from their last hash.` : ""}
        </p>
        <p className="sr" role="status" aria-live="polite">{said}</p>
      </div>
      <button type="button" disabled={action.busy} onClick={() => action.run(async () => {
        const r = await api<Integrity>("/audit/verify", {});
        setSaid(r.checked?.broken ? `The chain is broken at entry ${r.checked.broken.id}.` : `Checked ${r.checked?.checked.toLocaleString("en-US") ?? 0} entries. No break was found.`);
        await reload();
        again();
      })}>
        <Icon name="refresh" />{action.busy ? "Checking…" : "Verify integrity"}
      </button>
      {action.error && <p className="alert al-banner-error" role="alert">{action.error}</p>}
    </section>
  );
}

export function AuditLog({ me, id }: { me: Me; id?: number }) {
  const { data: integ, error, reload } = useData<Integrity>("/audit/integrity", 30_000);
  const [refresh, setRefresh] = useState(0);
  const action = useAction();
  const again = () => setRefresh((n) => n + 1);
  if (!integ) return <Loading error={error} />;
  return (
    <>
      <Title aside={<Link to="/mgmt/activity" className="al-aside">What happened in the system <Icon name="chevron_right" /></Link>}>Audit log</Title>
      <p className="meta al-lead"><span>Who changed what, and what happened to the things they tried. It is only ever added to. How long it is kept is set in <Link to="/mgmt/settings">Settings</Link>.</span></p>
      <Banner integ={integ} reload={reload} again={again} />
            <Alert>{action.error}</Alert>
      <LogTable
        kind="audit" noun="Audit" path="/audit" base="/mgmt/audit" detail={(n) => `/audit/${n}`} me={me} openId={id}
        features={FEATURES} facetsPath="/audit/facets" chain={integ} refresh={refresh}
        extra={({ f, range }) => <ExportMenu f={f} range={range} run={(format) => action.run(async () => { await download(format, toApiBody(f, range)); await reload(); again(); })} busy={action.busy} />}
      />
    </>
  );
}

function ExportMenu({ f, range, run, busy }: { f: Filters; range: { from?: number; to?: number }; run: (format: "csv" | "json") => void; busy: boolean }) {
  const narrowed = Object.keys(toApiBody(f, range)).length > 0;
  return (
    <Menu icon="download" label="Export">
      <p className="al-menu-title">{narrowed ? "What is shown, with these filters" : "Everything"}</p>
      <button type="button" className="al-menu-item" disabled={busy} onClick={(e) => { run("csv"); e.currentTarget.closest("details")?.removeAttribute("open"); }}>CSV</button>
      <button type="button" className="al-menu-item" disabled={busy} onClick={(e) => { run("json"); e.currentTarget.closest("details")?.removeAttribute("open"); }}>JSON, with hashes</button>
      <p className="al-menu-note muted">Up to 50,000 entries. The export is recorded in the log.</p>
    </Menu>
  );
}
