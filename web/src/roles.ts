// What each role may do. One table: the account page, the help page and the tests read it,
// and a test checks it against the server's route table (`src/server/mod.rs`).

export type Role = "viewer" | "operator" | "maintainer" | "admin";

/** Weakest first. */
export const ROLES: Role[] = ["viewer", "operator", "maintainer", "admin"];

export const roleName: Record<Role, string> = {
  viewer: "Viewer", operator: "Operator", maintainer: "Maintainer", admin: "Admin",
};

export interface Action {
  id: string;
  /** What the role may do, as a sentence that follows "You can". */
  label: string;
  /** The weakest role that may. */
  min: Role;
  /** The route that enforces it, as `METHOD path`, in the server's own notation. */
  route: string;
}

export const ACTIONS: Action[] = [
  { id: "read", label: "see the project, its runs and their logs", min: "viewer", route: "GET /api/v1/projects/{id}" },
  { id: "run", label: "start a run", min: "operator", route: "POST /api/v1/projects/{id}/runs" },
  { id: "cancel", label: "cancel a run", min: "operator", route: "POST /api/v1/runs/{id}/cancel" },
  { id: "edit", label: "change what the project runs", min: "maintainer", route: "POST /api/v1/projects/{id}/pipeline" },
  { id: "admin", label: "add projects, runners and users, and say who sees what", min: "admin", route: "POST /api/v1/projects" },
];

/** One line per role: what it adds to the role below. */
export const summary: Record<Role, string> = {
  viewer: "Reads: the project, its runs and their logs.",
  operator: "Also starts and cancels runs.",
  maintainer: "Also changes what the project runs (its pipeline).",
  admin: "Everything, in every project, and runs the server.",
};

const rank = (role: Role) => ROLES.indexOf(role);

/** Whether `role` may do `action`. */
export const allows = (role: Role, action: Action) => rank(role) >= rank(action.min);

/** The actions a role may do. */
export const actionsOf = (role: Role) => ACTIONS.filter((a) => allows(role, a));

/**
 * Whether "Run now" is offered: operator or above, and a project that is not built from
 * GitHub (the run route answers those with a conflict). The home page gets the same answer
 * from the server as `can_run`.
 */
export const canRun = (role: Role, github: boolean) => !github && allows(role, ACTIONS[1]!);

/** A role from the server's text, or `viewer`, the weakest, for text this UI does not know. */
export const asRole = (text: string): Role => (ROLES as string[]).includes(text) ? (text as Role) : "viewer";

/** What a role can and cannot do, as the two halves of a sentence each. */
export function explain(role: Role): { can: string[]; cannot: string[] } {
  return {
    can: ACTIONS.filter((a) => allows(role, a)).map((a) => a.label),
    cannot: ACTIONS.filter((a) => !allows(role, a)).map((a) => a.label),
  };
}
