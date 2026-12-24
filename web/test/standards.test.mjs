// The rules of the UI, as a test. A page that breaks one of them fails here with the file and the line, so that
// the same mistake is not made twice. To allow an exception, add it to ALLOWED below with the reason.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

const SRC = new URL("../src/", import.meta.url).pathname;
const files = readdirSync(SRC).filter((f) => /\.(tsx|ts|css)$/.test(f));
const read = (f) => readFileSync(join(SRC, f), "utf8");
const lineOf = (text, index) => text.slice(0, index).split("\n").length;

/** Each exception: the rule, the file, what it matches, and why it is allowed. */
const ALLOWED = [
  { rule: "style", file: "ui.tsx", match: /style=\{nth\(|=> \(\{ "--i"/, why: "nth() returns a CSS custom property (--i) that React sets through the CSSOM, which the policy allows; there is no style attribute in the HTML" },
  { rule: "style", file: "pages.tsx", match: /style=\{nth\(/, why: "the same custom property, for the staggered entrance" },
  { rule: "style", file: "run.tsx", match: /style=\{nth\(|style=\{\{ "--lines"/, why: "custom properties (--i, --lines) set through the CSSOM: the entrance, and the height of a log block that is not drawn yet" },
  { rule: "tracking", file: "style.css", match: /h1 \{[^}]*letter-spacing: -0\.01em/, why: "a heading is set a hair tighter; nothing is spaced out and nothing is upper case" },
  { rule: "uppercase", file: "style.css", match: /\.jb-live \{/, why: "the owner asked for the two live counters of the Jobs page in capitals; the source text stays Running and Queued" },
  { rule: "tracking", file: "style.css", match: /\.jb-live \{/, why: "a little space between the capitals of those counters" },
  { rule: "uppercase", file: "art.tsx", match: /toUpperCase\(\)/, why: "sentence(): the first letter of a state word is a capital" },
  { rule: "uppercase", file: "jenkins.ts", match: /toUpperCase\(\)/, why: "sentence(): the first letter of a finding is a capital (a pure file: node runs it, so it cannot import art.tsx)" },
  { rule: "uppercase", file: "auditlib.ts", match: /charAt\(0\)\.toUpperCase\(\)/, why: "sentenceCase(): the first letter is a capital" },
  { rule: "uppercase", file: "time.ts", match: /toUpperCase\(\)/, why: "AM and PM" },
  { rule: "uppercase", file: "user.ts", match: /toLocaleUpperCase\(\)/, why: "the initials of a name" },
  { rule: "uppercase", file: "openapi.ts", match: /method\.toUpperCase\(\)/, why: "an HTTP method is written in capitals: GET, POST" },
].filter((a) => a.why);
const allowed = (rule, file, text) => ALLOWED.some((a) => a.rule === rule && a.file === file && a.match.test(text));

const found = [];
const flag = (rule, file, line, text, message) => { if (!allowed(rule, file, text)) found.push(`${file}:${line}: ${message}`); };

/** style.css without the two blocks that define the tokens: everything else must use them. */
const cssBody = (css) => css.replace(/:root(\[data-theme="light"\])? \{[^}]*\}/g, (m) => m.replace(/[^\n]/g, " "));

/** The text of an opening tag: up to the first ">" that is not inside braces or quotes. */
function tagEnd(text, from) {
  let brace = 0, quote = "";
  for (let end = from; end < text.length; end++) {
    const c = text[end];
    if (quote) { if (c === quote) quote = ""; continue; }
    if (c === '"' || c === "'" || c === "`") quote = c;
    else if (c === "{") brace++;
    else if (c === "}") brace--;
    else if (c === ">" && brace === 0 && text[end - 1] !== "=") return end;
  }
  return text.length;
}

test("the UI follows its own rules", () => {
  for (const f of files) {
    const text = read(f);
    const code = f.endsWith(".tsx") || f.endsWith(".ts");
    text.split("\n").forEach((line, i) => {
      const n = i + 1;
      if (!code || /^\s*(\/\/|\*|\/\*)/.test(line)) return;
      if (f !== "select.tsx" && /<(select|option)\b|createElement\(\s*["'](select|option)["']/.test(line)) flag("select", f, n, line, "a native select or option: use Select (select.tsx)");
      if (/(^|[^\w.])(window\.|globalThis\.|self\.)?(confirm|alert|prompt)\(|(window|globalThis|self)\[\s*["'](confirm|alert|prompt)["']/.test(line)) flag("dialog", f, n, line, "confirm(), alert() or prompt(): use ConfirmDialog or Dialog (dialog.tsx)");
      if (/\bstyle\s*=(?!=)|\.\.\.\{?\s*style\b|createElement\([^)]*style|setAttribute\(\s*["']style["']|\.style\.[a-zA-Z-]+\s*=(?!=)|\.style\.cssText/.test(line)) flag("style", f, n, line, "an inline style: the policy forbids it. Use a class, or a custom property (style.setProperty)");
      if (/dangerouslySetInnerHTML|\.(innerHTML|outerHTML)\b|insertAdjacentHTML|document\.write/.test(line)) flag("html", f, n, line, "raw HTML: render text through React");
      if (/javascript:|window\.open\(|\.open\(\s*["'`]/.test(line)) flag("url", f, n, line, "javascript: or window.open: use a link");
      if (/textTransform|\.toUpperCase\(\)|\.toLocaleUpperCase\(\)|\.toLowerCase\(\).*(label|title|heading)/.test(line)) flag("uppercase", f, n, line, "upper-casing text: it is written in sentence case, and sentence() makes the first letter");
    });
    if (f.endsWith(".css")) {
      const css = cssBody(text);
      const at = (index) => lineOf(css, index);
      const around = (index) => css.slice(css.lastIndexOf("\n", index), index + 90);
      for (const m of css.matchAll(/text-transform\s*:\s*(?!none)[a-z-]+/g)) flag("uppercase", f, at(m.index), around(m.index), `${m[0]}: text is sentence case, written in the source`);
      for (const m of css.matchAll(/font-variant(?:-caps)?\s*:\s*[^;}]*caps/g)) flag("uppercase", f, at(m.index), around(m.index), `${m[0]}: no small caps`);
      for (const m of css.matchAll(/letter-spacing\s*:[^;}]+/g)) flag("tracking", f, at(m.index), around(m.index), "letter-spacing: no spaced-out type");
      for (const m of css.matchAll(/#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch)\(/g)) flag("colour", f, at(m.index), around(m.index), `${m[0]}: a colour of its own: use a token (var(--ink), var(--accent), ...)`);
      for (const m of css.matchAll(/(?<![\w-])(text-shadow|filter|backdrop-filter)\s*:[^;}]*(drop-shadow|text-shadow|blur)|(?<![\w-])text-shadow\s*:/g)) flag("shadow", f, at(m.index), around(m.index), "a text or drop shadow: use --shadow-*");
      for (const m of css.matchAll(/(?<![\w-])(border(?:-[a-z]+)*-radius)\s*:\s*([^;}]+)/g)) {
        if (/^(0|var\(--radius-[\w-]+\))(\s+(0|var\(--radius-[\w-]+\)))*$/.test(m[2].trim())) continue;
        flag("radius", f, at(m.index), around(m.index), `${m[1]}: ${m[2].trim()}: only the tokens (--radius-*) and 0`);
      }
      for (const m of css.matchAll(/(?<![\w-])box-shadow\s*:\s*([^;}]+)/g)) {
        if (/^(var\(--shadow-[\w-]+\)|none)$/.test(m[1].trim())) continue;
        flag("shadow", f, at(m.index), around(m.index), `box-shadow: ${m[1].trim()}: only a token (--shadow-*) or none`);
      }
      // Type: a size is one of the six --text-* tokens of style.css, never a length of its own.
      for (const m of css.matchAll(/(?<![\w-])(font-size|font)\s*:\s*([^;}]+)/g)) {
        const value = m[2].replace(/\s*!important\s*$/, "").trim();
        if (m[1] === "font" ? value === "inherit" || /var\(--text-[\w-]+\)/.test(value) : /^(var\(--text-[\w-]+\)|inherit|0|100%)$/.test(value)) continue;
        flag("type", f, at(m.index), around(m.index), `${m[1]}: ${value}: only the type scale (--text-*)`);
      }
      // Space: a margin, a padding or a gap is a token, 0, auto, or a 1px. Not a length of its own.
      for (const m of css.matchAll(/(?<![\w-])(margin(?:-[a-z]+)*|padding(?:-[a-z]+)*|gap|row-gap|column-gap)\s*:\s*([^;}]+)/g)) {
        const bare = m[2].replace(/\b(?:calc|clamp|min|max)\((?:[^()]|\([^()]*\))*\)/g, (fn) => (/var\(--(space|gap|pad)/.test(fn) || /^(clamp|min|max)/.test(fn) ? "" : fn));
        const literal = bare.match(/-?\d*\.?\d+(?:rem|em|px)\b/g)?.filter((v) => v !== "1px" && v !== "-1px");
        if (literal?.length) flag("space", f, at(m.index), around(m.index), `${m[1]}: ${m[2].trim()}: use the space tokens (--space-*, --gap-*, --pad-*), not ${literal.join(", ")}`);
      }
    }
    if (f.endsWith(".tsx")) {
      const at = (index) => lineOf(text, index);
      // A button that does not say what it is will submit a form it happens to sit in. Every one says type="submit" or type="button".
      for (const m of text.matchAll(/<button\b/g)) {
        if (!/\btype=/.test(text.slice(m.index, tagEnd(text, m.index)))) flag("button", f, at(m.index), "", '<button> without type="submit" or type="button"');
      }
      // An empty state's way forward is not a primary button: the page has one already.
      for (const m of text.matchAll(/emptyAction=\{|<Empty\b/g)) {
        const piece = text.slice(m.index, m.index + 500).split(/\/>|<\/Empty>/)[0];
        if (/\bprimary\b/.test(piece)) flag("empty", f, at(m.index), "", "an empty state with a primary button: use a secondary one (the page header has the primary)");
      }
    }
  }
  assert.deepEqual(found, [], `\n${found.join("\n")}\n`);
});

test("every exception is still needed", () => {
  for (const a of ALLOWED) assert.ok(a.match.test(read(a.file)), `${a.file}: the exception for ${a.rule} matches nothing now. Remove it. (${a.why})`);
});

test("the empty state has one rhythm, made of tokens", () => {
  const css = read("style.css");
  assert.match(css, /\.empty-action\s*\{[^}]*var\(--space-/, ".empty-action has a gap token");
  assert.match(css, /\.empty\s*\{[^}]*gap:\s*var\(--space-/, ".empty spaces its parts with a token");
  assert.match(css, /\.empty p\s*\{[^}]*max-width/, "the text of an empty state has a measure");
  // And the space scale is there.
  for (let i = 0; i <= 8; i++) assert.match(css, new RegExp(`--space-${i}:`), `--space-${i}`);
});
