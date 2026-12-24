// The routes of the app, in ONE table: path pattern, who may be there, the page title and the breadcrumb
// trail. Pure (no DOM, no React), so that node tests it. main.tsx draws the pages, shell.tsx the title and
// the breadcrumbs, ui.tsx the links.

export type Portal = "user" | "admin";
/** public: anyone. user: signed in. admin: an admin; anyone else is sent away without a look. */
export type Guard = "public" | "user" | "admin";
export type Params = Record<string, string>;
export interface Crumb { label: string; to?: string }

/** What the pages have loaded so far: "api-server" for project 7. Entity names come from the server, not from the path. */
export interface Names {
  name(type: string, id: string): string | undefined;
  parent(type: string, id: string): { type: string; id: string } | undefined;
}

export type RouteId =
  | "home" | "projects" | "project" | "edit" | "run" | "jobs"
  | "account" | "account-tokens" | "help" | "help-api"
  | "overview" | "users" | "user" | "runners" | "runner" | "mgmt-projects" | "new-project"
  | "sso" | "sso-new" | "sso-edit" | "auth-tokens"
  | "github" | "github-handoff" | "bitbucket" | "registries" | "notifications" | "jenkins" | "ai"
  | "log-shipping" | "log-shipping-setup"
  | "audit" | "audit-entry" | "activity" | "activity-entry" | "project-activity" | "project-activity-entry" | "mgmt-settings"
  | "none";

interface Route {
  id: RouteId;
  /** `:name` is one segment; `:name(\d+)` one segment that matches the pattern. */
  path: string;
  guard: Guard;
  /** The page title without the app name, and the trail above the page. */
  title: string | ((p: Params, n: Names) => string);
  crumbs?: (p: Params, n: Names) => Crumb[];
  /** An old path: go here instead. */
  redirect?: string;
}

const ADMIN: Crumb = { label: "Admin", to: "/mgmt" };
const PROJECTS: Crumb = { label: "Projects", to: "/projects" };
const project = (id: string, n: Names): Crumb => ({ label: n.name("project", id) ?? "Project", to: `/projects/${id}` });
const admin = (...rest: Crumb[]) => () => [ADMIN, ...rest];
// A group of the sidebar is a name in the trail, not a page: Admin > Authentication > Single sign-on.
const grouped = (group: string, label: string, to: string): Crumb[] => [ADMIN, { label: group }, { label, to }];

/**
 * Order is precedence: the first pattern that matches wins, so a fixed path goes before a pattern that
 * could swallow it. A page that does not exist yet is a route like any other; its component is a placeholder.
 */
export const routes: Route[] = [
  { id: "home", path: "/", guard: "user", title: "Home" },
  { id: "projects", path: "/projects", guard: "user", title: "Projects", crumbs: () => [PROJECTS] },
  { id: "project", path: "/projects/:id(\\d+)", guard: "user", title: (p, n) => n.name("project", p.id!) ?? "Project", crumbs: (p, n) => [PROJECTS, { label: project(p.id!, n).label }] },
  { id: "edit", path: "/projects/:id(\\d+)/edit", guard: "user", title: (p, n) => `Edit ${n.name("project", p.id!) ?? "project"}`, crumbs: (p, n) => [PROJECTS, project(p.id!, n), { label: "Edit" }] },
  {
    id: "run", path: "/runs/:id(\\d+)", guard: "user",
    title: (p, n) => [n.name("run", p.id!) ?? "Run", parentName(n, "run", p.id!)].filter(Boolean).join(" · "),
    crumbs: (p, n) => {
      const up = n.parent("run", p.id!);
      return [PROJECTS, up ? project(up.id, n) : { label: "Project" }, { label: n.name("run", p.id!) ?? "Run" }];
    },
  },
  { id: "project-activity", path: "/projects/:id(\\d+)/activity", guard: "user", title: (p, n) => `${n.name("project", p.id!) ?? "Project"} · Activity`, crumbs: (p, n) => [PROJECTS, project(p.id!, n), { label: "Activity" }] },
  { id: "project-activity-entry", path: "/projects/:id(\\d+)/activity/:event(\\d+)", guard: "user", title: (p, n) => `${n.name("project", p.id!) ?? "Project"} · Event ${p.event}`, crumbs: (p, n) => [PROJECTS, project(p.id!, n), { label: "Activity", to: `/projects/${p.id}/activity` }, { label: `Event ${p.event}` }] },
  { id: "jobs", path: "/jobs", guard: "user", title: "Jobs", crumbs: () => [{ label: "Jobs" }] },
  { id: "account", path: "/account", guard: "user", title: "Account", crumbs: () => [{ label: "Account" }] },
  { id: "account-tokens", path: "/account/tokens", guard: "user", title: "API tokens", crumbs: () => [{ label: "Account", to: "/account" }, { label: "API tokens" }] },
  { id: "help", path: "/help", guard: "user", title: "Help", crumbs: () => [{ label: "Help" }] },
  { id: "help-api", path: "/help/api", guard: "user", title: "API", crumbs: () => [{ label: "Help", to: "/help" }, { label: "API" }] },
  { id: "overview", path: "/mgmt", guard: "admin", title: "Overview", crumbs: admin() },
  { id: "users", path: "/mgmt/users", guard: "admin", title: "Users", crumbs: admin({ label: "Users" }) },
  // A person and a runner each have a page of their own. The name is what the page loaded, not the id in the address.
  { id: "user", path: "/mgmt/users/:id(\\d+)", guard: "admin", title: (p, n) => n.name("user", p.id!) ?? "User", crumbs: (p, n) => [ADMIN, { label: "Users", to: "/mgmt/users" }, { label: n.name("user", p.id!) ?? "User" }] },
  { id: "runners", path: "/mgmt/runners", guard: "admin", title: "Runners", crumbs: admin({ label: "Runners" }) },
  { id: "runner", path: "/mgmt/runners/:id(\\d+)", guard: "admin", title: (p, n) => n.name("runner", p.id!) ?? "Runner", crumbs: (p, n) => [ADMIN, { label: "Runners", to: "/mgmt/runners" }, { label: n.name("runner", p.id!) ?? "Runner" }] },
  { id: "new-project", path: "/mgmt/projects/new", guard: "admin", title: "New project", crumbs: admin({ label: "Projects", to: "/mgmt/projects" }, { label: "New project" }) },
  { id: "mgmt-projects", path: "/mgmt/projects", guard: "admin", title: "Projects", crumbs: admin({ label: "Projects" }) },
  // Authentication
  { id: "sso-new", path: "/mgmt/auth/sso/new", guard: "admin", title: "Add a provider", crumbs: () => [ADMIN, { label: "Authentication" }, { label: "Single sign-on", to: "/mgmt/auth/sso" }, { label: "Add a provider" }] },
  { id: "sso-edit", path: "/mgmt/auth/sso/:id(\\d+)", guard: "admin", title: (p, n) => n.name("provider", p.id!) ?? "Provider", crumbs: (p, n) => [ADMIN, { label: "Authentication" }, { label: "Single sign-on", to: "/mgmt/auth/sso" }, { label: n.name("provider", p.id!) ?? "Provider" }] },
  { id: "sso", path: "/mgmt/auth/sso", guard: "admin", title: "Single sign-on", crumbs: () => grouped("Authentication", "Single sign-on", "/mgmt/auth/sso") },

  { id: "auth-tokens", path: "/mgmt/auth/tokens", guard: "admin", title: "API tokens", crumbs: () => grouped("Authentication", "API tokens", "/mgmt/auth/tokens") },

  // Integrations
  { id: "github", path: "/mgmt/integrations/github", guard: "admin", title: "GitHub", crumbs: () => grouped("Integrations", "GitHub", "/mgmt/integrations/github") },

  { id: "github-handoff", path: "/github/handoff", guard: "admin", title: "GitHub", crumbs: () => grouped("Integrations", "GitHub", "/mgmt/integrations/github") },

  { id: "bitbucket", path: "/mgmt/integrations/bitbucket", guard: "admin", title: "Bitbucket", crumbs: () => grouped("Integrations", "Bitbucket", "/mgmt/integrations/bitbucket") },

  { id: "registries", path: "/mgmt/integrations/registries", guard: "admin", title: "Registries", crumbs: () => grouped("Integrations", "Registries", "/mgmt/integrations/registries") },

  { id: "notifications", path: "/mgmt/integrations/notifications", guard: "admin", title: "Notifications", crumbs: () => grouped("Integrations", "Notifications", "/mgmt/integrations/notifications") },

  { id: "jenkins", path: "/mgmt/integrations/jenkins", guard: "admin", title: "Jenkins import", crumbs: () => grouped("Integrations", "Jenkins import", "/mgmt/integrations/jenkins") },
  { id: "ai", path: "/mgmt/integrations/ai", guard: "admin", title: "AI assistant", crumbs: () => grouped("Integrations", "AI assistant", "/mgmt/integrations/ai") },

  // Audit and logs
  { id: "audit", path: "/mgmt/audit", guard: "admin", title: "Audit log", crumbs: () => grouped("Audit and logs", "Audit log", "/mgmt/audit") },

  { id: "audit-entry", path: "/mgmt/audit/:id(\\d+)", guard: "admin", title: (p) => `Audit entry ${p.id}`, crumbs: (p) => [ADMIN, { label: "Audit and logs" }, { label: "Audit log", to: "/mgmt/audit" }, { label: `Entry ${p.id}` }] },

  { id: "activity", path: "/mgmt/activity", guard: "admin", title: "Activity", crumbs: () => grouped("Audit and logs", "Activity", "/mgmt/activity") },

  { id: "activity-entry", path: "/mgmt/activity/:id(\\d+)", guard: "admin", title: (p) => `Event ${p.id}`, crumbs: (p) => [ADMIN, { label: "Audit and logs" }, { label: "Activity", to: "/mgmt/activity" }, { label: `Event ${p.id}` }] },

  { id: "log-shipping", path: "/mgmt/logs/shipping", guard: "admin", title: "Log shipping", crumbs: () => grouped("Audit and logs", "Log shipping", "/mgmt/logs/shipping") },

  { id: "log-shipping-setup", path: "/mgmt/logs/shipping/setup", guard: "admin", title: "Set up log shipping", crumbs: () => [ADMIN, { label: "Audit and logs" }, { label: "Log shipping", to: "/mgmt/logs/shipping" }, { label: "Set up" }] },

  { id: "mgmt-settings", path: "/mgmt/settings", guard: "admin", title: "Settings", crumbs: admin({ label: "Settings" }) },
  // The first page of a group: a group is a toggle in the sidebar, and its own address goes to its first page.
  { id: "none", path: "/mgmt/auth", guard: "public", title: "", redirect: "/mgmt/auth/sso" },
  { id: "none", path: "/mgmt/integrations", guard: "public", title: "", redirect: "/mgmt/integrations/github" },
  { id: "none", path: "/mgmt/logs", guard: "public", title: "", redirect: "/mgmt/logs/shipping" },
  // The paths the single sign-on, log shipping and token pages were first built at.
  ...[
    ["/mgmt/integrations/sso", "/mgmt/auth/sso"],
    ["/mgmt/integrations/log-shipping", "/mgmt/logs/shipping"],
    ["/mgmt/integrations/log-shipping/setup", "/mgmt/logs/shipping/setup"],
    ["/mgmt/tokens", "/mgmt/auth/tokens"],
  ].map(([path, redirect]): Route => ({ id: "none", path: path!, guard: "public", title: "", redirect: redirect! })),
  // The old paths. Anyone may follow them: where they lead is guarded in turn.
  { id: "none", path: "/settings", guard: "public", title: "", redirect: "/account" },
  { id: "none", path: "/settings/users", guard: "public", title: "", redirect: "/mgmt/users" },
  { id: "none", path: "/settings/github", guard: "public", title: "", redirect: "/mgmt/integrations/github" },
  { id: "none", path: "/settings/audit", guard: "public", title: "", redirect: "/mgmt/audit" },
  { id: "none", path: "/github", guard: "public", title: "", redirect: "/mgmt/integrations/github" },
  { id: "none", path: "/runners", guard: "public", title: "", redirect: "/mgmt/runners" },
  { id: "none", path: "/health", guard: "public", title: "", redirect: "/mgmt" },
  { id: "none", path: "/projects/new", guard: "public", title: "", redirect: "/mgmt/projects/new" },
];

const parentName = (n: Names, type: string, id: string) => {
  const up = n.parent(type, id);
  return up ? n.name(up.type, up.id) : undefined;
};

/**
 * Pages the server gives a different content security policy: the hand-off whose form posts to github.com (src/server/web.rs).
 * A script that moves to one of them without loading the page would keep the policy of the page it came from, and the
 * browser would refuse the form. So these are always a full page load. Only the hand-off is one: the GitHub page itself is
 * an ordinary page, and the full load happens when the person leaves for GitHub, as they do anyway.
 */
export const FULL_LOAD = ["/github/handoff"];
export const needsFullLoad = (url: string) => FULL_LOAD.includes(split(url).path);

/** The old paths and where they went. */
export const moved: Record<string, string> = Object.fromEntries(routes.filter((r) => r.redirect).map((r) => [r.path, r.redirect!]));

// ---- paths, queries and patterns

/** Slashes squeezed, none at the end, so that `//a/` and `/a` are the same path. */
export const clean = (path: string) => path.replace(/\/{2,}/g, "/").replace(/(.)\/$/, "$1") || "/";

/** `/a/b?x=1#top` as its three parts. The path is clean; the query is what is after the `?`, with the `?`. */
export function split(url: string): { path: string; search: string; hash: string } {
  const hash = url.indexOf("#") < 0 ? "" : url.slice(url.indexOf("#"));
  const rest = hash ? url.slice(0, url.length - hash.length) : url;
  const q = rest.indexOf("?");
  return { path: clean(q < 0 ? rest : rest.slice(0, q)), search: q < 0 ? "" : rest.slice(q), hash };
}

/** The query as an object. A key given twice has its first value. */
export function parseQuery(search: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of new URLSearchParams(search.startsWith("?") ? search.slice(1) : search)) if (!(key in out)) out[key] = value;
  return out;
}

/** The query string for `values`, in key order, leaving out what is empty: "" when nothing is left. */
export function buildQuery(values: Record<string, string | undefined>): string {
  const q = new URLSearchParams();
  for (const key of Object.keys(values).sort()) if (values[key]) q.set(key, values[key]!);
  const text = q.toString();
  return text ? `?${text}` : "";
}

const compiled = new Map<string, { re: RegExp; names: string[] }>();
function compile(pattern: string) {
  let c = compiled.get(pattern);
  if (!c) {
    const names: string[] = [];
    const body = pattern.split("/").map((seg) => {
      const m = seg.match(/^:(\w+)(?:\((.+)\))?$/);
      if (!m) return seg.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      names.push(m[1]!);
      return `(${m[2] ?? "[^/]+"})`;
    }).join("/");
    c = { re: new RegExp(`^${body}$`), names };
    compiled.set(pattern, c);
  }
  return c;
}

/** The params of `path` under `pattern`, decoded, or null. A segment that is not valid percent-encoding does not match. */
export function matchPath(pattern: string, path: string): Params | null {
  const c = compile(pattern);
  const m = clean(path).match(c.re);
  if (!m) return null;
  const params: Params = {};
  for (const [i, name] of c.names.entries()) {
    try {
      params[name] = decodeURIComponent(m[i + 1]!);
    } catch {
      return null;
    }
  }
  return params;
}

export interface Matched { id: RouteId; params: Params; route?: Route }

export function match(url: string): Matched {
  const { path } = split(url);
  for (const route of routes) {
    const params = matchPath(route.path, path);
    if (params) return { id: route.id, params, route };
  }
  return { id: "none", params: {} };
}

export const portalOf = (url: string): Portal => (/^\/mgmt(\/|$)/.test(split(url).path) ? "admin" : "user");

export type Decision = { to: string } | { portal: Portal };

/**
 * What to do with `url` for a user who is `me` (null: not signed in): go somewhere else, or show the
 * portal. Nothing under /mgmt is ever shown to anyone but an admin, not even a "no such page": the
 * server refuses the data as well, this keeps the pages out of sight.
 */
export function resolve(url: string, me: { admin: boolean } | null): Decision {
  const { path, search } = split(url);
  const { route } = match(path);
  if (route?.redirect) return { to: route.redirect + search };
  const portal = portalOf(path);
  const guard: Guard = route?.guard ?? (portal === "admin" ? "admin" : "user");
  if (guard === "public") return { portal };
  if (!me) return { to: signIn(url) };
  if (guard === "admin" && !me.admin) return { to: "/" };
  return { portal };
}

/** The page title (without the app name) and the breadcrumb trail for `url`. */
export function describe(url: string, names: Names): { title: string; crumbs: Crumb[] } {
  const { route, params } = match(url);
  if (!route) return { title: portalOf(url) === "admin" ? "Admin page not found" : "Page not found", crumbs: [] };
  const title = typeof route.title === "function" ? route.title(params, names) : route.title;
  return { title, crumbs: route.crumbs?.(params, names) ?? [] };
}

// ---- signing in, and coming back

/** Where to send someone to sign in, so that they return to `url`. */
export const signIn = (url: string) => {
  const target = safeNext(url);
  return target && target !== "/" ? `/login?next=${encodeURIComponent(target)}` : "/login";
};

/**
 * A return target that is safe to navigate to, or null. Only a path on this origin: it starts with one
 * slash, has no backslash, control character or second slash at the start (a browser reads `//host` and
 * `/\host` as another host, and ignores tabs and newlines inside a URL), and still has none after it is
 * decoded, once or twice. The sign-in pages themselves are not a target.
 */
export function safeNext(raw: string | null | undefined): string | null {
  if (!raw) return null;
  const bad = (s: string) => !s.startsWith("/") || s.startsWith("//") || /[\\\u0000-\u001f\u007f]/.test(s);
  const BASE = "https://flowgrid.invalid";
  // Parse it as a browser would, and look at what is left: the parser takes out "." and "..", so "/.//evil" is "//evil",
  // which is another host. The origin must not move, and the path must not start with a second slash.
  const parse = (s: string): URL | null => {
    try { const u = new URL(s, BASE); return u.origin === BASE && !u.pathname.startsWith("//") && !bad(u.pathname + u.search + u.hash) ? u : null; } catch { return null; }
  };
  // The text as it is, and decoded once and twice: a server or a proxy may decode it, and then it must still be safe.
  let seen = raw;
  for (let i = 0; i < 3; i++) {
    if (bad(seen) || !parse(seen)) return null;
    try {
      const next = decodeURIComponent(seen);
      if (next === seen) break;
      seen = next;
    } catch {
      return null;
    }
  }
  const url = parse(raw);
  if (!url) return null;
  const target = url.pathname + url.search + url.hash;
  const { path } = split(target);
  return path === "/login" || path === "/setup" ? null : target;
}

// ---- entities: one place that knows where a thing lives

/** Where each kind of thing is shown. A new kind (audit entry, integration, token) is one line. */
export const entityPaths: Record<string, (id: string) => string> = {
  project: (id) => `/projects/${encodeURIComponent(id)}`,
  run: (id) => `/runs/${encodeURIComponent(id)}`,
  runner: (id) => `/mgmt/runners/${encodeURIComponent(id)}`,
  user: (id) => `/mgmt/users/${encodeURIComponent(id)}`,
  integration: (id) => `/mgmt/integrations/${encodeURIComponent(id)}`,
};

export const entityPath = (type: string, id: string | number): string | null => entityPaths[type]?.(String(id)) ?? null;
