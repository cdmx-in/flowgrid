// The server's JSON API. Nothing here ever turns a response into markup.

export type State =
  | "pending" | "queued" | "running" | "success" | "failure"
  | "timed_out" | "cancelled" | "lost" | "skipped";

/** In one project. `admin` is the instance-wide flag. */
export type Role = "viewer" | "operator" | "maintainer" | "admin";
export interface Me { id: number; username: string; admin: boolean }
export interface Session { authenticated: boolean; needs_setup: boolean; user?: Me | null }
export interface ProjectRow { id: number; name: string; repo_url: string; last_state: State | null; role: Role }
export interface User {
  id: number; username: string; admin: boolean; disabled: boolean;
  access: { project_id: number; project: string; role: Exclude<Role, "admin"> }[];
}
export interface AuditRow {
  id: number; at: number; actor: string; action: string; detail: string;
  user: string | null; project: string | null; runner: string | null;
}
export interface RunRow { id: number; number: number; state: State; trigger: string; message: string }
export interface Project {
  id: number; name: string; repo_url: string; image: string; step1: string; step2: string;
  labels: string; github: boolean; baselined: boolean; poll_error: string; paused: string;
  runs: RunRow[]; role: Role;
}
export interface Step { idx: number; name: string; state: State; exit_code: number | null; log: string }
export interface Run {
  id: number; number: number; trigger: string; commit: string; author: string; message: string;
  project_id: number; project: string; state: State; note: string; live: boolean;
  cancelling: boolean; steps: Step[]; signature: string; offsets: string; role: Role;
}
export interface Runner {
  id: number; name: string; labels: string; capacity: number; status: string;
  paused: boolean; revoked: boolean; restricted: boolean; projects: number[];
}
export interface Github {
  slug: string; paused: string; note: string;
  repos: { installation: number; id: number; full_name: string }[];
}

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

/** Called when the server says the session is over. */
export let onSignedOut = () => {};
export const whenSignedOut = (f: () => void) => { onSignedOut = f; };
/** Called when the server refuses: the role may have changed since the page was drawn. */
let onRefused = () => {};
export const whenRefused = (f: () => void) => { onRefused = f; };

/** GET without a body, POST with one. */
export async function api<T>(path: string, body?: unknown): Promise<T> {
  const response = await fetch("/api/v1" + path, body === undefined ? undefined : {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  const text = await response.text();
  if (!response.ok) {
    let message = text || response.statusText;
    try { message = JSON.parse(text).error ?? message; } catch { /* a plain-text refusal */ }
    // A wrong password is a 401 too, and is not a lost session.
    if (response.status === 401 && path !== "/login") onSignedOut();
    if (response.status === 403) onRefused();
    throw new ApiError(response.status, message);
  }
  return (text ? JSON.parse(text) : undefined) as T;
}
