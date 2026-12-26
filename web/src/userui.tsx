// Small pieces shared by the user pages (home, account, help).
import { type ReactNode, useEffect, useState } from "react";
import { sentence } from "./art";
import { stateView } from "./jobs-logic";
import { ConfirmDialog } from "./dialog";
import type { Runner } from "./api";
import { canBuild } from "./stats";
import { Link, useData } from "./ui";

/** Where the admin portal lives. */
export const ADMIN_PORTAL = "/mgmt";

/** Re-renders every `ms` while `on` and the page is visible. Gives the time of the last tick. */
export function useTick(on: boolean, ms = 1000): number {
  const [time, setTime] = useState(() => Date.now());
  useEffect(() => {
    if (!on) return;
    const tick = () => { if (!document.hidden) setTime(Date.now()); };
    const timer = setInterval(tick, ms);
    document.addEventListener("visibilitychange", tick);
    return () => { clearInterval(timer); document.removeEventListener("visibilitychange", tick); };
  }, [on, ms]);
  return time;
}

/** One run in a history strip: a shape, a colour, and words for those who cannot see either. */
export function Mark({ state, label }: { state: string; label: string }) {
  const path = stateView(state).icon;
  return (
    <li className={`mark s-${state}`} title={label}>
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d={path} /></svg>
      <span className="sr">{label}</span>
    </li>
  );
}

/** A grey block where text will be, so that the page does not jump when it arrives. */
export const Skel = ({ className = "" }: { className?: string }) => <span className={`skel ${className}`} aria-hidden="true" />;

/** The page could not load. It says why, and the button asks again. */
export function Failed({ what, message, retry }: { what: string; message: string; retry: () => void }) {
  return (
    <div className="u-failed" role="alert">
      <h2>Could not load {what}</h2>
      <p className="wrap">{sentence(message)}</p>
      <button type="button" className="primary" onClick={retry}>Try again</button>
    </div>
  );
}

/** A named section of a page. */
export function Section({ id, title, aside, children }: { id: string; title: ReactNode; aside?: ReactNode; children: ReactNode }) {
  return (
    <section aria-labelledby={id} className="u-section">
      <div className="u-head"><h2 id={id} tabIndex={-1}>{title}</h2>{aside}</div>
      {children}
    </section>
  );
}

/**
 * Whether any runner can build, given to what is inside: `undefined` until the server has said.
 * Only an admin may ask about runners, so this is drawn for one.
 */
export function Builders({ children }: { children: (builds: boolean | undefined) => ReactNode }) {
  const runners = useData<Runner[]>("/runners", 5000);
  return children(runners.data && canBuild(runners.data));
}

/** For an admin, in the place of the all-clear: nothing else on the page would say that no build can start. */
export const NoBuilderWarning = () => (
  <p id="no-builder" className="notice warn" role="status">No runner can build, so no build will start. <Link to={`${ADMIN_PORTAL}/runners`}>Add a runner</Link></p>
);

/** A button that asks before it acts, in a dialog (never `window.confirm`). */
export function ConfirmAction({ label, question, confirm, busy, onConfirm }: {
  label: string; question: string; confirm: string; busy: boolean; onConfirm: () => void;
}) {
  const [ask, setAsk] = useState(false);
  return (
    <div className="after">
      <button type="button" onClick={() => setAsk(true)}>{label}</button>
      <ConfirmDialog open={ask} title={label} tone="danger" confirm={confirm} busy={busy} onClose={() => setAsk(false)}
        onConfirm={() => { onConfirm(); setAsk(false); }}>
        <p>{question}</p>
      </ConfirmDialog>
    </div>
  );
}
