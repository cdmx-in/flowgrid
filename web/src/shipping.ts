// The logic of log shipping that needs no React: names, checks, the wizard's state, the texts
// that depend on a setting. Run by `node --test`, so it imports nothing from the browser.
import { formatRelative } from "./time.ts"; // .ts: node runs this file in its tests

export type Rotation = "daily" | "monthly" | "yearly";
export const ROTATIONS: Rotation[] = ["daily", "monthly", "yearly"];

/** Days an index stays open for writing. ISM counts from its creation, so retention adds this. */
export const PERIOD_DAYS: Record<Rotation, number> = { daily: 1, monthly: 31, yearly: 366 };

const two = (n: number) => String(n).padStart(2, "0");

/** The time part of an index name, from a time in UTC. Never the local time zone. */
export function suffix(rotation: Rotation, at: Date): string {
  const y = String(at.getUTCFullYear()).padStart(4, "0");
  const m = two(at.getUTCMonth() + 1);
  const d = two(at.getUTCDate());
  return rotation === "daily" ? `${y}.${m}.${d}` : rotation === "monthly" ? `${y}.${m}` : y;
}

export const indexName = (prefix: string, rotation: Rotation, at: Date) => `${prefix}-${suffix(rotation, at)}`;

/** "Documents are kept between 30 and 61 days." */
export function retentionRange(days: number, rotation: Rotation) {
  const max = days + PERIOD_DAYS[rotation];
  return { min: days, max, text: `Documents are kept between ${days} and ${max} days.` };
}

/** The retention choices offered in a list, in days. Anything else is "custom". */
export const PRESET_DAYS = [7, 14, 30, 60, 90, 180, 365];
export const retentionPreset = (days: number): string => (PRESET_DAYS.includes(days) ? String(days) : "custom");

export const rotationAdvice: Record<Rotation, { label: string; text: string }> = {
  daily: {
    label: "Daily",
    text: "Suits a high volume and fine-grained deletion. With a low volume it makes many small indices and shards.",
  },
  monthly: {
    label: "Monthly",
    text: "A balanced choice for most installations.",
  },
  yearly: {
    label: "Yearly",
    text: "Suits a low volume and the fewest shards. Deletion is coarse, and one index grows all year.",
  },
};

export const SHARD_ADVICE =
  "Aim for shards of about 10 to 50 GB. The default of one primary shard fits all but very large installations.";

/** Mirrors the server's check of the prefix, to say what is wrong while typing. The server decides. */
export function checkPrefix(prefix: string): string | null {
  if (prefix.length < 1 || prefix.length > 100) return "1 to 100 characters";
  if (!/^[a-z0-9]/.test(prefix)) return "Start with a lowercase letter or a digit";
  if (!/^[a-z0-9._-]+$/.test(prefix)) return "Only lowercase letters, digits, - _ and .";
  if (prefix.includes("..")) return "No two dots in a row";
  // OpenSearch and its security plugin keep names that start like these for themselves.
  if (/^(security|opendistro|opensearch)/.test(prefix)) return "Not one that starts with security, opendistro or opensearch: OpenSearch keeps those for itself";
  return null;
}

export function checkInstance(name: string): string | null {
  if (!/^[a-z0-9][a-z0-9._-]{0,63}$/.test(name)) return "1 to 64 of a-z 0-9 - _ . , starting with a letter or digit";
  return null;
}

const loopback = (host: string) => host === "localhost" || /^127\.\d+\.\d+\.\d+$/.test(host) || host === "[::1]";

/** The address of the cluster. https, or http for this machine only. */
export function checkUrl(raw: string): string | null {
  const text = raw.trim();
  if (!text) return "Enter the address of the cluster";
  if (text.length > 256) return "At most 256 characters";
  if (/[^\x21-\x7e]/.test(text) || text.includes("\\")) return "No spaces, control characters or non-ASCII characters";
  const m = /^(https?):\/\/([^/?#]*)(.*)$/i.exec(text);
  if (!m) return "Start with https://";
  const [, scheme, authority, rest] = m as unknown as [string, string, string, string];
  if (authority.includes("@")) return "No user name or password here: use the authentication fields";
  const host = authority.replace(/:\d*$/, "").toLowerCase();
  if (!host) return "A host name is missing";
  if (scheme!.toLowerCase() === "http" && !loopback(host)) return "https is required (http only for localhost)";
  if (rest.includes("?")) return "No query string";
  if (rest.includes("#")) return "No #fragment";
  const segments = rest.replace(/^\//, "").replace(/\/$/, "").split("/").filter((_, i, all) => all.length > 1 || all[0] !== "");
  if (segments.length > 4 || segments.some((s) => !/^[A-Za-z0-9._~-]+$/.test(s) || s === "." || s === "..")) {
    return "The path, if any, is a base path of letters, digits and - . _ ~";
  }
  return null;
}

// ---------------------------------------------------------------------------------------
// Failures

export type FailureKind =
  | "refused" | "dns" | "timeout" | "tls" | "unauthorized" | "forbidden" | "not_found" | "not_opensearch"
  | "rate_limited" | "server_error" | "version_too_old" | "redirect" | "too_large" | "bad_request"
  | "plugin_missing" | "other";

export interface Failure {
  kind: FailureKind; status: number | null; error_type: string; reason: string; hint: string;
}

/** What to try, by the kind of failure: the troubleshooting list of the last step. */
export const troubleshooting: Record<FailureKind, { title: string; steps: string[] }> = {
  refused: { title: "Connection refused", steps: ["Check the address and the port (9200 is the default).", "Check that OpenSearch is running, and that this server can reach it: a firewall or a container network can be in the way."] },
  dns: { title: "The name does not resolve", steps: ["Check the spelling of the host name.", "Try the IP address. If that works, the DNS of the host Flowgrid runs on does not know the name."] },
  timeout: { title: "No answer in time", steps: ["Check for a firewall that drops packets, or a proxy that needs HTTPS_PROXY set for Flowgrid.", "Check the load on the cluster."] },
  tls: { title: "The certificate is not trusted", steps: ["Paste the CA certificate that signed the cluster's certificate into the CA field.", "Check that the name in the address is one the certificate is valid for.", "Flowgrid has no switch to skip this check."] },
  unauthorized: { title: "The credentials were not accepted", steps: ["Check the user name and password, or the API key.", "A password with a leading or trailing space does not match."] },
  forbidden: { title: "Signed in, but not allowed", steps: ["The message names the permission that is missing. Add it to the user's role: step 4 has a role to copy.", "Or use different credentials for the setup steps."] },
  not_found: { title: "No such path", steps: ["The address may need a base path (for a cluster behind a proxy at /opensearch, say).", "Check that this is OpenSearch and not another service."] },
  not_opensearch: { title: "Not OpenSearch", steps: ["The answer was a web page, or came from Elasticsearch. Flowgrid ships to OpenSearch 2.x.", "A login page or proxy in front of the cluster can cause this: use the address of the cluster itself."] },
  rate_limited: { title: "The cluster is busy", steps: ["Flowgrid backs off and retries by itself.", "If it stays, the cluster is short of memory or write capacity."] },
  server_error: { title: "The cluster reported an error", steps: ["Flowgrid retries by itself. Look at the cluster's health and its logs."] },
  version_too_old: { title: "OpenSearch is older than 2.0", steps: ["Flowgrid targets OpenSearch 2.x and later."] },
  redirect: { title: "The address redirects", steps: ["Flowgrid does not follow redirects. Use the address it redirects to."] },
  too_large: { title: "The answer is too large", steps: ["This is not an OpenSearch API answer. Check the address."] },
  bad_request: { title: "The request was refused", steps: ["If gzip is on, turn it off: the cluster may not accept it.", "If it says too large, lower the batch size."] },
  plugin_missing: { title: "A plugin is missing", steps: ["Index state management (retention) and the security plugin are optional. The step that needs one cannot run on this cluster."] },
  other: { title: "The request failed", steps: ["Check the address and the network path from the Flowgrid server."] },
};

export const failureTitle = (kind: FailureKind) => troubleshooting[kind]?.title ?? "The request failed";

// ---------------------------------------------------------------------------------------
// The wizard

export const STEPS = [
  { id: "what", name: "What it does" },
  { id: "connect", name: "Connect" },
  { id: "prepare", name: "Prepare OpenSearch" },
  { id: "permissions", name: "Permissions" },
  { id: "choose", name: "What to ship" },
  { id: "verify", name: "Verify and turn on" },
  { id: "done", name: "Done" },
] as const;

/** A step number from a URL or storage: whole, within the list. */
export const clampStep = (n: unknown): number => {
  const v = typeof n === "number" ? n : Number(n);
  return Number.isInteger(v) ? Math.min(Math.max(v, 0), STEPS.length - 1) : 0;
};

/** Everything the wizard remembers between visits. No secret is ever in it. */
export interface Remembered {
  step: number;
  /** Highest step reached: the stepper lets the admin go back to any step up to it. */
  reached: number;
  url: string;
  auth_kind: "none" | "basic" | "api_key";
  username: string;
  index_prefix: string;
  rotation: Rotation;
  instance: string;
  setup_user: string;
}

export const emptyRemembered = (): Remembered => ({
  step: 0, reached: 0, url: "", auth_kind: "basic", username: "", index_prefix: "flowgrid", rotation: "daily",
  instance: "", setup_user: "",
});

const KEY = "flowgrid.shipping.wizard";

interface Store { getItem(k: string): string | null; setItem(k: string, v: string): void; removeItem(k: string): void }

/** What was remembered, checked field by field: a value from storage is not trusted. */
export function loadRemembered(store: Store | undefined): Remembered {
  const base = emptyRemembered();
  if (!store) return base;
  let raw: Record<string, unknown> = {};
  try { raw = JSON.parse(store.getItem(KEY) ?? "{}") as Record<string, unknown>; } catch { return base; }
  if (typeof raw !== "object" || raw === null) return base;
  const text = (v: unknown, fallback: string, max = 300) => (typeof v === "string" && v.length <= max ? v : fallback);
  const step = clampStep(raw.step);
  return {
    step,
    reached: Math.max(clampStep(raw.reached), step),
    url: text(raw.url, base.url, 256),
    auth_kind: raw.auth_kind === "none" || raw.auth_kind === "api_key" || raw.auth_kind === "basic" ? raw.auth_kind : base.auth_kind,
    username: text(raw.username, base.username, 256),
    index_prefix: text(raw.index_prefix, base.index_prefix, 100),
    rotation: ROTATIONS.includes(raw.rotation as Rotation) ? (raw.rotation as Rotation) : base.rotation,
    instance: text(raw.instance, base.instance, 64),
    setup_user: text(raw.setup_user, base.setup_user, 256),
  };
}

/** Stores the non-secret values. A password or key is not a field of `Remembered` at all. */
export function saveRemembered(store: Store | undefined, value: Remembered) {
  try { store?.setItem(KEY, JSON.stringify(value)); } catch { /* storage full or off: the wizard still works */ }
}

export const forgetRemembered = (store: Store | undefined) => { try { store?.removeItem(KEY); } catch { /* nothing to do */ } };

// ---------------------------------------------------------------------------------------
// The role to copy

/** The role for the writer, as the body of a Dev Tools request. */
export function roleBody(prefix: string) {
  return {
    // OpenSearch 3 asks for bulk at the cluster level too; 2.19 did without it.
    cluster_permissions: ["cluster_monitor", "indices:data/write/bulk"],
    index_permissions: [{
      // A year first: the name of every index Flowgrid makes, and no other.
      index_patterns: [`${prefix}-2*`],
      // `index` holds indices:data/write/bulk* for the index itself. It cannot be limited to creating
      // documents: it also lets the account overwrite one of the same `_id`. Nothing reads or deletes.
      allowed_actions: ["create_index", "index"],
    }],
  };
}

export const ROLE = "flowgrid_log_writer";
export const WRITER = "flowgrid_logs";

/** For OpenSearch Dashboards, Dev Tools. The password is a placeholder, always. */
export function devTools(prefix: string): string {
  return [
    `PUT _plugins/_security/api/roles/${ROLE}`,
    JSON.stringify(roleBody(prefix), null, 2),
    "",
    `PUT _plugins/_security/api/internalusers/${WRITER}`,
    JSON.stringify({ password: "<choose a long password>", opendistro_security_roles: [ROLE] }, null, 2),
  ].join("\n");
}

/** The same with curl. `url` is the cluster's address, or a placeholder. */
export function curlCommands(prefix: string, url: string): string {
  const base = url.trim() || "https://opensearch.example:9200";
  const body = (v: unknown) => `'${JSON.stringify(v).replaceAll("'", "'\\''")}'`;
  return [
    `curl --cacert ca.pem -u '<admin user>:<admin password>' -X PUT \\`,
    `  -H 'Content-Type: application/json' \\`,
    `  '${base}/_plugins/_security/api/roles/${ROLE}' \\`,
    `  -d ${body(roleBody(prefix))}`,
    "",
    `curl --cacert ca.pem -u '<admin user>:<admin password>' -X PUT \\`,
    `  -H 'Content-Type: application/json' \\`,
    `  '${base}/_plugins/_security/api/internalusers/${WRITER}' \\`,
    `  -d ${body({ password: "<choose a long password>", opendistro_security_roles: [ROLE] })}`,
  ].join("\n");
}

// ---------------------------------------------------------------------------------------
// Small formats

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

/** "just now", "4 minutes ago", "2 hours ago": the shared words (time.ts), or "never" for no time. */
export function ago(at: number | null | undefined, now: number): string {
  return at ? formatRelative(at, now) : "never";
}

export type ShipState = "off" | "paused" | "not_configured" | "on";

/** The word and the shape of the state, so that it is never colour alone. */
export function stateLabel(state: ShipState, failing: boolean): { word: string; shape: "dot" | "ring" | "bars" | "warn" | "cross" } {
  if (state === "off") return { word: "Off", shape: "ring" };
  if (state === "paused") return { word: "Paused", shape: "bars" };
  if (state === "not_configured") return { word: "Needs setup", shape: "warn" };
  return failing ? { word: "Retrying", shape: "cross" } : { word: "Shipping", shape: "dot" };
}

/** Where the wizard has not been completed: the first step whose condition is not met. */
export function firstUndone(done: { connected: boolean; template: boolean; chosen: boolean; verified: boolean }): number {
  if (!done.connected) return 1;
  if (!done.template) return 2;
  if (!done.chosen) return 4;
  if (!done.verified) return 5;
  return 6;
}

// ---------------------------------------------------------------------------------------
// What the server answers

export type AuthKind = "none" | "basic" | "api_key";

export interface Settings {
  enabled: boolean; paused: boolean; url: string; auth_kind: AuthKind; username: string;
  secret_set: boolean; secret_hint: string; ca_pem: string; index_prefix: string; rotation: Rotation; instance: string;
  ship_step_logs: boolean; ship_audit_events: boolean; ship_run_events: boolean; ship_existing: boolean;
  batch_documents: number; batch_bytes: number; flush_seconds: number; gzip: boolean;
  index_shards: number; index_replicas: number; refresh_seconds: number; retention_days: number; keep_max_days: number;
  dashboards_url: string;
}

export interface Status {
  state: ShipState; last_success_at: number | null; last_error: Failure | null; last_error_at: number | null;
  documents_shipped: number; documents_skipped: number; retried: number; skipped_since_start: number;
  last_skip: string | null; pending_log_bytes: number; pending_steps: number; pending_events: number;
  current_index: string; buffered_bytes: number; buffered_peak: number; cluster: string | null;
}

export interface Sample { index: string; id: string; document: Record<string, unknown> }
export interface View { settings: Settings; status: Status; samples: Record<"step_log" | "audit" | "run_event", Sample> }

export interface Check { name: string; state: "ok" | "failed" | "unverified" | "skipped"; detail: string }
export interface Report {
  ok: boolean; cluster_name: string; version: string; distribution: string; health: string; tls: string;
  authentication: string; checks: Check[]; failure: Failure | null; elapsed_ms: number;
}

export interface Plan {
  action: "create" | "update" | "up_to_date"; foreign: boolean; existing_version: number | null; version: number;
  name: string; path: string; body: string; changes: { path: string; from: string; to: string }[];
  keep_min_days?: number; keep_max_days?: number;
}
export type PieceState = "missing" | "up_to_date" | "outdated" | "foreign" | "unknown";
export interface Inspection {
  reachable: boolean; failure: Failure | null;
  template: { state: PieceState; plan: Plan; failure: Failure | null };
  retention: { state: PieceState; plan: Plan; failure: Failure | null };
  index: { name: string; exists: boolean | null };
  strangers: string[]; strangers_known: boolean;
}
export interface Applied { outcome: string; plan: Plan | null; failure: Failure | null }
export interface Made { outcome: string; index: string; failure: Failure | null }
export interface Sent { outcome: string; id: string; index: string; found_after: number | null; failure: Failure | null }
export interface Removed { outcome: string; failure: Failure | null }

/** The words for what an object's state means to the admin. */
export const pieceWord: Record<PieceState, string> = {
  missing: "Not created", up_to_date: "Up to date", outdated: "Update available", foreign: "Made by someone else", unknown: "Could not be read",
};

// ---------------------------------------------------------------------------------------
// The form

/** What the wizard's fields hold. `secret` is typed, sent once, and never kept or remembered. */
export interface Form {
  url: string; auth_kind: AuthKind; username: string; secret: string; ca_pem: string; instance: string;
  index_prefix: string; rotation: Rotation; index_shards: number; index_replicas: number; refresh_seconds: number;
  retention_days: number; ship_step_logs: boolean; ship_audit_events: boolean; ship_run_events: boolean;
  ship_existing: boolean; batch_documents: number; batch_bytes: number; flush_seconds: number; gzip: boolean;
  dashboards_url: string;
}

/** The server's settings, with what was remembered where the server has nothing yet. */
export function toForm(s: Settings, remembered: Remembered): Form {
  const fresh = !s.url && !s.enabled;
  return {
    url: s.url || (fresh ? remembered.url : ""),
    auth_kind: s.url || !fresh ? s.auth_kind : remembered.auth_kind,
    username: s.username || (fresh ? remembered.username : ""),
    secret: "", ca_pem: s.ca_pem,
    // The server made this name up and keeps it. The wizard never replaces it with a guess.
    instance: s.instance,
    index_prefix: fresh ? remembered.index_prefix || s.index_prefix : s.index_prefix,
    rotation: fresh ? remembered.rotation : s.rotation,
    index_shards: s.index_shards, index_replicas: s.index_replicas, refresh_seconds: s.refresh_seconds,
    retention_days: s.retention_days, ship_step_logs: s.ship_step_logs, ship_audit_events: s.ship_audit_events,
    ship_run_events: s.ship_run_events, ship_existing: s.ship_existing, batch_documents: s.batch_documents,
    batch_bytes: s.batch_bytes, flush_seconds: s.flush_seconds, gzip: s.gzip, dashboards_url: s.dashboards_url,
  };
}

/** Only the fields that differ from what the server has, plus the secret if one was typed. */
export function formChanges(f: Form, s: Settings): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const key of Object.keys(f) as (keyof Form)[]) {
    if (key === "secret") continue;
    if (f[key] !== (s as unknown as Form)[key]) out[key] = f[key];
  }
  if (f.secret) out.secret = f.secret;
  return out;
}

/** The part of the form the wizard may keep between visits. */
export function rememberedFrom(f: Form, step: number, reached: number, setupUser: string): Remembered {
  return {
    step, reached, url: f.url, auth_kind: f.auth_kind, username: f.username, index_prefix: f.index_prefix,
    rotation: f.rotation, instance: f.instance, setup_user: setupUser,
  };
}

// ---------------------------------------------------------------------------------------
// Credentials for one step, and times

/** Credentials typed for the buttons of one step. Kept in memory only, never stored or remembered. */
export interface Once { use: boolean; kind: "basic" | "api_key"; username: string; password: string; key: string }

export const emptyOnce = (username = ""): Once => ({ use: false, kind: "basic", username, password: "", key: "" });

/** The part of a request body that carries them: nothing, unless they are to be used. */
export function onceBody(o: Once): Record<string, unknown> {
  if (!o.use) return {};
  return { credentials: o.kind === "basic" ? { kind: "basic", username: o.username, password: o.password } : { kind: "api_key", key: o.key } };
}

/** At most this many rows are counted. The server stops counting there. */
export const COUNT_CAP = 100_000;
export const countText = (n: number) => (n >= COUNT_CAP ? `${COUNT_CAP.toLocaleString("en-US")} or more` : n.toLocaleString("en-US"));
