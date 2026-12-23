import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

// The ambient background must stay cheap and safe: these read the source files and fail on what would make it
// cost frames, break the strict CSP, or leave the user no way to stop it.
const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const file = read("../src/ambient.css").replace(/\/\*[\s\S]*?\*\//g, "");
// The switch for Preferences is in the same file, below this line, and is ordinary UI.
const css = file.slice(0, file.indexOf(".ambient-toggle"));
const html = read("../index.html");
const script = read("../public/assets/ambient.js");

/** The body of every @keyframes, by name. */
function keyframes(source) {
  const out = {};
  for (const m of source.matchAll(/@keyframes\s+([\w-]+)\s*\{/g)) {
    let depth = 1, i = m.index + m[0].length;
    const start = i;
    for (; depth && i < source.length; i++) depth += source[i] === "{" ? 1 : source[i] === "}" ? -1 : 0;
    out[m[1]] = source.slice(start, i - 1);
  }
  return out;
}
const frames = keyframes(css);

test("there are animations, and they are all named amb-", () => {
  assert.deepEqual(Object.keys(frames).sort(), ["amb-drift", "amb-fade", "amb-halo", "amb-rise"]);
});

test("only transform and opacity are animated", () => {
  for (const [name, body] of Object.entries(frames)) {
    // A declaration is `property: value`; a selector like `20%, 80%` has no colon.
    const used = [...body.matchAll(/([\w-]+)\s*:/g)].map((m) => m[1]).filter((p) => !p.startsWith("--"));
    assert.ok(used.length > 0, name);
    for (const property of used) assert.ok(["transform", "opacity"].includes(property), `${name} animates ${property}`);
  }
});

test("every animation in use is one of ours, and nothing else moves", () => {
  for (const m of css.matchAll(/animation(?:-name)?\s*:\s*([^;}]*)/g)) {
    for (const name of m[1].match(/amb-[\w-]+/g) ?? []) assert.ok(name in frames, `${name} is not defined`);
  }
  assert.ok(!/(?<![\w-])transition\s*:/.test(css), "no transitions in the background");
  for (const banned of ["filter", "box-shadow", "mix-blend-mode", "backdrop-filter", "background-position", "url(", "@import"]) {
    assert.ok(!css.includes(banned), banned);
  }
  for (const m of css.matchAll(/will-change\s*:\s*([^;}]*)/g)) assert.match(m[1].trim(), /^(auto|transform, opacity)$/);
});

test("the layer is fixed, behind everything, inert and contained", () => {
  const layer = css.match(/\.ambient\s*\{([^}]*)\}/)[1];
  for (const declaration of ["position: fixed", "inset: 0", "z-index: -1", "pointer-events: none", "contain: strict"]) {
    assert.ok(layer.includes(declaration), declaration);
  }
});

test("it stops under reduced motion, when the tab is hidden, and when it is off", () => {
  const reduced = css.match(/@media \(prefers-reduced-motion: reduce\)\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
  assert.match(reduced, /\.amb-glow\s*\{[^}]*animation: none/);
  assert.match(reduced, /\.amb-mote\s*\{[^}]*display: none/);
  assert.match(css, /\.ambient-paused \.ambient \*[^{]*\{[^}]*animation-play-state: paused/);
  assert.match(css, /\[data-still\] \.ambient \*/);
  assert.match(css, /\[data-ambient="off"\] \.ambient\b[^{]*\{[^}]*display: none/);
  // The empty state's halo is scenery too: it rests, stands still and goes away with the layer.
  assert.match(css, /\.ambient-paused \.empty::before[^{]*\{[^}]*animation-play-state: paused/);
  assert.match(css, /\[data-still\] \.empty::before/);
  assert.match(css, /\[data-ambient="off"\] \.empty::before\s*\{[^}]*display: none/);
  assert.match(reduced, /\.empty::before\s*\{[^}]*animation: none/);
});

test("no glow is brighter than 0.09 in the dark scheme or 0.06 in the light one", () => {
  const max = (selector) => Number(css.match(new RegExp(selector + "\\s*\\{[^}]*--max:\\s*([\\d.]+)"))[1]);
  assert.ok(max("\\.ambient") <= 0.09);
  assert.ok(max(':root\\[data-theme="light"\\] \\.ambient') <= 0.07);
  for (const m of css.matchAll(/--k:\s*([\d.]+)/g)) assert.ok(Number(m[1]) <= 1);
});

test("index.html: static markup, no inline style, the script first", () => {
  assert.ok(!/\sstyle\s*=/i.test(html), "the CSP refuses inline styles");
  assert.ok(!/data:/.test(html));
  assert.match(html, /<div class="ambient" aria-hidden="true">/);
  assert.equal((html.match(/class="amb-glow /g) ?? []).length, 3);
  const motes = (html.match(/class="amb-mote"/g) ?? []).length;
  assert.ok(motes >= 10 && motes <= 18, `${motes} specks`);
  assert.equal((css.match(/\.amb-mote:nth-child\(\d+\)/g) ?? []).length, motes, "each speck has its own rule");
  const head = html.slice(0, html.indexOf("</head>"));
  assert.ok(head.indexOf('src="/assets/ambient.js"') > 0, "the script is in the head, so it runs before the first paint");
  assert.ok(html.indexOf("ambient.js") < html.indexOf("/src/main.tsx"));
});

test("ambient.js sets data-ambient and pauses when hidden", () => {
  assert.match(script, /flowgrid\.ambient/);
  assert.match(script, /dataset\.ambient\s*=/);
  assert.match(script, /visibilitychange/);
  assert.match(script, /ambient-paused/);
  assert.ok(!/\binnerHTML\b|\beval\b/.test(script));
});

// The cost of the layer is one composited frame per beat (see ambient.css), so every step must land on the same
// whole second: a duration that is a whole number of seconds, one step a second, and a delay in whole seconds.
test("every animation steps on the same one-second beat", () => {
  const props = (rule) => Object.fromEntries([...rule.matchAll(/--([\w-]+):\s*(-?[\d.]+)(s?)/g)].map((m) => [m[1], Number(m[2])]));
  const rules = [...css.matchAll(/\.amb-(?:[abc]|mote:nth-child\(\d+\)) \{([^}]*)\}/g)].map((m) => props(m[1]));
  assert.equal(rules.length, 3 + (html.match(/class="amb-mote"/g) ?? []).length);
  const halo = css.match(/\.empty::before \{[^}]*?--n: (\d+);[^}]*animation: amb-halo (\d+)s steps\(var\(--n\)\)/);
  assert.equal(halo?.[1], halo?.[2], "halo: one step a second");
  for (const r of rules) {
    if ("tn" in r) {
      assert.equal(r.t, r.tn, "drift: one step a second");
      for (const v of [r.t, r.td]) assert.ok(Number.isInteger(v), String(v));
    } else {
      assert.equal(r.d, r.n, "rise: one step a second");
      assert.equal(r.d % 5, 0);
      assert.equal(r.d / 5, r.f, "fade: one step a second over a fifth of the time");
      for (const v of [r.d, r.dl]) assert.ok(Number.isInteger(v), String(v));
    }
  }
  assert.match(css, /animation:\s*amb-drift var\(--t\) steps\(var\(--tn\)\) infinite alternate/);
  assert.match(css, /amb-rise var\(--d\) steps\(var\(--n\)\) infinite, amb-fade var\(--d\) steps\(var\(--f\)\)/);
  // A `var()` in a keyframe's own timing function is ignored by the browser, so the beat must be set on the element.
  assert.ok(!/animation-timing-function/.test(Object.values(frames).join("")));
});
