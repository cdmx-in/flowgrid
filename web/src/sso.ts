// Single sign-on, the parts that are plain functions: presets, addresses, what a URL may be.
// Nothing here touches the page, so `test/sso.test.mjs` runs it under Node.

export type Kind = "google" | "authbridge" | "generic";

export interface Button { id: number; name: string; kind: Kind }

export interface Preset {
  kind: Kind;
  label: string;
  /** What the form starts with. The admin fills in the rest. */
  name: string;
  issuer: string;
  scopes: string;
  hint: string;
}

export const presets: Preset[] = [
  {
    kind: "google", label: "Google", name: "Google", issuer: "https://accounts.google.com", scopes: "openid email profile",
    hint: "In the Google Cloud console, create an OAuth client of type Web application, with the redirect address shown here as an authorized redirect URI. Google then gives you the client ID and secret.",
  },
  {
    kind: "authbridge", label: "AuthBridge", name: "AuthBridge", issuer: "", scopes: "openid email profile",
    hint: "In AuthBridge, create an application with the redirect address shown here, and add the sign-out address to its post-logout redirect URIs, which are a separate list. AuthBridge then gives you the client ID and secret.",
  },
  {
    kind: "generic", label: "Generic OpenID Connect", name: "", issuer: "", scopes: "openid email profile",
    hint: "Any provider with a discovery document at the issuer address plus /.well-known/openid-configuration. Register these addresses with it first.",
  },
];

/** What a kind is called, as its makers write it. */
export const kindLabel = (kind: string): string => (kind === "generic" ? "Generic" : presetFor(kind).label);

export const presetFor = (kind: string): Preset => presets.find((p) => p.kind === kind) ?? presets[2]!;

/** A path on this site, or nothing: the same rule the server applies to `next`. */
export function safePath(path: string | null | undefined): string {
  if (!path || !path.startsWith("/") || path.startsWith("//") || path.length > 256) return "";
  return /[\u0000-\u001f\u007f\\ ]/.test(path) ? "" : path;
}

/** Where the sign-in page was asked to return to: `?next=/runs/4`. */
export const nextOf = (search: string): string => safePath(new URLSearchParams(search).get("next"));

/** The address a "Continue with" button goes to. */
export function startUrl(id: number, next = ""): string {
  const path = safePath(next);
  return `/api/auth/oidc/${id}/start${path ? `?next=${encodeURIComponent(path)}` : ""}`;
}

/** What a failed sign-in says, by the `why` the server gives. */
const FAILURES: Record<string, string> = {
  access: "Account not found or inactive. Contact your administrator.",
  email: "No verified email address from your sign-in provider.",
  retry: "Sign-in did not finish. Try again.",
};

/** What to say on the sign-in page after a provider sign-in that failed, or "". */
export function signInFailure(search: string): string {
  const query = new URLSearchParams(search);
  if (!query.has("sso_error")) return "";
  const why = query.get("why") ?? "";
  return Object.hasOwn(FAILURES, why) ? FAILURES[why]! : "Could not sign you in. Contact your administrator.";
}

/** `/settings/signin`: whether people may sign in with a password. */
export interface SignInSetting { password_login: boolean; forced_on: boolean; sso_available: boolean; can_turn_off: boolean }

/** Why the password switch cannot be moved, in a line, or "". */
export function switchLocked(s: SignInSetting): string {
  if (s.forced_on) return "Forced on by FLOWGRID_FORCE_PASSWORD_LOGIN.";
  // Stored off, but passwords are accepted while no provider can be used.
  if (!s.password_login && !s.sso_available) return "On for now: no single sign-on provider is enabled.";
  if (!s.password_login || s.can_turn_off) return "";
  return s.sso_available ? "Sign in through single sign-on first, then you can turn this off." : "No single sign-on provider. Add one before turning this off.";
}

/** Where the provider's logout is: an https address, or http on this machine. Anything else is ignored. */
export function logoutTarget(url: unknown): string {
  if (typeof url !== "string" || url.length > 4096) return "";
  let parsed: URL;
  try { parsed = new URL(url); } catch { return ""; }
  const local = ["localhost", "127.0.0.1", "[::1]"].includes(parsed.hostname);
  return parsed.protocol === "https:" || (parsed.protocol === "http:" && local) ? parsed.href : "";
}

/** "Example.com, corp.example" into the words the server stores. */
export const domainList = (text: string): string[] =>
  text.split(/[\s,]+/).map((d) => d.toLowerCase()).filter(Boolean);

/** Why the form cannot be sent yet, in a sentence, or nothing. */
export function problem(f: { name: string; issuer: string; client_id: string; scopes: string; domains: string; kind?: Kind; allowed_groups?: string; admin_groups?: string }): string {
  if (!f.name.trim()) return "Give the provider a name. It is on the sign-in button.";
  if (!/^https:\/\/[^\s/?#@]+[^\s?#]*$/.test(f.issuer.trim()) && !/^http:\/\/(localhost|127\.0\.0\.1|\[::1\])(:\d+)?([^\s?#]*)$/.test(f.issuer.trim())) {
    return "The issuer is an https address, such as https://accounts.google.com. Plain http works only for localhost.";
  }
  if (!f.client_id.trim()) return "Enter the client ID the provider gave you.";
  const scopes = f.scopes.trim().split(/\s+/);
  if (!scopes.includes("openid")) return "The scopes must include openid.";
  if (f.kind === "authbridge" && `${f.allowed_groups ?? ""}${f.admin_groups ?? ""}`.trim() && !scopes.includes("groups")) {
    return "Add groups to the scopes. Without it, AuthBridge sends no group names.";
  }
  if (domainList(f.domains).some((d) => !/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(d))) return "Domains look like example.com, separated by spaces.";
  return "";
}

export interface Provider {
  id: number; name: string; kind: Kind; issuer: string; client_id: string; has_secret: boolean;
  scopes: string; domains: string; create_users: boolean; link_by_email: boolean; enabled: boolean;
  /** Group names, comma separated: who may sign in ("" is anyone), and who is an admin. */
  allowed_groups: string; admin_groups: string;
  redirect_uri: string | null; identities: number;
}
export interface Listing { unavailable: string | null; next_redirect_uri: string | null; post_logout_uri: string | null; providers: Provider[] }
export interface Linked {
  id: number; user_id: number; user_email: string; provider_id: number; provider: string;
  /** The address the provider gave. `user_email` is the user's own. */
  email: string; created_at: number; last_login_at: number;
}
export interface Identities {
  identities: Linked[]; users: { id: number; email: string; password: boolean }[]; providers: number;
}
