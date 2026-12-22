# Coding standards

Short on purpose. Where a tool can enforce a rule, the tool is the standard and CI fails without it.

## Enforced by CI

| Rule | Tool |
|---|---|
| Formatting | `cargo fmt --check` |
| Lints, warnings are errors | `cargo clippy --all-targets -- -D warnings` |
| No `unsafe` in our code | `#![forbid(unsafe_code)]` at the crate root |
| No `unwrap`, `expect` or `panic!` outside tests and startup | clippy `unwrap_used`, `expect_used`, `panic` |
| Dependencies: advisories, licences, sources | `cargo deny check` |
| No secrets in history | gitleaks, full history |
| Workflow hygiene | zizmor, Actions pinned by commit SHA |
| Tests pass | `cargo test`, including integration tests on real containers |
| Web UI type checks and builds; no known advisories | `tsc --noEmit`, `vite build`, `npm audit`, osv-scanner on `web/package-lock.json` |

## Simplicity

1. **Does it need to exist?** If the need is a guess, do not build it. Say so in one line.
2. Standard library first, then a dependency already in the tree, then new code. A new
   dependency is the last resort.
3. No trait with one implementation, no generic with one caller, no setting for a value that
   never changes, no scaffolding for later.
4. Boring over clever. Fewest files. Deletion is a contribution.
5. A deliberate shortcut gets a comment that names its ceiling and the upgrade path:
   `// ponytail: one writer connection, add a read pool if list pages get slow`.
   `grep -rn "ponytail:"` is the debt list.

## Security rules for code

- **Parse at the edge.** Forge answers, the pipeline file, form input and API input become
  typed values once, at the boundary. Inside, code handles types, not strings.
  `deny_unknown_fields` on anything a user writes.
- **Every external input has a size limit.** Bodies, files, log lines, names.
- **Every route declares its permission in `routes()`** (`Need`). One gate enforces it, and
  handlers take the IDs it proved (`ProjectAccess`, `RunAccess`), not the path. A new or
  changed route also changes the role-matrix test. Every list query is scoped by membership.
- **SQL is always parameterised** and checked at compile time. Never build SQL from strings.
- **Never build a shell command from input.** Values reach steps as environment variables.
- **Secrets live in a secret type** whose debug and display output is `[redacted]`. Never log
  request bodies, headers or environment wholesale.
- **Compare secrets and signatures in constant time**, using the crypto library's verify call.
- **No crypto of our own.** Only the library calls named in TECH_STACK.md.
- **Paths from outside are canonicalised** and must stay under the data directory.
- **Every outbound call has a timeout.** No blocking work on the async runtime.
- **User-facing errors do not leak internals.** Details go to the log with a request ID.

## Web UI (`web/`)

- Untrusted text is rendered as React text. No `dangerouslySetInnerHTML`, `innerHTML` or
  `eval`, and no inline script or `style` attribute in `index.html`: the CSP refuses them.
- Nothing is loaded from another host. Assets are our own or permissively licensed, and the
  licence text goes in `web/public/assets/third-party.txt`.
- Motion shows a change of state. Scenery gets the `ambient` class so it rests when idle or
  hidden, and everything stops under `prefers-reduced-motion`.
- A state is a shape and a word, never colour alone. Every control works from the keyboard.

## `unsafe`, C code and trusted modules

- Our code has no `unsafe`, and the compiler enforces it.
- If it ever becomes unavoidable: its own module, a `// SAFETY:` comment on every block, Miri
  in CI, two reviewers. The review question is the one the security skill asks: does any
  pointer, length or index in the block come from a request, file or network read?
- C code enters only through dependencies (SQLite, AWS-LC). No new C dependency without a
  recorded decision in TECH_STACK.md.
- The starred modules in [CODEMAP.md](CODEMAP.md) are the trusted core. Changes there need a
  second reviewer and a test for the refusing case.

## Tests

- Anything with a branch on a security path leaves a test behind that fails if the check is
  removed: signature, role, masking, fork gating, path handling.
- Parsers that read outside input get a fuzz target.
- Isolation claims are tested on a real container, by inspecting it, not by mocking the API.
- No test suites for trivial code. Test behaviour, not lines.

## Dependencies

The same bar applies to npm packages, with exact versions (`web/.npmrc`).
Adding a crate needs one paragraph in the pull request: what it does, why the standard library
or an existing dependency cannot, when it last released, how many crates it pulls in. No git
dependencies. Updates wait out a minimum release age unless they fix a vulnerability.

## Scanner suppressions

None without a reason and an expiry date on the same line. A suppression is a claim that will
be re-read by hand at every audit.

## Conventions

- UTC everywhere, RFC 3339 in APIs.
- HTTP API under `/api/v1`, JSON, one error shape.
- Migrations only go forward. Never edit a merged one.
- Structured logs with a request ID. Log events, not prose.
- Commits: small, one concern, imperative subject, Conventional Commits prefix.

## Documentation is part of the change

- State changed? Update [STATUS.md](STATUS.md) in the same pull request.
- File added or moved? Update [CODEMAP.md](CODEMAP.md).
- Learned something the hard way? One entry in [LESSONS.md](LESSONS.md).
- New dependency or runtime piece? One row in [TECH_STACK.md](TECH_STACK.md).
- No number in any document without how it was measured.
