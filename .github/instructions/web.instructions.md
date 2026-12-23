---
applyTo: "web/src/**/*.ts,web/src/**/*.tsx,web/src/**/*.css"
---
# Web UI (`web/src/`)

React and TypeScript, built by Vite and embedded in the binary. `web/test/standards.test.mjs` (part
of `npm test`, so of CI) checks, in the files directly in `web/src/` (not subfolders): no native
`<select>` or `<option>` (except in `select.tsx`), no `confirm`, `alert` or `prompt`, no inline
`style`, no raw HTML or `javascript:` or `window.open`, no upper-casing, and in the CSS no
`text-transform`, small caps, `letter-spacing` or colour literal, and only tokens for radius, shadow,
margin, padding and gap; a `<button>` has a `type`; an empty state has no primary button. The other
rules below (DataTable, Dialog for create flows, 12-hour times, a page rather than a drawer, nothing
loaded from another host) are conventions that review holds, not checks: flag a change that works
around any of them, and any exception in the test without a reason.

## Shared components, never browser defaults

- Every dropdown is `Select` (`select.tsx`). No native `<select>` or `<option>`.
- Every modal is `Dialog`, and a confirmation is `ConfirmDialog`. No `window.confirm`, `alert` or
  `prompt`. A create or edit flow opens in a dialog, not an inline form.
- Every list of records is `DataTable`: search, filters, sorting, pagination, and a row that opens
  its page as a real link. An empty list is `Empty`, whose action is never a primary button.
- An entity (user, runner, project) has a page of its own. A `Drawer` is a quick preview only.

## Style

- No inline `style=` (a CSS custom property set through the CSSOM is the one allowed form).
- Colour, radius, shadow and spacing come from tokens (`--space-0` to `--space-8`, `--radius-*`,
  `--shadow-*`, the colour variables). No hex colour, no literal margin, padding or gap.
- Sentence case. No upper-casing, `text-transform` or letter-spacing.
- A `<button>` always has `type="button"` or `type="submit"`.
- Motion shows a change of state. Scenery has the `ambient` class and everything stops under
  `prefers-reduced-motion`.
- A state is a shape and a word, never colour alone. Everything works from the keyboard.

## Text and time

- Times are 12-hour with AM/PM in the local zone, through `time.ts` and `fields.tsx`. Do not format
  dates by hand.
- Layout: user name, theme and sign out are in the top bar. User pages are at `/`, admin pages
  under `/mgmt`.

## Security

- Untrusted text is rendered as React text. No `dangerouslySetInnerHTML`, `innerHTML`, `eval`,
  `javascript:` link, or `window.open`. The CSP forbids inline script and style in `index.html`.
- Nothing is loaded from another host. A bundled asset is ours or permissively licensed, with its
  licence text in `web/public/assets/third-party.txt`.
- A stored secret is write-only: the UI never shows its value, and never puts one in a URL.
- The UI may hide what a role cannot do, but the server decides. Never rely on the UI for access.

## Dependencies and tests

- A new npm package needs a reason in the pull request and an exact version (`web/.npmrc`).
- Pure logic goes in a `.ts` file with a `web/test/*.test.mjs` next to the others, so that node can
  run it without a browser.
