// A button that opens a menu of actions (role="menu"): arrow keys, Home, End, Esc, Tab, and a click outside, as in a desktop menu.
import { type KeyboardEvent, type ReactNode, useEffect, useId, useRef, useState } from "react";

export interface MenuEntry {
  id: string;
  label: string;
  run: () => void;
  tone?: "danger";
  /** Why it cannot be done now. The entry stays, greyed, and says why in a tooltip. */
  disabled?: string | false;
}

export function MenuButton({ label, entries, className = "", children }: { label: string; entries: (MenuEntry | "divider")[]; className?: string; children?: ReactNode }) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const id = useId();
  const items = () => [...(wrap.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [])];
  useEffect(() => {
    if (!open) return;
    items()[0]?.focus();
    const away = (e: PointerEvent) => { if (!wrap.current?.contains(e.target as Node)) setOpen(false); };
    addEventListener("pointerdown", away);
    return () => removeEventListener("pointerdown", away);
  }, [open]);
  const close = () => { setOpen(false); button.current?.focus(); };
  const keys = (e: KeyboardEvent) => {
    const all = items(), at = all.indexOf(document.activeElement as HTMLElement);
    if (e.key === "ArrowDown") all[(at + 1) % all.length]?.focus();
    else if (e.key === "ArrowUp") all[(at - 1 + all.length) % all.length]?.focus();
    else if (e.key === "Home") all[0]?.focus();
    else if (e.key === "End") all[all.length - 1]?.focus();
    else if (e.key === "Escape") close();
    else if (e.key === "Tab") { setOpen(false); button.current?.focus(); return; }
    else return;
    e.preventDefault();
  };
  return (
    <div className="menu-wrap" ref={wrap} onClick={(e) => e.stopPropagation()}>
      <button ref={button} type="button" className={`ghost kebab ${className}`} aria-haspopup="menu" aria-expanded={open} aria-controls={open ? id : undefined} aria-label={label}
        onClick={() => setOpen(!open)} onKeyDown={(e) => { if (!open && (e.key === "ArrowDown" || e.key === "ArrowUp")) { setOpen(true); e.preventDefault(); } }}>
        {children ?? <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 6h.01M12 12h.01M12 18h.01" /></svg>}
      </button>
      {open && (
        <div className="menu-panel small" id={id} role="menu" aria-label={label} onKeyDown={keys}>
          {entries.map((e, i) => e === "divider"
            ? <div key={i} role="separator" className="menu-sep" />
            : <button key={e.id} type="button" role="menuitem" tabIndex={-1} className={`menu-item${e.tone ? ` ${e.tone}` : ""}`} aria-disabled={e.disabled ? true : undefined} title={e.disabled || undefined}
                onClick={() => { if (e.disabled) return; setOpen(false); button.current?.focus(); e.run(); }}>{e.label}</button>)}
        </div>
      )}
    </div>
  );
}
