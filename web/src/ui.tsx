// Routing, data loading and the few shared pieces.
import { type CSSProperties, type FormEvent, type MouseEvent, type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { EmptyIcon, Spinner } from "./art";
import { api, ApiError } from "./api";
import { buildQuery, entityPath, match, needsFullLoad, parseQuery, split } from "./routes";

// ---- leaving a page with unsaved work

let explicit = false;
const touched = new Set<HTMLFormElement>();
const dirty = () => {
  for (const form of touched) if (!form.isConnected) touched.delete(form);
  return explicit || touched.size > 0;
};
// Asked at the moment of leaving, so that a form that was cleaned in the meantime does not stop anyone.
addEventListener("beforeunload", (e) => { if (dirty()) e.preventDefault(); });
/** While `on`, leaving the page asks first. Returns the way to stop asking. Saying `false` forgets every form too. */
export function guardLeaving(on: boolean): () => void {
  explicit = on;
  if (!on) touched.clear();
  return () => { guardLeaving(false); };
}
// A form that has been typed in and not sent is unsaved work, so that no page has to remember to ask.
// A form that is only a filter says `data-clean`.
const formOf = (e: Event) => (e.target instanceof Element ? e.target.closest("form") : null);
document.addEventListener("input", (e) => {
  const form = formOf(e);
  if (form && form.dataset.clean === undefined) touched.add(form);
}, true);
for (const event of ["submit", "reset"]) {
  document.addEventListener(event, (e) => { const form = formOf(e); if (form) touched.delete(form); }, true);
}

// ---- moving between pages

// Scroll is kept per history entry. Going back puts the page where it was, going forward to a new page starts at the top.
if ("scrollRestoration" in history) history.scrollRestoration = "manual";
let saving: ReturnType<typeof setTimeout>;
addEventListener("scroll", () => {
  clearTimeout(saving);
  saving = setTimeout(() => history.replaceState({ y: scrollY }, ""), 120);
}, { passive: true });
function restore(y: number) {
  // The page may still be loading: wait for it to be tall enough, but not for ever.
  let frames = 0;
  const step = () => {
    if (!y || document.documentElement.scrollHeight >= y + innerHeight || ++frames > 40) scrollTo(0, y);
    else requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}
addEventListener("popstate", (e) => { if (!(e.state && e.state.synthetic)) restore(history.state?.y ?? 0); });

let askLeave: ((proceed: () => void) => void) | null = null;
/** The shell says how to ask "Leave without saving?": it shows a dialog and calls `proceed` if the answer is yes. */
export function onLeaveAsk(ask: (proceed: () => void) => void): () => void {
  askLeave = ask;
  return () => { if (askLeave === ask) askLeave = null; };
}

/**
 * Go to `to` (a path, with its query) with the History API: no reload. `replace` does not add a history
 * entry. `scroll: false` stays where it is, for a change of query on the same page.
 */
export function navigate(to: string, opts: { replace?: boolean; scroll?: boolean } = {}) {
  const leaving = split(to).path !== location.pathname;
  // Unsaved work: the shell asks (a dialog), and comes back here once the person has said to leave.
  if (leaving && dirty() && askLeave) { askLeave(() => { guardLeaving(false); navigate(to, opts); }); return; }
  if (leaving) guardLeaving(false);
  // A page with its own security policy is loaded, not swapped in: the policy belongs to the document.
  if (leaving && needsFullLoad(to)) { if (opts.replace) location.replace(to); else location.assign(to); return; }
  const show = () => {
    history[opts.replace ? "replaceState" : "pushState"](null, "", to);
    flushSync(() => dispatchEvent(new PopStateEvent("popstate", { state: { synthetic: true } })));
    if (opts.scroll !== false) scrollTo(0, 0);
  };
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (document.startViewTransition && !reduced && leaving) document.startViewTransition(show);
  else show();
}
export const go = (path: string, replace = false) => navigate(path, { replace });

/** Where the page is: the path, and the query with its `?`. Renders again when either changes. */
export function useLocation() {
  const [at, setAt] = useState({ path: location.pathname, search: location.search });
  useEffect(() => {
    const changed = () => setAt((a) => (a.path === location.pathname && a.search === location.search ? a : { path: location.pathname, search: location.search }));
    addEventListener("popstate", changed);
    return () => removeEventListener("popstate", changed);
  }, []);
  return at;
}
export const usePath = () => useLocation().path;
/** The params of the current route: `{ id: "42" }` on /runs/42, decoded. */
export const useParams = () => match(useLocation().path).params;

type Patch = Record<string, string | undefined>;
/** The query of the page, and a way to change some of it. A change replaces the history entry and keeps the scroll. */
export function useQuery(): [Record<string, string>, (patch: Patch, opts?: { replace?: boolean }) => void] {
  const { path, search } = useLocation();
  const set = useCallback((patch: Patch, opts?: { replace?: boolean }) =>
    navigate(path + buildQuery({ ...parseQuery(location.search), ...patch }), { replace: opts?.replace ?? true, scroll: false }), [path]);
  return [parseQuery(search), set];
}
/** One value kept in the URL, for a filter or a tab: `?state=failed`. The default is not written, so it never clutters the address. */
export function useQueryState(key: string, fallback = ""): [string, (value: string) => void] {
  const [query, set] = useQuery();
  return [query[key] ?? fallback, (value) => set({ [key]: value === fallback ? undefined : value })];
}

/**
 * A real `<a href>`: middle click, ctrl or cmd click and "open in a new tab" work. A plain click uses the
 * History API. `current` marks it (with aria-current) while the page is it ("exact") or below it ("prefix").
 */
export function Link({ to, children, current, ...rest }: {
  to: string; children: ReactNode; className?: string; title?: string; current?: "exact" | "prefix"; "aria-current"?: "page";
}) {
  const here = usePath();
  const click = (e: MouseEvent) => {
    if (e.defaultPrevented || e.button || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || needsFullLoad(to)) return;
    e.preventDefault();
    navigate(to);
  };
  const dest = split(to).path;
  const on = current === "exact" ? here === dest : current === "prefix" ? here === dest || here.startsWith(dest === "/" ? "/" : dest + "/") : false;
  const { "aria-current": given, ...other } = rest;
  return <a href={to} onClick={click} aria-current={given ?? (on ? "page" : undefined)} {...other}>{children}</a>;
}

/** The link to a thing, wherever its name is shown: one mapping from kind to address (routes.ts). */
export function EntityLink({ type, id, children, className }: { type: string; id: string | number; children: ReactNode; className?: string }) {
  const to = entityPath(type, id);
  return to ? <Link to={to} className={className}>{children}</Link> : <>{children}</>;
}

/** Loads `path`, and again every `every` ms while the page is visible. */
export function useData<T>(path: string, every = 0) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState("");
  const [status, setStatus] = useState(0);
  const current = useRef(path);
  current.current = path;
  const reload = useCallback(async () => {
    try {
      const got = await api<T>(path);
      if (current.current === path) { setData(got); setError(""); setStatus(0); }
    } catch (e) {
      if (current.current === path) { setError((e as Error).message); setStatus(e instanceof ApiError ? e.status : 0); }
    }
  }, [path]);
  useEffect(() => {
    reload();
    if (!every) return;
    const timer = setInterval(() => document.hidden || reload(), every);
    return () => clearInterval(timer);
  }, [reload, every]);
  return { data, error, status, reload };
}

/** A button or form action: busy while it runs, and says why it failed. */
export function useAction() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setError("");
    try {
      await work();
    } catch (e) {
      setError((e as Error).message);
    }
    setBusy(false);
  };
  /** Forget a failure that was shown and dealt with. */
  const reset = () => setError("");
  return { busy, error, run, reset };
}

export const fields = (e: FormEvent<HTMLFormElement>) => {
  e.preventDefault();
  return Object.fromEntries(new FormData(e.currentTarget)) as Record<string, string>;
};

/** An error. It scrolls into view: the button that caused it may be a screen away from where it is drawn. */
export function Alert({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLParagraphElement>(null);
  useEffect(() => { if (children) ref.current?.scrollIntoView({ block: "nearest" }); }, [children]);
  return children ? <p ref={ref} className="alert" role="alert">{children}</p> : null;
}

/** A label has one colour wherever it is shown: picked by its name from the eight of style.css (.lbl-0 to .lbl-7). */
export function labelClass(name: string) {
  let h = 2166136261; // FNV-1a
  for (const c of name) h = Math.imul(h ^ c.codePointAt(0)!, 16777619) >>> 0;
  return `lbl lbl-${h % 8}`;
}

/** "linux,gpu" as "linux, gpu", so that a long list wraps between labels and not inside one. */
export const labelList = (labels: string) => labels.split(",").join(", ");

/** A page the server said no to. A page that is not there and one that is not yours look the same on purpose. */
export const NoAccess = () => (
  <>
    <Title>Not found or no access</Title>
    <Empty title="Not found, or you have no access">The page does not exist, or you may not see it. <Link to="/projects">Back to your projects</Link></Empty>
  </>
);

export function Loading({ error, status }: { error: string; status?: number }) {
  if (status === 403 || status === 404) return <NoAccess />;
  return error
    ? <Empty title="Could not load this page" action={<button type="button" onClick={() => location.reload()}>Try again</button>}>
      <span role="alert">{error}</span>. <Link to="/projects">Back to your projects</Link></Empty>
    : <Spinner />;
}

/**
 * Nothing to show: an icon, a title, a line of text, and the way forward in `action`. One rhythm for all of them (style.css).
 * `action` is never a primary button: the page already has its own, and two of them side by side is one too many.
 */
export function Empty({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="empty">
      <EmptyIcon />
      <h3>{title}</h3>
      {children && <p>{children}</p>}
      {action && <div className="empty-action">{action}</div>}
    </div>
  );
}

/** A `ref` for the current step of a `.stepper`: on a narrow screen the strip scrolls sideways until it is in sight. */
export const inStrip = (button: HTMLButtonElement | null) => {
  const item = button?.parentElement, strip = item?.parentElement;
  if (item && strip) strip.scrollLeft += item.getBoundingClientRect().left - strip.getBoundingClientRect().left - (strip.clientWidth - item.offsetWidth) / 2;
};

/** Position in a list, for the staggered entrance. */
export const nth = (i: number) => ({ "--i": Math.min(i, 12) }) as CSSProperties;

export function Title({ children, aside }: { children: ReactNode; aside?: ReactNode }) {
  const ref = useRef<HTMLHeadingElement>(null);
  // Move focus to the new page's heading, so keyboard and screen reader users land there.
  useEffect(() => ref.current?.focus({ preventScroll: true }), []);
  return (
    <header className="title">
      <h1 ref={ref} tabIndex={-1}>{children}</h1>
      {aside}
    </header>
  );
}
