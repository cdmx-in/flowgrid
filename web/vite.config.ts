import { defineConfig } from "vite";

export default defineConfig({
  build: {
    // The CSP allows no `data:` URL, so nothing is inlined.
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    // One script and one stylesheet, under `assets/`: `build.rs` embeds that directory, flat.
    cssCodeSplit: false,
  },
  server: {
    // /install is the runner packages and install script, which the Runners page reads.
    proxy: { "/api": "http://127.0.0.1:8080", "/install": "http://127.0.0.1:8080" },
  },
});
