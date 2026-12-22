import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource/ibm-plex-sans/latin-400.css";
import "@fontsource/ibm-plex-sans/latin-500.css";
import "@fontsource/ibm-plex-sans/latin-600.css";
import "@fontsource/ibm-plex-sans/latin-ext-400.css";
import "@fontsource/ibm-plex-sans/latin-ext-500.css";
import "@fontsource/ibm-plex-sans/latin-ext-600.css";
import "@fontsource/ibm-plex-mono/latin-400.css";
import "@fontsource/ibm-plex-mono/latin-500.css";
import "@fontsource/ibm-plex-mono/latin-600.css";
import "@fontsource/ibm-plex-mono/latin-ext-400.css";
import "@fontsource/ibm-plex-mono/latin-ext-500.css";
import "@fontsource/ibm-plex-mono/latin-ext-600.css";
import "./style.css";
import { api, type Me, type Session, whenRefused, whenSignedOut } from "./api";
import { Logo, Spinner } from "./art";
import { GithubPage, Login, ProjectPage, Projects, Runners, Setup } from "./pages";
import { RunPage } from "./run";
import { Account, Audit, Users } from "./settings";
import { EditProject, NewProject } from "./wizard";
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

const icons = {
  projects: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  runners: "M4 4h16v6H4zM4 14h16v6H4zM8 7h.01M8 17h.01",
  settings: "M4 7h10M18 7h2M4 17h2M10 17h10M16 5v4M8 15v4",
  logout: "M15 4h4v16h-4M10 8l-4 4 4 4M6 12h9",
};
const Icon = ({ name }: { name: keyof typeof icons }) => (
  <svg className="icon" viewBox="0 0 24 24" aria-hidden="true"><path d={icons[name]} /></svg>
);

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

function Page({ path, me }: { path: string; me: Me }) {
  const id = path.match(/^\/(?:projects|runs)\/(\d+)$/)?.[1];
  if (path === "/") return <Projects me={me} />;
  if (path === "/settings") return <Account me={me} />;
  const edit = path.match(/^\/projects\/(\d+)\/edit$/)?.[1];
  if (edit) return <EditProject key={edit} me={me} id={edit} />;
  if (me.admin) {
    if (path === "/projects/new") return <NewProject me={me} />;
    if (path === "/runners") return <Runners />;
    if (path === "/github") return <GithubPage me={me} />;
    if (path === "/settings/users") return <Users me={me} />;
    if (path === "/settings/audit") return <Audit me={me} />;
  }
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
    whenRefused(check);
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
  const me = session.user;
  if (!me) return <Spinner />;

  const section = path.startsWith("/runners") ? "runners" : /^\/(github|settings)/.test(path) ? "settings" : "projects";
  const current = (name: string) => (section === name ? "page" : undefined);
  return (
    <>
      <a className="skip" href="#main">Skip to content</a>
      <header className="side">
        <Link to="/" className="brand"><Logo /><span>MillGate<small>CI / CD</small></span></Link>
        <nav aria-label="Main">
          <Link to="/" aria-current={current("projects")}><Icon name="projects" />Projects</Link>
          {me.admin && <Link to="/runners" aria-current={current("runners")}><Icon name="runners" />Runners</Link>}
          <Link to="/settings" aria-current={current("settings")}><Icon name="settings" />Settings</Link>
        </nav>
        <p className="who"><span className="wrap">{me.username}</span><span className="badge">{me.admin ? "Admin" : "Member"}</span></p>
        <div className="foot">
        <ThemeButton />
        <button className="logout" disabled={logout.busy} onClick={() => logout.run(async () => {
          await api("/logout", {});
          setSession({ authenticated: false, needs_setup: false });
        })}>
          <Icon name="logout" />Log out
        </button>
        </div>
      </header>
      <main id="main" tabIndex={-1}><Alert>{logout.error && `Still logged in: ${logout.error}`}</Alert><Page path={path} me={me} /></main>
    </>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
