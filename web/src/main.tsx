import { type ReactNode, StrictMode, useCallback, useEffect, useState } from "react";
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
import { Account } from "./account";
import { ApiHelp } from "./apihelp";
import "./ambient.css";
import { api, type Me, type Session, whenRefused, whenSignedOut } from "./api";
import { LogPage } from "./activity";
import { applyTheme } from "./appearance";
import { Spinner } from "./art";
import { Health } from "./health";
import { logRoute } from "./auditlib";
import { Help } from "./help";
import { Home } from "./home";
import { AiSettings } from "./ai";
import { JenkinsPage } from "./jenkins-page";
import { JobsPage } from "./jobs";
import { BitbucketPage, GithubHandoff, GithubPage, Login, ProjectPage, Setup } from "./pages";
import { ProjectsAdmin } from "./mgmtprojects";
import { Projects } from "./projects";
import { Registries } from "./registries";
import { RunnerPage, Runners } from "./runners";
import { Notifications } from "./notify";
import { NotFound, SettingsIndex } from "./portal";
import { match, parseQuery, portalOf, resolve, safeNext, signIn } from "./routes";
import { RunPage } from "./run";
import { Shell } from "./shell";
import { forgetRemembered } from "./shipping";
import { LogShipping } from "./shipping-status";
import { ShippingWizard } from "./shipping-wizard";
import { logoutTarget } from "./sso";
import { SsoProviderPage, SsoSettings } from "./sso-page";
import { AdminTokens, ApiTokens } from "./tokenpages";
import { UserPage, Users } from "./users";
import { EditProject, NewProject } from "./wizard";
import { Alert, go, useAction, useLocation } from "./ui";

applyTheme();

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

/** The page for a path (routes.ts says which it is). Who may see it was decided before this is called. */
function Page({ path, me }: { path: string; me: Me }): ReactNode {
  const { id, params } = match(path);
  switch (id) {
    case "home": return <Home me={me} />;

    case "projects": return <Projects me={me} />;

    case "project": return <ProjectPage key={params.id} me={me} id={params.id!} />;

    case "edit": return <EditProject key={params.id} me={me} id={params.id!} />;

    case "run": return <RunPage key={params.id} id={params.id!} />;

    case "jobs": return <JobsPage me={me} />;

    case "account": return <Account me={me} />;

    case "help": return <Help />;

    // The admin portal. `resolve` has already sent anyone else away.
    case "overview": return <Health />;

    case "mgmt-settings": return <SettingsIndex />;

    case "users": return <Users me={me} />;

    case "user": return <UserPage key={params.id} me={me} id={params.id!} />;

    case "runners": return <Runners />;

    case "runner": return <RunnerPage key={params.id} id={params.id!} />;

    case "mgmt-projects": return <ProjectsAdmin />;

    case "new-project": return <NewProject me={me} />;

    case "github": return <GithubPage me={me} />;
    case "github-handoff": return <GithubHandoff />;

    // The audit log, the activity log, and the activity of one project: pages of one family (activity.tsx).
    case "audit": case "audit-entry": case "activity": case "activity-entry": case "project-activity": case "project-activity-entry": {
      const log = logRoute(path, me.admin);
      return log ? <LogPage route={log} me={me} /> : <NotFound path={path} />;
    }

    case "sso": return <SsoSettings />;
    case "sso-new": return <SsoProviderPage key="new" />;
    case "sso-edit": return <SsoProviderPage key={params.id} id={params.id!} />;

    case "jenkins": return <JenkinsPage me={me} />;

    case "ai": return <AiSettings />;

    case "log-shipping": return <LogShipping me={me} />;

    case "log-shipping-setup": return <ShippingWizard me={me} />;

    case "bitbucket": return <BitbucketPage me={me} />;

    case "notifications": return <Notifications />;

    case "registries": return <Registries />;

    case "account-tokens": return <ApiTokens me={me} />;

    case "help-api": return <ApiHelp me={me} />;

    case "auth-tokens": return <AdminTokens me={me} />;

    default: return <NotFound path={path} />;
  }
}

function App() {
  const { path, search } = useLocation();
  const [session, setSession] = useState<Session>();
  const [error, setError] = useState("");
  const logout = useAction();
  const check = useCallback(() => api<Session>("/session").then(setSession, (e) => setError(e.message)), []);
  // Signed out: ask again, since only that answer names the ways to sign in. No answer is still signed out.
  // Several calls can fail together: the first answer wins, so the redirect below runs once.
  const signedOut = useCallback(() => api<Session>("/session")
    .catch((): Session => ({ authenticated: false, needs_setup: false }))
    .then((s) => setSession((old) => (old?.authenticated === false ? old : s))), []);
  useEffect(() => {
    whenSignedOut(() => { forgetRemembered(localStorage); signedOut(); });
    whenRefused(check);
    check();
  }, [check, signedOut]);

  const gate = !session ? "" : session.needs_setup ? "/setup" : session.authenticated ? "" : "/login";
  const me = session?.user ?? null;
  // Old paths move, and the admin portal is for admins: both are decided here, before anything is drawn.
  const decision = me && !gate ? resolve(path + search, me) : null;
  const to = decision && "to" in decision ? decision.to : "";
  useEffect(() => {
    if (!session) return;
    // Signed out: sign in, and come back to this page. Signed in on a sign-in page: go where we were going.
    if (gate && path !== gate) go(gate === "/login" ? signIn(path + search) : gate, true);
    else if (!gate && (path === "/login" || path === "/setup")) go(safeNext(parseQuery(search).next) ?? "/", true);
    else if (to) go(to, true);
  }, [session, gate, path, search, to]);

  if (!session) return error ? <main><Alert>{error}</Alert></main> : <Spinner />;
  if (gate === "/setup") return <Setup done={check} />;
  if (gate === "/login") return <Login signedIn={check} providers={session.sso ?? []} password={session.password !== false} />;
  // Signed in on a sign-in page: the effect above is moving on, and there is no page here to draw.
  if (!me || to || path === "/login" || path === "/setup") return <Spinner />;

  return (
    <Shell me={me} path={path} portal={portalOf(path)} version={session.version} onLogout={() => logout.run(async () => {
      const ended = await api<{ redirect?: string } | undefined>("/logout", {});
      // The log shipping wizard remembers an address and user names: not for the next person.
      forgetRemembered(localStorage);
      // A session made by a provider that has a logout of its own ends there too.
      const there = logoutTarget(ended?.redirect);
      if (there) location.assign(there);
      else await signedOut();
    })}>
      <main id="main" tabIndex={-1}><Alert>{logout.error && `Still logged in: ${logout.error}`}</Alert><Page path={path} me={me} /></main>
    </Shell>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
