// The small parts the audit log, the activity pages and the dialog share: the address, the
// sentence, who, when, and how an outcome looks.
import { Fragment, type ReactNode, useEffect, useRef, useState } from "react";
import { Icon } from "./icons";
import { usePlaced } from "./menu";
import { actorLabel, outcomeTone, sentenceCase, spelled, toneOf, type LogRow, type MessagePart } from "./auditlib";
import { formatDateTime, formatRelative } from "./auditTime";
import { Avatar as UserAvatar } from "./shell";

// ---- The address bar: the query string is the state of the page.

/** The query string, now. It changes when the reader goes back, and when `moveTo` is called. */
export function useSearch(): string {
  const [search, setSearch] = useState(location.search);
  useEffect(() => {
    const changed = () => setSearch(location.search);
    addEventListener("popstate", changed);
    return () => removeEventListener("popstate", changed);
  }, []);
  return search;
}

/** Goes to an address inside the page. `replace` keeps the history as it was. A push is marked,
 * so that closing the dialog the reader opened can go back instead of piling up addresses. */
export function moveTo(url: string, replace = false) {
  if (replace) history.replaceState(history.state, "", url);
  else history.pushState({ al: true }, "", url);
  dispatchEvent(new PopStateEvent("popstate"));
}

/** Seconds, from now on, once a half minute: so that "4 minutes ago" keeps up. */
export function useNow(): number {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now() / 1000), 30_000);
    return () => clearInterval(t);
  }, []);
  return now;
}

/** Puts text on the clipboard. Without a secure context there is none, so it is selected in a hidden field. */
export async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard) { await navigator.clipboard.writeText(text); return true; }
  } catch { /* fall through */ }
  const field = document.createElement("textarea");
  field.value = text;
  field.setAttribute("readonly", "");
  field.className = "sr";
  document.body.append(field);
  field.select();
  let ok = false;
  try { ok = document.execCommand("copy"); } catch { /* none */ }
  field.remove();
  return ok;
}

// ---- Looks.

export function Badge({ tone, icon, children }: { tone: string; icon: string; children?: ReactNode }) {
  return <span className={`al-badge tone-${toneOf(tone)}`}><Icon name={icon} />{children}</span>;
}

export function Pill({ outcome }: { outcome: string }) {
  const tone = outcomeTone(outcome);
  const icon = outcome === "success" ? "check_circle" : outcome === "denied" ? "ban" : outcome === "failed" ? "x_circle" : "circle";
  return <span className={`al-pill tone-${tone}`}><Icon name={icon} />{sentenceCase(outcome)}</span>;
}

export function Avatar({ name, kind, display }: { name: string; kind: string; display?: string | null }) {
  if (kind === "system") return <span className="al-avatar av-sys" aria-hidden="true"><Icon name="settings" /></span>;
  if (kind === "runner") return <span className="al-avatar av-run" aria-hidden="true"><Icon name="server" /></span>;
  if (kind === "anonymous") return <span className="al-avatar av-anon" aria-hidden="true"><Icon name="user" /></span>;
  // A person looks the same here as everywhere: the shared avatar. An entry holds no picture, only the address.
  return <UserAvatar user={{ email: name, name: display ?? "" }} />;
}

/** An address or a name too long for its space breaks after an "@", a "/" or a "_", not in the middle of a word. */
export function breakable(name: string): ReactNode {
  return name.split(/(?<=[@/_])/).map((part, i) => <Fragment key={i}>{i > 0 && <wbr />}{part}</Fragment>);
}

export function Who({ row, me }: { row: Pick<LogRow, "actor">; me: number | null }) {
  const a = row.actor;
  const label = actorLabel(a, me);
  const via = a.via && a.via !== "none" && a.via !== "system" ? `via ${spelled(a.via)}` : "";
  // That a token did it, not the person at a keyboard, is never folded away: the compact table hides the rest.
  const token = a.via === "api_token";
  const detail = sentenceCase([a.kind === "user" ? a.role : "", token ? "" : via].filter(Boolean).join(" · "));
  return (
    <span className="al-who">
      <Avatar name={a.name || label} display={a.display} kind={a.kind} />
      <span className="al-who-text">
        <span className="wrap al-who-name" title={a.display ? `${label} (${a.name})` : label}>{breakable(label)}</span>
        {detail && <span className="muted al-who-sub">{detail}</span>}
        {token && <span className="muted al-who-token">{sentenceCase(via)}</span>}
      </span>
    </span>
  );
}

/** A time the way the table shows it: the date and the clock, and under it how long ago. */
export function When({ at, now, exact }: { at: number; now: number; exact?: boolean }) {
  const local = formatDateTime(at, { seconds: true, zoneName: true });
  const utc = formatDateTime(at, { zone: "UTC", seconds: true, zoneName: true });
  return (
    <time dateTime={new Date(at * 1000).toISOString()} title={`${local}\n${utc}`} className="al-when">
      <span className="al-when-abs">{formatDateTime(at, exact ? { seconds: true } : {})}</span>
      <span className="muted al-when-rel">{formatRelative(at, now)}</span>
    </time>
  );
}

// ---- A sentence of parts. Text is text: nothing here ever becomes markup.

export interface SentenceProps {
  row: LogRow;
  me: number | null;
  /** If given, an actor or a target in the sentence can be picked to see its history. */
  onPick?: (key: "actor" | "target" | "project", value: string) => void;
  /** Names as plain text, with no links: for a heading. */
  plain?: boolean;
  /** Columns beside the sentence: what one of them says is not said again. "page": the project's own page, which names it. */
  beside?: { actor: boolean; project: boolean | "page" };
}

export function Sentence({ row, me, onPick, plain, beside }: SentenceProps) {
  const actorEntity = row.message_parts.findIndex((p) => p.type === "entity" && p.kind === row.actor.kind && p.id === row.actor.id && (p.id !== null || p.kind !== "user"));
  const part = (p: MessagePart, i: number) => <Part key={i} part={p} row={row} me={me} isActor={i === actorEntity} onPick={onPick} plain={plain} />;
  let parts = row.message_parts, first = 0, last = parts.length;
  if (beside?.actor) {
    // "Ann signed in" is "Signed in"; "… was paused by Ann" ends before "by".
    const before = parts[actorEntity - 1];
    if (actorEntity === 0) first = 1;
    else if (actorEntity === last - 1 && before?.type === "text" && before.text.endsWith(" by ")) { last -= 1; parts = parts.map((p, i) => (i === actorEntity - 1 ? { type: "text", text: before.text.slice(0, -4) } : p)); }
  }
  const lead = parts[first];
  if (first && lead?.type === "text") parts = parts.map((p, i) => (i === first ? { type: "text", text: sentenceCase(lead.text.trimStart()) } : p));
  // "… of <project>" stays in the markup: a phone has no Project column and shows it (auditlog.css).
  const of = beside?.project && row.target?.kind !== "project"
    ? parts.findIndex((p, i) => { const q = parts[i - 1]; return p.type === "entity" && p.kind === "project" && p.id === row.project?.id && q?.type === "text" && q.text.endsWith(" of "); })
    : -1;
  return (
    <span className="al-sentence">
      {parts.map((p, i) => {
        if (i < first || i >= last || i === of) return null;
        if (i !== of - 1 || p.type !== "text") return part(p, i);
        return <Fragment key={i}>{p.text.slice(0, -4)}{beside?.project !== "page" && <span className="al-dup"> of {part(parts[of]!, of)}</span>}</Fragment>;
      })}
    </span>
  );
}

function Part({ part, row, me, isActor, onPick, plain }: { part: MessagePart; row: LogRow; me: number | null; isActor: boolean; onPick?: SentenceProps["onPick"]; plain?: boolean }) {
  if (part.type === "text") return <>{part.text}</>;
  if (part.type === "value") {
    if (part.kind === "role") return <span className="al-role">{sentenceCase(part.text)}</span>;
    return <span className={`al-val al-val-${part.kind}`}>{part.text}</span>;
  }
  const you = isActor && row.actor.kind === "user" && row.actor.id === me && me !== null;
  const label = you ? "You" : part.display || part.label;
  let key: "actor" | "target" | "project" | null = null;
  let value = "";
  if (isActor && part.id !== null && (part.kind === "user" || part.kind === "runner")) { key = "actor"; value = `${part.kind}:${part.id}`; }
  else if (isActor && (part.kind === "system" || part.kind === "anonymous")) { key = "actor"; value = part.kind; }
  else if (part.id !== null && part.kind === "project" && row.target?.kind !== "project" && row.project?.id === part.id) { key = "project"; value = String(part.id); }
  else if (part.id !== null && part.kind !== "system" && part.kind !== "anonymous") { key = "target"; value = `${part.kind}:${part.id}`; }
  const gone = !part.exists;
  // The address stays in reach where a name stands in for it.
  const renamed = part.current && part.current !== part.label ? `Now called ${part.current}` : "";
  const title = gone ? `${label} no longer exists` : [part.display ? part.label : "", renamed].filter(Boolean).join(". ") || undefined;
  if (onPick && key) {
    return (
      <button type="button" className={`al-ent${gone ? " al-gone" : ""}`} title={title}
        onClick={(e) => { e.stopPropagation(); onPick(key!, value); }}>
        {breakable(label)}
      </button>
    );
  }
  return part.link && !plain
    ? <a className="al-ent" href={part.link} title={title} onClick={(e) => e.stopPropagation()}>{breakable(label)}</a>
    : <span className={`al-ent${gone ? " al-gone" : ""}`} title={title}>{breakable(label)}</span>;
}

/** A button with a small panel under it, closed by a click outside or Escape. */
export function Menu({ icon, label, children }: { icon: string; label: string; children: ReactNode }) {
  const ref = useRef<HTMLDetailsElement>(null);
  const button = useRef<HTMLElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  usePlaced(open, button, panel);
  useEffect(() => {
    const away = (e: Event) => { if (ref.current?.open && !ref.current.contains(e.target as Node)) ref.current.open = false; };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape" && ref.current?.open) { ref.current.open = false; ref.current.querySelector("summary")?.focus(); } };
    document.addEventListener("click", away);
    document.addEventListener("keydown", esc);
    return () => { document.removeEventListener("click", away); document.removeEventListener("keydown", esc); };
  }, []);
  return (
    <details className={`al-menu al-${label.toLowerCase()}`} ref={ref} onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary ref={button} title={label}><Icon name={icon} /><span className="al-menu-label">{label}</span></summary>
      <div ref={panel} className="al-menu-pop menu-drop">{children}</div>
    </details>
  );
}
