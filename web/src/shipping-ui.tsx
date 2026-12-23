// Small pieces shared by the log shipping pages: a help disclosure, a result, a code block with
// a copy button, a state badge. Colour and shape are in shipping.css; none of it is inline.
import { type ReactNode, useRef, useState } from "react";
import { type Check, type Failure, failureTitle, type PieceState, pieceWord, type Plan } from "./shipping";
import "./shipping.css";

/** "Why am I doing this?" A native disclosure: it works from the keyboard and with a screen reader. */
export function Why({ children, title = "Why am I doing this?" }: { children: ReactNode; title?: string }) {
  return (
    <details className="why">
      <summary>{title}</summary>
      <div className="why-body">{children}</div>
    </details>
  );
}

/** A failure as it may be shown: the status, OpenSearch's error type, a short reason, what to try. */
export function FailureBox({ failure, title, soft }: { failure: Failure; title?: string; soft?: boolean }) {
  const detail = [failure.status ? `HTTP ${failure.status}` : "", failure.error_type, failure.reason].filter(Boolean).join(" · ");
  // `soft`: not an error of the page, only something that this account cannot do (yet).
  return (
    <div className={soft ? "notice result" : "alert result"} role={soft ? "status" : "alert"}>
      <strong>{title ?? failureTitle(failure.kind)}</strong>
      {detail && <code className="detail">{detail}</code>}
      <span>{failure.hint}</span>
    </div>
  );
}

/** A state as a shape and a word, so that it is never colour alone. */
export function Mark({ tone, children }: { tone: "ok" | "todo" | "warn" | "info" | "bad" | "off" | "busy"; children: ReactNode }) {
  return <span className={`ship-mark ship-mark-${tone}`}>{children}</span>;
}

const pieceTone: Record<PieceState, "ok" | "todo" | "warn" | "off"> = {
  up_to_date: "ok", missing: "todo", outdated: "warn", foreign: "warn", unknown: "off",
};

export const PieceMark = ({ state }: { state: PieceState }) => <Mark tone={pieceTone[state]}>{pieceWord[state]}</Mark>;

const checkTone = { ok: "ok", failed: "bad", unverified: "info", skipped: "off" } as const;
const checkWord = { ok: "OK", failed: "Failed", unverified: "Could not be verified", skipped: "Skipped" } as const;

export function Checks({ checks }: { checks: Check[] }) {
  return (
    <ul className="checks">
      {checks.map((c) => (
        <li key={c.name}>
          <Mark tone={checkTone[c.state]}>{checkWord[c.state]}</Mark>
          <span><strong>{c.name}</strong><span className="muted"> {c.detail}</span></span>
        </li>
      ))}
    </ul>
  );
}

/** Text to copy: a block, and a button that says when it worked. */
export function Code({ text, label, tall }: { text: string; label: string; tall?: boolean }) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(false), 2000);
    } catch { /* clipboard refused: the text can still be selected by hand */ }
  };
  return (
    <div className={tall ? "code tall" : "code"}>
      <div className="code-bar">
        <span className="muted">{label}</span>
        <button type="button" onClick={copy}>{copied ? "Copied" : "Copy"}</button>
      </div>
      <pre tabIndex={0} aria-label={label}>{text}</pre>
    </div>
  );
}

/** What changed, between what the cluster has and what would be sent. */
export function Changes({ plan }: { plan: Plan }) {
  if (!plan.changes.length) return null;
  return (
    <details className="why" open>
      <summary>What would change ({plan.changes.length})</summary>
      <ul className="changes">
        {plan.changes.map((c) => (
          <li key={c.path}><code>{c.path}</code> <span className="muted">{c.from}</span> <span aria-label="becomes">→</span> <strong>{c.to}</strong></li>
        ))}
      </ul>
    </details>
  );
}

export const Spin = ({ children }: { children: ReactNode }) => (
  <p className="busy" role="status"><span className="ring" aria-hidden="true" />{children}</p>
);
