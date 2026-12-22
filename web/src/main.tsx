import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/bricolage-grotesque/opsz.css";
import "@fontsource-variable/jetbrains-mono/wght.css";
import "./style.css";
import { api, type Session, whenSignedOut } from "./api";
import { Logo, Spinner, Tide } from "./art";
import { GithubPage, Login, ProjectPage, Projects, Runners, Setup } from "./pages";
import { RunPage } from "./run";
import { Alert, Empty, go, Link, useAction, usePath } from "./ui";

type Theme = "light" | "dark";
const preferred = (): Theme => matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
const theme = () => (localStorage.getItem("theme") as Theme | null) ?? preferred();
document.documentElement.dataset.theme = theme();

// Scenery rests when the page is hidden or nobody has touched it for a while.
let idle: ReturnType<typeof setTimeout>;
const still = (on: boolean) => document.documentElement.toggleAttribute("data-still", on);
function wake() {
  clearTimeout(idle);
  still(document.hidden);
  idle = setTimeout(() => still(true), 20_000);
}
for (const event of ["pointermove", "pointerdown", "keydown", "scroll", "visibilitychange"]) {
  addEventListener(event, wake, { passive: true, capture: true });
}
wake();

function ThemeButton() {
  const [now, setNow] = useState(theme);
  const next = now === "dark" ? "light" : "dark";
  return (
    <button className="theme" onClick={() => {
      document.documentElement.dataset.theme = next;
      localStorage.setItem("theme", next);
      setNow(next);
    }}>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d={next === "light"
          ? "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8ZM12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2"
          : "M20 14.5A8.5 8.5 0 0 1 9.500 4a8.500 8.500 0 1 0 10.500 10.500Z"} />
      </svg>
      <span className="sr">Switch to {next} theme</span>
    </button>
  );
}

function Page({ path }: { path: string }) {
  const id = path.match(/^\/(?:projects|runs)\/(\d+)$/)?.[1];
  if (path === "/") return <Projects />;
  if (path === "/runners") return <Runners />;
  if (path === "/github") return <GithubPage />;
  if (id && path.startsWith("/projects/")) return <ProjectPage key={id} id={id} />;
  if (id) return <RunPage key={id} id={id} />;
  return <Empty title="No such page"><Link to="/">Back to your projects</Link></Empty>;
}

function App() {
  const path = usePath();
  const [session, setSession] = useState<Session>();
  const [error, setError] = useState("");
  const logout = useAction();
  const check = useCallback(() => api<Session>("/session").then(setSession, (e) => setError(e.message)), []);
  useEffect(() => {
    whenSignedOut(() => setSession({ authenticated: false, needs_setup: false }));
    check();
  }, [check]);

  const gate = !session ? "" : session.needs_setup ? "/setup" : session.authenticated ? "" : "/login";
  useEffect(() => {
    if (!session) return;
    if (gate && path !== gate) go(gate, true);
    else if (!gate && (path === "/login" || path === "/setup")) go("/", true);
  }, [session, gate, path]);

  if (!session) return error ? <main><Alert>{error}</Alert></main> : <Spinner />;
  if (gate === "/setup") return <Setup done={check} />;
  if (gate === "/login") return <Login signedIn={check} />;

  const section = path.startsWith("/runners") ? "runners" : path.startsWith("/github") ? "github" : "projects";
  const current = (name: string) => (section === name ? "page" : undefined);
  return (
    <>
      <a className="skip" href="#main">Skip to content</a>
      <header className="bar">
        <Link to="/" className="brand"><Logo />millgate</Link>
        <nav aria-label="Main">
          <Link to="/" aria-current={current("projects")}>Projects</Link>
          <Link to="/runners" aria-current={current("runners")}>Runners</Link>
          {/* A full load: only this page's policy lets the form reach github.com. */}
          <a href="/github" aria-current={current("github")}>GitHub</a>
        </nav>
        <ThemeButton />
        <button disabled={logout.busy} onClick={() => logout.run(async () => {
          await api("/logout", {});
          setSession({ authenticated: false, needs_setup: false });
        })}>
          Log out
        </button>
      </header>
      <main id="main" tabIndex={-1}><Alert>{logout.error && `Still logged in: ${logout.error}`}</Alert><Page path={path} /></main>
      <Tide />
    </>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
