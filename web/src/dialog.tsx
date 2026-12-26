// A dialog on the browser's own <dialog>: showModal() gives the focus trap, Esc, and an inert page behind it.
// The same code is a drawer (a panel on the right, the whole width on a small screen) with `drawer`.
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { sentence } from "./art";

export interface DialogProps {
  open: boolean;
  onClose: () => void;
  title: string;
  size?: "sm" | "md" | "lg" | "xl";
  drawer?: boolean;
  children: ReactNode;
  /** The actions: a sticky bar under the body. */
  footer?: ReactNode;
  /** Working: the dialog cannot be closed, and the actions should be disabled by their owner. */
  busy?: boolean;
  /** Shown above the footer, where it cannot scroll away. */
  error?: string;
  /** Unsaved input: a click on the backdrop then does not close the dialog. */
  dirty?: boolean;
}

/** Whatever has `data-autofocus` gets the focus when the dialog opens; else the first field, else the close button. */
export function Dialog({ open, onClose, title, size = "md", drawer, children, footer, busy, error, dirty }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const id = useId();
  const [asking, setAsking] = useState(false);
  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (open && !d.open) {
      opener.current = document.activeElement as HTMLElement | null;
      d.showModal();
      const first = d.querySelector<HTMLElement>("[data-autofocus]") ?? d.querySelector<HTMLElement>(".dialog-body input, .dialog-body select, .dialog-body textarea");
      first?.focus();
    } else if (!open && d.open) {
      d.close();
      // The page gives the focus back to what opened the dialog, if that is still there.
      if (opener.current?.isConnected) opener.current.focus();
      setAsking(false);
    }
  }, [open]);
  // Esc, the close button and the browser's own close all come here. Never while working; with unsaved input, ask first.
  const request = () => {
    if (busy) return;
    if (dirty) setAsking(true); else onClose();
  };
  return (
    <dialog
      ref={ref} className={`dialog ${size}${drawer ? " drawer" : ""}`} aria-labelledby={id} {...{ closedby: busy ? "none" : "any" }}
      onCancel={(e) => { e.preventDefault(); request(); }}
      onClick={(e) => { if (e.target === ref.current && !dirty && !busy) onClose(); }}
      onClose={() => {
        // The browser closed it by itself (a second Esc does that): it is only closed if it was meant to be.
        if (!open) return;
        ref.current?.showModal();
        request();
      }}
    >
      {open && (
        <div className="dialog-card">
          <header className="dialog-head">
            <h2 id={id}>{title}</h2>
            <button type="button" className="ghost dialog-x" aria-label="Close" disabled={busy} onClick={request}>
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18" /></svg>
            </button>
          </header>
          <div className="dialog-body">{children}</div>
          {error && <p className="alert dialog-error" role="alert">{sentence(error)}</p>}
          {footer && <footer className="dialog-foot">{footer}</footer>}
          {asking && (
            <ConfirmDialog open onClose={() => setAsking(false)} title="Discard your changes?" tone="danger" confirm="Discard" onConfirm={() => { setAsking(false); onClose(); }}>
              <p>What is in this window is not saved. If you close it now, it is lost.</p>
            </ConfirmDialog>
          )}
        </div>
      )}
    </dialog>
  );
}

export const Drawer = (props: Omit<DialogProps, "drawer">) => <Dialog {...props} drawer />;

/**
 * Asks before something that cannot be undone. `tone="danger"` for a destructive one; `requireText` makes the person
 * type that text (a name) before the button works. This is what every "Are you sure?" in the app uses.
 */
export function ConfirmDialog({ open, title, children, confirm = "Confirm", keep = "Cancel", tone = "default", requireText, busy, error, onConfirm, onClose }: {
  open: boolean; title: string; children: ReactNode; confirm?: string; keep?: string; tone?: "default" | "danger"; requireText?: string;
  busy?: boolean; error?: string; onConfirm: () => void; onClose: () => void;
}) {
  const [typed, setTyped] = useState("");
  useEffect(() => { if (!open) setTyped(""); }, [open]);
  const ready = !requireText || typed === requireText;
  return (
    <Dialog open={open} onClose={onClose} title={title} size="sm" busy={busy} error={error} dirty={!!typed}
      footer={<>
        <button type="button" data-autofocus={requireText ? undefined : ""} disabled={busy} onClick={onClose}>{keep}</button>
        <button type="button" className={tone === "danger" ? "danger solid" : "primary"} disabled={busy || !ready} onClick={onConfirm}>{busy ? "Working…" : confirm}</button>
      </>}>
      <div className="stack">
        {children}
        {requireText && (
          <label><span>Type <strong>{requireText}</strong> to confirm</span>
            <input data-autofocus value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} />
          </label>
        )}
      </div>
    </Dialog>
  );
}
