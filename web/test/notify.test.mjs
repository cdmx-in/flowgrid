// Notification channels: what the form sends, what it refuses before sending, the WhatsApp template, and the page's parts drawn.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  DEFAULT_LANGUAGE, MAX_RECIPIENTS, TEMPLATE_PARAMETERS, TEMPLATE_TEXT, body, kindIcons, kinds, maskPhone, moved, normalizePhone, phoneOk, problem,
  recipientsProblem, splitRecipients,
} from "../src/notifylogic.ts";
import { components, draw, React } from "./render.mjs";

const h = React.createElement;
const { ChannelFields, kindOptions, Select } = components;

/** A form as the browser builds it: only the fields given, and a repeated name once for each value. */
const form = (fields) => {
  const data = new FormData();
  for (const [name, value] of Object.entries(fields)) for (const v of [].concat(value)) data.append(name, v);
  return data;
};
const whatsapp = (extra = {}) => ({
  name: "Phones", phone_number_id: "109876543210987", template: "millgate_run_finished", language: "en_US", to: "+919876541234, +14155552671", ...extra,
});
const existing = { id: 1, kind: "whatsapp", name: "Phones", enabled: true, pending: 0, failed: 0, last_error: "", projects: 0, all_projects: false, allowed: [], dropped: 0,
  phone_number_id: "109876543210987", template: "millgate_run_finished", language: "en_US", to: ["+919876541234", "+14155552671"] };

test("the template the page shows is the one the server fills in, in the same order", () => {
  const rust = readFileSync(new URL("../../src/server/notify/whatsapp.rs", import.meta.url), "utf8");
  const literal = rust.match(/pub const TEMPLATE_TEXT: &str =\s*"((?:[^"\\]|\\.)*)";/s)?.[1];
  assert.ok(literal, "TEMPLATE_TEXT in whatsapp.rs");
  assert.equal(literal.replace(/\\n/g, "\n"), TEMPLATE_TEXT);
  for (const [n] of TEMPLATE_PARAMETERS) assert.equal(TEMPLATE_TEXT.split(n).length - 1, 1, `${n} once`);
  assert.deepEqual(TEMPLATE_PARAMETERS.map(([n]) => n), ["{{1}}", "{{2}}", "{{3}}", "{{4}}"]);
  // Meta refuses a template that starts or ends with a parameter.
  assert.ok(!TEMPLATE_TEXT.startsWith("{{") && !TEMPLATE_TEXT.endsWith("}}"));
  // The page's constants are the server's.
  assert.equal(MAX_RECIPIENTS, 20);
  assert.equal(DEFAULT_LANGUAGE, "en_US");
  assert.match(rust, /pub const DEFAULT_LANGUAGE: &str = "en_US";/);
  assert.match(rust, /pub const MAX_RECIPIENTS: usize = 20;/);
});

test("phone numbers: international form, as the server checks it", () => {
  for (const ok of ["+919876541234", "+14155552671", "+12345678", "+123456789012345"]) assert.ok(phoneOk(ok), ok);
  for (const bad of ["919876541234", "+0123456789", "+1234567", "+1234567890123456", "+91 98765 41234", "+91-9876541234", "", "+", "++919876541234"]) assert.ok(!phoneOk(bad), bad);
  assert.equal(normalizePhone("+91 (98765) 41-234"), "+919876541234");
  assert.equal(maskPhone("+919876541234"), "+91 ••••• 1234");
  assert.equal(maskPhone("+1234567"), "+•••••");
});

test("a list of recipients: commas, semicolons, new lines, or a plus sign for each; spaces inside a number; each once", () => {
  assert.deepEqual(splitRecipients("+919876541234, +14155552671"), ["+919876541234", "+14155552671"]);
  assert.deepEqual(splitRecipients("+91 98765 41234\n+1 (415) 555-2671;"), ["+919876541234", "+14155552671"]);
  assert.deepEqual(splitRecipients("+91 98765 41234 +1 415 555 2671"), ["+919876541234", "+14155552671"]);
  assert.deepEqual(splitRecipients("+14155552671,+14155552671, +1 415 555 2671"), ["+14155552671"]);
  assert.deepEqual(splitRecipients(" , ;\n "), []);
  assert.equal(recipientsProblem("+919876541234"), "");
  assert.match(recipientsProblem(""), /at least one/i);
  assert.match(recipientsProblem(Array.from({ length: 21 }, (_, i) => `+1415555${String(i).padStart(4, "0")}`).join(",")), /At most 20/);
  assert.equal(recipientsProblem(Array.from({ length: 20 }, (_, i) => `+1415555${String(i).padStart(4, "0")}`).join(",")), "");
  // It says which, by position, and does not repeat what was typed.
  const why = recipientsProblem("+919876541234, 14155552671");
  assert.match(why, /Number 2 is not in international form/);
  assert.ok(!why.includes("14155552671"));
});

test("the form: what each kind sends, and an empty secret is not sent", () => {
  assert.deepEqual(body("whatsapp", form(whatsapp({ access_token: "token-value", all_projects: "on", project: ["3", "4"] }))), {
    name: "Phones", all_projects: true, projects: [3, 4], phone_number_id: "109876543210987", template: "millgate_run_finished", language: "en_US",
    to: ["+919876541234", "+14155552671"], access_token: "token-value",
  });
  const kept = body("whatsapp", form(whatsapp({ access_token: "", language: "" })));
  assert.ok(!("access_token" in kept), "an empty token keeps the stored one");
  assert.equal(kept.language, "en_US");
  assert.equal(kept.all_projects, false);
  assert.deepEqual(body("chat", form({ name: "Room", webhook_url: "" })), { name: "Room", all_projects: false, projects: [] });
  assert.equal(body("chat", form({ name: "Room", webhook_url: "https://chat.googleapis.com/x" })).webhook_url, "https://chat.googleapis.com/x");
  const mail = body("email", form({ name: "Mail", host: "smtp.example.com", port: "587", tls: "starttls", username: "u", password: "", from: "a@b.co", reply_to: "", to: "x@b.co, y@b.co\nz@b.co", ca_pem: " " }));
  assert.deepEqual(mail.to, ["x@b.co", "y@b.co", "z@b.co"]);
  assert.ok(!("password" in mail));
  assert.equal(mail.port, 587);
});

test("moving a channel is known before the server refuses it", () => {
  assert.equal(moved(existing, form(whatsapp())), false);
  assert.equal(moved(existing, form(whatsapp({ template: "other", to: "+14155552671" }))), false, "only the sending number moves the token");
  assert.equal(moved(existing, form(whatsapp({ phone_number_id: "222222222222222" }))), true);
  assert.equal(moved(existing, form(whatsapp({ phone_number_id: " 109876543210987 " }))), false);
  const mail = { ...existing, kind: "email", host: "smtp.example.com", port: 587, tls: "starttls", username: "u", ca_pem: "" };
  assert.equal(moved(mail, form({ host: "smtp.example.com", port: "587", tls: "starttls", username: "u", ca_pem: "" })), false);
  assert.equal(moved(mail, form({ host: "smtp.other.com", port: "587", tls: "starttls", username: "u", ca_pem: "" })), true);
  assert.equal(moved({ kind: "chat" }, form({})), false);
  assert.equal(moved(undefined, form({})), false);
});

test("the WhatsApp form is checked before it is sent", () => {
  assert.equal(problem("whatsapp", form(whatsapp({ access_token: "token-value" }))), "");
  assert.equal(problem("whatsapp", form(whatsapp())), "", "editing: the token may stay empty");
  assert.match(problem("whatsapp", form(whatsapp({ phone_number_id: "+919876541234" }))), /phone number ID/);
  assert.match(problem("whatsapp", form(whatsapp({ phone_number_id: "1234" }))), /phone number ID/);
  assert.match(problem("whatsapp", form(whatsapp({ template: "Millgate Run" }))), /template name/);
  assert.match(problem("whatsapp", form(whatsapp({ language: "english" }))), /language/);
  assert.match(problem("whatsapp", form(whatsapp({ access_token: "two words" }))), /token/);
  assert.match(problem("whatsapp", form(whatsapp({ to: "9876541234" }))), /Number 1/);
  assert.match(problem("whatsapp", form(whatsapp({ to: "" }))), /at least one/i);
  assert.equal(problem("email", form({})), "");
  assert.equal(problem("chat", form({})), "");
});

test("the kinds: a name and an icon each, WhatsApp among them", () => {
  assert.deepEqual(kinds, { chat: "Google Chat", email: "Email", whatsapp: "WhatsApp" });
  assert.deepEqual(kindIcons, { chat: "chat", email: "mail", whatsapp: "whatsapp" });
  assert.deepEqual(kindOptions.map((o) => [o.value, o.label]), [["chat", "Google Chat"], ["email", "Email"], ["whatsapp", "WhatsApp"]]);
  assert.ok(kindOptions.every((o) => o.icon), "every option has an icon");
  // The dropdown shows the icon of the kind chosen, in its trigger: the handset of WhatsApp, not the bubble of Chat.
  const icon = (value) => draw(h(Select, { options: kindOptions, value })).match(/<svg.*?<\/svg>/s)?.[0] ?? "";
  assert.ok(icon("whatsapp").length > 0);
  assert.notEqual(icon("whatsapp"), icon("chat"));
  assert.notEqual(icon("whatsapp"), icon("email"));
  assert.match(draw(h(Select, { options: kindOptions, value: "whatsapp" })), /WhatsApp/);
});

test("the WhatsApp fields: the sending number, the token that is stored and not shown, the template, the numbers", () => {
  let html = draw(h(ChannelFields, { kind: "whatsapp", projects: [] }));
  for (const name of ["phone_number_id", "access_token", "template", "language", "to"]) assert.match(html, new RegExp(`name="${name}"`), name);
  assert.match(html, /name="access_token"[^>]*type="password"|type="password"[^>]*name="access_token"/);
  assert.match(html, /name="access_token"[^>]*required|required[^>]*name="access_token"/, "a new channel needs the token");
  assert.match(html, /Stored encrypted, not shown again/);
  assert.match(html, /international form/);
  assert.match(html, /value="millgate_run_finished"/);
  assert.match(html, /value="en_US"/);
  // The template to copy is there, open for a new channel, with the four parameters named.
  assert.match(html, /<details class="template-help" open="">/);
  assert.ok(html.includes("MillGate: run {{2}} of {{1}} {{3}}."), "the template text");
  for (const [n] of TEMPLATE_PARAMETERS) assert.ok(html.includes(`<code>${n}</code>`), n);
  assert.doesNotMatch(html, /<select|style=/);
  // Editing: what is stored is filled in, the token is not asked for, and says that it is kept.
  html = draw(h(ChannelFields, { kind: "whatsapp", channel: existing, projects: [] }));
  assert.match(html, /value="109876543210987"/);
  assert.match(html, /\+919876541234, \+14155552671/);
  assert.match(html, /Stored, not shown\. Leave empty to keep it\./);
  assert.doesNotMatch(html, /name="access_token"[^>]*required/);
  assert.doesNotMatch(html, /template-help" open/, "the template is folded for a channel that exists");
  // Moving the sending number asks for the token again.
  html = draw(h(ChannelFields, { kind: "whatsapp", channel: existing, projects: [], again: true }));
  assert.match(html, /The phone number ID changed: type the token again\./);
  assert.match(html, /name="access_token"[^>]*required|required[^>]*name="access_token"/);
  // The fields of the other kinds are not on this form.
  for (const other of ["webhook_url", 'name="host"', 'name="password"']) assert.ok(!html.includes(other), other);
});

test("the other kinds still have their own fields", () => {
  const chat = draw(h(ChannelFields, { kind: "chat", projects: [] }));
  assert.match(chat, /name="webhook_url"/);
  assert.ok(!chat.includes("phone_number_id"));
  const mail = draw(h(ChannelFields, { kind: "email", projects: [] }));
  assert.match(mail, /name="host"/);
  assert.ok(!mail.includes("phone_number_id") && !mail.includes("template-help"));
});
