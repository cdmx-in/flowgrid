// The frame around every signed-in page: a sidebar (the portal's navigation), a top bar (the theme, and
// the person's menu), and the page. The user portal and the admin portal are the same frame, drawn
// differently so that nobody mistakes which one they are in.
import { type KeyboardEvent, type ReactNode, type RefObject, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import type { Me } from "./api";
import { Logo } from "./art";
import { useNames } from "./entities";
import { adminNav, isActive, navFor, type NavItem, portals, userNav } from "./nav";
import { type Crumb, describe, type Portal } from "./routes";
import { toggleTheme, useTheme } from "./appearance";
import { ConfirmDialog } from "./dialog";
import { go, Link, onLeaveAsk, usePath } from "./ui";
import { avatarColour, displayName, fullName, initials, menuFor, type MenuItem, type Person, roleLabel } from "./user";

const Svg = ({ d }: { d: string }) => (
  <svg className="icon" viewBox="0 0 24 24" aria-hidden="true"><path d={d} /></svg>
);

/** A link in the sidebar. A page with its own security policy (`fullLoad`) is a plain link, so that the browser loads it. */
function NavLink({ item, on, children }: { item: NavItem; on: "page" | undefined; children: ReactNode }) {
  return item.fullLoad ? <a href={item.path} aria-current={on} title={item.label}>{children}</a> : <Link to={item.path} aria-current={on} title={item.label}>{children}</Link>;
}

/** A group of pages: a button that opens and shuts them. It is open while one of them is the page, and keeps what the person chose. */
function NavGroup({ item, path }: { item: NavItem; path: string }) {
  const active = isActive(item, path);
  const key = `flowgrid.nav.${item.id}`;
  const [open, setOpen] = useState(() => { try { return active || localStorage.getItem(key) === "open"; } catch { return active; } });
  useEffect(() => { if (active) setOpen(true); }, [active]);
  const toggle = (next: boolean) => {
    setOpen(next);
    try { localStorage.setItem(key, next ? "open" : "shut"); } catch { /* it is kept until the page is closed */ }
  };
  const sub = `nav-sub-${item.id}`;
  return (
    <div className={`group${active ? " active" : ""}`}>
      <button type="button" className="group-toggle" aria-expanded={open} aria-controls={sub} onClick={() => toggle(!open)}>
        <Svg d={item.icon} /><span className="nl">{item.label}</span>
        <svg className="chevron" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
      </button>
      {open && (
        <div className="sub" id={sub}>
          {item.children!.map((c) => <NavLink key={c.id} item={c} on={isActive(c, path) ? "page" : undefined}><Svg d={c.icon} /><span className="nl">{c.label}</span></NavLink>)}
        </div>
      )}
    </div>
  );
}

function NavLinks({ items, path }: { items: NavItem[]; path: string }) {
  let last = "";
  return items.flatMap((item) => {
    const label = item.section && item.section !== last ? [<p key={`s-${item.section}`} className="nav-label">{item.section}</p>] : [];
    last = item.section ?? last;
    return [...label, item.children
      ? <NavGroup key={item.id} item={item} path={path} />
      : <NavLink key={item.id} item={item} on={isActive(item, path) ? "page" : undefined}><Svg d={item.icon} /><span className="nl">{item.label}</span></NavLink>];
  });
}

/** A person's picture over their initials: the initials are what is seen while it loads, when there is none, and when it fails.
 *  The colour follows the address, so that a change of name does not change it. */
export function Avatar({ user, large }: { user: Person; large?: boolean }) {
  const [broken, setBroken] = useState("");
  const src = user.avatar && user.avatar !== broken ? user.avatar : "";
  return (
    <span className={`avatar av${avatarColour(user.email)}${large ? " large" : ""}`} aria-hidden="true">
      {initials(displayName(user))}
      {/* `loaded` covers the initials, which a picture with a clear background would otherwise show through. */}
      {src && <img key={src} src={src} alt="" onLoad={(e) => e.currentTarget.classList.add("loaded")} onError={() => setBroken(src)} />}
    </span>
  );
}

const SUN = "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8ZM12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2";
const MOON = "M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5Z";

function ThemeButton() {
  const next = useTheme().shown === "dark" ? "light" : "dark";
  const name = `Switch to ${next} mode`;
  return (
    <button type="button" className="ghost theme" aria-label={name} title={name} onClick={toggleTheme}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d={next === "light" ? SUN : MOON} /></svg>
    </button>
  );
}

/** The person: an avatar and a name, and a menu of what they may do. Arrow keys, Home, End, Esc and Tab as in a desktop menu. */
function UserMenu({ me, portal, onLogout }: { me: Me; portal: Portal; onLogout: () => void }) {
  const path = usePath();
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const start = useRef<"first" | "last">("first");
  const items = menuFor(me, portal);
  const entries = () => [...(wrap.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [])];

  useEffect(() => setOpen(false), [path]);
  useEffect(() => {
    if (!open) return;
    const all = entries();
    (start.current === "last" ? all[all.length - 1] : all[0])?.focus();
    const away = (e: PointerEvent) => { if (!wrap.current?.contains(e.target as Node)) setOpen(false); };
    addEventListener("pointerdown", away);
    return () => removeEventListener("pointerdown", away);
  }, [open]);

  const close = () => { setOpen(false); button.current?.focus(); };
  const choose = (item: MenuItem) => {
    setOpen(false);
    if (item.logout) onLogout();
    else if (item.to) go(item.to);
  };
  const inMenu = (e: KeyboardEvent) => {
    const all = entries();
    const at = all.indexOf(document.activeElement as HTMLElement);
    if (e.key === "ArrowDown") all[(at + 1) % all.length]?.focus();
    else if (e.key === "ArrowUp") all[(at - 1 + all.length) % all.length]?.focus();
    else if (e.key === "Home") all[0]?.focus();
    else if (e.key === "End") all[all.length - 1]?.focus();
    else if (e.key === "Escape") close();
    // Tab leaves the menu closed, and goes on from the button.
    else if (e.key === "Tab") { setOpen(false); button.current?.focus(); return; }
    else return;
    e.preventDefault();
  };
  const onButton = (e: KeyboardEvent) => {
    if (open || (e.key !== "ArrowDown" && e.key !== "ArrowUp")) return;
    start.current = e.key === "ArrowUp" ? "last" : "first";
    setOpen(true);
    e.preventDefault();
  };
  return (
    <div className="user-menu" ref={wrap}>
      <button ref={button} id="user-button" type="button" className="ghost user-btn" aria-haspopup="menu" aria-expanded={open}
        title={fullName(me)} aria-label={`${displayName(me)} ${roleLabel(me)} account menu`} aria-controls={open ? "user-menu-list" : undefined} onKeyDown={onButton}
        onClick={() => { start.current = "first"; setOpen(!open); }}>
        <Avatar user={me} />
        <span className="user-name">{displayName(me)}</span>
        <span className="badge">{roleLabel(me)}</span>
      </button>
      {open && (
        <div className="menu-panel" onKeyDown={inMenu}>
          <div className="menu-head">
            <Avatar user={me} large />
            <div><strong className="wrap">{displayName(me)}</strong>{me.name && <span className="muted wrap">{me.email}</span>}<span className="badge">{roleLabel(me)}</span></div>
          </div>
          <div role="menu" id="user-menu-list" aria-labelledby="user-button">
            {items.map((item, i) => item === "divider"
              ? <div key={i} role="separator" className="menu-sep" />
              : <button key={item.id} type="button" role="menuitem" tabIndex={-1} className="menu-item" onClick={() => choose(item)}>{item.label}</button>)}
          </div>
        </div>
      )}
    </div>
  );
}

/** Where the page is: Projects > api-server > Run #42. Long names are cut, with the whole name as the tooltip; a small screen keeps the last two levels. */
function Breadcrumbs({ crumbs }: { crumbs: Crumb[] }) {
  return (
    <nav className="crumbs" aria-label="Breadcrumb">
      <ol>
        {crumbs.map((c, i) => (
          <li key={i}>
            {i < crumbs.length - 1 && c.to
              ? <Link to={c.to} title={c.label}>{c.label}</Link>
              : <span title={c.label} aria-current={i === crumbs.length - 1 ? "page" : undefined}>{c.label}</span>}
          </li>
        ))}
      </ol>
    </nav>
  );
}

function TopBar({ me, portal, open, menu, crumbs, onMenu, onLogout }: {
  me: Me; portal: Portal; open: boolean; menu: RefObject<HTMLButtonElement | null>; crumbs: Crumb[]; onMenu: () => void; onLogout: () => void;
}) {
  // One level is the page's own heading: a trail is only worth drawing from two.
  const trail = crumbs.length > 1;
  return (
    <header className={"topbar" + (portal === "admin" ? " admin" : "") + (trail ? " has-crumbs" : "")}>
      <button ref={menu} type="button" className="ghost menu-btn" aria-label="Open menu" aria-expanded={open} aria-controls="sidebar" onClick={onMenu}>
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h16" /></svg>
      </button>
      <Link to="/" className="brand-mini"><Logo /><span>Flowgrid</span></Link>
      {trail && <Breadcrumbs crumbs={crumbs} />}
      <div className="topbar-end">
        <ThemeButton />
        <UserMenu me={me} portal={portal} onLogout={onLogout} />
      </div>
    </header>
  );
}

export function Shell({ me, path, portal, version, onLogout, children }: {
  me: Me; path: string; portal: Portal; version?: string; onLogout: () => void; children: ReactNode;
}) {
  // On a small screen the sidebar is a drawer, opened from the top bar.
  const [open, setOpen] = useState(false);
  const menu = useRef<HTMLButtonElement>(null);
  const side = useRef<HTMLDivElement>(null);
  // Flushed first: the page is inert while the drawer is open, and nothing inert takes focus.
  const close = (refocus: boolean) => { flushSync(() => setOpen(false)); if (refocus) menu.current?.focus(); };
  useEffect(() => setOpen(false), [path]);
  // In a short window the sidebar scrolls: the current page's link is brought into sight. A frame later, when its group is open.
  useEffect(() => {
    const frame = requestAnimationFrame(() => side.current?.querySelector("nav:not(.switch) a[aria-current]")?.scrollIntoView({ block: "nearest" }));
    return () => cancelAnimationFrame(frame);
  }, [path]);
  useEffect(() => {
    if (!open) return;
    side.current?.querySelector<HTMLElement>("nav a[aria-current], nav a, nav summary")?.focus();
    const key = (e: globalThis.KeyboardEvent) => { if (e.key === "Escape") close(true); };
    const wide = matchMedia("(min-width: 56.01rem)");
    const grew = () => { if (wide.matches) setOpen(false); };
    addEventListener("keydown", key);
    wide.addEventListener("change", grew);
    return () => { removeEventListener("keydown", key); wide.removeEventListener("change", grew); };
  }, [open]);

  // Leaving a page with unsaved work asks first, in a dialog.
  const [leave, setLeave] = useState<(() => void) | null>(null);
  useEffect(() => onLeaveAsk((proceed) => setLeave(() => proceed)), []);
  // The title follows the page, a screen reader is told when the page changes, and focus has somewhere to be.
  const names = useNames();
  const { title, crumbs } = describe(path, names);
  const [said, setSaid] = useState("");
  useEffect(() => { document.title = title ? `${title} · Flowgrid` : "Flowgrid"; }, [title]);
  useEffect(() => {
    setSaid("");
    const t = setTimeout(() => {
      setSaid(document.title);
      if (!document.activeElement || document.activeElement === document.body) document.getElementById("main")?.focus({ preventScroll: true });
    }, 300);
    return () => clearTimeout(t);
  }, [path]);

  const admin = portal === "admin";
  // The ambient background is cooler in the admin portal (ambient.css reads this).
  useEffect(() => {
    document.documentElement.dataset.portal = portal;
    return () => { delete document.documentElement.dataset.portal; };
  }, [portal]);
  return (
    <>
      <a className="skip" href="#main">Skip to content</a>
      <div className="sr" role="status" aria-live="polite">{said}</div>
      <div ref={side} id="sidebar" className={"side" + (admin ? " admin" : "")} data-open={open || undefined}>
        <div className="side-head">
          <Link to="/" className="brand"><Logo /><span>Flowgrid<small>CI / CD</small></span></Link>
          {admin && <span className="portal-chip">Admin</span>}
          <button type="button" className="ghost menu-close" aria-label="Close menu" onClick={() => close(true)}>
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18" /></svg>
          </button>
        </div>
        {portals(me).length > 0 && (
          <nav className="switch" aria-label="Portal">
            {portals(me).map((p) => <Link key={p.id} to={p.path} aria-current={p.id === portal ? "page" : undefined}>{p.label}</Link>)}
          </nav>
        )}
        <nav aria-label={admin ? "Admin" : "Main"}><NavLinks items={navFor(admin ? adminNav : userNav, me)} path={path} /></nav>
        <div className="side-foot"><Link to="/help">Help</Link><Link to="/help/api">API</Link>{version && <span className="side-version" title="The version of this server">Flowgrid {version}</span>}</div>
      </div>
      {open && <div className="scrim" onClick={() => close(false)} />}
      <ConfirmDialog open={!!leave} onClose={() => setLeave(null)} title="Leave without saving?" tone="danger" confirm="Leave" onConfirm={() => { const go = leave; setLeave(null); go?.(); }}>
        <p>You have changes that are not saved. If you leave now they are lost.</p>
      </ConfirmDialog>
      <div className="shell" inert={open || undefined}>
        <TopBar me={me} portal={portal} open={open} menu={menu} crumbs={crumbs} onMenu={() => setOpen(!open)} onLogout={onLogout} />
        {children}
      </div>
    </>
  );
}
