// The navigation of both portals, as data. To add a page to a sidebar, add one line to `userNav` or
// `adminNav` (and its route to routes.ts): the shell draws whatever the signed-in user may see.
import type { Me } from "./api";

export interface NavItem {
  id: string;
  label: string;
  path: string;
  /** The `d` of one 24 x 24 stroke path. Every item has one, a child of a group too. */
  icon: string;
  /** Who sees it. An item the user may not use is not drawn at all, never drawn disabled. */
  visible: (me: Me) => boolean;
  /** Which paths light it up. Default: its own path and everything below it. */
  active?: (path: string) => boolean;
  /** A small heading above this item and the ones after it that share it. */
  section?: string;
  /** The server gives this page its own security policy, so it is loaded, not swapped in: drawn as a plain link. */
  fullLoad?: true;
  /** A collapsible group: its own path is only a heading. */
  children?: NavItem[];
}

export const everyone = () => true;
export const admins = (me: Me) => me.admin;
export const under = (path: string, to: string) => path === to || path.startsWith(to + "/");

export const isActive = (item: NavItem, path: string): boolean =>
  item.children ? item.children.some((c) => isActive(c, path)) : item.active ? item.active(path) : under(path, item.path);

const icon = {
  home: "M4 11 12 4l8 7M6 10v10h12V10M10 20v-5h4v5",
  projects: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  jobs: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM10 8.5l5 3.5-5 3.5z",
  overview: "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z",
  users: "M15 8a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM5 20a7 7 0 0 1 14 0",
  runners: "M4 4h16v6H4zM4 14h16v6H4zM8 7h.01M8 17h.01",
  settings: "M4 7h10M18 7h2M4 17h2M10 17h10M16 5v4M8 15v4",
  back: "M19 12H5M11 6l-6 6 6 6",
  // Authentication
  lock: "M7 11V8a5 5 0 0 1 10 0v3M5 11h14v10H5z",
  sso: "M12 3l7 3v6c0 4-3 7-7 9-4-2-7-5-7-9V6zM12 11a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM8.5 16a3.5 3.5 0 0 1 7 0",
  tokens: "M14 10a4 4 0 1 1-1-2.6L21 15v3h-3v-2h-2v-2h-2.4",
  // Integrations
  plug: "M9 3v5M15 3v5M7 8h10v4a5 5 0 0 1-10 0zM12 17v4",
  github: "M9 19c-4.3 1.4-4.3-2.5-6-3m12 5v-3.5c0-1 .1-1.4-.5-2 2.8-.3 5.5-1.4 5.5-6a4.6 4.6 0 0 0-1.3-3.2 4.2 4.2 0 0 0-.1-3.2s-1.1-.3-3.5 1.3a12.3 12.3 0 0 0-6.2 0C6.5 2.8 5.4 3.1 5.4 3.1a4.2 4.2 0 0 0-.1 3.2A4.6 4.6 0 0 0 4 9.5c0 4.6 2.7 5.7 5.5 6-.6.6-.6 1.2-.5 2V21",
  bitbucket: "M3 4h18l-2.4 15.5a1 1 0 0 1-1 .8H6.4a1 1 0 0 1-1-.8zM9.5 9h5l-.8 5h-3.4z",
  registry: "M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9",
  bell: "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.9 1.9 0 0 0 3.4 0",
  download: "M12 4v11M7 11l5 5 5-5M5 20h14",
  sparkle: "M11 3l1.8 5.2L18 10l-5.2 1.8L11 17l-1.8-5.2L4 10l5.2-1.8zM18 15l.9 2.1L21 18l-2.1.9L18 21l-.9-2.1L15 18l2.1-.9z",
  // Audit and logs
  logs: "M6 3h9l4 4v14H6zM14 3v5h5M9 13h6M9 17h6",
  audit: "M12 3l7 3v6c0 4-3 7-7 9-4-2-7-5-7-9V6z",
  activity: "M3 12h4l3-8 4 16 3-8h4",
  shipping: "M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3zM4 6v6c0 1.7 3.6 3 8 3M4 12v6c0 1.7 3.6 3 8 3M15 17h6M18 14l3 3-3 3",
};
export const icons = icon;

/** The user portal: for everyone who is signed in. */
export const userNav: NavItem[] = [
  { id: "home", label: "Home", path: "/", icon: icon.home, visible: everyone, active: (p) => p === "/" },
  { id: "projects", label: "Projects", path: "/projects", icon: icon.projects, visible: everyone, active: (p) => under(p, "/projects") || under(p, "/runs") },
  { id: "jobs", label: "Jobs", path: "/jobs", icon: icon.jobs, visible: everyone },
];

/**
 * The admin portal, under /mgmt: admins only. A group (`children`) is a toggle, not a page: it opens and shuts, and is
 * lit while one of its pages is open. To add a page to a group, add a line to its children (and a route in routes.ts).
 */
export const adminNav: NavItem[] = [
  { id: "overview", label: "Overview", path: "/mgmt", icon: icon.overview, visible: admins, active: (p) => p === "/mgmt" },
  { id: "users", label: "Users", path: "/mgmt/users", icon: icon.users, visible: admins, section: "Manage" },
  { id: "runners", label: "Runners", path: "/mgmt/runners", icon: icon.runners, visible: admins },
  { id: "mgmt-projects", label: "Projects", path: "/mgmt/projects", icon: icon.projects, visible: admins },
  {
    id: "auth", label: "Authentication", path: "/mgmt/auth", icon: icon.lock, visible: admins, section: "Connect",
    children: [
      { id: "sso", label: "Single sign-on", path: "/mgmt/auth/sso", icon: icon.sso, visible: admins },
      { id: "tokens", label: "API tokens", path: "/mgmt/auth/tokens", icon: icon.tokens, visible: admins },
    ],
  },
  {
    id: "integrations", label: "Integrations", path: "/mgmt/integrations", icon: icon.plug, visible: admins,
    children: [
      { id: "github", label: "GitHub", path: "/mgmt/integrations/github", icon: icon.github, visible: admins },
      { id: "bitbucket", label: "Bitbucket", path: "/mgmt/integrations/bitbucket", icon: icon.bitbucket, visible: admins },
      { id: "registries", label: "Registries", path: "/mgmt/integrations/registries", icon: icon.registry, visible: admins },
      { id: "notifications", label: "Notifications", path: "/mgmt/integrations/notifications", icon: icon.bell, visible: admins },
      { id: "jenkins", label: "Jenkins import", path: "/mgmt/integrations/jenkins", icon: icon.download, visible: admins },
      { id: "ai", label: "AI assistant", path: "/mgmt/integrations/ai", icon: icon.sparkle, visible: admins },
    ],
  },
  {
    id: "logs", label: "Audit and logs", path: "/mgmt/logs", icon: icon.logs, visible: admins, section: "Operate",
    children: [
      { id: "audit", label: "Audit log", path: "/mgmt/audit", icon: icon.audit, visible: admins },
      { id: "activity", label: "Activity", path: "/mgmt/activity", icon: icon.activity, visible: admins },
      { id: "log-shipping", label: "Log shipping", path: "/mgmt/logs/shipping", icon: icon.shipping, visible: admins },
    ],
  },
  { id: "mgmt-settings", label: "Settings", path: "/mgmt/settings", icon: icon.settings, visible: admins },
];

/** The switch between the two portals: for an admin, the app and the admin portal. Anyone else has one portal, so no switch. */
export const portals = (me: Me): { id: "user" | "admin"; label: string; path: string }[] =>
  me.admin ? [{ id: "user", label: "App", path: "/" }, { id: "admin", label: "Admin", path: "/mgmt" }] : [];

/** The items of a list that `me` may see, and the visible children of each group. */
export function navFor(list: NavItem[], me: Me): NavItem[] {
  return list.filter((i) => i.visible(me)).map((i) => (i.children ? { ...i, children: navFor(i.children, me) } : i));
}

/** Every item and every child, flat. */
export const allItems = (list: NavItem[]): NavItem[] => list.flatMap((i) => [i, ...(i.children ? allItems(i.children) : [])]);
