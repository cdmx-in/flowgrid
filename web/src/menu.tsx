// A button that opens a menu of actions (role="menu"): arrow keys, Home, End, Esc, Tab, and a click outside, as in a desktop menu.
import { type KeyboardEvent, type ReactNode, type RefObject, useEffect, useId, useLayoutEffect, useRef, useState } from "react";

export interface MenuEntry {
  id: string;
  label: string;
  run: () => void;
  tone?: "danger";
  /** Why it cannot be done now. The entry stays, greyed, and says why in a tooltip. */
  disabled?: string | false;
}

/**
 * Puts a panel that drops from a button (class `menu-drop`) where all of it is seen: under the button, or over it where
 * there is more room, and never past an edge of the screen. It is `position: fixed`, so a card that clips what is in it
 * (the table) does not cut it off. It is placed by its right edge unless that would push it off the left.
 */
export function usePlaced(open: boolean, anchor: RefObject<HTMLElement | null>, panel: RefObject<HTMLElement | null>) {
  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const a = anchor.current, p = panel.current;
      if (!a || !p) return;
      const r = a.getBoundingClientRect(), vw = document.documentElement.clientWidth, vh = innerHeight;
      const below = vh - r.bottom - 12, above = r.top - 12;
      const up = p.scrollHeight + 2 > below && above > below;
      const height = Math.min(p.scrollHeight + 2, up ? above : below);
      p.style.setProperty("--drop-left", `${Math.max(8, Math.min(r.right - p.offsetWidth, vw - p.offsetWidth - 8))}px`);
      p.style.setProperty("--drop-top", `${up ? r.top - 4 - height : r.bottom + 4}px`);
      p.style.setProperty("--drop-max", `${up ? above : below}px`);
    };
    place();
    addEventListener("resize", place);
    addEventListener("scroll", place, true);
    return () => { removeEventListener("resize", place); removeEventListener("scroll", place, true); };
  }, [open]);
}

export function MenuButton({ label, entries, className = "", children }: { label: string; entries: (MenuEntry | "divider")[]; className?: string; children?: ReactNode }) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const id = useId();
  usePlaced(open, button, panel);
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
        <div ref={panel} className="menu-panel small menu-drop" id={id} role="menu" aria-label={label} onKeyDown={keys}>
          {entries.map((e, i) => e === "divider"
            ? <div key={i} role="separator" className="menu-sep" />
            : <button key={e.id} type="button" role="menuitem" tabIndex={-1} className={`menu-item${e.tone ? ` ${e.tone}` : ""}`} aria-disabled={e.disabled ? true : undefined} title={e.disabled || undefined}
                onClick={() => { if (e.disabled) return; setOpen(false); button.current?.focus(); e.run(); }}>{e.label}</button>)}
        </div>
      )}
    </div>
  );
}
