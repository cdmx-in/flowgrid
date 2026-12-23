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

/** The reference the server puts on a failed sign-in, or nothing. Shown as text only. */
export function failureReference(search: string): string {
  const ref = new URLSearchParams(search).get("sso_error") ?? "";
  return /^[A-Za-z0-9_-]{8}$/.test(ref) ? ref : "";
}

/** What a failed sign-in is called, by the `why` the server gives. Anything else is a fault of the set-up. */
const FAILURES: Record<string, { title: string; text: string }> = {
  access: { title: "You don't have access", text: "This account has no access to Flowgrid. Ask your administrator to add you." },
  email: { title: "No verified email address", text: "Your sign-in provider did not send a verified email address. Verify your email there, then try again." },
  retry: { title: "Please try again", text: "That sign-in could not be completed. Wait a moment, then try again." },
};
const SETUP_FAULT = { title: "Single sign-on is not working", text: "This is a set-up problem, not your account. Give your administrator this reference." };

/** What to say after a sign-in that failed, or nothing. Only a set-up fault has a reference to hand on: the others say what to do. */
export function signInFailure(search: string): { title: string; text: string; reference: string } | null {
  const reference = failureReference(search);
  if (!reference) return null;
  const why = new URLSearchParams(search).get("why") ?? "";
  return Object.hasOwn(FAILURES, why) ? { ...FAILURES[why]!, reference: "" } : { ...SETUP_FAULT, reference };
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
export function problem(f: { name: string; issuer: string; client_id: string; scopes: string; domains: string }): string {
  if (!f.name.trim()) return "Give the provider a name. It is on the sign-in button.";
  if (!/^https:\/\/[^\s/?#@]+[^\s?#]*$/.test(f.issuer.trim()) && !/^http:\/\/(localhost|127\.0\.0\.1|\[::1\])(:\d+)?([^\s?#]*)$/.test(f.issuer.trim())) {
    return "The issuer is an https address, such as https://accounts.google.com. Plain http works only for localhost.";
  }
  if (!f.client_id.trim()) return "Enter the client ID the provider gave you.";
  if (!f.scopes.trim().split(/\s+/).includes("openid")) return "The scopes must include openid.";
  if (domainList(f.domains).some((d) => !/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(d))) return "Domains look like example.com, separated by spaces.";
  return "";
}

export interface Provider {
  id: number; name: string; kind: Kind; issuer: string; client_id: string; has_secret: boolean;
  scopes: string; domains: string; create_users: boolean; link_by_email: boolean; enabled: boolean;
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
