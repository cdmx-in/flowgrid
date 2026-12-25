// One entry of the audit log or of the event log, in the shared drawer or dialog (dialog.tsx): who did what to
// what, when, and for the audit log what changed, from what to what, and whether the chain vouches for it.
import { type ReactNode, useEffect, useMemo, useState } from "react";
import { api } from "./api";
import { Dialog, Drawer } from "./dialog";
import { Icon } from "./icons";
import {
  actionTitle, browserOf, chainState, listDiff, parseStoredDiff, sentenceCase, typedValue, viaName, words,
  type Change, type LogRow,
} from "./auditlib";
import { formatDateTime, formatRelative } from "./auditTime";
import { Badge, Pill, Sentence, Who, copyText, moveTo } from "./logbits";

export interface Chain { status: string; verified_id: number; broken_id: number | null }

interface AuditDetail { entry: LogRow; changes: Change[]; prev_hash: string; entry_hash: string; raw: unknown }

export interface DialogProps {
  kind: "audit" | "events";
  id: number;
  /** The API path of this entry. */
  path: string;
  me: number;
  chain: Chain | null;
  /** The address of the list, for the links to an actor's or a target's history. */
  base: string;
  /** What the list already has of it, to show while the rest is read. */
  row: LogRow | null;
  canPrev: boolean;
  canNext: boolean;
  /** The address of this entry, for Copy link. */
  link: string;
  views: boolean;
  /** A centred dialog, not the drawer at the side: for a table that is part of another page. */
  modal?: boolean;
  onPrev: () => void;
  onNext: () => void;
  onClose: () => void;
}

export function EntryDialog(p: DialogProps) {
  const [detail, setDetail] = useState<AuditDetail | LogRow | null>(null);
  const [error, setError] = useState("");
  const [said, setSaid] = useState("");

  useEffect(() => {
    let live = true;
    setDetail(null);
    setError("");
    api<AuditDetail | LogRow>(p.path).then((d) => live && setDetail(d), (e: Error) => live && setError(e.message));
    return () => { live = false; };
  }, [p.path]);

  useEffect(() => {
    if (!said) return;
    const t = setTimeout(() => setSaid(""), 2500);
    return () => clearTimeout(t);
  }, [said]);

  const Box = p.modal ? Dialog : Drawer;
  const audit = p.kind === "audit" ? (detail as AuditDetail | null) : null;
  const row: LogRow | null = audit ? audit.entry : p.kind === "events" ? ((detail as LogRow | null) ?? p.row) : p.row;
  const copy = async (text: string, what: string) => setSaid((await copyText(text)) ? `${what} copied.` : `Could not copy ${what.toLowerCase()}.`);
  const now = Date.now() / 1000;

  const footer = (
    <>
      <span className="al-dlg-nav">
        <button type="button" onClick={p.onPrev} disabled={!p.canPrev} aria-keyshortcuts="K"><Icon name="chevron_left" />Previous entry</button>
        <button type="button" onClick={p.onNext} disabled={!p.canNext} aria-keyshortcuts="J">Next entry<Icon name="chevron_right" /></button>
      </span>
      <span className="al-dlg-tools">
        <button type="button" onClick={() => copy(p.link, "Link")}><Icon name="link" />Copy link</button>
        <button type="button" onClick={() => copy(JSON.stringify(audit?.raw ?? row ?? {}, null, 2), "JSON")} disabled={!row}><Icon name="copy" />Copy JSON</button>
        <button type="button" className="primary" onClick={p.onClose}>Close</button>
      </span>
      <span className="sr" role="status" aria-live="polite">{said}</span>
      {said && <span className="al-said" aria-hidden="true">{said}</span>}
    </>
  );
  return (
    <Box open onClose={p.onClose} title={`${p.kind === "audit" ? "Audit entry" : "Event"} ${p.id}`} size="lg" footer={footer}>
      <div className="al-dlg"
        onKeyDown={(e) => {
          const t = e.target as HTMLElement;
          if (e.metaKey || e.ctrlKey || e.altKey || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName)) return;
          if (e.key === "j" || e.key === "J") { e.preventDefault(); if (p.canNext) p.onNext(); }
          if (e.key === "k" || e.key === "K") { e.preventDefault(); if (p.canPrev) p.onPrev(); }
        }}>
        <header className={`al-dlg-head${row ? ` tone-${row.tone}` : ""}`}>
          {row ? <Badge tone={row.tone} icon={row.icon} /> : <span className="al-badge tone-neutral"><Icon name="circle" /></span>}
          <h3>{row ? <Sentence row={row} me={p.me} plain /> : error ? "This entry could not be read" : "Reading the entry"}</h3>
          {row?.outcome && <Pill outcome={row.outcome} />}
        </header>

        <div className="al-dlg-body">
          {error && <p className="alert" role="alert">{error}</p>}
          {!row && !error && <div className="al-skeleton-block" aria-busy="true"><span className="al-bar" /><span className="al-bar" /><span className="al-bar" /></div>}
          {row && (
            <>
              <Facts row={row} me={p.me} base={p.base} views={p.views} now={now} kind={p.kind} />
              {p.kind === "audit" && (
                <section className="al-wide sec-changes" aria-labelledby="al-s-changes">
                  <SecTitle id="al-s-changes" icon="file_code">What changed</SecTitle>
                  {!audit ? <span className="al-bar" /> : audit.changes.length === 0 ? (
                    <p className="muted">No field changes were recorded for this action.{row.changes_omitted ? "" : ""}</p>
                  ) : <ChangesTable changes={audit.changes} />}
                  {row.changes_omitted ? <p className="muted">{row.changes_omitted} more {row.changes_omitted === 1 ? "change was" : "changes were"} not recorded: an entry keeps at most 32.</p> : null}
                </section>
              )}
              {p.kind === "audit" && audit && (
                <section className="al-wide sec-integrity" aria-labelledby="al-s-integrity">
                  <SecTitle id="al-s-integrity" icon="shield_check">Integrity</SecTitle>
                  <Integrity row={row} audit={audit} chain={p.chain} copy={copy} />
                </section>
              )}
              <section className="al-wide sec-request" aria-labelledby="al-s-request">
                <SecTitle id="al-s-request" icon="link">Request</SecTitle>
                <dl className="al-facts">
                  <dt>Request id</dt>
                  <dd>{row.request_id ? <code>{row.request_id}</code> : <span className="muted">Not recorded</span>}</dd>
                </dl>
                <details className="al-raw">
                  <summary><Icon name="file_code" />Raw entry</summary>
                  <pre tabIndex={0}>{JSON.stringify(audit?.raw ?? row, null, 2)}</pre>
                </details>
              </section>
            </>
          )}
        </div>
      </div>
    </Box>
  );
}

/** The heading of a section of the dialog: its icon sits in a tile of the colour of the section. */
function SecTitle({ id, icon, children }: { id: string; icon: string; children: ReactNode }) {
  return <h3 id={id}><span className="al-sec-ico" aria-hidden="true"><Icon name={icon} /></span>{children}</h3>;
}

/** A time on one line, and under it, muted, its zone and how long ago it was: "5:52:08 AM" over "GMT+5:30 · 15 minutes ago". */
function Moment({ text, ago }: { text: string; ago?: string }) {
  const m = /^(.*?\b(?:AM|PM))\s+(.+)$/.exec(text);
  return (
    <span className="al-moment">
      <strong>{m ? m[1] : text}</strong>
      {(m || ago) && <span className="muted">{[m?.[2], ago].filter(Boolean).join(" · ")}</span>}
    </span>
  );
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return <><dt>{label}</dt><dd>{children}</dd></>;
}

function Facts({ row, me, base, views, now, kind }: { row: LogRow; me: number; base: string; views: boolean; now: number; kind: string }) {
  const a = row.actor;
  const target = row.target;
  const targetLink = row.message_parts.find((p) => p.type === "entity" && target && p.kind === target.kind && p.id === target.id);
  const projectLink = row.message_parts.find((p) => p.type === "entity" && p.kind === "project" && p.id === row.project?.id);
  const see = (qs: string) => (views ? <a href={`${base.replace(/\/\d+$/, "")}?${qs}`} onClick={(e) => { e.preventDefault(); moveTo(`${base}?${qs}`); }}><Icon name="history" /> See the history</a> : null);
  const agent = browserOf(row.user_agent);
  return (
    <>
      <section className="sec-who" aria-labelledby="al-s-who">
        <SecTitle id="al-s-who" icon="user">Who</SecTitle>
        <div className="al-who-big"><Who row={row} me={me} /></div>
        <dl className="al-facts">
          {(a.kind === "user" || a.kind === "runner") && (!a.exists || (a.current && a.current !== a.name)) && a.id !== null && (
            <Fact label="Account now">{a.exists ? <>called {a.current}</> : <span className="al-deleted">deleted</span>}</Fact>
          )}
          {kind === "audit" && a.kind === "user" && <Fact label="Role at the time">{a.role ? <span className="al-role">{sentenceCase(a.role)}</span> : <span className="muted">Not recorded</span>}{a.is_admin ? <span className="muted"> · instance admin</span> : null}</Fact>}
          {kind === "audit" && <Fact label="Signed in by">{a.via && a.via !== "none" ? sentenceCase(viaName(a.via)) : <span className="muted">Not signed in</span>}{a.credential_id !== null ? <span className="muted"> · credential {a.credential_id}</span> : null}</Fact>}
          <Fact label="Address">{row.client_address ? <code>{row.client_address}</code> : <span className="muted">Kept only for sign-ins and refusals</span>}</Fact>
          {kind === "audit" && row.client_address && <Fact label="Browser">{agent ? <span className="al-moment"><strong>{agent}</strong><span className="muted wrap">{row.user_agent}</span></span> : <span className="muted">Not sent</span>}</Fact>}
          {a.kind === "user" && a.id !== null && see(`actor=user:${a.id}`) && <Fact label="Everything they did">{see(`actor=user:${a.id}`)}</Fact>}
        </dl>
      </section>

      <section className="sec-what" aria-labelledby="al-s-what">
        <SecTitle id="al-s-what" icon="activity">What</SecTitle>
        <dl className="al-facts">
          <Fact label="Action"><strong>{actionTitle(row.action)}</strong> <code>{row.action}</code>{!row.known && <span className="muted"> · not in this version's list of actions</span>}</Fact>
          <Fact label="Category">{sentenceCase(row.category)}</Fact>
          {row.outcome && <Fact label="Outcome"><Pill outcome={row.outcome} />{row.error_kind ? <span className="muted"> · {words(row.error_kind)}</span> : null}</Fact>}
          {row.note && <Fact label="Note"><span className="wrap">{row.note}</span></Fact>}
          {row.value && kind === "events" && <Fact label="Detail"><span className="wrap">{row.value}</span></Fact>}
          {row.duration_secs !== undefined && row.duration_secs !== null && <Fact label="Took">{typedValue("duration", String(row.duration_secs)).text}</Fact>}
          {row.count !== undefined && row.count > 1 && <Fact label="Happened">{row.count.toLocaleString("en-US")} times{row.last_at ? `, until ${formatDateTime(row.last_at, { seconds: true })}` : ""}</Fact>}
        </dl>
      </section>

      <section className="sec-to" aria-labelledby="al-s-to">
        <SecTitle id="al-s-to" icon="folder">To what</SecTitle>
        {target || row.project ? (
          <dl className="al-facts">
            {target && <Fact label="Target">{words(target.kind)} <strong className="wrap">{target.name || `#${target.id ?? "?"}`}</strong>
              {target.current && target.current !== target.name ? <span className="muted"> now called {target.current}</span> : null}
              {!target.exists ? <span className="al-deleted">deleted</span> : null}
              {targetLink?.type === "entity" && targetLink.link ? <> <a href={targetLink.link}>Open <Icon name="external" /></a></> : null}
              {target.id !== null && see(`target=${target.kind}:${target.id}`) ? <> · {see(`target=${target.kind}:${target.id}`)}</> : null}
            </Fact>}
            {row.project && <Fact label="Project"><strong className="wrap">{row.project.name}</strong>
              {row.project.current && row.project.current !== row.project.name ? <span className="muted"> now called {row.project.current}</span> : null}
              {!row.project.exists ? <span className="al-deleted">deleted</span> : null}
              {projectLink?.type === "entity" && projectLink.link ? <> <a href={projectLink.link}>Open <Icon name="external" /></a></> : null}
            </Fact>}
          </dl>
        ) : <p className="muted">This does not act on one thing.</p>}
      </section>

      <section className="sec-when" aria-labelledby="al-s-when">
        <SecTitle id="al-s-when" icon="clock">When</SecTitle>
        <dl className="al-facts">
          <Fact label="Your time"><Moment text={formatDateTime(row.at, { seconds: true, zoneName: true })} ago={formatRelative(row.at, now)} /></Fact>
          <Fact label="UTC"><Moment text={formatDateTime(row.at, { zone: "UTC", seconds: true, zoneName: true })} /></Fact>
        </dl>
      </section>
    </>
  );
}

function Integrity({ row, audit, chain, copy }: { row: LogRow; audit: AuditDetail; chain: Chain | null; copy: (text: string, what: string) => void }) {
  const s = chainState(row, chain);
  const icon = s.state === "verified" ? "shield_check" : s.state === "broken" ? "shield_alert" : "shield";
  const tone = s.state === "verified" ? "success" : s.state === "broken" ? "danger" : "neutral";
  return (
    <>
      <p className={`al-integrity tone-${tone}`}><Icon name={icon} /><span><strong>{sentenceCase(s.state)}.</strong> {s.text}</span></p>
      <dl className="al-facts">
        <Fact label="Entry hash">{audit.entry_hash ? <code className="al-hash">{audit.entry_hash}</code> : <span className="muted">None</span>}</Fact>
        <Fact label="Previous hash">{audit.prev_hash ? <code className="al-hash">{audit.prev_hash}</code> : <span className="muted">None: this is where the chain starts</span>}</Fact>
        <Fact label="Entry number">{row.id.toLocaleString("en-US")} <button type="button" className="al-link" onClick={() => copy(String(row.id), "Entry id")}>Copy id</button></Fact>
      </dl>
    </>
  );
}

// ---- The changes.

function ChangesTable({ changes }: { changes: Change[] }) {
  return (
    <table className="al-changes">
      <thead>
        <tr><th scope="col">Field</th><th scope="col">Before</th><th scope="col">After</th></tr>
      </thead>
      <tbody>{changes.map((c, i) => <ChangeRow key={i} c={c} />)}</tbody>
    </table>
  );
}

const cutNote = (c: Change) => (c.format === "diff" ? "the first 8 KiB" : "the first 1 KiB");

function ChangeRow({ c }: { c: Change }) {
  if (c.is_secret || c.format === "secret") {
    return (
      <tr>
        <th scope="row">{c.label}</th>
        <td className="al-chg al-chg-before" data-label="Before"><span className="muted">••••</span></td>
        <td className="al-chg al-chg-after" data-label="After"><span className="al-secret">•••• changed</span><span className="sr"> The value is never recorded.</span></td>
      </tr>
    );
  }
  if (c.format === "diff") {
    return (
      <tr>
        <th scope="row">{c.label}</th>
        <td colSpan={2} className="al-chg-long"><StoredDiff c={c} /></td>
      </tr>
    );
  }
  const was = typedValue(c.format, c.before), now = typedValue(c.format, c.after);
  const lists = c.format === "list" ? listDiff(c.before, c.after) : null;
  return (
    <tr>
      <th scope="row">
        {c.label}
        <span className="sr"> changed from {was.text} to {now.text}</span>
      </th>
      <td className={`al-chg ${c.before !== null ? "al-chg-before" : "al-chg-none"}`} data-label="Before">
        {c.before !== null && <><span className="al-mk" aria-hidden="true">−</span><span className="sr">Before: </span></>}
        {lists ? <Chips kept={lists.kept} other={lists.removed} side="del" empty={c.before === null} /> : <Value c={c} shown={was} cut={c.before_truncated} />}
      </td>
      <td className={`al-chg ${c.after !== null ? "al-chg-after" : "al-chg-none"}`} data-label="After">
        {c.after !== null && <><span className="al-mk" aria-hidden="true">+</span><span className="sr">After: </span></>}
        {lists ? <Chips kept={lists.kept} other={lists.added} side="add" empty={c.after === null} /> : <Value c={c} shown={now} cut={c.after_truncated} />}
      </td>
    </tr>
  );
}

function Chips({ kept, other, side, empty }: { kept: string[]; other: string[]; side: "add" | "del"; empty: boolean }) {
  if (empty) return <span className="muted">(none)</span>;
  if (kept.length + other.length === 0) return <span className="muted">(empty)</span>;
  return (
    <span className="al-chips-list">
      {kept.map((k) => <span key={`k-${k}`} className="al-tag">{k}</span>)}
      {other.map((k) => (
        <span key={`o-${k}`} className={`al-tag al-tag-${side}`}>
          <span aria-hidden="true">{side === "add" ? "+" : "−"}</span>{k}<span className="sr">{side === "add" ? " (added)" : " (removed)"}</span>
        </span>
      ))}
    </span>
  );
}

function Value({ c, shown, cut }: { c: Change; shown: ReturnType<typeof typedValue>; cut: boolean }) {
  const [more, setMore] = useState(false);
  if (shown.kind === "none") return <span className="muted">(none)</span>;
  if (shown.kind === "bool") return <span className={`al-onoff ${shown.text === "On" ? "is-on" : "is-off"}`}><Icon name={shown.text === "On" ? "check" : "minus"} />{shown.text}</span>;
  if (shown.kind === "role") return <span className="al-role">{sentenceCase(shown.text)}</span>;
  const long = shown.text.length > 180 && !cut;
  return (
    <span className="al-value">
      <span className={`wrap${long && !more ? " al-clamp" : ""}`}>{shown.text}</span>
      {long && <button type="button" className="al-link" onClick={() => setMore(!more)} aria-expanded={more}>{more ? "Show less" : "Show full value"}</button>}
      {cut && <span className="al-cut">Only {cutNote(c)} of this value was recorded.</span>}
    </span>
  );
}

/** What the log keeps of a long text: the lines that changed and the ones beside them, with what looked like a secret hidden. */
function StoredDiff({ c }: { c: Change }) {
  const { rows, added, removed } = useMemo(() => parseStoredDiff(c.after ?? ""), [c.after]);
  return (
    <div className="al-diff">
      <p className="al-diff-sum">
        <span className="al-add-n">+{added}</span> <span className="al-del-n">−{removed}</span> lines
        <span className="muted"> · only what changed is recorded, with the lines beside it. Anything that looks like a secret is hidden.</span>
        {c.after_truncated && <span className="al-cut"> Only {cutNote(c)} of the changes were recorded.</span>}
      </p>
      {rows.length === 0 ? <p className="muted">The text changed, but no line did that this record can show.</p> : (
        <table className="al-diff-table">
          <caption className="sr">Line changes, with the line numbers of the old and the new text</caption>
          <tbody>
            {rows.map((l, k) => l.kind === "gap" ? (
              <tr key={k} className="al-fold">
                <td colSpan={4}><span className="muted">{l.skipped === null ? "…" : `${l.skipped} unchanged ${l.skipped === 1 ? "line" : "lines"}, not recorded`}</span></td>
              </tr>
            ) : (
              <tr key={k} className={`dl dl-${l.kind}`}>
                <td className="ln" aria-hidden="true">{l.a ?? ""}</td>
                <td className="ln" aria-hidden="true">{l.b ?? ""}</td>
                <td className="mk" aria-hidden="true">{l.kind === "add" ? "+" : l.kind === "del" ? "−" : ""}</td>
                <td className="tx">
                  {l.kind !== "same" && <span className="sr">{l.kind === "add" ? "Added: " : "Removed: "}</span>}
                  {l.words ? l.words.map((w, j) => (w.changed ? <mark key={j}>{w.text}</mark> : <span key={j}>{w.text}</span>)) : l.text || "\u00a0"}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

