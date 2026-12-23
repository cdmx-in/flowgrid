// The person in the top bar: initials, a colour that is the same for the same name, and the menu.
import type { Me } from "./api";
import type { Portal } from "./routes";

/** Up to two letters: the first letters of the first two words, or the first two letters of one. */
export function initials(name: string): string {
  const parts = name.trim().split(/[\s._\-@+]+/).filter(Boolean);
  const first = (s: string) => Array.from(s)[0] ?? "";
  const letters = parts.length > 1 ? first(parts[0]!) + first(parts[1]!) : Array.from(parts[0] ?? "").slice(0, 2).join("");
  return Array.from(letters.toLocaleUpperCase()).slice(0, 2).join("") || "?";
}

/** How many colours `.av0` to `.av5` in style.css make. */
export const AVATAR_COLOURS = 6;

/** FNV-1a, so that the same name is always the same colour, on every device. */
export function avatarColour(name: string): number {
  let h = 0x811c9dc5;
  for (const ch of name) {
    h ^= ch.codePointAt(0)!;
    h = Math.imul(h, 0x01000193);
  }
  return (h >>> 0) % AVATAR_COLOURS;
}

/** The role badge: what the app knows about the person, which is the instance-wide flag. */
export const roleLabel = (me: Me) => (me.admin ? "Admin" : "Member");

export interface MenuItem {
  id: string;
  label: string;
  /** A page to go to. */
  to?: string;
  /** Ends the session. */
  logout?: boolean;
  visible?: (me: Me, portal: Portal) => boolean;
}

/** The user menu. To add an item, add one line; keep "Log out" last. */
export const userMenu: (MenuItem | "divider")[] = [
  { id: "account", label: "Account", to: "/account" },
  { id: "admin", label: "Admin portal", to: "/mgmt", visible: (me, portal) => me.admin && portal === "user" },
  { id: "app", label: "Back to app", to: "/", visible: (_me, portal) => portal === "admin" },
  "divider",
  { id: "logout", label: "Log out", logout: true },
];

/** The items `me` sees in `portal`, with no divider at an end or twice in a row. */
export function menuFor(me: Me, portal: Portal): (MenuItem | "divider")[] {
  const out: (MenuItem | "divider")[] = [];
  for (const item of userMenu) {
    if (item !== "divider" && item.visible && !item.visible(me, portal)) continue;
    if (item === "divider" && (out.length === 0 || out[out.length - 1] === "divider")) continue;
    out.push(item);
  }
  if (out[out.length - 1] === "divider") out.pop();
  return out;
}
