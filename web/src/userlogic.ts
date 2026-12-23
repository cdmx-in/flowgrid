// What may be done to which user, and the rules for a name and a password. Pure: users.tsx draws it, node tests it.
// The server enforces the real rules; these only keep the screen from offering what will be refused.
import type { User } from "./api";

export const USERNAME_MAX = 64;
export const PASSWORD_MIN = 12;
export const PASSWORD_MAX = 256;

/** The server's rule: 1 to 64 of a-z 0-9 . _ - . Returns what is wrong, or "". */
export function usernameProblem(name: string, taken: string[] = []): string {
  if (!name) return "Enter a username.";
  if (name.length > USERNAME_MAX) return `At most ${USERNAME_MAX} characters.`;
  if (/[A-Z]/.test(name)) return "Use lower case letters only.";
  if (!/^[a-z0-9._-]+$/.test(name)) return "Use a-z, 0-9, dot, dash and underscore only.";
  if (taken.includes(name)) return "That username is taken.";
  return "";
}

/** The server's only rule for a password is its length. */
export function passwordProblem(password: string): string {
  if (password.length < PASSWORD_MIN) return `${PASSWORD_MIN} characters or more.`;
  if (password.length > PASSWORD_MAX) return `At most ${PASSWORD_MAX} characters.`;
  return "";
}

// No 0 O o 1 l I i: a password that is read aloud or copied by eye.
export const PASSWORD_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghjkmnpqrstuvwxyz23456789";
/** `length` characters, filled by `fill` (crypto.getRandomValues by default), without modulo bias. */
export function generatePassword(length = 20, fill: (a: Uint32Array<ArrayBuffer>) => void = (a) => { crypto.getRandomValues(a); }): string {
  const n = PASSWORD_ALPHABET.length;
  const limit = Math.floor(0x1_0000_0000 / n) * n;
  let out = "";
  while (out.length < length) {
    const values = new Uint32Array(length * 2);
    fill(values);
    for (const v of values) if (v < limit && out.length < length) out += PASSWORD_ALPHABET[v % n];
  }
  return out;
}

/** 0 to 4, for a meter: only length counts, because only length is asked for. */
export const lengthMeter = (password: string) => (password.length === 0 ? 0 : Math.min(4, Math.ceil((password.length / 20) * 4)));

/** Why `action` may not be done to `user` by `me`, or "" when it may. The server still decides. */
export function whyNot(action: "disable" | "demote", user: User, me: { id: number }, users: User[]): string {
  if (action === "disable" && user.id === me.id) return "You cannot disable your own account.";
  const active = users.filter((u) => u.admin && !u.disabled).length;
  if (user.admin && !user.disabled && active <= 1) return "This is the last administrator.";
  return "";
}
