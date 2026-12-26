# API

**Built, with the limits stated in [STATUS.md](STATUS.md#api-tokens-what-was-verified).** A user makes a
personal API token in the UI and uses it from a script or another system. A token acts as its
user and never as more: the user's role now, the token's scope and the token's project list
all apply, and the smallest wins.

The API is the one the web UI uses, under `/api/v1`, on the routes listed in
[Routes a token may use](#routes-a-token-may-use). The machine-readable description is the
OpenAPI 3.1 document at `GET /api/v1/openapi.json`, which anyone can read. The page *API help*
in the UI is drawn from it.

## Start

1. *Account*, *API tokens*, *New token*. Choose a name, read or write, the projects, and how
   long it lasts. The token is shown once. Copy it.
2. Send it as a bearer credential:

```sh
export FLOWGRID=https://flowgrid.example.internal
export FLOWGRID_TOKEN=fgt_…
curl -sS -H "Authorization: Bearer $FLOWGRID_TOKEN" "$FLOWGRID/api/v1/me"
```

## The token

`fgt_<public id>_<secret>`: `fgt_`, 12 lowercase hex characters, `_`, 64 lowercase hex
characters. The secret is 256 random bits from the same source as runner credentials.

**A secret scanner should look for `fgt_[0-9a-f]{12}_[0-9a-f]{64}`.** Revoke any token that
matches.

- Only the public id and a SHA-256 of the secret are stored. The secret is random and long, so
  a fast hash is the right one: there is nothing to guess, and a slow hash would only make every
  request dear. The comparison is constant time.
- The whole token is in the response that creates it and in no other place: not in a list, not in
  the audit log, not in the log output, not in the database. The UI shows the public id after
  `fgt_` (`fgt_a1b2c3d4e5f6…`) so that a token can be told apart and found in the audit log.
- A name that contains a whole token is refused, because a token pasted into the wrong field
  would be kept and shown.

## Authentication

Only `Authorization: Bearer <token>`. A token in a query string, a body or a cookie is **ignored**
and the request is as anonymous as it was: 401.

- A request that carries a Flowgrid token is judged by the token alone. Its session cookie is not
  looked at, so a bad token is 401 even beside a good cookie.
- The browser's `Origin` check, which protects cookie requests, does not apply to a request with
  a token, since a browser never adds `Authorization: Bearer fgt_…` by itself and a page of
  another site cannot. A request with only a cookie still has to pass it.
- A bearer credential that does not start with `fgt_` is not ours and is left alone. This is
  deliberate: a proxy in front of Flowgrid may add its own `Authorization` header (a login proxy
  adds a JWT), and that must not break the UI. Likewise `Basic`.
- Two `Authorization` headers that both carry a Flowgrid token are refused: 401.
- A token on a public route that changes something (`/login`, `/setup`, the runner registration) is
  refused: 403 `token_not_allowed`. Those routes look at no token, and the origin check is lifted
  for a request with one, so the two kinds of request are never mixed.
- Unknown id, wrong secret, malformed, expired, revoked, and a disabled or deleted user all get
  the same 401, the same body, and the same work: one lookup, one hash, one comparison.

```json
{ "error": { "code": "invalid_token", "message": "The API token is missing, malformed, unknown, expired or revoked." } }
```

## Making a token asks for proof

A token outlives the session that makes it, so a stolen session cookie must not be enough.

- **An account with a password** sends `current_password` in `POST /api/v1/tokens`. A wrong one is
  403 `wrong_password`, and guesses are counted like guesses at the login (ten wrong in ten minutes
  from one address, then 429). A missing one is 400 `password_required`.
- **An account without one** (SSO, or any hash that is not a password hash) needs a session that
  began in the last ten minutes, else 403 `recent_sign_in_required`: sign in again, then make the
  token. The age of a session is worked out from when it ends, since it lasts a fixed twelve hours.
- The audit row of `token_created` has the client address.

## What a token may do

The effective access in a project is the **smallest** of:

| | Read token | Write token |
|---|---|---|
| The token's scope allows | at most `viewer` | at most `operator` |
| The user's role in the project **now** | looked up on every request | looked up on every request |
| The token's projects | all the user can reach, or the list chosen at creation | same |

A demotion, a removal from a project, or disabling the user applies on the next request. An
admin's token acts as an operator at most, on any project: admin work stays in the UI.

A project outside a token's list answers as a project that does not exist: same status, same
body, for reading, listing, counting, paging and fetching by id. The list is stored as rows, and
a flag says whether it applies, so that deleting the listed projects can never turn a limited
token into one for everything.

### Routes a token may use

| Method and path | Scope | Role needed |
|---|---|---|
| `GET /api/v1/me` | read | any |
| `GET /api/v1/projects` | read | viewer, per project |
| `GET /api/v1/projects/{id}` | read | viewer |
| `GET /api/v1/projects/{id}/runs` | read | viewer |
| `POST /api/v1/projects/{id}/runs` | write | operator |
| `GET /api/v1/runs` | read | viewer, per project |
| `GET /api/v1/runs/{id}` | read | viewer |
| `GET /api/v1/runs/{id}/steps/{idx}/log` | read | viewer |
| `GET /api/v1/runs/{id}/steps/{idx}/artifact` | read | viewer |
| `POST /api/v1/runs/{id}/cancel` | write | operator |
| `GET /api/v1/runs/{id}/timing` | read | viewer |
| `GET /api/v1/runs/{id}/findings` | read | viewer |
| `GET /api/v1/projects/{id}/findings` | read | viewer |
| `POST /api/v1/runs/{id}/rerun` (security checks only) | write | operator |
| `POST /mcp` | read (write for the tools that start and cancel) | viewer, or operator for those |
| `GET /api/v1/openapi.json` | none | none |

Every other route is closed to tokens, and a token on one gets **403 `token_not_allowed`**
whoever its user is: making, listing and revoking tokens, passwords, users, roles and
memberships, settings, project secrets, runners and registration tokens, exceptions to the security
check and ratings of the AI's answers, GitHub connections, the audit log, removing a run's kept
files, and the live log stream. Read a run's log with `GET /runs/{id}`, passing `offsets` to get only what is new.
That answer holds at most the newest 256 KiB of each step's log, and the steps of a run share 2 MiB
(so a run of 33 steps gets about 62 KiB each): a step with `skipped` above 0 left that many bytes out.
The whole log of one step, up to the 10 MiB the server keeps, is `GET /runs/{id}/steps/{idx}/log`: plain text, read in chunks by the server.
A step whose `when` left it out of the run is `skipped` from the start, and its `skip_reason` says why; it is empty for every other step.

`/mcp` is for agents and speaks the Model Context Protocol, not REST: setup in
[GETTING_STARTED.md](GETTING_STARTED.md#connect-an-agent-mcp). It takes a token and nothing else.

This is a table in the source, `src/server/tokens/declared.rs`. Every route of the router is
named there, and a test fails for one that is not. The default for a route that is not listed
is closed.

**Admin operations are not provided.** A script that creates users, changes roles or edits
runners reaches everyone, and a leaked token would be as strong as a stolen admin session.
They stay in the UI until there is a reason and a design for a separate, narrower credential.
Not provided either: OAuth2 client credentials, a service account type (a service account is a
normal user with a role), outgoing webhooks, a CLI, client libraries.

## Limits

| What | Limit | When it is hit |
|---|---|---|
| Requests | 60 a minute for each token, burst of 20. `--api-rate-limit` or `FLOWGRID_API_RATE_LIMIT` changes the rate | 429, `Retry-After`, `rate_limited` |
| Unknown ids | 300 in ten minutes from one address, counting only ids that do not exist or are not shaped like one. And 50 a second from everywhere, so that many addresses cannot evict the counters | 429, without a lookup, except for a token whose right secret the server can tell (below). Other addresses and logins are not affected |
| Wrong secrets | 10 in a minute for one public id | That id is locked for a minute and answers as any bad token (401), without a lookup. The right secret still passes |
| Tokens | 20 that work for each user | 409 `too_many_tokens` when making one |
| Life | 1 to 365 days, default 90. UI presets: 7, 30, 90, 365 | 400 `invalid_expiry`, or `expiry_required` |
| No expiry | Only after an admin turns on *Allow tokens that never expire* (*All tokens*, off by default). Turning it off gives every such token an expiry 30 days away | 403 `no_expiry_disabled` |

Every answer to a token has `X-RateLimit-Limit`, `X-RateLimit-Remaining` (left in the burst) and
`X-RateLimit-Reset` (seconds until full), and every answer of the server has `X-Request-Id`.
A 429 also has `Retry-After`. Quote the request id when you report a problem.

What counts against whom: an id that does not exist counts against the address and the server's
second. A wrong secret for an id that does exist counts against that id, and never against the
address. The right secret of a token that has expired or been revoked counts for nothing, so a
script that needs a new token cannot lock out the others on its host. A success for one token
lifts no limit for another.

**The holder of the right secret is never limited.** Whenever the server finds a public id in the
database it remembers the stored hash of its secret for ten minutes, and a request whose secret has
that hash goes on to the lookup whatever limit applies. So nobody can lock out an owner by guessing
at a public id, which is not secret, and a token that was never used is as safe as one that was,
as soon as anything has asked for it once.

The rate and the counts are in memory: a restart clears them. Behind a proxy all clients share the
proxy's address (the server reads the connection's, not `X-Forwarded-For`), so someone spraying
unknown ids through the same proxy takes the 300 of everyone behind it. A token that the server has
not looked up since it started is then answered 429 until the window ends, and so is any token for
the rest of a second in which the whole server has seen 50 unknown ids.

`last_used_at` and the address of the last use are written at most once a minute for each token,
so a busy token is not a write on every request.

## Errors

JSON, always this shape. Act on `code`. The message is for people.

```json
{ "error": { "code": "insufficient_scope", "message": "This API token has read scope. The request needs write scope." } }
```

| Status | Code | Meaning |
|---|---|---|
| 400 | `invalid_limit`, `invalid_cursor`, `bad_request` | A parameter is wrong |
| 401 | `invalid_token` | See [Authentication](#authentication) |
| 401 | `unauthorized` | No credential, or a session that ended (the UI's calls) |
| 403 | `insufficient_scope` | A read token where write is needed |
| 403 | `token_not_allowed` | A route that tokens cannot use |
| 403 | `forbidden` | The user's role in the project is below what the request needs |
| 400, 403 | `password_required`, `wrong_password`, `recent_sign_in_required` | Making a token: see [Making a token asks for proof](#making-a-token-asks-for-proof) |
| 404 | `not_found` | Does not exist, or this token may not see it: the same answer |
| 409 | `conflict` | For example, a project that builds from a connected repository (GitHub or Bitbucket), which a run cannot be started for by hand |
| 429 | `rate_limited` | See Limits |
| 500 | `internal_error` | A fault. The cause is in the server log, with the request id |

The older UI routes answered `{"error": "text"}`. They now answer this shape too, and the UI reads both.

## Lists and pages

Lists are JSON arrays. Ask for a page with `?limit=` (1 to 200). If there are more, the answer has
`X-Next-Cursor` and `Link: </api/v1/…?limit=…&cursor=…>; rel="next"` (a relative reference, so no
`Host` header is ever copied into a link). Pass the cursor back unchanged. No `X-Next-Cursor`
means the end.

A cursor is where you stopped, not a page number: runs are paged newest first by their id, projects
by name and id, so runs started meanwhile do not move the next page. Runs of a project default
to 50 a page. `GET /api/v1/projects` without `limit` returns every project, which is what the UI
asks for.

JSON is `snake_case`. Times are Unix seconds, UTC (the audit log's `at` is the same).

## Life of a token

- **Revoke** one, or *Revoke all*. Both end the token on the next request.
- **Disable** the user and every token of theirs stops, at once. Enabling the user does not bring
  back a revoked one.
- **Delete** the user (no route does yet) and the tokens go with them (`ON DELETE CASCADE`).
- **A password change ends the tokens too, unless the box says not to.** The change-password form
  has *Also revoke my API tokens*, ticked, and the route takes `revoke_tokens` (default `true`).
  **An admin's reset of a password** (`revoke_tokens`, default `true`) ends that user's tokens and
  the audit log has the count. Ending sessions, your own others or, by an admin, all of a user's,
  does not touch tokens.
- A user who signs in without a password (SSO) can make tokens like any other, after a recent sign-in.
- An admin can list every user's tokens and revoke any of them. Both are audited.
- Dead tokens stay listed for a month, then go.
- Expiring soon is shown for the last seven days.

A stolen session cookie alone cannot make a token: it needs the password, or for an account without
one a sign-in from the last ten minutes. Where a person holds both, the token is theirs to make,
and the user's list, the admin's list under *All tokens*, the audit log with the address, and
*Revoke all* are how it is found and ended.

## Audit

Written to the audit log, with the name and the public id of the token and never the secret:

- `token_created` (with the client address), `token_revoked` (by the owner or by an admin),
  `tokens_revoked_all` (by the owner, or with a password change, with the count)
- `api_no_expiry_enabled`, `api_no_expiry_disabled`
- `token_expired_use`: someone used the right secret of an expired token. The first, then at
  most one an hour, with the number of attempts in between, so that a script in a loop cannot
  fill the log.
- A refused token, other than a bad one, is in the server log at info level: its public id, the route,
  the address and the reason, a few lines every ten seconds and then a count of those left out.
  Never the secret.
- Every change made with a token. Today that is `run_started` and `run_cancelled`, whose detail ends
  `with api token "name" (fgt_…)`.

## Managing tokens over HTTP

These take a session, **not a token**, and are listed for completeness. The UI is their client.

| Route | Does |
|---|---|
| `GET /api/v1/tokens` | Your tokens, the limits, the projects you may choose, the instance's address |
| `POST /api/v1/tokens` | `{name, scope, expires_in_days \| no_expiry, projects, current_password}`. The response has `token` |
| `POST /api/v1/password`, `POST /api/v1/users/{id}` | Take `revoke_tokens` (default `true`) beside the new password |
| `POST /api/v1/tokens/{id}/revoke`, `POST /api/v1/tokens/revoke-all` | |
| `GET /api/v1/admin/tokens` | Admin: everyone's, with `user`, `state`, `limit`, `cursor` |
| `POST /api/v1/admin/tokens/{id}/revoke` | Admin |
| `POST /api/v1/admin/api-settings` | Admin: `{allow_no_expiry}` |

## A user's sessions

Admins only, with a session, **not a token**.

| Route | Does |
|---|---|
| `GET /api/v1/users/{id}/sessions` | The user's open sessions: `id` (public, not the cookie), `current`, `provider` (null for a password), `user_agent`, `address`, `location` (null when [not known](GETTING_STARTED.md#locations-of-ip-addresses)), `created_at`, `last_seen_at`, `expires_at` |
| `POST /api/v1/users/{id}/sessions/{session}/revoke` | Ends one. 404 if it is not that user's |
| `POST /api/v1/users/{id}/sessions/revoke_all` | Ends all of them: `{revoked}` |

Each end is audited (`session.revoked`, `session.all_revoked`). Ending your own current session
this way is logging out.

## Connecting a project added by URL

Admins, with a session, **not a token**. What it does:
[GETTING_STARTED.md](GETTING_STARTED.md#connect-a-project-added-by-url).

| Route | Does |
|---|---|
| `POST /api/v1/projects/{id}/connect` | `{forge: "github", installation, repo, secrets}` (the numbers of the installation and repository in `GET /api/v1/github`) or `{forge: "bitbucket", repo, secrets}` (the repository's `full_name` in `GET /api/v1/bitbucket`). `secrets` is `default_branch` (the default) or `all`. Answers `{limited: [names], branch}` |
| `POST /api/v1/projects/{id}/disconnect` | Back to a project added by URL, at the repository's address |

`409` if the project follows a repository already, if another project follows that one, or if a
secret is to be limited and the forge did not name a default branch; nothing changes then. `404`
for an unknown project. Audited as `project.connected` and `project.disconnected`.

## Project secrets

Maintainers of the project and admins, with a session, **not a token**. A value goes in and no
route returns it. Rules for names and values:
[GETTING_STARTED.md](GETTING_STARTED.md#secrets).

| Route | Does |
|---|---|
| `GET /api/v1/projects/{id}/secrets` | `[{name, only: [{kind, pattern}], updated_at, updated_by}]` |
| `POST /api/v1/projects/{id}/secrets` | `{name, value, only, replace}`, answered `204`. `only` is required: `[]` for every branch, tag and pull request, or up to 20 of `{kind: "branch" \| "tag", pattern}`. `409` if the name exists and `replace` is not `true` |
| `POST /api/v1/projects/{id}/secrets/{name}/delete` | `204`. `404` for an unknown name |

Audited as `secret.created`, `secret.replaced` and `secret.deleted`.

## Registry logins

Admins, with a session, **not a token**; the last route is for the project's maintainers too. A
password goes in and no route returns it. A login is sent only to a runner limited to named
projects. What each login is for:
[GETTING_STARTED.md](GETTING_STARTED.md#private-images).

| Route | Does |
|---|---|
| `GET /api/v1/registries` | `[{id, registry, username, updated_at, updated_by, grants: [{project_id, project, pull}]}]` |
| `POST /api/v1/registries` | `{registry, username, password}`, answered `{id}`. `registry` is a host, with its port if any (`docker.io`, `ghcr.io`). `409` if that registry and user have a login |
| `POST /api/v1/registries/{id}` | `{username, password}`, answered `204`. Grants stay |
| `POST /api/v1/registries/{id}/delete` | `204`. Its grants go with it |
| `POST /api/v1/registries/{id}/grants` | `{project_id, pull}`, answered `204`. `pull` is a repository or a pattern, `*` any text. Again for the same project changes the pattern. `409` if the project has another login for that registry |
| `POST /api/v1/registries/{id}/grants/{project}/delete` | `204` |
| `GET /api/v1/projects/{id}/registries` | `[{registry, username, pull}]` |

Audited as `registry.created`, `registry.replaced`, `registry.deleted`, `registry.granted` and
`registry.revoked`.

## Signing in

For the UI, and for whoever scripts an admin's session. **None of these takes a token.**

| Route | What |
|---|---|
| `GET /api/v1/session` | Public. `password` says whether password sign-in is offered now |
| `POST /api/v1/login` | `{email, password}`. `403` "Password sign-in is turned off." while it is off; the password is not looked at |
| `GET /api/v1/settings/signin` | Admin: `{password_login, forced_on, sso_available, can_turn_off}`. `password_login` is the stored choice, `forced_on` the server's `--force-password-login`, `sso_available` whether a provider can be used now, `can_turn_off` whether this session was made by single sign-on |
| `POST /api/v1/settings/signin` | Admin: `{password_login}`, answered `204`. Turning it off from a session that was not made by single sign-on is `409`. Audited as `settings.signin_changed` |

Password sign-in is offered when the server was started with `--force-password-login`
(`FLOWGRID_FORCE_PASSWORD_LOGIN`), **or** the stored choice is on, **or** no provider can be used
(none enabled, or no `https` external URL). So disabling or deleting the last provider brings it back.

A provider (`POST /api/v1/sso/providers`, `.../{id}`, and the list) has `allowed_groups` and
`admin_groups`: names separated by commas or new lines (a name may contain spaces), at most 20 of at
most 128 characters each, returned joined with `", "`. Both are required in the body (`""`: no
rule), and both must be empty for kind `google`. What they do: [SECURITY.md](SECURITY.md#single-sign-on-openid-connect).

## Recipes

Start a run and wait for the result:

```sh
#!/bin/sh
set -eu
AUTH="Authorization: Bearer $FLOWGRID_TOKEN"
run=$(curl -fsS -X POST -H "$AUTH" "$FLOWGRID/api/v1/projects/$PROJECT/runs" | jq -r .id)
while :; do
  state=$(curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run" | jq -r .state)
  case "$state" in
    queued|running) sleep 5 ;;
    success) exit 0 ;;
    *) echo "ended: $state"; exit 1 ;;
  esac
done
```

The log of the newest run (the newest part of each step; `skipped` says how much was left out):

```sh
run=$(curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/projects/$PROJECT/runs?limit=1" | jq -r '.[0].id')
curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run" | jq -r '.steps[] | "=== \(.name): \(.state)\n\(.log)"'
# All of step 1:
curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run/steps/1/log"
```

The files a step kept (`artifacts:`), a `.tar.gz`. In `GET /runs/{id}`, `steps[].artifacts` is what
the step was asked to keep and `steps[].artifact` is `null` or its `size`, `sha256` and `expires_at`:

```sh
want=$(curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run" | jq -r '.steps[1].artifact.sha256')
curl -fsS -H "$AUTH" -o files.tar.gz "$FLOWGRID/api/v1/runs/$run/steps/1/artifact"
echo "$want  files.tar.gz" | sha256sum -c
```

From GitHub Actions, with the token in a repository secret (never in the workflow file):

```yaml
- name: Run the Flowgrid pipeline
  env:
    FLOWGRID: https://flowgrid.example.internal
    FLOWGRID_TOKEN: ${{ secrets.FLOWGRID_TOKEN }}
    PROJECT: "3"
  run: |
    AUTH="Authorization: Bearer $FLOWGRID_TOKEN"
    run=$(curl -fsS -X POST -H "$AUTH" "$FLOWGRID/api/v1/projects/$PROJECT/runs" | jq -r .id)
    until state=$(curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run" | jq -r .state); \
          [ "$state" != queued ] && [ "$state" != running ]; do sleep 5; done
    [ "$state" = success ]
```

A gitleaks rule for leaked tokens:

```toml
[[rules]]
id = "flowgrid-api-token"
description = "Flowgrid API token"
regex = '''fgt_[0-9a-f]{12}_[0-9a-f]{64}'''
```

## Compatibility

`/api/v1` is the version. Fields and routes may be added to it. A field is not removed or
changed in meaning without `/api/v2`. The UI and the API share their handlers, so a change that
the UI needs changes both: a drift test keeps the OpenAPI document and the route table the same
set, and a second test compares the examples in the document with real responses.
