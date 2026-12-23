// The detail pages' shared pieces (src/entity-ui.tsx, src/tabs.tsx): what they draw, and what they promise to assistive technology.
import assert from "node:assert/strict";
import { test } from "node:test";
import { components, draw, React } from "./render.mjs";

const { Tabs, Chip, EntityHeader, Fact, FactCard, FactList, Usage } = components;
const h = React.createElement;

test("Tabs: an icon and a count sit inside the tab, and the roles and ids stay", () => {
  const tabs = [{ id: "a", label: "Overview", icon: "user" }, { id: "b", label: "Sessions", icon: "monitor", count: 3 }, { id: "c", label: "Access", count: "All" }];
  const html = draw(h(Tabs, { prefix: "u", label: "About", tabs, value: "b", onChange() {} }));
  assert.match(html, /role="tablist" aria-label="About" class="tabs-inline"/);
  assert.equal((html.match(/role="tab"/g) ?? []).length, 3);
  // The count is a part of the tab's own name, after the word.
  assert.match(html, /<span class="tab-text">Sessions<span class="tab-count">3<\/span><\/span>/);
  assert.match(html, /<span class="tab-text">Access<span class="tab-count">All<\/span><\/span>/);
  // A tab without a count has no empty badge, and the icon is decoration.
  assert.match(html, /<span class="tab-text">Overview<\/span>/);
  assert.match(html, /<svg class="ico"[^>]*aria-hidden="true"/);
  // Still one tab in the tab order.
  assert.equal((html.match(/tabindex="0"/g) ?? []).length, 1);
});

test("EntityHeader: one h1 with the name, the chips beside it, the actions as a group, the tabs in the card", () => {
  const html = draw(h(EntityHeader, {
    back: { to: "/mgmt/users", label: "Back to users" }, tile: h("b", null, "MS"), tone: "violet", title: "maria.santos",
    chips: h(Chip, { tone: "ok", icon: "check_circle" }, "Active"), summary: h("li", null, "Signs in with Password"),
    actions: h("button", { type: "button", className: "primary" }, "Manage access"), tabs: h("div", { role: "tablist", "aria-label": "T" }),
  }));
  assert.equal((html.match(/<h1/g) ?? []).length, 1);
  assert.match(html, /<h1 tabindex="-1">maria\.santos<\/h1><div class="ent-chips"><span class="tag ent-chip ent-t-ok">/);
  assert.match(html, /class="ent-head ent-t-violet"/);
  assert.match(html, /<a href="\/mgmt\/users"[^>]*>.*Back to users<\/a>/);
  assert.match(html, /class="ent-actions" role="group" aria-label="Actions"><button type="button" class="primary">Manage access/);
  assert.match(html, /<\/div><div role="tablist"[^>]*><\/div><\/header>/);
  // Without actions, chips or a summary the header has no empty boxes.
  const bare = draw(h(EntityHeader, { tile: h("b", null, "x"), title: "T" }));
  assert.doesNotMatch(bare, /ent-actions|ent-chips|ent-meta|ent-back/);
});

test("Fact: a value that is missing reads as a dash and the reason, never as a blank", () => {
  const html = draw(h(FactList, null,
    h(Fact, { label: "Last sign-in", none: "Never signed in" }),
    h(Fact, { label: "Created", none: "Not recorded" }, ""),
    h(Fact, { label: "Sessions", none: "No open sessions" }, null),
    h(Fact, { label: "Username" }, "maria"),
    h(Fact, { label: "Count" }, 0),
  ));
  assert.match(html, /<dd><span class="ent-none"><span aria-hidden="true">–<\/span> Never signed in<\/span><\/dd>/);
  assert.match(html, /Not recorded/);
  assert.match(html, /No open sessions/);
  assert.match(html, /<dd>maria<\/dd>/);
  // A zero is a value.
  assert.match(html, /<dt>Count<\/dt><dd>0<\/dd>/);
  assert.match(draw(h(Fact, { label: "X" })), /Not set/);
});

test("FactCard: a section named by its own heading; Usage: a progress bar that cannot overflow", () => {
  const html = draw(h(FactCard, { icon: "user", tone: "teal", title: "Account" }, h("p", null, "x")));
  const id = html.match(/aria-labelledby="([^"]+)"/)[1];
  assert.match(html, new RegExp(`<h2 id="${id}">Account</h2>`));
  assert.match(draw(h(FactCard, { icon: "user", title: "T", level: 3 }, "x")), /<h3 id=/);
  assert.match(draw(h(Usage, { used: 9, of: 4, label: "Slots in use" })), /max="4" value="4" aria-label="Slots in use"/);
  assert.match(draw(h(Usage, { used: 0, of: 0, label: "Empty" })), /max="1" value="0"/);
});
