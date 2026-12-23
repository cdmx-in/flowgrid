// Draws a component to a string, in node: the browser's pieces it touches are stood in for, and the components are built
// with the same Vite that builds the app. Returns the module of components, and `draw(element)`.
import { mkdirSync, renameSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { build } from "vite";

const here = new URL("./", import.meta.url).pathname;

export function shim(search = "") {
  globalThis.document = { addEventListener() {}, removeEventListener() {}, documentElement: {}, getElementById: () => null };
  globalThis.addEventListener = () => {};
  globalThis.removeEventListener = () => {};
  globalThis.history = {};
  globalThis.location = { pathname: "/mgmt/users", search, hash: "" };
  globalThis.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
}
shim();

const result = await build({
  root: here + "..", configFile: false, logLevel: "silent",
  build: { ssr: here + "entry.tsx", write: false, target: "node22", rollupOptions: { external: ["react", "react-dom", "react-dom/server", "react/jsx-runtime"], output: { format: "esm" } } },
});
const out = (Array.isArray(result) ? result[0] : result).output.find((o) => o.type === "chunk");
// Under node_modules, so that "react" is found where the app's own copy is.
const dir = here + "../node_modules/.cache/millgate-test/";
mkdirSync(dir, { recursive: true });
// Renamed into place: the test files run in parallel, and none may read what another is half through writing.
writeFileSync(`${dir}components.${process.pid}`, out.code);
renameSync(`${dir}components.${process.pid}`, dir + "components.mjs");
export const components = await import(dir + "components.mjs");
const require = createRequire(import.meta.url);
export const React = require("react");
export const { renderToStaticMarkup } = require("react-dom/server");
export const draw = (element) => renderToStaticMarkup(element);
