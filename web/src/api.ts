// The server's JSON API. Nothing here ever turns a response into markup.
import type { Button } from "./sso";
import type { Checked } from "./steps";

export type State =
  | "pending" | "queued" | "running" | "success" | "failure"
  | "timed_out" | "cancelled" | "lost" | "skipped";

/** In one project. `admin` is the instance-wide flag. */
export type Role = "viewer" | "operator" | "maintainer" | "admin";
export interface Me {
  id: number; email: string; admin: boolean;
  /** From the person or their provider: "" when there is none. */
  name: string;
  /** A picture, as a path on this server, or null. */
  avatar: string | null;
  /** Whether a password can sign this account in. `false`: it signs in only through single sign-on. */
  password: boolean;
  /** The single sign-on provider this session was made through, if any. */
  sso_provider: string | null;
}
export interface Session { authenticated: boolean; needs_setup: boolean; user?: Me | null; /** Providers to offer on the sign-in page. */ sso?: Button[]; /** Whether the sign-in page takes a password; absent is yes. */ password?: boolean; /** The version of the server. */ version?: string }
export interface ProjectRow {
  id: number; name: string; repo_url: string; last_state: State | null; role: Role; labels: string;
  /** The security check of the default branch, else the newest one. */
  check_state: State | null;
  /** What it is connected to; "" for a project added by URL. */
  forge: "" | "github" | "bitbucket";
  /** Steps of its own; null where they are read from the repository. */
  steps?: number | null;
}
/** A session, as `/account/sessions` lists your own and `/users/{id}/sessions` a user's. `id` is its public id. */
export interface SessionInfo {
  id: string; current: boolean; user_agent: string; address: string;
  /** Where the address is, if the server has a GeoIP database that knows it. */
  location?: string | null;
  /** The single sign-on provider it was made through; `null` for a password. */
  provider: string | null;
  created_at: number; last_seen_at: number; expires_at: number;
}
/** `/home`: one scoped read for the dashboard. */
export interface HomeMark { run_id: number; number: number; state: State; at: number }
export interface HomeData {
  now: number;
  /** How many there are, which is more than `attention` holds once that list is capped. */
  attention_total: number;
  attention: {
    kind: "failed" | "stuck"; check: boolean; project_id: number; project: string; run_id: number; number: number;
    state: State; at: number; reason: string;
  }[];
  active: {
    check: boolean; run_id: number; number: number; project_id: number; project: string; state: State;
    created_at: number; started_at: number | null; reason: string;
  }[];
  active_total: number;
  projects: {
    id: number; name: string; source: string; forge: "" | "github" | "bitbucket"; role: Role; can_run: boolean;
    last: HomeMark | null; check: HomeMark | null; strip: HomeMark[];
  }[];
  projects_total: number;
  tiles: {
    since: number; runs: number; finished: number; succeeded: number; failed: number;
    success_rate: number | null; median_secs: number | null;
  };
}
export interface User {
  id: number; email: string; name: string; avatar: string | null; admin: boolean; disabled: boolean;
  access: { project_id: number; project: string; role: Exclude<Role, "admin"> }[];
  /** From the audit log: null for an account that predates it, or one that never signed in. */
  created_at: number | null; last_login_at: number | null;
  /** The single sign-on providers linked to the account, and how many sessions are open. */
  providers: string[]; sessions: number;
}
/** `""`: a build. "security": the server's own check of a commit. */
export type Gate = "" | "security";
export interface RunRow { id: number; number: number; state: State; trigger: string; message: string; gate: Gate; created_at: number; started_at: number | null; finished_at: number | null }
/** One security run, as the findings are shown for it. */
export interface Check { id: number; number: number; state: State; sha: string; error: string; judged_at: number | null; created_at: number; unscanned: number }
export interface Finding {
  id: number; tool: "gitleaks" | "trivy" | "semgrep"; rule: string; severity: "critical" | "high" | "medium" | "low";
  path: string; line: number; title: string; count: number;
  /** New against the default branch when the check ran; whether it keeps a commit from passing, as exceptions are now. */
  new: boolean; blocks: boolean;
  excepted: { by: string | null; reason: string; until: number } | null;
  ai: Advice | null;
}
/** What the model made of a finding and what follows from it. `verdict` null: a leaked secret, not asked. */
export interface Advice {
  verdict: "real" | "false_alarm" | "unsure" | null;
  would_pr: boolean; why: string; reason: string; fix: string; line: number; model: string;
  /** What a person said of it. */
  right: boolean | null;
}
/** `check`: whose findings these are. `latest`: a newer check of the default branch that has no verdict. */
export interface Findings {
  check: Check | null; latest: Check | null; total: number; findings: Finding[];
  /** Of the project's rated answers, how many were right. Not of one run. */
  ratings: { right: number; rated: number } | null;
}
/** Where a project secret may be used. */
export interface SecretRef { kind: "branch" | "tag"; pattern: string }
/** A project secret. No route returns its value. `only: []`: every branch, tag and same-repository pull request. */
export interface Secret { name: string; only: SecretRef[]; updated_at: number; updated_by: string }
/** A login to a container registry, as an admin sees it. No route returns its password. `pull`: the repositories, `*` any text. */
export interface RegistryLogin {
  id: number; registry: string; username: string; updated_at: number; updated_by: string;
  grants: { project_id: number; project: string; pull: string }[];
}
/** What a project may pull with, for its maintainers. */
export interface ProjectRegistry { registry: string; username: string; pull: string }
export interface Project {
  id: number; name: string; repo_url: string; pipeline: string; pipeline_sha256: string;
  labels: string; github: boolean; forge: "" | "github" | "bitbucket"; hook: "none" | "waiting" | "active"; hook_error: string; clone_warning: string;
  baselined: boolean; poll_error: string; paused: string;
  runs: RunRow[]; role: Role;
  /** Whether the AI assistant may be asked about this project's runs. */
  ai_allowed: boolean;
  /** Whether every new commit gets a security run. */
  security_gate: boolean;
  /** The pipeline, read and checked. Null where the project has none of its own (a forge project). */
  check?: Checked | null;
  /** The steps a project connected in place ran while it was added by URL. */
  former_pipeline?: string;
}
export interface Step {
  idx: number; name: string; state: State; exit_code: number | null; log: string;
  /** "" when the step has none, as the checkout. `on_failure` "": the run stops. */
  stage: string; on_failure: string;
  /** Bytes of the log, from where the page asked, that `log` leaves out: it holds the newest part. */
  skipped: number;
  /** Why the step's `when` left it out of this run; "" for a step that is part of it. */
  skip_reason: string;
  /** The paths whose files the step was to keep, and the stored archive of them if there is one. */
  artifacts: string[];
  artifact: { size: number; sha256: string; expires_at: number | null } | null;
}
/** Seconds against what is usual; `null` is "not measured". */
export interface Spread { seconds: number | null; median: number | null; p90: number | null; samples: number; slower: boolean }
export interface Timing {
  state: State; queue: Spread; waited_for: string; total: Spread;
  steps: (Spread & { idx: number; name: string; state: State; share: number | null })[];
  baseline_runs: number; first_on_runner: boolean | null; pipeline_changed: boolean | null;
}
export interface Run {
  id: number; number: number; trigger: string; commit: string; author: string; message: string;
  project_id: number; project: string; state: State; note: string; live: boolean;
  cancelling: boolean; steps: Step[]; signature: string; offsets: string; role: Role;
  /** The AI assistant may be asked about this run. */
  ai: boolean;
  gate: Gate;
  created_at: number; started_at: number | null;
}

/** What the assistant says about a run, or the server itself where it already knows. */
export interface Explanation {
  known: string | null; answer: { quote: boolean; text: string }[]; cut: boolean;
  /** Measured by the server, in the order the answer cites them; lines of it that did not match are left out. */
  facts: string[]; dropped: number;
  model: string | null; sent: string | null; redactions: number;
}
export interface Runner {
  id: number; name: string; labels: string; capacity: number; status: string;
  paused: boolean; revoked: boolean; restricted: boolean; projects: number[];
  /** Which runs it takes. An admin chose it with the registration token. */
  pool: "build" | "security";
  /** The protocol it speaks, when the server last heard of it (Unix seconds, 0 never), and the runs it holds now. */
  protocol: number; last_seen: number; in_use: number;
}
export interface Bitbucket {
  workspace: string; paused: string; note: string;
  /** What runners clone with: a token that only reads, the admin token (accepted), or nothing. */
  clone_with: "token" | "admin" | "none"; clone_scopes: string; clone_note: string;
  repos: { uuid: string; full_name: string }[];
}
export interface Github {
  slug: string; paused: string; note: string;
  repos: { installation: number; id: number; full_name: string }[];
}

export class ApiError extends Error {
  constructor(public status: number, message: string, public code = "") {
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
    let code = "";
    try {
      // `{"error": {"code", "message"}}`, or an older plain string.
      const error = JSON.parse(text).error;
      message = typeof error === "string" ? error : (error?.message ?? message);
      code = error?.code ?? "";
    } catch { /* a plain-text refusal */ }
    // A wrong password is a 401 too, and is not a lost session. Signing out asks `/session`, so its own 401 must not.
    if (response.status === 401 && path !== "/login" && path !== "/session") onSignedOut();
    if (response.status === 403) onRefused();
    throw new ApiError(response.status, message, code);
  }
  return (text ? JSON.parse(text) : undefined) as T;
}
