// What the API tokens pages work out, kept apart from the pages so that node can test it.
// Times are Unix seconds, as the server sends them. `now` is a parameter, never read here.

export const PREFIX = "fgt_";
/** What a secret scanner looks for. The server sends the same text in `limits.token_regex`. */
export const TOKEN_REGEX = "fgt_[0-9a-f]{12}_[0-9a-f]{64}";

export type Scope = "read" | "write";
export type Tone = "neutral" | "warning" | "danger";

export interface ProjectRef { id: number; name: string }
export interface TokenRow {
  /** `owner` is the address; `owner_name` is added by the admin page, which has the accounts. */
  id: number; user_id: number; owner: string; owner_name?: string; public_id: string; prefix: string; name: string;
  scope: Scope; all_projects: boolean; projects: ProjectRef[]; created_at: number;
  last_used_at: number | null; last_used_address: string | null; last_used_location?: string | null;
  expires_at: number | null; revoked_at: number | null; status: "active" | "expired" | "revoked";
}
export interface Limits {
  max_active: number; max_days: number; default_days: number; presets: number[];
  allow_no_expiry: boolean; token_regex: string;
}
export interface Listing {
  tokens: TokenRow[]; active: number; limits: Limits; projects: ProjectRef[]; base_url: string | null;
  /** What making a token asks for: the password, or for an account without one a recent sign-in. */
  proof: "password" | "recent_sign_in";
  /** Whether the session began in the last ten minutes. */
  recent: boolean;
}
export interface AdminListing { tokens: TokenRow[]; allow_no_expiry: boolean; next_cursor: string | null }
export interface Created extends TokenRow { token: string }

export const DAY = 86400;
/** A token that ends within this many days is shown as ending soon. */
export const SOON_DAYS = 7;

const plural = (n: number, unit: string) => `${n} ${unit}${n === 1 ? "" : "s"}`;

/** A length of time, in its largest whole unit: "3 days", "5 hours", "12 minutes". */
export function span(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  if (s >= DAY) return plural(Math.floor(s / DAY), "day");
  if (s >= 3600) return plural(Math.floor(s / 3600), "hour");
  if (s >= 60) return plural(Math.floor(s / 60), "minute");
  return plural(s, "second");
}

/** "just now", "5 minutes ago". */
export function ago(at: number, now: number): string {
  const s = now - at;
  return s < 45 ? "just now" : `${span(s)} ago`;
}

/** When the token was last used, or that it never was. */
export function lastUsed(at: number | null, now: number): string {
  return at === null ? "Never used" : `Used ${ago(at, now)}`;
}

export function expiryTone(expiresAt: number | null, now: number): Tone {
  if (expiresAt === null) return "neutral";
  if (expiresAt <= now) return "danger";
  return expiresAt - now < SOON_DAYS * DAY ? "warning" : "neutral";
}

export function expiryText(expiresAt: number | null, now: number): string {
  if (expiresAt === null) return "Never expires";
  if (expiresAt <= now) return `Expired ${ago(expiresAt, now)}`;
  return `Expires in ${span(expiresAt - now)}`;
}

/** What a token's pill says: revoked and expired are final, expiring is a warning. */
export type Shown = "active" | "expiring" | "expired" | "revoked";
export function shown(token: Pick<TokenRow, "status" | "expires_at">, now: number): Shown {
  if (token.status === "revoked") return "revoked";
  if (token.status === "expired" || (token.expires_at !== null && token.expires_at <= now)) return "expired";
  return expiryTone(token.expires_at, now) === "warning" ? "expiring" : "active";
}

/** What the list shows of a token: enough to tell them apart, and to find one in the audit log. */
export const tokenPrefix = (publicId: string) => `${PREFIX}${publicId}…`;

/** What each scope allows, in words for the person making the token. */
export const scopeText: Record<Scope, { title: string; text: string }> = {
  read: {
    title: "Read",
    text: "Can list your projects and read their runs, steps and logs. Cannot start or cancel anything.",
  },
  write: {
    title: "Read and write",
    text: "Can also start and cancel runs, in the projects where you are an operator or more. Nothing else: no settings, users or tokens.",
  },
};

export const shellQuote = (text: string) => `'${text.replaceAll("'", "'\\''")}'`;

/** The address the instance is reached at: the configured one, else the page's own. */
export const baseUrl = (configured: string | null, origin: string) => (configured || origin).replace(/\/+$/, "");

/** A command that works as it is, token and address filled in. */
export function curlExample(base: string, token: string, path = "/api/v1/me"): string {
  return `curl -sS -H ${shellQuote(`Authorization: Bearer ${token}`)} ${shellQuote(base + path)}`;
}

export interface Form {
  name: string; scope: string; days: number | "never"; allProjects: boolean; projects: number[];
  /** The user's password. Only for an account that has one. */
  password: string;
}

/** What is wrong with a form, by field. Empty means it can be sent. */
export function validate(
  form: Form, limits: Pick<Limits, "max_days" | "allow_no_expiry">, needsPassword = false,
): Partial<Record<keyof Form, string>> {
  const problems: Partial<Record<keyof Form, string>> = {};
  const name = form.name.trim();
  if (!name) problems.name = "Give the token a name.";
  else if ([...name].length > 64) problems.name = "Use 64 characters or fewer.";
  else if (/[\p{Cc}]/u.test(name)) problems.name = "Use one line, without control characters.";
  else if (new RegExp(TOKEN_REGEX).test(name)) problems.name = "That looks like a token. Give it a name instead.";
  if (form.scope !== "read" && form.scope !== "write") problems.scope = "Choose read or write.";
  if (form.days === "never") {
    if (!limits.allow_no_expiry) problems.days = "An admin has not allowed tokens without an expiry.";
  } else if (!Number.isInteger(form.days) || form.days < 1 || form.days > limits.max_days) {
    problems.days = `Choose 1 to ${limits.max_days} days.`;
  }
  if (!form.allProjects && form.projects.length === 0) problems.projects = "Choose at least one project.";
  if (needsPassword && !form.password) problems.password = "Enter your password.";
  return problems;
}

/** The body the server takes. */
export function body(form: Form) {
  return {
    name: form.name.trim(),
    scope: form.scope,
    ...(form.days === "never" ? { no_expiry: true } : { expires_in_days: form.days }),
    projects: form.allProjects ? null : form.projects,
    ...(form.password ? { current_password: form.password } : {}),
  };
}

/** Narrows a list of tokens by owner, status and what was typed. */
export function filterTokens(tokens: TokenRow[], now: number, by: { owner?: string; shown?: string; text?: string }): TokenRow[] {
  const text = (by.text ?? "").trim().toLowerCase();
  return tokens.filter((t) =>
    (!by.owner || t.owner === by.owner)
    && (!by.shown || shown(t, now) === by.shown)
    && (!text || [t.name, t.owner, t.owner_name ?? "", t.public_id].some((x) => x.toLowerCase().includes(text))));
}
