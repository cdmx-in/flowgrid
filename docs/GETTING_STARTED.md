# Getting started

The longer version of the README's quick start: run Flowgrid from source or as an image, add a
runner, connect a forge, set up sign-in and notifications, and write a pipeline file. For the
design see [ARCHITECTURE.md](ARCHITECTURE.md), for what was verified and what was not see
[STATUS.md](STATUS.md).

**Status, in one line:** the forge integrations, single sign-on, notifications and log shipping were
built against local fakes of GitHub, Bitbucket Cloud, an OpenID Connect provider, Google Chat, a
mail server, WhatsApp's Graph API and OpenSearch, not against the real services (log shipping was also run once against a
real OpenSearch 2.19.9, and the Jenkins importer once, read-only, against a real Jenkins). Where a
section below says "has not been tried", that is still true. Details: [STATUS.md](STATUS.md).

- [Run it](#run-it)
- [Locations of IP addresses](#locations-of-ip-addresses)
- [Install a runner](#install-a-runner)
- [Connect GitHub](#connect-github)
- [Connect Bitbucket Cloud](#connect-bitbucket-cloud)
- [Webhooks](#webhooks)
- [Single sign-on](#single-sign-on)
- [Notifications](#notifications)
- [Migrate from Jenkins](#migrate-from-jenkins)
- [Pipeline file](#pipeline-file)
- [Run the server in a container, with limits](#run-the-server-in-a-container-with-limits)

## Run it

Needs Rust (the version in `rust-toolchain.toml`), Node 26 to build the web UI,
and, on the runner host, Docker.

```sh
(cd web && npm ci --ignore-scripts && npm run build)   # the web UI, embedded by the next line
cargo build --release

# Server. It prints a one-time setup token in its log.
./target/release/flowgrid server --data-dir ./data
# Open http://localhost:8080/setup, create the admin (email and password), log in,
# then Runners > New registration token.

# Runner, in another shell
FLOWGRID_TOKEN=<token> ./target/release/flowgrid runner register \
  --server http://127.0.0.1:8080 --data-dir ./runner-data
./target/release/flowgrid runner run --data-dir ./runner-data
```

Then choose Projects > New project (an `https` URL, runner labels, and a pipeline in the
`.flowgrid.yml` format with as many steps as you need), then Create and run. Or connect
[GitHub](#connect-github) or [Bitbucket Cloud](#connect-bitbucket-cloud).

**As an image** (the server only; jobs run on a runner elsewhere):

```sh
docker build -t flowgrid .
docker run -d --name flowgrid -p 127.0.0.1:8080:8080 \
  -e FLOWGRID_INSECURE_HTTP=true -v flowgrid-data:/data flowgrid
docker logs flowgrid 2>&1 | grep setup_token     # the one-time setup token
```

`docker ps` shows `healthy` after the first check (every 30 s, 20 s grace).

- **From another machine, use TLS** (`--tls-cert`, `--tls-key`, or a proxy in front). Plain
  HTTP beyond loopback is refused unless `--insecure-http` says a proxy handles TLS. The
  session cookie is `Secure`, and a runner refuses plain `http` except on loopback. For a
  private CA register with `--ca-file`. `HTTPS_PROXY` is honoured.
- **The web UI** is inside the binary. Without the first command above, `cargo build` and
  `cargo test` still work (the tests use the API), and the pages only say how to build the UI.
  The Dockerfile builds it itself. For UI work, run the server and `npm run dev` in `web/`
  (it proxies `/api` to `127.0.0.1:8080`; also start the server with
  `--external-url http://localhost:5173` so the origin check accepts it).
- Behind a proxy set `--external-url`. It is also the address in the runner install script, so it
  must be exactly `https://host` or `https://host:port`, and the server will not start with
  anything else. With an `https://` URL, or with `--tls-cert`, every answer carries
  `Strict-Transport-Security: max-age=31536000`.
- Behind a proxy also set **`--trusted-proxy <network>`** (`FLOWGRID_TRUSTED_PROXY`; repeat the flag,
  or separate with commas), for example `--trusted-proxy 10.0.0.0/8` or the proxy's own address.
  A request that comes from that network is attributed to the right-most `X-Forwarded-For`
  address that is not a proxy, and the header is read from nobody else. Without it every client
  is the proxy to the login limit and the audit log, and 50 failed logins from anyone lock
  everyone out for ten minutes. The proxy must add the client's address to the header
  (nginx: `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`).
- The server answers 503 (`Retry-After: 1`) when 512 requests are being served, or when 256 are
  waiting for a body from a caller it does not know yet. It takes 30 s at most for the head and
  for the body of a request (10 minutes for a runner's upload of files), and keeps 256 live log
  streams at most. None of these is a flag.
- To run steps under a sandbox runtime, register it with the container daemon and start the
  runner with `--runtime runsc` (or `FLOWGRID_RUNTIME`).
  - **gVisor** must be registered with its host networking: `sudo runsc install -- --network=host`,
    then restart Docker. Without it no step can resolve a name, and every clone fails: each run has
    its own Docker network, whose DNS gVisor's own network stack cannot reach. Host networking means
    the host kernel, not gVisor, handles the step's network traffic. The container keeps its own
    network namespace.
  - **Kata Containers** does not work yet, for the same reason, and has no such switch.
- A step's image is pulled before every step. To use images that exist only on the runner
  host, start the runner with `--allow-local-images`: any pipeline can then use any of them.
- **As services:** copy the binary to `/usr/local/bin`, the unit from [packaging/](../packaging)
  to `/etc/systemd/system`, register the runner with `sudo` (default directory
  `/var/lib/flowgrid-runner`), then `systemctl enable --now`. CI runs the runner unit under
  systemd; the server unit has not been run.
- **Single sign-on:** *Admin > Authentication > Single sign-on*, see [below](#single-sign-on). Needs `--external-url`.
- **Runners on other hosts:** *Runners > New registration token* shows the install commands, with
  the token filled in. The host needs no Flowgrid: the server serves the packages itself. See
  [Install a runner](#install-a-runner).
- **Users:** *Admin > Users*. A user is added with an email address and a password, and signs in
  with them (the case of the address does not matter). An admin can change either later. A user
  sees only the projects they are given, as **viewer** (read), **operator** (also run and cancel)
  or **maintainer**. Admins see everything.
- **Your own pages, for everyone signed in:** *Home* (what needs attention, what runs now, your
  projects with their last ten runs and *Run now*, the last seven days), *Jobs* (every run of the
  projects you may see, newest first, with filters), *Account* (profile, password, your sessions
  with sign-out, what your role allows, theme and time display kept in the browser), and *Help*
  (the words, the roles, the pipeline file, common problems).
- **API tokens:** *Account > API tokens* makes a personal token for scripts and other systems:
  list projects, start and cancel a run, read its state and log, with your own permissions and
  never more. Shown once, expiring, revocable. See [API.md](API.md), and *API help* in the UI.
- **Coding agents:** [`skills/flowgrid`](../skills/flowgrid/SKILL.md) is an agent skill that
  teaches an agent that API: find why a run failed, start and cancel runs. Install it for Claude
  Code with `mkdir -p ~/.claude/skills && cp -r skills/flowgrid ~/.claude/skills/` (other agents
  have their own skills folder). Start the agent from a shell that has `FLOWGRID_URL` (such as
  `https://flowgrid.example.com`) and `FLOWGRID_TOKEN` set, then ask, for example, "why did the
  last run of api-server fail?". Give it a read token unless it should start or cancel runs.
- **Audit log and Activity:** *Admin > Audit and logs > Audit log* records who changed what, with
  the before and after of each field, in a hash chain that it can check; *Activity* shows what
  happened in the system, and a project's members see their project's. See
  [SECURITY.md](SECURITY.md#61-the-audit-log-and-the-event-log).
- **Log shipping:** *Admin > Audit and logs > Log shipping > Set up* connects to OpenSearch, makes the
  index template, an optional retention policy and the first index, shows the exact JSON first,
  proves a document gets through, and only then turns it on. Indices rotate daily, monthly or
  yearly. Build logs can contain secrets and leave Flowgrid when this is on. Tested against
  OpenSearch 2.19.9. See [INTEGRATIONS.md](INTEGRATIONS.md#log-shipping-to-opensearch).
- **Dedicated runners:** tick *Dedicated* before making a registration token, then pick the
  runner's projects on the Runners page. Other runners take any project.
- **Health and metrics:** `/healthz` and `/readyz` need no login. The image checks itself with
  `flowgrid healthcheck` (a `HEALTHCHECK`, because it has no curl). `/metrics` is **off** until
  `FLOWGRID_METRICS_TOKEN` (32 characters or more) or `FLOWGRID_METRICS_TOKEN_FILE` is set, then
  asks for `Authorization: Bearer <token>`. Admins also get a *Health* page. Details, a
  Prometheus scrape config and example alert rules:
  [INTEGRATIONS.md](INTEGRATIONS.md#health-and-metrics).
- **Stopping a runner** with `SIGTERM` finishes its current runs first. A second signal
  cancels them.
- **Upgrade the server first, then every runner.** The runner protocol is now version 5 and must
  match exactly: an outdated runner is refused and given no work until it is upgraded.

Tests: `cargo test` (needs Docker and access to github.com). `cargo test --bin flowgrid` runs the
unit and server tests alone, against fakes of the GitHub and Bitbucket APIs, with no network. Nothing needs a
database to build. After changing the schema, regenerate the entities:
`UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests` (see [DATABASE.md](DATABASE.md)).

## Locations of IP addresses

Optional. With a MaxMind **GeoLite2-City** database, the audit log, the Activity pages, the session
lists and a token's last use say where an address is ("Mumbai, India"), under the address. Without
one, addresses are shown alone.

1. Download `GeoLite2-City.mmdb` yourself with a free MaxMind account, under MaxMind's licence.
   Flowgrid does not ship it, and it must not be committed to a repository.
2. Give the server its path: `--geoip-db <file>` or `FLOWGRID_GEOIP_DB`. With `compose.yaml`, put
   the file in a `geoip` folder next to it (or set `FLOWGRID_GEOIP_DIR` to the folder that has
   it): the folder is mounted read-only. With `docker run`, add
   `-v /path/to/folder:/geoip:ro -e FLOWGRID_GEOIP_DB=/geoip/GeoLite2-City.mmdb`. The server runs
   as uid 65532, so the file must be readable by it (`chmod 644`).
3. Restart the server. It reads the file once, at start: after a newer download, restart again.

The lookup reads the local file only; no address is sent anywhere. It is made when a page is read:
nothing is added to the database, the audit log's entries, their hash chain or its exports, so an
older entry shows what today's database says. A private, loopback or unknown address has no
location, and neither has any address if the file is missing or cannot be read (the log says so
once). The whole file is held in memory, about 60 MB: if the server is close to its memory limit,
raise `FLOWGRID_MEMORY`.

This product includes GeoLite2 data created by MaxMind, available from
<https://www.maxmind.com>.

## Install a runner

A runner is the same `flowgrid` binary. The host it runs on does not have it yet, so the server
carries the runner itself and serves it, which also keeps the runner at the version that the server's
protocol wants (the server accepts only its own protocol version).

**Needs on the runner host:** Linux on amd64 or arm64, systemd for the service, root or `sudo`,
Docker or a compatible runtime that is running (the runner starts every step in a container, and
the install script only warns when it is missing), and outbound HTTPS to the server. No inbound port.

**On the server:** set `FLOWGRID_EXTERNAL_URL` to the **https** address that runners use (a TLS
proxy in front, or `--tls-cert` and `--tls-key`). A runner refuses plain `http` except on the
loopback address, so a server without an https address cannot be used from another host, and the page
says so. The image brings the packages for its own architecture in `/usr/share/flowgrid/packages`.
A build from source has none: put files there, or in another directory named by
`FLOWGRID_PACKAGE_DIR`. See [packaging/README.md](../packaging/README.md) for other architectures.

**Then**, on the Runners page (and in the dialog that shows a new registration token) the panel
*Add a runner* gives three steps with the commands filled in: **install**, **register**, **run as a
service**. The server address in them is the server's `FLOWGRID_EXTERNAL_URL` when it has one, and
the address of your browser otherwise, with a warning, because the install script is not served
without it. Pick your system. For Debian and Ubuntu, or for RHEL,
Rocky, Alma and Fedora, or any other Linux, and either the one line

```sh
curl -q -fsSL --proto '=https' --tlsv1.2 https://flowgrid.example.internal/install/runner.sh \
  | FLOWGRID_TOKEN=fgreg_… sudo --preserve-env=FLOWGRID_TOKEN sh
```

or the manual steps, each a block of its own: download, `sha256sum -c`, `apt install ./….deb` or
`dnf install ./….rpm` (or unpack the archive), register, `systemctl enable --now flowgrid-runner`.
The page watches the runner list and says *Runner … connected* when it appears.

`--preserve-env=FLOWGRID_TOKEN` hands sudo the token and nothing else of your environment: `-E` would
give a root process your `TMPDIR` and `CURL_HOME` too, and `sudo env FLOWGRID_TOKEN=… sh`, which an
older sudo (before 1.8.21) needs, puts the token in sudo's arguments, where `ps` shows it while the
install runs. The installer itself starts `curl -q`, so that no `.curlrc` changes what it does, and
works in a directory that root makes in `/tmp`, whatever `TMPDIR` says. It needs `curl`: BusyBox `wget`
cannot be held to https or a CA, and is not used.

Piping a script into a shell trusts the server and the connection to it, so
`/install/runner.sh` is served as plain text: read it first. Nothing runs until the whole script has
arrived. It takes `--name`, `--labels`, `--capacity`, `--ca-file` (a private CA), `--server` (which must
name the server the script came from: a check, not a way to point it elsewhere), `--version`,
`--format deb|rpm|tar`, `--no-register`, `--no-start`, and `--uninstall` (with `--purge`, which belongs to `--uninstall` and nothing else, to delete the
credential). It checks the SHA-256 of the download against the server's `/install/SHA256SUMS`, installs,
checks that Docker answers (a warning, nothing more), registers with the token from the environment,
and starts the service. The server offers **one version** of each format and CPU, the newest it holds
(versions are compared as dpkg does, so 0.10.0 is newer than 0.9.0). Running the installer again
upgrades to it, puts a rebuild of the same version number in again (it compares the program, not
only the number), and keeps the credential in `/var/lib/flowgrid-runner/runner.json`. It never goes
back to an older version by itself: if the server was rolled back, run it with `--version <that one>`.
Builds that are not releases carry `~git<commit time>.<commit>` in the package version (set by
`FLOWGRID_BUILD`), so apt and dnf see each as newer than the one before and older than the release. Settings such as `HTTPS_PROXY` and `FLOWGRID_RUNTIME` go in
`/etc/flowgrid/runner.env`.

Each run gets its own Docker network. On a host that already has many, Docker can run out of
address pools, and every run then fails with `all predefined address pools have been fully
subnetted`. Set `FLOWGRID_RUN_SUBNETS` in `/etc/flowgrid/runner.env` to a free IPv4 range from /16 to
/28, such as `10.250.200.0/24`, and restart the runner: it takes a /28 of it for each run. The range
must not overlap anything the host reaches.

To **upgrade** a runner, run the script again (upgrade the server first). To **remove** one, run it
with `--uninstall`, then revoke the runner on the Runners page.

The server image is also a runner image, but a container that runs steps needs the container
runtime's socket, which is root on the host: see the warning under
[Run the server in a container](#run-the-server-in-a-container-with-limits). CI installs the runner on a systemd host, on
amd64 and arm64 (`tests/install/systemd.sh`); see [STATUS.md](STATUS.md).

## Connect GitHub

Start the server with `--external-url`, the address you open in the browser (for a trial,
`--external-url http://localhost:8080`). With an `http` address nothing on GitHub connects to
the server, and it polls. With an `https` address that GitHub can reach, each repository you
connect also gets a webhook (see [Webhooks](#webhooks)), and is polled far less often.

1. **GitHub** in the menu, then *Connect GitHub* (give an organization name, or leave it
   empty), then *Continue to GitHub*. Create the app. You are sent back to Flowgrid.
2. Follow *Install it on repositories*, choose a test repository, reload the Flowgrid page and
   click *Connect*.
3. Add `.flowgrid.yml` (below) to the repository. What exists at the first poll is not built.

**This has not been tried with a real App.** To check it, and tick the open boxes in
[PLAN.md](PLAN.md#5-phases):

| Do | Expect |
|---|---|
| Steps 1 and 2, then open the app's settings on GitHub | Connected. The app has no webhook of its own. Permissions: contents, pull requests and metadata read, statuses and repository webhooks write |
| With an `https` `--external-url` GitHub can reach: connect a repository, then open its Settings, Webhooks | A hook to `/api/v1/hooks/...` with a green `ping` delivery. The project page says "webhook: working" |
| Push to that repository | A run within a few seconds, not a poll interval. Redeliver the same delivery from GitHub: no second run |
| An app made before this change (no Webhooks permission) | The project page says what to approve in the app's settings. Polling carries on |
| Push a commit, push a new tag, open a pull request from a branch, push to it | A run for each within about 30 s. The commit shows `flowgrid/branch`, `flowgrid/tag` or `flowgrid/pr`, pending then success or failure |
| Open a pull request from a fork | A `skipped` run, nothing executed, no status |
| Use a private repository | The checkout step succeeds |
| Leave it idle for more than an hour and watch the server log | No `GitHub rate limit` lines, and pushes are still picked up |

Delete the test app on GitHub afterwards (Settings, Developer settings, GitHub Apps). A
project's *Disconnect* button (admin) removes its hook and stops following the repository; the
app itself cannot be removed from Flowgrid yet. A project added by URL can be
[connected later](#connect-a-project-added-by-url).

## Notifications

A run that ends (succeeded, failed, cancelled, timed out, lost) can post to **Google Chat** as a
card, send **email** as HTML with a plain-text part, and message phones on **WhatsApp** with an
approved template (what you need from Meta is in [INTEGRATIONS.md](INTEGRATIONS.md#whatsapp-what-you-need-from-meta)).
Start the server with `--external-url` so that messages have an *Open run* button or link.

1. **Admin > Integrations > Notifications** (an admin): add a Google Chat channel with the webhook address of
   a space (Apps and integrations, Webhooks), or an email channel with a mail server, a
   username and password, a sender and up to 10 recipients (and, for a server with a private
   certificate authority, that authority's certificate), or a WhatsApp channel with the phone number ID, an
   access token, the name and language of an approved template, and up to 20 phone numbers. Choose which projects may use it:
   none until you say so. Press *Send test notification*.
2. **A project's page, Notifications** (a maintainer or an admin): for each channel open to the
   project choose *every finish*, *failures only*, or *failures and the first success after one*.

The address, password and token are stored encrypted and never shown again, and moving an email
channel to another server, or a WhatsApp channel to another sending number, needs the secret typed again. Slack and a signed generic webhook
are **not built**.

**This has not been tried against a real Chat space, a real mail server or real WhatsApp**, only
against fakes in the tests and a mail sink on loopback. To check it, and tick the open boxes in
[PLAN.md](PLAN.md#notifications-google-chat-and-email-built-ahead-of-v02):

| Do | Expect |
|---|---|
| Add a Chat channel with a real webhook, *Send test notification* for each state | A card: header, status, details, *Open run* button; the phone notification reads the fallback text |
| Add an email channel (port 587 STARTTLS, and 465 TLS), *Send test notification* for each state, open it in Gmail, Outlook and Apple Mail, light and dark | The coloured band with the state in words, a working button, a readable plain-text part |
| Add a WhatsApp channel with a real token, phone number ID and an approved template, *Send a test* | A template message on each number. A wrong template name or language answers with a plain sentence and the code (`132001`), a bad token with `190` |
| A wrong password, and a server with a self-signed certificate | A short refusal, with a code, and no secret or server text in it |
| Subscribe a project with *failures and the first success after one*, fail a run, then pass it | Two messages, the second marked as the first success after a failure |

Mail needs the server's certificate to be trusted by this host's own certificate store, or by an authority pasted into the channel.

## Connect Bitbucket Cloud

Bitbucket Cloud allows 1,000 API requests an hour. Polling ten repositories at the GitHub rate
would use that in minutes, so without a webhook Flowgrid polls Bitbucket repositories no
faster than the budget allows (10 repositories: every 155 s at best, 50: every 13 minutes).
**Run it with an `https` `--external-url` that Bitbucket can reach**, and each connected
repository gets a webhook: a push is seen at once, and the repository is polled once an hour
as a safety net. That makes the server reachable from the forge, a deliberate exception to
"nothing connects in" ([Webhooks](#webhooks)).

1. In Bitbucket, make **two access tokens** (Workspace settings, Access tokens; workspace and
   project tokens need a Premium workspace, a repository token covers one repository). The
   *access token* Flowgrid works with: read for repositories and pull requests, build status,
   and Webhooks. It stays on the server. The *clone token* runners clone with: Repository read
   and nothing else. Flowgrid refuses one that Bitbucket says can write or manage webhooks.
2. **Bitbucket** under Settings: give the workspace name and paste the access token (checked
   by listing the workspace, then stored encrypted and shown nowhere; pasting again replaces
   it), then paste the clone token. Until there is one, runs of Bitbucket projects wait, and
   you may accept that runners get the access token instead, which can change repositories and
   webhooks. That is audited and warned about on every project until you set a clone token.
3. Pick repositories. Add `.flowgrid.yml` to one. What exists at the first poll is not built.

**This has not been tried with Bitbucket Cloud.** To check it, and tick the open boxes in
[PLAN.md](PLAN.md#5-phases):

| Do | Expect |
|---|---|
| Steps 1 to 3 | Connected, repositories listed. Repository settings, Webhooks: a Flowgrid hook for push and pull request created and updated. If the token lacks the Webhooks scope, the project page says so and polling carries on |
| Push a commit, a tag, open a pull request from a branch, push to it | A run for each within seconds. The commit shows build status `flowgrid/branch`, `flowgrid/tag` or `flowgrid/pr`, in progress and then successful or failed |
| Open a pull request from a fork | A `skipped` run, nothing executed, no status |
| Use a private repository | The checkout step succeeds (`x-token-auth` with the clone token) |
| Paste a clone token that can write, then one that only reads | The first is refused if Bitbucket reports its scopes. The second is kept. If Bitbucket reports no scopes, the page says it could not verify them |
| In the hook's request log (repository settings) look at a delivery | Answered `202`. A wrong secret in the hook gives `401` and no run |
| Idle for an hour with a few repositories | No `429` in the server log. The project page shows the hook "working" after the first delivery |
| *Disconnect* a project | The hook is gone from Bitbucket. The project stays, as one added by URL |

## Connect a project added by URL

A project added by URL (the Jenkins import makes these) is never polled and cannot use the
security check. An admin can connect it to a repository of the GitHub App or the Bitbucket
workspace, **in place**: *Connect repository* on the project's page, or under **Admin >
Projects** tick several and *Connect to repositories*. Each project's repository is chosen by
you, from what the connections list. A repository with the same address, or else the same name,
is offered as a suggestion; nothing is filled in until you ask.

It stays the same project: id, name, runs, members, labels, secrets, registry grants, runner
limits and audit history. The name is kept, because people know the project by it. What changes:

| | |
|---|---|
| Pipeline | `.flowgrid.yml` is read from the repository from now on. **The steps stored with the project no longer run.** Without the file, nothing is built. They are kept, shown on the project's *Pipeline* tab to copy into the file, and in use again after *Disconnect* |
| Runs | Branches, tags and pull requests that exist at the first poll are recorded and not built. There is no *Run now* for a connected project, so the first run is the next push |
| Secrets without a limit | Now limited to the default branch, so that a pull request or a new branch is not given them. Choose *every branch, tag and pull request* to leave them as they are. A run given a limited secret gets no build cache |
| Secrets after *Disconnect* | A limited secret is given to no run started by hand, and its value cannot be replaced: delete it and add it again |
| Caches | The first build starts with an empty cache, and so does the first after connecting to another repository |
| Webhook | Registered, with an `https` `--external-url` ([Webhooks](#webhooks)) |
| Security check | Off until an admin switches it on |

One repository is followed by one project. If several projects build the same repository (a
build job and a deploy job, say), only one of them can be connected: put their steps in one
`.flowgrid.yml`, with `when:` to choose what runs where.

## Webhooks

A webhook is an accelerator and never a source of truth. Its route is
`POST /api/v1/hooks/<key>`, open to anyone who can reach the server, so it is checked before
anything is read: the key in the address names one repository, the body must be signed with
that repository's own secret (GitHub `X-Hub-Signature-256`, Bitbucket `X-Hub-Signature`, both
HMAC-SHA256, compared in constant time), and the body is capped at 1 MiB. A signed delivery does
one thing: the server fetches that repository's branches, tags and pull requests from the
forge, as the poller does. A run is only ever made from the forge's own answer, so a forged,
replayed or duplicated delivery cannot make or repeat one. The secret is made per repository,
registered through the forge's API and stored encrypted. Without an `https` `--external-url`
no hook is registered. If the address changes, *Disconnect* and connect again.

Keep `master.key` from the data directory (or pass `--master-key-file` with 64 hex
characters kept elsewhere). Without it the stored app key, Bitbucket token and webhook secrets
cannot be read.

## Single sign-on

People can sign in with Google, AuthBridge or any provider that speaks OpenID Connect (a
discovery document at `<issuer>/.well-known/openid-configuration`). Flowgrid is the client. It
uses the authorization code flow with PKCE. Password sign-in stays on unless an admin
[turns it off](#turning-password-sign-in-off). Needs `--external-url`, with `https` (plain `http` works on
`localhost`, to try it). Add a provider under *Admin > Authentication > Single sign-on*: pick Google,
AuthBridge or Generic, and the page fills in what it can and shows the two addresses to register
at the provider:

- the **redirect address**, `<external URL>/api/auth/oidc/<id>/callback`
- the **sign-out address**, `<external URL>/login`, for a provider that has a sign-out

Per provider you choose the allowed email domains, whether a first sign-in **creates a user**
(off by default: the new user has the provider's verified email, no password, no project and, unless
an [admin group](#who-may-sign-in-and-who-is-an-admin) says so, no admin right, and an admin grants
access under *Users*; without a verified email, or when an
account has that address already, the sign-in is refused), and whether it **links to an existing
user with the same verified email** (off by default, and it trusts the provider: every account
has an email, so this covers every user who is not an admin and does not already sign in through
a provider, and an admin too when the provider has them in an admin group). A person is known by the provider's `sub`, never by their address. Their name and
picture are taken from the provider at each sign-in (scope `profile`), replacing what was there.
A picture is fetched by the server: from the issuer's own host, or from a public one, directly
and not through `HTTPS_PROXY`. Switching a provider off, deleting it or changing
its issuer ends the sessions it started.

### Who may sign in, and who is an admin

Two optional lists per provider (not for Google, which sends no groups), matched exactly, letter
case included, against the `groups` claim of the ID token, or of the userinfo endpoint when the
token has none. Separate names with commas or new lines.

- **Allowed groups:** only members of one of these, or of an admin group, may sign in. Asked at
  every sign-in, also of someone who has signed in before.
- **Admin groups:** an account **with no password** (one single sign-on made) is an admin while the
  person is in one of these, and stops being one at the first sign-in after they leave it, even if
  an admin of Flowgrid had ticked the box. Accounts with a password are never changed, and the
  last admin is never demoted. With *link by email* on, a member of an admin group may also be
  linked to an existing admin account.

With both lists empty, nothing in a token grants anything. Make sure the provider sends the claim
(AuthBridge: add `groups` to the scopes): without it nobody is a member of anything. A change at the
provider counts from the next sign-in; until then a session lasts up to 12 hours and API tokens
keep working, so disable the user in Flowgrid when someone has to be out at once.

### Turning password sign-in off

An admin who is signed in **through single sign-on** (which shows that it works) turns it off under
*Admin > Settings*. It comes back by itself while no provider is enabled. It does not end sessions
already made with a password, and API tokens keep working.

**If you are locked out** (the provider is down, or a group list shuts everybody out), start the
server with `--force-password-login`, or set `FLOWGRID_FORCE_PASSWORD_LOGIN=true` (with compose: in
`.env`, then `docker compose up -d`). Sign in with the password of an admin account that has one, such
as the one made at `/setup`, fix the provider, and remove the setting again.

A generic provider must list `S256` in `code_challenge_methods_supported`, as Google and
AuthBridge do. **Neither provider has been tried for real.** The code is tested against a fake provider, and the
parser was checked against copies of Google's discovery document and keys and of an AuthBridge's,
read on 2026-12-22. Treat the steps below as a plan, and tick the open boxes in
[PLAN.md](PLAN.md#single-sign-on-built-ahead-of-v02) when each was seen to work.

### Set up SSO with Google

1. In the Google Cloud console: *APIs & Services, Credentials, Create credentials, OAuth client
   ID*, type **Web application**. (If asked, configure the consent screen first. *Internal*
   limits it to your Workspace.)
2. In Flowgrid: *Add a provider*, **Google**. Copy the redirect address it shows into the
   client's *Authorized redirect URIs*. Google has no sign-out address to register.
3. Copy Google's client ID and secret into the form. The issuer is `https://accounts.google.com`
   and the scopes `openid email profile`.
4. *Allowed email domains*: your Workspace domain. With a list, the address must be verified,
   its domain on the list, **and** Google's `hd` claim on the list too, because any Google
   account can carry any address. A plain Gmail account has no `hd`, so it cannot pass a list.
5. Save, press *Check the provider*, then sign in with *Continue with Google*.

### Set up SSO with AuthBridge

1. In AuthBridge's console, create an application (a confidential client, grant
   `authorization_code`, scopes `openid email profile`). Flowgrid always sends PKCE with S256,
   which AuthBridge requires.
2. Register the redirect address Flowgrid shows in the application's `redirect_uris`, **and** the
   sign-out address in its `post_logout_redirect_uris`. They are separate lists. Without the
   second, *Log out* ends the Flowgrid session, and AuthBridge refuses the redirect back.
3. In Flowgrid: *Add a provider*, **AuthBridge**. The issuer is AuthBridge's issuer exactly as its
   discovery document says (`issuer`), such as `https://idp.example.com`, without a trailing slash
   unless the document has one. Give the client ID and secret.
4. AuthBridge identifies people by email and says `email_verified` only after the address was
   proved (its documentation, not tested here). Even so, link-by-email stays an admin's choice.
5. Save, *Check the provider*, sign in with *Continue with AuthBridge*.

To check either one, and tick the boxes in the plan:

| Do | Expect |
|---|---|
| Steps above, then *Check the provider* | "Reached the provider, issuer matches" and the number of signing keys |
| Sign in with the button, with *Create users* on | You land on the projects page as a new user with no projects. *Users* shows the linked sign-in |
| Sign in again | The same user, not another |
| Sign in with an address outside *Allowed email domains* | The login page says "You don't have access". *Audit* has `sso_login_failed` with the reason and the reference from the page's address |
| Disable the user, then try | Refused, and the first session ended |
| *Log out* from an SSO session (AuthBridge) | You end on the Flowgrid login page and AuthBridge no longer has the session |
| Stop the provider, then sign in as the admin with the password | Works, unless password sign-in was turned off: then see [the way back in](#turning-password-sign-in-off) |

## AI assistant

Optional, and off until you set it up. It answers two questions on a run page: *Why did it
fail?* and *Why was it slow?*, for operators, only when they press the button. It needs an
OpenAI-compatible endpoint of your choice: a proxy such as LiteLLM, a local server such as vLLM
or Ollama, or a hosted API.

1. *Admin > Integrations > AI assistant*.
2. **Address**: the base address, the part before `/chat/completions`, usually ending in `/v1`.
3. A plain `http` address needs the box that accepts it: the key and the log excerpts then travel
   unencrypted. Private and loopback addresses are allowed. When the server runs in a container,
   `localhost` is the container itself: use the host's name or address as the container sees it.
4. **API key**, if the endpoint asks for one. It is stored sealed and never shown again. Changing
   the address means typing it again.
5. **Test**, then choose the **model** from the list, or type its name. Switch it on and save.

To keep a project out, clear *The AI assistant may be asked about this project's runs* under
*Edit project* (admins).

Before you switch it on, know what it does: a question sends the failed step's script, the end of
its log and the change of the pipeline to that endpoint, after removing what looks like a secret.
**Redaction can miss secrets, and an answer can be wrong.** The page shows exactly what was sent.
Details: [SECURITY.md](SECURITY.md#15-the-ai-assistant-and-the-mcp-server).

The server calls `GET {address}/models` and `POST {address}/chat/completions` with `model`,
`messages`, `max_completion_tokens` (16384, to leave a reasoning model room) and `stream`, and
waits at most 55 s. An endpoint that does not accept `max_completion_tokens` of that size refuses
the request. It trusts the system's certificate authorities: there is no field for a private one.
**Tried only against fake servers, never a real model.**

## Connect an agent (MCP)

An agent (a coding assistant, say) can look at runs and logs, and with your permission start and
cancel runs, through `https://<your server>/mcp`. It needs no AI assistant setup: the model is
the agent's own.

1. *Account > API tokens*: make a token. Take **read** scope unless the agent must start or cancel
   runs, and limit it to the projects it needs.
2. Give the agent the address and the token. For Claude Code:

   ```sh
   claude mcp add --transport http flowgrid https://flowgrid.example.com/mcp \
     --header "Authorization: Bearer $FLOWGRID_TOKEN"
   ```

   Many other clients take a configuration like this:

   ```json
   {"mcpServers": {"flowgrid": {"type": "http", "url": "https://flowgrid.example.com/mcp",
     "headers": {"Authorization": "Bearer fgt_…"}}}}
   ```

| Tool | Scope | Does |
|---|---|---|
| `list_projects` | read | The projects the token can see |
| `list_runs` | read | A project's runs, newest first |
| `get_run` | read | A run and its steps, without logs; by `run_id`, or `project_id` and `number` |
| `get_run_timing` | read | How long it and each step took, against what is usual |
| `read_step_log` | read | The end of a step's log, a range of lines, or those matching a search; says what it left out |
| `start_run` | write | Starts a run of a project added by URL |
| `cancel_run` | write | Cancels, and says what state the run is in |

The log tool hides what looks like a secret. It can miss some, and whatever the agent reads goes
to its model. Tried with the official MCP inspector's command line; **not with any particular
agent**, so the commands above follow those clients' documentation.

## Migrate from Jenkins

Flowgrid does not run Jenkinsfiles. It can read a Jenkins, say honestly what each job needs,
and write a draft `.flowgrid.yml` where a faithful one exists. Read-only, `GET` only, and never
runs Groovy.

```sh
read -rs JENKINS_API_TOKEN; export JENKINS_API_TOKEN   # type it: not echoed, not in the history. Never an argument
flowgrid migrate jenkins --url https://jenkins.example.internal --user ci-reader --out ./jenkins-migration
```

That writes a report and one `flowgrid.yml` per job under `--out` and creates nothing else. Admins
also have *Admin > Integrations > Jenkins import*: connect, scan, look at every job with its reasons, edit a
draft, preview, then create projects. Guide: [MIGRATING_FROM_JENKINS.md](MIGRATING_FROM_JENKINS.md).
A job with a secret typed into its script is imported only when you agree, and the project's
pipeline then has that text replaced. A job is called ready only when nothing in it silently runs
differently.
**Tested against a fake Jenkins, and once, read-only and from the command line, against a real
one (225 jobs), with the first and less strict version of the rules, which was not repeated. The
wizard has not been used against a real Jenkins.**

## Pipeline file

```yaml
# .flowgrid.yml
clone: { depth: 0 }        # optional. Default 1, shallow. 0 is the full history
cache: [.cargo-home]       # optional. Kept for the next run of the same branch, tag or PR
steps:                     # in order, each in its own container, stopping at the first failure
  - name: test
    image: rust:1-slim     # pin by digest in real use. Needs /bin/sh
    run: CARGO_HOME=$PWD/.cargo-home cargo test --locked
    timeout: 30m           # optional: s, m or h, at most the server's --max-step-timeout (1h)
    artifacts: [target/nextest, "*.log"]   # optional: files to download from the run
```

Unknown keys, anchors, aliases, tags and files over 64 KiB are refused with file and line.
`flowgrid lint` says the same before you push.

### Keeping files

`artifacts:` on a step names what to keep when it ends, whether it succeeded or failed (not after
a timeout or a cancel):

```yaml
  - name: build
    image: rust:1-slim
    run: cargo build --release --locked
    artifacts: [target/release/app, "reports/*.xml", dist]
```

- A path is inside the checkout: relative, no `.`, `..` or `.git` part, at most 16 of them.
  `*` and `?` work, and a directory is kept with everything in it. Cache directories count too.
- Each step's files become one `.tar.gz`, on the run page under **Files** and at
  `GET /api/v1/runs/{id}/steps/{idx}/artifact`, with its SHA-256. Whoever may read the run may
  download it; a maintainer may remove it.
- Symbolic links and special files are left out, and the step's log says what was left out. A
  path that matches nothing is noted and is not a failure. Files that are too large or too many
  fail the step. When the server has no room for them (its limits, or its disk), the step passes,
  and the step's log and the run say they were not kept. A file the runner may not read (mode
  600, written by another user) is left out and named in the log.
- A cache that is inside another cache, or whose path is a link, is not looked into.
- Steps of one run already share the checkout: `artifacts:` is for people and for other
  systems, not for passing files to the next step.

The server's limits:

| Option (variable) | Default | What it sets |
|---|---|---|
| `--artifact-max-mb` (`FLOWGRID_ARTIFACT_MAX_MB`) | 100 | the most one step may keep, at most 4096 and no more than `--artifact-project-mb`: the server does not start otherwise |
| `--artifact-project-mb` (`FLOWGRID_ARTIFACT_PROJECT_MB`) | 2048 | one project's archives: past it, its oldest are removed, but another branch, tag or PR never removes the default branch's newest |
| `--artifact-store-mb` (`FLOWGRID_ARTIFACT_STORE_MB`) | 5120 | all stored archives together |
| `--artifact-days` (`FLOWGRID_ARTIFACT_DAYS`) | 30 | how long one is kept. 0: until someone removes it |

A reverse proxy in front of the server must let a body of `--artifact-max-mb` through and give
it time (nginx: `client_max_body_size`, 1 MiB unless set). Upgrade the runners with the server:
an older one is refused.

### Stages, failures and built-in steps

Under **Edit project, Pipeline**, **Add step** offers these and fills in the file for you.

```yaml
steps:
  - name: unit tests
    stage: QA                  # optional. Groups steps on the pages; the order is still the list's
    image: node:26
    run: npm test
    on_failure: continue       # stop (default) | continue (run the rest, still fail) | ignore
  - name: secrets
    stage: Security
    uses: secret-scan          # built into the runner: no image, no script
  - name: scan
    stage: Security
    uses: zscan
    with: {profile: 0b6c1c1e-0000-4000-8000-000000000000, fail_on: high, wait: true}
  - name: tell the team
    stage: Notify
    uses: webhook
    with: {url: 'https://hooks.example.com/x', body: '{"text": "build passed"}'}
    headers: {X-Team: payments}
```

| `uses` | Runs | `with` (**bold**: required) | Fails when |
|---|---|---|---|
| `secret-scan` | gitleaks on the checkout | none | it finds a secret |
| `dependency-scan` | Trivy: vulnerable packages and misconfiguration | `severity` (`HIGH,CRITICAL`) | it finds one of those severities |
| `code-scan` | Semgrep | `ruleset` (`p/default`) | it has a finding |
| `api-test` | Newman, a Postman collection | **`collection`**, `environment` | a test fails |
| `browser-test` | `npm ci && npx playwright test` | **`version`** (your Playwright version), `directory` | a test fails |
| `webhook` | one HTTP request | **`url`**, `method` (`POST`), `body`, `expect` (any 2xx) | the status is not the expected one |
| `zscan` | a ZScan scan profile | **`profile`**, `kind` (`web` or `code`), `fail_on` (`high`), `wait` (`true`) | findings at `fail_on` or above, or the scan fails |
| `qa-sephire` | a QA Sephire test plan, with its saved settings | **`plan`**, `wait` (`true`) | a case fails, or none ran |

With `wait: false`, `zscan` and `qa-sephire` start the run, print its link and pass. ZScan's
severity counts include findings already marked false positive or mitigated.

The images are pinned by digest in the runner, except Playwright's, which follows `version`.
The scanners fetch their rules or database from the internet at each run.
They also honour the repository's own ignore files (`.gitleaksignore`, `.trivyignore`,
`.semgrepignore`), so whoever can push can silence a finding.

`zscan` and `qa-sephire` need the service's address and an API key **on the runner host**, in
`/etc/flowgrid/runner.env` (`FLOWGRID_ZSCAN_URL`, `FLOWGRID_ZSCAN_KEY`,
`FLOWGRID_QASEPHIRE_URL`, `FLOWGRID_QASEPHIRE_KEY`), then restart the runner. The address must
be reachable from a step container, so not `127.0.0.1`.

**A `webhook` header is stored as plain text** in the pipeline, and a `webhook` step takes no
[`secrets:`](#secrets). Do not put a token there: use a script step with `curl` that lists the
secret.

A runner that speaks an older protocol is refused and given no work: upgrade the server, then
each runner.

The pipeline editor and `flowgrid lint` also warn, without refusing anything, about a variable
that nothing sets, Jenkins variables and syntax, the importer's placeholders, paths of a Jenkins
host, `sudo`, a script with no command and two steps of one name.

Every step sees `CI=true`, `FLOWGRID_COMMIT`, `FLOWGRID_RUN_NUMBER`, `FLOWGRID_RUN_URL`, and
by trigger `FLOWGRID_BRANCH` (branch and pull request), `FLOWGRID_TAG` or
`FLOWGRID_PR_NUMBER`. They are values: branch names are never pasted into a script.

### Run conditions

A step is run for every change unless its `when` says otherwise. In the editor it is each step's
**Run conditions**.

```yaml
steps:
  - name: publish docs
    image: node:26
    run: ./publish.sh
    when:
      branch: main                     # pushes to these branches, never pull requests
      paths: [docs/**, "*.md"]         # only if one of these changed
  - name: release
    image: rust:1-slim
    run: ./release.sh
    when: { tag: "v*" }
  - name: lint
    image: alpine:3
    run: ./lint.sh
    when: { trigger: [push, pull_request] }   # any of push, tag, pull_request, manual
```

- Everything given must hold. `branch` and `tag` together mean either one.
- Each takes one value or a list of at most 16. There is no `!` and there are no expressions.
- In `branch` and `tag` only `*` is special, and it stands for any text, `/` included.
- In `paths`, `*` stays within one directory, `**` crosses them and `?` is one character. A name
  without any of these is that file, or that directory with everything below it. `dir/**` also
  matches `dir` itself, which is how a submodule bump is listed. A pattern that could never match
  is refused: an empty, `.` or `..` part, or a trailing `/` after `*` or `?`.

A step left out is shown on the run as skipped, with the reason, and no runner is told of it. A
run that leaves out every step runs the checkout and **passes**, and says so to the forge.

A forge keeps **one status per kind and commit** (`flowgrid/branch`, `flowgrid/tag`,
`flowgrid/pr`), and two branches, two tags or two pull requests can hold one commit, with
different steps left out. So a run that passed is reported as passed only once every other run of
its kind and commit has: until then the commit shows theirs. A failed or cancelled one keeps the
commit that way, also after its branch is deleted or its pull request closed, and a run of a forge
project cannot be started again: push a new commit.

**What changed** is known for:

- a push to a branch: the difference from the last commit of that branch that was built and
  passed, so that what failed or was not built since then still counts;
- a pull request **into the repository's default branch**: what its head changed since it left
  the base. One into any other branch is not filtered by path: that branch may hold changes of its
  own that have not reached the default one, and retargeting a pull request makes no new run.

In every other case `paths` leaves nothing out: the first build of a branch, a tag, a run started
by hand, a rewritten (force-pushed) branch on GitHub, a list the forge cuts (300 files on GitHub,
1,000 paths on Bitbucket), or an error while asking. A change to `.flowgrid.yml` counts for every
`paths`.

A project added by a web address is only built by hand. That builds the default branch, whose
name Flowgrid does not know there: `branch` counts as met, `tag` on its own does not, and `paths`
does not limit anything. So only `trigger` and `tag` leave a step out; the editor warns.

### Building nothing

A commit whose message holds `[skip ci]` or `[ci skip]`, anywhere and in any case, is not built:
a push, a tag or the head of a pull request. The run is listed as skipped and **no status** is
sent to the forge, so a required check stays unmet.

Two that catch people out: a release tool that makes a `[skip ci]` commit and tags it gets nothing
built for the tag either, and a squash merge whose body quotes `[skip ci]` from one of its commits
builds nothing.

### Secrets

```yaml
steps:
  - name: publish
    image: node:26
    run: npm publish
    secrets: [NPM_TOKEN]       # a variable of the same name, in this step only
```

Only a script step or `uses: browser-test` can list secrets, at most 16, each once. The values
are read when a runner takes the run, so a queued run gets the newest. A name that is not set,
or not allowed for the run's branch or tag, fails the step before it starts, with the reason in
its log (`secret NPM_TOKEN is only for branch main`), and `on_failure` applies.

Maintainers and admins manage them on the project's **Secrets** tab:

- A name is `A-Z`, `0-9` and `_`, at most 64, and does not start with a digit. `CI`, `PATH`,
  `HOME` and names starting `FLOWGRID_`, `FG_` or `GIT_` are reserved.
- A value is 8 bytes to 16 KiB (spaces and newlines at its ends do not count for the 8), and a
  project holds at most 100. A run is given at most 128 KiB of values in all its steps together,
  each secret counted once: the step that would cross that fails, with the reason in its log. It is write-only: never shown
  again, only replaced or deleted.
- You must choose who a secret reaches: every branch, tag and pull request of the repository,
  or only the branches and tags you list (`*` matches any text, at most 20). Pull requests and
  runs started by hand never match a list. A run started by hand does meet a step's
  `when: {branch: …}` (above), so such a step that lists a limited secret fails there. A project
  added by URL has no branches or tags to
  list. To change the choice, type the value again. A limited secret of a project since
  disconnected from its forge cannot be replaced: delete it and add it again.
- A run that is given a limited secret gets no build cache, in any of its steps.
- Pull requests from forks get no secrets (they are not run at all).

**Anyone who can change a pipeline that receives a secret can read it.** Printed values are
masked in logs, but that is a courtesy, not a boundary: see
[SECURITY.md](SECURITY.md#5-secrets).

### Private images

A step can run a private image from Docker Hub, GitHub (`ghcr.io`) or another registry. An
admin adds a login under *Admin > Integrations > Registries* and grants it to a project, with
the repositories it may pull (`acme/app`, `acme/*`). The pipeline file does not change: a step
whose `image:` the grant covers is pulled with the login. A project's maintainers see what it
may pull on its Secrets tab.

**A login is sent only to a runner limited to named projects** (*Admin > Runners*, the runner's
Projects). A runner of every project is sent none, so a private image fails there.

- Give such a runner a container daemon of its own, which no runner serving other projects
  uses. **Every project on it may run every image it has pulled**, also one that another
  project's login fetched.
- To widen it, or add a project to it: pause the runner, let its runs finish (a run it has
  taken keeps its login for its later steps), remove the pulled images from its host, then widen
  it and resume it.
- If a runner of every project can take the same runs, they fail whenever it gets one first.
  Give the project a runner label that only the limited runner has (`--labels` when that runner
  registers).

- **Docker Hub:** a personal access token with *Repository Read-only* permission, or an
  organization access token.
- **ghcr.io:** a *classic* personal access token with `read:packages`. GitHub Packages takes no
  fine-grained token, and a GitHub App or Actions token is refused here.
- Make a user that may only read what CI needs: a personal token reads all that its owner can.
- A project has one login for each registry. Forks and runs not yet reviewed get none.
- What a pull does and does not keep apart is in
  [SECURITY.md](SECURITY.md#private-images-on-a-runner).
- Pushing images is **not built**.

## What it will not be

- A drop-in Jenkins replacement. It will not run Jenkinsfiles. See the migration section in
  [PLAN.md](PLAN.md#6-migrating-from-jenkins) and the feature-by-feature comparison in
  [JENKINS_REFERENCE.md](JENKINS_REFERENCE.md).
- A sandbox for hostile code in v0.1. Containers share the host kernel. See
  [SECURITY.md](SECURITY.md#4-job-isolation).

## Run the server in a container, with limits

`compose.yaml` in the repository root is the supported way to run the server in a container:

```sh
docker compose up -d --build          # builds the image from this checkout
docker compose logs flowgrid | grep setup_token   # the one-time token for /setup
```

Open `http://127.0.0.1:8080/setup` (loopback only: plain HTTP is safe there), enter the token, and
create the first admin. Change anything with the shell or a `.env` file next to `compose.yaml`
(never commit it):

| Variable | Default | What it sets |
|---|---|---|
| `FLOWGRID_PORT`, `FLOWGRID_BIND` | `8080`, `127.0.0.1` | the published port and address. Bind to another address only behind a TLS proxy |
| `FLOWGRID_CPUS` | `1.0` | CPU limit |
| `FLOWGRID_MEMORY` | `256m` | memory limit, with swap equal to it (none). Login hashing (Argon2) takes about 20 MiB per attempt, four at once, and is the largest user |
| `FLOWGRID_EXTERNAL_URL` | unset | the https address people open. Set it behind a proxy: the origin check, the runner install script and the Runners page use it |
| `FLOWGRID_TRUSTED_PROXY` | unset | the address or network of your reverse proxy, **as the server sees it**, comma separated. Without it every session and audit entry records the proxy's address. A proxy on the same host that reaches the published port is usually seen as the Docker bridge's gateway, not `127.0.0.1`: sign in once and use the address shown. See [Run it](#run-it) |
| `FLOWGRID_METRICS_TOKEN` | unset | a 32-character bearer token that turns `/metrics` on |
| `FLOWGRID_GEOIP_DIR` | `./geoip` | the folder with your `GeoLite2-City.mmdb`, mounted read-only at `/geoip`. See [Locations of IP addresses](#locations-of-ip-addresses) |
| `FLOWGRID_GEOIP_DB` | `/geoip/GeoLite2-City.mmdb` | the database inside the container. No file there: no locations, and one warning at start |
| `FLOWGRID_FORCE_PASSWORD_LOGIN` | unset | `true` offers password sign-in although an admin turned it off: [the way back in](#turning-password-sign-in-off) |
| `FLOWGRID_ARTIFACT_MAX_MB`, `FLOWGRID_ARTIFACT_PROJECT_MB`, `FLOWGRID_ARTIFACT_STORE_MB`, `FLOWGRID_ARTIFACT_DAYS` | `100`, `2048`, `5120`, `30` | [kept files](#keeping-files) |
| `FLOWGRID_IMAGE` | `flowgrid:local` | the image to run |

What the file does and why:

- **Limits:** 1 CPU, 256 MiB with no swap, 256 processes, 4,096 open files, three 10 MiB log files.
  Raise them if the server has many projects, runners or a long audit log.
- **Hardening:** read-only root file system, a 16 MiB `noexec` tmpfs for `/tmp`, every capability
  dropped, `no-new-privileges`, and a distroless image that runs as an unprivileged user and writes only to
  `/data`. The image has a health check (`flowgrid healthcheck`).
- **Data:** one named volume, `/data`: the database, the logs, the kept files and `master.key`. Back up the whole
  volume, with the server stopped; without `master.key` the stored secrets cannot be read.
- **Upgrading:** stop, back up, start the newer build: it upgrades the database by itself. There is no
  downgrade, so going back means restoring that backup. **An install older than the first release
  (2026-12-25; `v0.1.0-alpha.1` is older) cannot be upgraded automatically**: the server refuses to
  start on its database, and it needs a fresh volume, which loses its projects, users and audit log.
  [DATABASE.md](DATABASE.md#upgrading-and-going-back)
- **No Docker socket.** The server runs no jobs. A runner on a build host does, and it
  is outbound-only: see [Install a runner](#install-a-runner). Mounting the socket into the server
  container would give a server bug root on the host.
- **No network of its own** (`network_mode: bridge`), because one container needs none and a host
  whose address pools are used up cannot create one. Remove the line on a host with room.

For production put a TLS proxy in front (or use `FLOWGRID_TLS_CERT` and `FLOWGRID_TLS_KEY`), set
`FLOWGRID_EXTERNAL_URL`, and read the layouts and their risks in
[ARCHITECTURE.md](ARCHITECTURE.md#deployment-layouts).

## Planned for the pipeline file (syntax not final)

```yaml
steps:
  - name: build
    image: rust:1-slim
    run: cargo build --release --locked
    secrets: [REGISTRY_TOKEN]     # explicit, per step
    artifacts: [target/release/app, deploy/]

deploy:                           # Phase 4
  - environment: staging          # which hosts, branches and approvals: set on the server
    run: ./deploy/install.sh      # runs on the target host, in the unpacked artifact
```

## Top risks

1. **Job isolation.** A CI server runs other people's code. Step containers drop all
   capabilities but share the host kernel. `flowgrid runner run --runtime <name>` puts them under
   gVisor once the daemon has it, and the runner does not start if it is missing.
   **It is off by default. gVisor needs its host networking here, and Kata does not work yet.** The shell
   executor planned for deploys is no boundary at all: a deploy job is a shell on that host.
   See [SECURITY.md](SECURITY.md#4-job-isolation).
2. **Scope.** v0.1 is about twice the size of the first plan. It ships as four milestones, and
   what could be deferred is [open question 14](PLAN.md#7-open-questions). Good small CI
   servers exist (Woodpecker CI is the closest).
3. **Polling has limits.** A change is noticed up to a poll interval plus the length of a
   round late, unless a webhook announces it. On GitHub, unchanged repositories cost no rate
   limit (tested against a fake only), and after a round cut short by a limit, the repositories
   left out go first. Bitbucket Cloud allows 1,000 API requests an hour, which is why it needs
   a webhook for anything but a few repositories. The
   [request budget](PLAN.md#bitbucket-request-budget) says what polling permits. Neither
   forge has been tried for real.
4. **Building container images inside jobs** is limited. Without added privileges, a step can
   only package files into a `FROM scratch` image (or change a base image's metadata):
   [recipe](SECURITY.md#building-images-in-a-step). A Dockerfile with `RUN` needs a Linux
   capability that Flowgrid does not grant.
