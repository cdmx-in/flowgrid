// Routing, data loading and the few shared pieces.
import { type CSSProperties, type FormEvent, type MouseEvent, type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { EmptyIcon, Spinner } from "./art";
import { api } from "./api";

let unsaved = false;
const warn = (e: BeforeUnloadEvent) => e.preventDefault();
/** While `dirty`, leaving the page asks first. Returns the way to stop asking. */
export function guardLeaving(dirty: boolean): () => void {
  unsaved = dirty;
  if (dirty) addEventListener("beforeunload", warn);
  else removeEventListener("beforeunload", warn);
  return () => { guardLeaving(false); };
}

export function go(path: string, replace = false) {
  if (unsaved && !confirm("Leave without saving your changes?")) return;
  guardLeaving(false);
  const show = () => {
    history[replace ? "replaceState" : "pushState"](null, "", path);
    flushSync(() => dispatchEvent(new PopStateEvent("popstate")));
    scrollTo(0, 0);
  };
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (document.startViewTransition && !reduced) document.startViewTransition(show);
  else show();
}

export function usePath() {
  const [path, setPath] = useState(location.pathname);
  useEffect(() => {
    const changed = () => setPath(location.pathname);
    addEventListener("popstate", changed);
    return () => removeEventListener("popstate", changed);
  }, []);
  return path;
}

export function Link({ to, children, ...rest }: { to: string; children: ReactNode; className?: string; "aria-current"?: "page" }) {
  const click = (e: MouseEvent) => {
    if (e.button || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    go(to);
  };
  return <a href={to} onClick={click} {...rest}>{children}</a>;
}

/** Loads `path`, and again every `every` ms while the page is visible. */
export function useData<T>(path: string, every = 0) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState("");
  const current = useRef(path);
  current.current = path;
  const reload = useCallback(async () => {
    try {
      const got = await api<T>(path);
      if (current.current === path) { setData(got); setError(""); }
    } catch (e) {
      if (current.current === path) setError((e as Error).message);
    }
  }, [path]);
  useEffect(() => {
    reload();
    if (!every) return;
    const timer = setInterval(() => document.hidden || reload(), every);
    return () => clearInterval(timer);
  }, [reload, every]);
  return { data, error, reload };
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
  return { busy, error, run };
}

export const fields = (e: FormEvent<HTMLFormElement>) => {
  e.preventDefault();
  return Object.fromEntries(new FormData(e.currentTarget)) as Record<string, string>;
};

export const Alert = ({ children }: { children: ReactNode }) =>
  children ? <p className="alert" role="alert">{children}</p> : null;

export function Loading({ error }: { error: string }) {
  return error
    ? <Empty title="Could not load this page"><span role="alert">{error}</span>. <Link to="/">Back to your projects</Link></Empty>
    : <Spinner />;
}

export function Empty({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="empty">
      <EmptyIcon />
      <h3>{title}</h3>
      <p>{children}</p>
    </div>
  );
}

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
