// What a notification channel is, and what its form sends. Pure: notify.tsx draws it, node tests it.
// The server enforces the real rules; these only keep the screen from offering what will be refused.

export type Tls = "starttls" | "tls" | "none";
export type Kind = "chat" | "email" | "whatsapp";
type Common = {
  id: number; name: string; enabled: boolean; pending: number; failed: number; last_error: string;
  projects: number; all_projects: boolean; allowed: number[]; dropped: number;
};
export type Chat = Common & { kind: "chat"; hint: string };
export type Email = Common & {
  kind: "email"; host: string; port: number; tls: Tls; username: string;
  from: string; reply_to: string; to: string[]; ca_pem: string;
};
export type WhatsApp = Common & {
  kind: "whatsapp"; phone_number_id: string; template: string; language: string; to: string[];
};
export type Channel = Chat | Email | WhatsApp;

export const kinds: Record<Kind, string> = { chat: "Google Chat", email: "Email", whatsapp: "WhatsApp" };
/** The name of each kind's icon in icons.tsx. */
export const kindIcons: Record<Kind, string> = { chat: "chat", email: "mail", whatsapp: "whatsapp" };

export const MAX_RECIPIENTS = 20;
export const DEFAULT_LANGUAGE = "en_US";

/** The body to register as a WhatsApp template. The server fills in these four parameters, in this order
 *  (src/server/notify/whatsapp.rs holds the same text, and a test keeps the two equal). */
export const TEMPLATE_TEXT = "MillGate: run {{2}} of {{1}} {{3}}.\n\nOpen the run: {{4}}\n\nSent by MillGate, your CI server.";
export const TEMPLATE_PARAMETERS: readonly (readonly [string, string])[] = [
  ["{{1}}", "The project name"],
  ["{{2}}", "The run number"],
  ["{{3}}", "What happened to the run, in words: succeeded, failed, was cancelled, timed out, was lost"],
  ["{{4}}", "The link to the run"],
];

/** A phone number in international form: a plus, then 8 to 15 digits, the first not 0. */
export const phoneOk = (n: string) => /^\+[1-9][0-9]{7,14}$/.test(n);

/** What a person types for a number: spaces, dashes, dots and brackets are dropped. */
export const normalizePhone = (text: string) => text.replace(/[\s().-]/g, "");

/** The numbers of a list typed with commas, semicolons or new lines between them, or only a plus sign at the start
 *  of each (a number may have spaces inside it). Each is normalised, none is empty, none is there twice. */
export function splitRecipients(text: string): string[] {
  const seen = new Set<string>();
  for (const part of text.split(/[,;\n]+|(?=\+)/)) {
    const n = normalizePhone(part);
    if (n) seen.add(n);
  }
  return [...seen];
}

/** What is wrong with a list of numbers, or "". It never repeats a number: it counts them. */
export function recipientsProblem(text: string): string {
  const numbers = splitRecipients(text);
  if (numbers.length === 0) return "Add at least one phone number.";
  if (numbers.length > MAX_RECIPIENTS) return `At most ${MAX_RECIPIENTS} numbers.`;
  const at = numbers.findIndex((n) => !phoneOk(n));
  if (at >= 0) return `Number ${at + 1} is not in international form: a plus sign, the country code and the number, 8 to 15 digits.`;
  return "";
}

/** `+91 ••••• 1234`: how a number is written where it is not the point. */
export function maskPhone(n: string): string {
  const digits = n.replace(/\D/g, "");
  return digits.length < 8 ? "+•••••" : `+${digits.slice(0, 2)} ••••• ${digits.slice(-4)}`;
}

/** What the form sends: only what was filled in, so that an empty secret keeps the stored one. */
export function body(kind: Kind, form: FormData) {
  const text = (name: string) => String(form.get(name) ?? "");
  const out: Record<string, unknown> = {
    name: text("name"),
    all_projects: form.has("all_projects"),
    projects: form.getAll("project").map(Number),
  };
  if (kind === "chat") {
    if (text("webhook_url")) out.webhook_url = text("webhook_url");
    return out;
  }
  if (kind === "whatsapp") {
    Object.assign(out, {
      phone_number_id: text("phone_number_id").trim(), template: text("template").trim(),
      language: text("language").trim() || DEFAULT_LANGUAGE, to: splitRecipients(text("to")),
    });
    if (text("access_token")) out.access_token = text("access_token").trim();
    return out;
  }
  Object.assign(out, {
    host: text("host"), port: Number(text("port")), tls: text("tls"), username: text("username"),
    from: text("from"), reply_to: text("reply_to"), to: text("to").split(/[\s,;]+/).filter(Boolean),
    ca_pem: text("ca_pem").trim(),
  });
  if (text("password")) out.password = text("password");
  return out;
}

/** Whether the form now sends the secret somewhere it was not sent before: the server then asks for it again. */
export function moved(channel: Channel | undefined, form: FormData) {
  const text = (name: string) => String(form.get(name) ?? "");
  if (channel?.kind === "email") {
    return text("host") !== channel.host || Number(text("port")) !== channel.port || text("tls") !== channel.tls
      || text("username") !== channel.username || text("ca_pem").trim() !== channel.ca_pem.trim();
  }
  if (channel?.kind === "whatsapp") return text("phone_number_id").trim() !== channel.phone_number_id;
  return false;
}

/** What is wrong with the form before it is sent, or "". The server checks it all again. */
export function problem(kind: Kind, form: FormData): string {
  if (kind !== "whatsapp") return "";
  const text = (name: string) => String(form.get(name) ?? "").trim();
  if (!/^[0-9]{5,24}$/.test(text("phone_number_id"))) return "The phone number ID is 5 to 24 digits, as Meta shows it. It is not the phone number.";
  if (!/^[a-z0-9_]{1,512}$/.test(text("template"))) return "The template name is lower case letters, digits and underscores, as registered with Meta.";
  if (!/^[a-z]{2,3}(_[A-Z]{2})?$/.test(text("language") || DEFAULT_LANGUAGE)) return "The language is a Meta code such as en_US or pt_BR.";
  const token = text("access_token");
  if (token && !/^[\x21-\x7e]{1,1024}$/.test(token)) return "The access token has no spaces or line breaks.";
  return recipientsProblem(String(form.get("to") ?? ""));
}
