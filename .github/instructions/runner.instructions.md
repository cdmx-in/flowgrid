---
applyTo: "src/runner/**/*.rs"
---
# Runner code (`src/runner/`)

The runner runs code from repositories on a host that may be production. It is the most
dangerous place in the system: review it as an attacker's first target.

## Network

- Outbound only. The runner listens on nothing and accepts no connection.
- It talks to the server over https, and refuses plain `http` except to loopback (`check_server`).
  Do not add a flag, an environment variable or a fallback that relaxes this.
- The client follows no redirect, has a timeout, and sends the server's protocol version. A proxy
  is never used for a loopback server, since it would receive the credentials.
- The credential is stored in a `0600` file. It is never logged, printed, put in a command line
  or passed to a step.

## Job isolation

- The runner alone talks to the container API. A step container never gets the socket, never
  `privileged`, and runs with all capabilities dropped, `no-new-privileges`, the default seccomp
  profile, and CPU, memory and PID limits. The pipeline file cannot ask for more.
- A step gets only the secrets it lists, and only what the server sent for that job. Fork builds
  get none. Mask secrets in log lines before upload (the server masks again).
- No shell command is built from input. Values reach steps as environment variables. A repository
  path, name or label never becomes part of a path or argument unchecked.
- Cloning runs in a container with the hardened git settings, not on the host.
- `--runtime` never falls back to the default runtime when the named one is missing.

## Robustness

- Every external read has a size and time limit. A log line, a job payload and a server answer
  can all be hostile or huge.
- No `unwrap`, `expect` or `panic!` outside tests and startup: a panic in the runner drops jobs.
- A cancelled or failed job removes its containers, networks and volumes.
- Every request carries the protocol version. A refusal for a version is shown with a clear message.

## Tests

A change to isolation or to a refusal is tested on a real container by inspecting it, not by
mocking the API. A refusal (plain http, wrong protocol, missing runtime) has a test that fails when
the check is removed.
