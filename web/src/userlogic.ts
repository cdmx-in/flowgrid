// What may be done to which user, and the rules for an address and a password. Pure: users.tsx draws it, node tests it.
// The server enforces the real rules; these only keep the screen from offering what will be refused.
import type { User } from "./api";

export const EMAIL_MAX = 254;
export const NAME_MAX = 100;
export const PASSWORD_MIN = 12;
export const PASSWORD_MAX = 256;

/** The server's rule for an address (`email_address` in src/server/api.rs): trimmed, printable ASCII, at most 254, one "@",
 *  1 to 64 without spaces before it, and after it two or more names of letters, digits and dashes, joined by dots. The server
 *  lower-cases it, so `taken` is compared that way. Returns what is wrong, or "". */
export function emailProblem(email: string, taken: string[] = []): string {
  const address = email.trim();
  if (!address) return "Enter an email address.";
  if (address.length > EMAIL_MAX) return `At most ${EMAIL_MAX} characters.`;
  if (/[^\x20-\x7e]/.test(address)) return "Use plain English letters, digits and symbols only.";
  const [local, domain, more] = address.split("@");
  if (!local || !domain || more !== undefined) return "Enter an address like name@example.com.";
  if (local.length > 64) return "At most 64 characters before the @.";
  if (local.includes(" ")) return "No spaces before the @.";
  if (!domain.includes(".")) return "The part after the @ needs a dot, as in example.com.";
  if (!/^[a-z0-9-]+(\.[a-z0-9-]+)+$/i.test(domain)) return "After the @, use letters, digits, dashes and single dots, as in example.com.";
  if (taken.includes(address.toLowerCase())) return "That address is taken.";
  return "";
}

/** The server's rule for a name: at most 100 characters once trimmed, and no control characters. Empty is allowed. */
export function nameProblem(name: string): string {
  if (Array.from(name.trim()).length > NAME_MAX) return `At most ${NAME_MAX} characters.`;
  return /\p{Cc}/u.test(name.trim()) ? "Remove the tabs, line breaks and other control characters." : "";
}

/** What an edit of `user` sends: only what changed. A `name` of "" clears it. An address is compared as the server keeps it. */
export function userChanges(user: { name: string; email: string }, name: string, email: string): { name?: string; email?: string } {
  const out: { name?: string; email?: string } = {};
  if (name.trim() !== user.name) out.name = name.trim();
  if (email.trim().toLowerCase() !== user.email.toLowerCase()) out.email = email.trim().toLowerCase();
  return out;
}

/** The one line beside a disabled "Add user": what is still missing. "" when the form can be sent. */
export function addUserWhy(name: string, email: string, password: string, taken: string[]): string {
  if (nameProblem(name)) return "Check the name.";
  const short = passwordProblem(password);
  if (!email.trim() && short) return `Enter an email address and a password of ${PASSWORD_MIN} characters or more.`;
  const mail = emailProblem(email, taken);
  if (mail) return email.trim() ? "Check the email address." : mail;
  return short ? `Enter a password of ${PASSWORD_MIN} characters or more.` : "";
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
