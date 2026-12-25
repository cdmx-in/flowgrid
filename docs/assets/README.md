# Media in the README

| Folder | What | Format |
|---|---|---|
| `screens/` | One page per file, `<name>-dark` and `<name>-light`. Desktop 1440x900. `m-*` are a phone, 390x844 at 2x | WebP, each under 110 KB |
| `demos/` | `tour` (sign in, Run now, live log), `audit-log` (filter, open an entry with its diff), `themes` (dark and light, preferences) | GIF, 800 px wide, at most 8 frames a second, looping |
| `diagrams/` | `flow-*` (how a change becomes a green build) and `runner-*` (the runner dials out) | SVG with CSS and SMIL animation, no script, no external reference. They stop moving under `prefers-reduced-motion`, and then show the finished state |

## How they were made, and what is staged

Everything is the real UI of a real server (the release binary, a scratch data directory, TLS with a throwaway certificate) driven by a headless Chrome. What is **not** real:

- **The data is synthetic.** Users Alice, Bob, Carol, Dave and Erin, five invented projects, four runners, email addresses and hosts under `example.invalid`. Users, projects, access, runner registrations, API tokens, notification channels, SSO providers, pipeline edits and the rest of the audit log went through the HTTP API, so the audit entries and their hash chain are genuine.
- **Runs, steps and their logs were written straight into the database and log files**, spread over two weeks, because no container runtime was used. The same goes for the Jenkins analysis (a scan of an invented Jenkins) and the runners' "last seen" times.
- **In the recordings a script played the runner**: it moved the new run from queued to running to success and appended log lines, and the page followed through its normal event stream.
- **`screens/project-*` and `demos/tour.gif` are newer**, and their runs all came through the server. The project screen is one connected to a stand-in GitHub, so its runs are pushes, tags and pull requests the server polled. The tour's `web-frontend` was added by URL, so every run of it was started with Run now: such a project is never polled, and no picture may show it building on a push. A script played the runner over the runner API, and the server ran in its container image over plain HTTP on loopback.
- The runner install panel lists six placeholder files as its packages, so that it shows the commands.
- Nothing was sent to GitHub, Google, a mail server or OpenSearch. The sign-in providers and notification channels were never contacted.

The screens are not produced by the build. Retake them when the UI changes.
