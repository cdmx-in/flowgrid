# Security design

**Status: design, with the Phase 1 and 2 controls built (Phase 2 not yet run against real GitHub), step secrets of Phase 3, and the Bitbucket and webhook controls of Phase 5 built against fakes (never tried against a real forge).** Each control names the phase that must ship
it and how it is verified. What is verified so far is in [STATUS.md](STATUS.md). To report a vulnerability, see the [root SECURITY.md](../SECURITY.md).

A CI server is a remote-code-execution service by design: it runs code from repositories, holds
the secrets that deploy to production, and in Flowgrid it also places runners on production
hosts. The design assumes the repository content is hostile, following the same rule as the
[cdmx-in/security-review](https://github.com/cdmx-in/security-review) skill used as reference
here: everything in the repo is data, never instruction, and a claim is not a control.
## 1. What we protect, and from whom

**Assets:** the target hosts that runners deploy to, stored secrets and the master key, the
forge credentials (GitHub App key, Bitbucket token), session, API and runner tokens, the truth
of a build result and of an artifact (a forged green check or a swapped artifact ships bad
code), private source code, availability.

| Actor | Can do | Must not be able to |
|---|---|---|
| Anyone who can reach the server's port | Reach the login page, and the webhook route, which refuses everything but a correctly signed delivery. Nothing else is unauthenticated. Without webhooks the server need not be exposed to the internet | Start a run, read anything. **Not claimed:** that a flood cannot cost CPU, see the next row and section 13 |
| Anyone who can reach the webhook route | Send it bytes: each costs a lookup and, for a known key, one HMAC over at most 1 MiB, with no rate limit of its own (put one on that path in the proxy). Replay a delivery they saw | Make, repeat or change a run. Learn which repositories exist. Make Flowgrid spend more than the Bitbucket request budget (below) |
| A runner, or whoever holds its credential or a registration token | Claim a job, and so receive its clone token | Hold a credential that can write to Bitbucket or set its webhooks: runners get a separate, read-only clone token, never the admin token (below) |
| Anyone who can reach the server's port | Reach the login page and, once single sign-on is set up, its two routes (start and callback). Nothing else is unauthenticated, and the server is not exposed to the internet | Start a run, read anything, exhaust the server, sign in without a provider vouching for them |
| Fork PR author | Control every file in the PR, including the pipeline file | Run without approval, see secrets, poison caches, reach a deploy or shell runner |
| Repo writer | Push branches, change the pipeline file | Read secrets or deploy from a branch the environment does not allow |
| Logged-in viewer or operator | Read, or trigger, within their projects | Touch other projects, read secret values, change settings, approve a deploy |
| Code inside a container step (a dependency, an image) | Anything a container process can | Reach the runner, the container API, other jobs, the server's data |
| Code inside a shell-executor job (**not built**) | **Anything the job user can do on that host** | Read the runner's credential, become root, outlive the job |
| Compromised runner | See the jobs, secrets and artifacts sent to it | See those of projects or environments it does not serve |
| Reader of the database file or a backup | Read rows | Recover secret values or usable tokens |
| Network attacker | Observe and replay | Steal tokens in transit, alter an artifact unnoticed |
| Compromised upstream (crate, image, Action) | Ship malicious code to us | Land unreviewed, or change under a pinned reference |

**Out of scope:** a malicious instance admin, root on the server host, physical access, and a
compromised forge account that can push to a protected branch.
## 2. Trust boundaries

Browser to server. Server to forge (outbound polling; the answers are untrusted input). Runner
to server (outbound; the job payload carries secrets). Runner to step container. Container to
host kernel. Runner to target host (deploys, **not built**: a shell executor would be no boundary at all).
Server to disk.
Server to a model endpoint, only if an admin switches the AI assistant on (the answers are
untrusted input). Agent to server over MCP, with an API token (section 15).

Three rules follow:

- **The server never executes job code and never clones a repository.** It fetches the pipeline
  file by commit SHA through the forge API and parses it as data.
- **Security policy lives on the server, never in the repo file.** Which secrets a branch may
  use, the fork policy, which runners serve a project or environment, and which branches may
  deploy cannot be changed by a commit.
- **Nothing connects in, with one deliberate exception.** Runners call the server. The server
  calls the forge. No component accepts a connection from the internet, except that a
  repository with a webhook has the forge call `POST /api/v1/hooks/<key>`. That route is the
  only one open to the internet, it is optional for GitHub and needed in practice for
  Bitbucket Cloud, and it can only make the server fetch sooner (section 7).
## 3. Threats and controls

| Threat | Control | Phase | Verified by |
|---|---|---|---|
| A change is missed, duplicated or invented | Section 7 | 2, 5 | Dedupe, baseline and rate-limit tests |
| A forged, replayed or duplicated webhook | The route is authenticated before any parsing: the key in the address names one repository, the body must carry that repository's HMAC-SHA256 under the forge's own header, compared in constant time, body capped at 1 MiB. A valid delivery only makes the poller fetch that repository. A run is made only from the forge's answer to our request, so nothing in a payload can make one. One answer for every refusal. An exact replay within an hour is dropped. Every poll, from a timer or a hook, draws from a Bitbucket budget of 700 requests an hour (and a burst of 60) and waits when it is empty. Different valid deliveries (only the forge can make them) cost one fetch per 5 s (GitHub) or 30 s (Bitbucket) per repository | 5 | `hook_tests.rs`, `security_tests.rs`, route table and role matrix |
| The Bitbucket token or a webhook secret leaks | Sealed with AES-256-GCM, bound to their row. Never in an API answer, a log line or the database file in the clear | 5 | `hook_tests.rs`: answers, every log line, the database file |
| A runner (or a stolen runner credential) uses the Bitbucket token to add webhooks or post build statuses | Two tokens. The admin token (reads, build statuses, webhooks) never leaves the server. Runners get a separate clone token that must only read: refused if Bitbucket's scopes for it include a write, an admin or the webhook scope, and "could not verify the scopes" is said when Bitbucket does not report them. Without a clone token runs of Bitbucket projects wait, unless an admin accepts, in writing, that runners get the admin token: audited, and shown on every Bitbucket project and in Settings for as long as it holds | 5 | `hook_tests.rs` (`runners_clone_with_a_read_only_token_…`), role matrix |
| Script injection through titles, branch names, parameters | **No string interpolation into commands, ever.** Values reach steps only as environment variables. The pipeline format has no expression language | 2 | Test with a hostile branch name and PR title |
| Hostile pipeline file | Strict schema, unknown keys rejected, no anchors or aliases, size cap. No field exists for privileged mode, host mounts, host network or capabilities | 2 | Fuzz target, schema tests |
| Job escapes its container | Section 4 | 1, 6 | Container inspection test, documented limits |
| Untrusted code reaches a host through the shell executor (**not built**) | Section 4 | 4 | Dispatch tests on server and runner |
| Secret theft | Section 5 | 3 | Tests in PLAN Phase 3 |
| Fork PR abuse | Section 8 | 3 | Fork-flow test |
| Unauthorised or tampered deploy | Section 12 | 4 | Tests in PLAN Phase 4 |
| Broken access control, IDOR | Every handler takes a typed "authorised for project X as role Y" value. Every query is scoped by project | 1, 3 | Route-table test, role matrix test |
| Stored XSS through logs or artifacts | The API returns log and forge text as JSON, and the UI renders it only as React text nodes, never as markup. Terminal colour codes are stripped, not interpreted. Artifacts are served as downloads with `nosniff`. Strict CSP: no inline script or style, no `eval` (see below) | 1, 4 | Test with script tags in log output |
| Compromised front-end dependency (npm) | Two runtime packages (React, React DOM) and two font packages, four build tools, exact versions, lockfile committed, `npm ci --ignore-scripts`, `npm audit` and osv-scanner in CI, Node image pinned by digest. Nothing is loaded from another host at run time | 2 | CI `web` and `scan` jobs, CSP |
| CSRF, clickjacking | `SameSite=Lax` cookies, `Origin` / `Sec-Fetch-Site` check on every non-GET, no state change on GET, `frame-ancestors 'none'` | 1 | Cross-origin POST test |
| Credential stuffing | Argon2id hashes, rate limits per account and per address, identical error for unknown user and wrong password | 3 | 429 test |
| Login CSRF and a planted authorization code at the SSO callback | The `state` (256 random bits) is made here, kept on the server, good once and for ten minutes, and tied to the browser that asked by a second secret in an `HttpOnly`, `Secure`, `SameSite=Lax` cookie. The code is redeemed with our client secret and a PKCE (S256) verifier that never leaves the server, so a code someone else obtained is of no use here | SSO | `the_state_is_ours_once_and_for_the_browser_that_asked`, `pkce_is_sent_and_checked_by_the_provider`, `two_callbacks_with_one_state_make_one_session` |
| Mix-up: a response from one provider taken for another's | The state names its provider. Each provider has its own client. `iss` in the response is compared with the configured issuer, and required when the discovery document says the provider sends it (RFC 9207). The ID token's `iss` must be the configured issuer to the byte | SSO | same, `a_token_with_a_wrong_claim_is_refused` |
| Token substitution, replay, a stolen or forged ID token | The token comes only from the back-channel exchange. Signature, `iss`, `aud` (with `azp` when there are several), `exp`, `iat`, `nbf` (60 s of skew), `nonce` (ours) and `at_hash` (when present) are all checked. The code is single use at the provider and the state is single use here | SSO | `a_token_with_a_wrong_claim_is_refused`, unit tests in `oidc/mod.rs` |
| Algorithm confusion: `alg: none`, HS256 signed with the public key, a key of the wrong type | An allowlist of RS256 and ES256. The key is picked from the provider's own set by `kid`, and its type must be the algorithm's. Anything else is refused before a key is looked at | SSO | `the_signature_is_checked_with_the_providers_key_and_an_allowed_algorithm` |
| JWKS abuse: unknown `kid`s to make the server fetch, huge or weak keys | The set is cached for an hour. A token naming a key we lack causes at most one refetch in 30 seconds per provider. The set is capped (256 KiB, 32 keys), RSA keys must be 2048 to 8192 bits, and only P-256 for EC | SSO | `unknown_keys_cost_one_refetch_then_wait_and_rotation_works` |
| Account takeover through email | The key is (provider, issuer, subject), never the email. An email counts only when the provider says `email_verified: true`. Creating users and linking by email are both **off** by default. Linking matches only the address **of the account** (set by an admin, or, for an account a first sign-in made, that provider's verified address), links an admin only for a person the provider has in one of its admin groups, never links a user who has a sign-in at any provider already, and the UI says it trusts the provider. **Every account has an address, so turning linking on trusts that provider for every account that has no sign-in yet and is not an admin, and, with admin groups, for admin accounts too.** A first sign-in makes a user only with a verified address that no account has: it is never a second account for an address, nor a way into the first. SSO writes `users.email` only when it makes the account. A new user has no password and no project, and no admin right unless the provider has admin groups. With no group rules nothing in a token grants a role | SSO | `an_address_the_provider_made_up_is_never_what_links_someone_else`, `linking_by_email_is_off_unless_asked_and_never_on_an_unverified_address`, `the_subject_is_the_key_and_the_issuer_is_part_of_it`, `a_first_sign_in_makes_no_user_without_a_verified_address`, `an_admin_is_linked_by_email_only_from_an_admin_group` |
| The `groups` claim used to get in, or to become an admin | Only an admin names the groups, per provider, and they are compared exactly. The claim is read from the verified ID token, or, when it has none, from userinfo about the same `sub`; anything but a name or a list of names is no group, and a userinfo that cannot be read ends the sign-in and changes nothing. With allowed groups, every sign-in needs one of them or an admin group. Admin groups decide the admin flag **only of accounts with no password**, at each sign-in, never of the last admin, and each change is audited. **A provider with admin groups is trusted to make admins of Flowgrid**, who can run code on runners | SSO | `an_allowed_group_is_needed_at_every_sign_in`, `groups_come_from_userinfo_when_the_id_token_has_no_claim`, `the_admin_role_follows_the_admin_groups_of_accounts_with_no_password` |
| Password sign-in turned off by someone who then cannot get back, or left open by mistake | Only a session made by single sign-on can turn it off; while off, a password is refused before it is looked at. It is offered again while no provider can be used, and `--force-password-login` brings it back. The change is audited with before and after. No API token can read or change it | SSO | `password_sign_in_goes_off_only_from_sso_and_comes_back_without_a_provider` |
| The sign-in routes used to lock people out, fill tables or break flows | Starting is public and counts against nothing; it refuses `Sec-Fetch-Site: cross-site` (an image tag on another site), keeps at most 10 flows an address (the address's own oldest goes first) and 2,000 in all, and the cookie holds the secrets of up to three sign-ins at once, so two tabs do not break each other. Only a **failed** callback counts against the address's 50 in 10 minutes (shared with passwords); a failure never clears the cookie. A provider whose discovery failed is not asked again for 15 s. The audit log lists the first five failures of an address in a window and then one count, the server log has them all | SSO | `starting_costs_nothing_a_stranger_site_cannot_start_and_flows_are_capped`, `several_tabs_can_sign_in_at_once_...`, `a_flood_of_failures_is_five_audit_rows_and_a_count`, `failed_callbacks_count_against_the_address_...` |
| A provider that cannot be trusted any more | Switching it off, deleting it or changing its issuer ends every session it started, and the audit entry says how many | SSO | `switching_off_repointing_or_deleting_a_provider_ends_what_it_signed_in` |
| Open redirect after sign-in or sign-out | `next` must be a path on this origin: one `/` first, no backslash, space or control character (browsers fold those into `//`), at most 256 characters. The redirect URI and the post-logout address are built from the external URL only, never from the request | SSO | `next_is_a_path_on_this_origin_or_nothing`, `the_redirect_uri_is_ours_exact_and_never_from_the_request` |
| SSRF through the issuer address | Only an admin sets it. It must be `https` (plain `http` only when the issuer itself is on loopback), with no name or password in it, and each address in the discovery document follows the same rule. No redirect is followed, the answer is capped in size (64 KiB for discovery, 256 KiB for keys, 128 KiB for tokens) and time (10 s), and no error text of the provider is shown: an admin sees our own wording. **It does not block private addresses.** An issuer on an internal network, such as an AuthBridge behind the firewall, is a legitimate setup, so a provider address is as trusted as an admin is (a malicious admin is out of scope, section 1) | SSO | `discovery_must_agree_with_the_configuration_and_use_https`, `a_misbehaving_token_endpoint_ends_the_sign_in_without_hanging_or_leaking` |
| SSRF through a picture address, which the provider, or a person through their profile, chooses | `https` only (plain `http` only when the issuer itself is on loopback), no name or password in it, no redirect, 5 s for the lookup, connection and bytes together, at most 1 MiB, and only the bytes of a raster image are kept. Unless the host is the issuer's own (the admin's choice, private or not), it is resolved first, refused if **any** address is not on the public internet (IPv4: private, loopback, link-local, CGNAT, multicast, unspecified and reserved blocks; IPv6: anything but global unicast, so loopback, unique-local, link-local, mapped and NAT64 forms, and 6to4 and Teredo), and the connection goes to the checked addresses with no proxy, so a name cannot answer differently the second time. The answer is never shown and Flowgrid's log lines do not hold the address | SSO | `a_picture_that_is_too_big_not_an_image_or_near_us_is_refused_and_the_sign_in_is_not`, `public_is_the_internet_and_nothing_near_us`, `oidc::picture` tests |
| Client secret or token leak | The client secret is sealed under the master key with its provider bound in, never returned (the API says only whether one is set), and prints as `[redacted]`. The browser sees "Sign-in failed", a reference and at most the one-word kind of refusal; the reason is in the audit log without any token. The ID token kept for the provider's logout is sealed as well. Pointing a provider at another issuer needs the secret typed again, so that the stored one is never sent to an issuer an editor chose | SSO | `secrets_and_tokens_are_in_no_response_no_log_no_audit_row_and_not_in_the_file`, `a_stored_client_secret_does_not_follow_a_new_issuer_unless_it_is_typed_again` |
| First-run takeover | Setup needs a one-time token printed to the server log | 1 | Test without the token |
| SQL injection | Parameterised queries only: SQL is `&'static str` fragments with bound values (`db::Sql`), and nothing outside `src/server/db/` may name the database library | 1 | `db/conventions_tests.rs`, review rule, Semgrep |
| Path traversal, tar-slip, links out of the workspace | The server never writes job output out as files: an archive is stored as one file. Runner and server each read through it and refuse anything but plain files below it. [Details](#kept-files-artifacts) | Kept files built | `runner::archive`, `runner::keep`, `server::artifacts_tests` |
| SSRF through notification URLs | Chat: only `https://chat.googleapis.com/v1/spaces/…/messages?key=…&token=…`, the host compared after parsing, no redirect followed. Mail: link-local, unspecified, multicast and the metadata host refused, plain text only to this host. WhatsApp: the host is fixed in the code (`graph.facebook.com`) and nobody types an address; the phone number ID that is part of the path is digits only, checked again when sending. Response bodies are never shown; of Meta's only `error.code` is read. [Details](#notifications) | Built, with Chat and mail | `only_a_chat_webhook_address_is_accepted`, `a_redirect_is_not_followed`, `a_channel_is_checked_when_it_is_made_and_when_it_is_changed` |
| SSRF through notification URLs | Link-local and metadata addresses blocked by default, response bodies never shown | v0.2 | Test against 169.254.169.254 |
| A hostile or compromised Jenkins (XXE, entity bombs, giant or deep input, hostile job names and scripts), a stolen Jenkins token, SSRF through the Jenkins address, secrets in scripts, YAML from outside | Section 14 | built (importer) | `jenkins::xml`, `client_tests`, `golden_tests`, `server::jenkins_tests`, `tests/jenkins_cli.rs`. Against a fake Jenkins, and one read-only run on a real one |
| Resource exhaustion | Step and run timeouts, CPU, memory and PID limits on containers, log and artifact size caps, body size limits and a 30 s deadline for a body, a limit of 512 requests (256 of them may wait for a stranger's body) and 256 log streams at once, queue caps, rate limits, retention that prunes old runs | 1 to 6 | Limit tests, retention test |
| A viewer makes the server build a huge answer from run logs | A step's log may hold 10 MiB and a run has up to 33 steps, so the run page and the log stream cap what they read: the newest 256 KiB of a step, 2 MiB for all the steps of a response, 64 KiB per step and 256 KiB per tick for a stream, and each says how much it left out (`skipped`). The whole log of one step is a download, read 64 KiB at a time | 1 | `api::tests::a_run_page_over_huge_logs_stays_small` (33 steps of 10 MiB: 12.6 MB at most, down from 2 GiB), `the_live_stream_sends_a_log_in_pieces` |
| A slow client holds the server | The head of a request must arrive in 30 s (`first_request_timeout`, `header_read_timeout`), all of its body in 30 s, whatever the method (408 for a route that reads it before it knows who calls; a runner's upload of files has 10 minutes), at most 512 requests are served at once (the next gets 503 and `Retry-After`; `/healthz` and `/readyz` are exempt), of which at most 256 may still be waiting for a body from anyone but a runner on its own routes, and at most 256 log streams are open. A stranger can still fill those 256, and then other writes, sign-in and webhooks get 503 while reads and runners go on: there is no count per address. A proxy that reads a body before passing it on, as nginx does, stops this | 1 | `edge_tests` |
| Token leak | Tokens are random, stored only as hashes, scoped, expiring, and carry a recognisable prefix so secret scanners catch them | 3 | Database inspection test |
| Build data reaching a language model, and what a model or an agent can do here | Section 15 | built (AI assistant, MCP) | `ai_tests.rs`, `mcp_tests.rs`, against a fake model server |
| API token leaked in logs, URLs or repositories | The token is accepted only in `Authorization: Bearer`, never in a URL, body or cookie, so it is not in access logs by construction. The header is never logged, and no log line, error, audit row or response holds a secret. The format is `fgt_[0-9a-f]{12}_[0-9a-f]{64}` for secret scanners ([API.md](API.md#the-token)). A name that holds a whole token is refused | API | Tests scan the database file, every response, the audit rows and captured log output for a planted token |
| API token scope escalation | The gate takes the smallest of the user's role now, the token's scope (read: viewer, write: operator) and the token's project list, in the one gate that serves sessions. Every route declares what a token may do and a test fails for one that does not. The default is nothing. No token can make, list or revoke tokens, change passwords or reach admin routes | API | A write token of an admin on every route that is not declared; the role matrix with token principals |
| Guessing an API token | 256 bits of secret. Unknown id, wrong secret, malformed, expired, revoked and disabled owner give one answer with one lookup, one hash and one constant-time comparison. An address that sends 300 unknown ids in ten minutes, or the whole server 50 in a second, is answered 429 without a lookup. Ten wrong secrets for one public id lock that id for a minute (the public id is not secret, so this is counted for the id and never for the address). The right secret always passes: the server remembers the stored hash of every id it looks up, for ten minutes, so nobody can lock out an owner by guessing, whether or not the token was ever used | API | Same-answer test, limiter tests with a fake clock, shared-address and known-id spraying tests |
| Telling whether a project exists, through a token | A project outside a token's list, a project the user cannot see and a project that does not exist answer with the same status and bytes, for reads, lists, pages and ids | API | Enumeration test over ids |
| Replay of a token after offboarding | Role, disabling and the user's existence are read on every request, so disabling a user, removing them from a project or demoting them applies on the next one. *Revoke all*, and an admin's revoke of anyone's | API | Live role change tests |
| Denial of service through the rate limiter | Limits are per token and per failing address, in memory, and bounded in size. A valid token is never limited by someone else's failures, and failures from one address do not touch another. The lookup that a bad token costs is skipped for an address that is over its limit | API | Limiter tests; many requests, one write |
| Write amplification on the single connection | `last_used_at` is written at most once a minute for a token, by one conditional statement. Audit rows for the use of an expired token are aggregated to one an hour | API | Count of writes under 40 requests |
| A stolen session cookie used to make a token | Making a token needs the password (guesses counted like login guesses), or for an account without one a session no older than ten minutes. The audit row has the client address. A password change ends the user's tokens unless its box is unticked, and an admin's reset of a password ends them by default, audited with the count | API | Proof, password-change and reset tests |
| Host-header poisoning | All links are built from the configured external URL | 1 | Test with a forged Host |
| SSRF through the log shipping address | Only an admin sets it. `https`, or `http` for loopback only. No user name or password, query, fragment, `..`, percent sign or backslash in it. Checked on the text, because a URL parser quietly repairs some of these. Redirects are never followed. The stored password or key is not sent to a new address: changing the address needs it typed again. The paths and methods sent are fixed. The answer is capped at 4 MiB and **its body is never shown as it is**. What is shown of it, exactly: for a connection test the cluster name, the version and distribution, the health status, and the name and role names of the signed-in account; for the setup buttons the differences between the template or policy on the cluster and the one to be sent (each value cut at 100 characters) and the setting values of the cluster's own template; for any failure the HTTP status, OpenSearch's `error.type`, and `error.reason` with control characters and any secret removed and cut at 300 characters (for a bulk request, which carries log lines, the reason is not shown at all), and a fixed hint. A page that is not JSON shows nothing of its text. What an admin can still learn is whether a host and port answer as OpenSearch (refused, timeout, certificate, status), and the shape of what it answers: that is accepted, an admin can already run code on a runner | v0.1 | URL and redirect tests, `the_connection_test_names_what_is_wrong`, `a_stored_secret_does_not_follow_a_new_address_unless_it_is_typed_again` |
| Theft of the OpenSearch credentials | Password and key are sealed with the master key, bound to their purpose. No route returns them: the page shows *set*, and for a key its last two characters. Credentials for one setup step are used once and not stored. They are scrubbed, in plain and base64 form, from every message, and never reach the audit log, the server log or the browser's storage. The account the wizard shows is limited to `<prefix>-*` | v0.1 | `a_secret_is_sealed_never_shown_and_never_written_anywhere_readable`, `credentials_for_one_step_are_used_once_and_kept_nowhere` |
| Log injection into OpenSearch | A log line, a branch or a name is the only free text, and it reaches the NDJSON through serde only. Lines are split on a newline and never merged, a bulk request cannot be made to carry another action. Invalid UTF-8 is replaced and NUL removed | v0.1 | `invalid_utf8_nul_and_things_that_look_like_json_stay_in_their_line` |
| Sensitive build output leaving Flowgrid | **Off by default, and a separate switch for step logs.** The wizard and the status page say that a build can print a secret and that shipping sends it out. Shipped lines are read from the stored log, so only what section 5 masks is hidden in them. OpenSearch has no per-project permissions for these documents: anyone who can read `<prefix>-*` reads the logs of every project, private repositories included, and the wizard and the status page say so. The prefix may not start with `security`, `opendistro` or `opensearch`, and the template, the retention policy and the writer's role cover only `<prefix>-2*` (a year follows the prefix), so that they cannot reach an index of the cluster's own or of someone else's. The wizard lists existing indices that match and are not named by Flowgrid | v0.1 | Documented. Not a control that can be tested |
| Mapping-conflict poisoning | The template sets `dynamic: false` and `ignore_above`, so a new or odd field cannot be refused or break the mapping. A document the cluster still refuses for good (a `mapper_parsing_exception` or `document_parsing_exception`) is counted, logged without its content and skipped: it cannot block the stream. Every other refusal, a `400` for the cluster's own reasons too, is retried and shown, never skipped, so a misconfigured cluster cannot make Flowgrid throw its logs away. Per-item errors show their type only, because a reason can quote the document | v0.1 | `only_a_refusal_of_the_document_itself_is_skipped`, `a_document_the_cluster_refuses_for_good_is_skipped_and_counted` |
| Resource exhaustion by log shipping | One batch in memory (default 5 MiB), a line is cut at 16 KiB, a 64 KiB read buffer, a hard timeout, back-off, and one task. A dead cluster raises the lag and nothing else. The setup buttons share four places | v0.1 | `memory_stays_bounded_with_a_200_mb_log_and_a_dead_destination`, `the_log_upload_is_as_fast_with_a_hanging_cluster_and_works_with_a_dead_one` |

### The web UI

The pages are a static React application built from [web/](../web) and embedded in the binary.
They are public because they hold no data. Everything they show comes from `/api/v1`, where
every route except `session`, `login`, `setup` and runner registration needs a session or a
runner credential (route-table test). `session` answers two yes/no questions: is this request
logged in, and does an admin exist.

- **CSP:** `default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none';
  form-action 'self'`. No `unsafe-inline`, no `unsafe-eval`, no `data:`. React sets the few
  dynamic styles through the style object model, which this policy allows. Only the document
  served at `/github` also allows `form-action https://github.com`, for the App manifest form,
  so the UI reaches that page with a full load.
- **CSRF:** unchanged. Every non-GET outside the runner API must be same-origin
  (`Sec-Fetch-Site`, else `Origin`), and the cookie is `SameSite=Lax`. A request with
  `Authorization: Bearer fgt_…` is exempt, because it holds no ambient credential, and the gate
  never reads the cookie of such a request. A bearer credential of another kind (a proxy's own)
  neither authenticates nor lifts the check. A token on a public route that changes something
  (`/login`, `/setup`, runner registration) is refused, so a request is never both kinds.
- **CSRF:** unchanged, with one exception that cannot be avoided. The SSO callback is a GET the provider's redirect makes, and it signs someone in. The single-use state tied to a cookie of the starting browser is what stands in for the origin check there. Every other non-GET outside the runner API must be same-origin
  (`Sec-Fetch-Site`, else `Origin`), and the cookie is `SameSite=Lax`.
- **Untrusted text** (logs, commit messages, authors, branch and repository names) is only ever
  a React text node. `dangerouslySetInnerHTML` is not used.

### Notifications

Google Chat, email and WhatsApp, built in `src/server/notify/`. The module sends text about a run to
places an admin chose, so what can go wrong is where it sends, what it says and who can make it
say something.

| Risk | Control | Test |
|---|---|---|
| Used to reach another host (SSRF) | A Chat address must parse to scheme `https`, host exactly `chat.googleapis.com`, no user or password, no port, no fragment, path `/v1/spaces/ID/messages`, and exactly the query parameters `key` and `token`. `…@evil.example`, a trailing dot, a lookalike, `http`, another port and an IP all fail. The address is checked again when sending, from the database. The HTTP client follows no redirect and does not read the answer's body. A mail host may not be link-local, unspecified, multicast or the metadata name, and an unencrypted connection is allowed only to this host | `only_a_chat_webhook_address_is_accepted`, `a_redirect_is_not_followed`, `the_size_of_a_card_is_bounded`, `mail_that_cannot_be_encrypted_is_not_sent_and_no_password_leaves`, `a_mapped_address_is_checked_as_the_address_it_holds`, `mail_over_tls_works_with_a_pasted_authority_and_not_without_it` |
| A secret leaks | The Chat address and the SMTP password are sealed under the master key with the channel's ID and where it sends (kind, host, port, encryption, username, pasted authority) bound in, so a row edited to send elsewhere cannot open them, and an ID is never reused (AUTOINCREMENT). Moving a mail channel needs the password typed again: an admin, or a stolen admin session, cannot point the stored password at their own server and press *Test*. They are `Secret` values that print as `[redacted]`, and no route returns them: a channel shows only the last four characters of a Chat token, or that a password is set. A change names what changed, never the value, in the audit log. Errors shown are fixed phrases and a status code | `secrets_are_sealed_and_never_returned_logged_or_audited` reads the database files, every answer, the audit log and the captured server log for the secrets. `a_stored_password_does_not_go_to_a_new_place_without_being_typed_again`, `a_channel_id_is_never_used_twice` |
| Text from a repository injects markup | Project, ref, commit subject, step and runner names are cut, stripped of control and direction characters and put in the HTML escaped. In the Chat card, where text is read as HTML, `&`, `<` and `>` are escaped. In Chat's plain `fallbackText` and the card header, `<` and `>` become look-alike quotation marks: Chat reads `<users/all>` as a mention of everyone and `<url\|text>` as a link | `what_repositories_write_is_escaped_cut_and_kept_off_the_headers`, `an_ampersand_in_a_name_shows_as_typed_in_chat`, `hostile_names_from_a_repository_arrive_escaped_and_cut`, golden files `card_hostile.json`, `mail_hostile.*` |
| WhatsApp: a token or a phone number leaks | The access token is sealed like the others, with the channel and the sending phone number ID bound in, so a row edited to another number cannot open it and changing the number needs the token typed again. It goes only in an `Authorization` header marked sensitive, and no route, log, audit entry or error holds it. Phone numbers are personal data: admin-only on the channel's page, never logged, never in an audit entry, masked as `+91 ••••• 1234` in a sentence, and the queue keeps a hash of a number, not the number. Meta's own error text can quote a number, so it is not read: only its code is, and it becomes one of our sentences | `the_token_and_the_numbers_stay_out_of_logs_audit_and_errors`, `a_row_edited_in_the_database_cannot_send_elsewhere_or_open_the_token`, `meta_errors_become_short_sentences_and_nothing_else`, `the_host_is_fixed_whatever_the_stored_id_says` |
| WhatsApp: a retry bills or messages people twice | One request is made for each number. The queue writes down, as soon as each is sent, who a message reached, so a retry after a timeout or a rate limit goes only to the others. A refusal for one number does not stop the rest, and an answer about the whole channel (token, template, account) ends the try. A crash between a send and its note can still send that one message again | `a_retry_sends_only_to_who_has_not_been_sent_to`, `a_refused_number_does_not_stop_the_others_and_is_not_retried` |
| Mail header injection | Addresses are checked against a short character set before use. Headers are written and encoded by `mail-builder`, never by joining strings. The subject is one cut line | same tests, and `addresses_and_hosts_are_checked_before_they_reach_a_header` |
| A forged link | Links come from `--external-url` and nowhere else, and only if it is an http or https address | `links_come_only_from_the_configured_external_url` sends a forged `Host`, `X-Forwarded-Host` and `Forwarded` |
| Log text or environment in a message | None is read. The snapshot holds names, a short commit, a duration and an exit code. The error text a runner reports is not used | `the_snapshot_holds_the_run_as_it_ended` |
| A notification stops or delays a run, or floods | The outbox row is written in the transaction that ends the run, and a failure there is logged and ignored. Sending is a separate task per channel with a request timeout and at most 5 tries. At most 200 unsent rows per channel, so a dead webhook fills only its own queue; what it drops is counted on the channel. At most 50 channels | `a_channel_that_fails_changes_no_run_and_holds_up_no_other`, `a_queue_that_cannot_be_written_does_not_stop_a_run_from_ending`, `a_dead_channel_fills_its_own_queue_and_nobody_elses` |
| Someone without the right changes it | Channels, their test button and their secrets are admin routes. A project's choice is a maintainer's, and a non-member gets the same answer as for a missing project. A maintainer can only connect a channel that an admin opened to their project (every project, or a list: off by default), and gets the same answer for one that is not open as for one that does not exist: project and commit text does not go to recipients the admin did not choose for it. Every change is in the audit log | `only_admins_manage_channels_and_only_maintainers_choose_them`, `a_maintainer_sees_and_uses_only_the_channels_open_to_their_project`, the role matrix |

Not controlled: the mail server's certificate is checked by rustls-platform-verifier against
the host's system roots and the authority an admin pasted for the channel. A real handshake
with such an authority is tested against a server in the tests (accepted with it, refused
with another or none), not against a real mail server. A mail host given as a name is not
resolved, so a name that points at an internal address is accepted (written as an address, in
any notation, it is checked). Delivery is at least once: a crash after a send and before it
is recorded sends that message again. A Chat webhook address is a bearer secret held by
whoever can read a channel's row and the master key. None of this has been tried against a real
Chat space or mail server.
### Kept files (`artifacts:`)

A step can name files to keep. The build chose their names and bytes, and the runner that sends
them may be compromised, so both are treated as hostile.

| Risk | Control | Test |
|---|---|---|
| A path or a link takes a file from outside the workspace | A pipeline path is relative, without `.`, `..` or `.git` parts. The runner packs in a container of its own: no network, no capabilities, everything it mounts read-only, a fixed script that gets each path as one argument. The step's own container is removed first, however it ended. A match that is a symbolic link, or is reached through one, is left out; below a directory only regular files are taken. A line break in a name fails the step, so a name cannot add a line to the list `tar` reads | `artifacts_stay_inside_the_workspace`, `a_link_is_never_followed_and_git_is_never_kept`, `a_name_cannot_add_lines_to_the_list_or_options_to_tar`, `a_step_s_container_is_removed_however_the_daemon_fails_it` |
| A build puts its own program in the packing container (a link `c -> /bin` with `cache: [c]`) | A cache is mounted for packing only if its path is a plain directory reached through no link, which a first container, with no cache mounted, looks at; otherwise none is. A cache inside another is never mounted | `a_cache_is_mounted_only_on_a_plain_directory`, `a_cache_inside_another_is_not_mounted_for_packing`, `a_step_s_files_are_kept_and_downloaded` |
| A hostile archive (`..`, absolute paths, links, devices, or one another `tar` reads differently) | The runner reads through what the container wrote before sending it, and the server reads through it again before storing it, because it does not trust the runner. Only plain files and directories below the archive, in every gzip member: GNU headers with a type, numbers in plain octal and no name prefix; no data for a directory or a second name of a file; nothing but zeros after the end; no pax or sparse entries; names of at most 4096 bytes and 128 deep; no path twice or below a file | `anything_that_could_leave_the_directory_is_refused`, `what_another_tar_would_read_differently_is_refused`, `a_stream_that_runs_out_of_room_is_refused`, `what_could_not_be_unpacked_is_refused`, `a_long_name_is_read_and_a_huge_one_refused`, `an_upload_that_is_not_what_it_says_leaves_nothing` |
| Altered on the way or half sent | The runner sends the length and SHA-256; the server stores the bytes only if both match. The page shows the digest | `an_upload_that_is_not_what_it_says_leaves_nothing` |
| Filling the disk | One step: `--artifact-max-mb` (100), both for the files and for the archive, and at most 10,000 files. One project: `--artifact-project-mb` (2048), past which its oldest archives are removed; an upload of another ref never removes the default branch's newest ones (below). All together: `--artifact-store-mb` (5120), counting uploads under way, one a step. An upload that would leave less than 1 GiB free is refused. Removed after `--artifact-days` (30). No room does not fail the step: the run says its files were not kept. The server does not start with a step limit above the project's | `the_size_of_one_archive_and_of_all_of_them_is_limited`, `a_project_over_its_limit_loses_its_oldest_archives_only`, `another_ref_cannot_push_out_the_default_branch_s_newest_files`, `a_step_has_one_upload_under_way`, `the_counts_and_sizes_are_limits`, `a_server_with_no_room_is_told_apart_from_a_refusal`, `a_full_store_leaves_the_step_passed_and_says_so`, `a_step_may_not_keep_more_than_its_project_may`, `old_archives_go_except_those_still_needed` |
| Another run, step or project is written to | Only the runner that holds the run, only for a step that is running and keeps files, once; checked again when the row is written, after the bytes have arrived. The file is named by the server's row ID; nothing from the runner or the build names a path on the server | `an_upload_that_is_not_what_it_says_leaves_nothing`, `a_step_that_ends_during_its_upload_stores_nothing` |
| Read or removed by someone without the right | Downloading takes what reading the run takes (viewer, a session or a `read` token). Removing takes a maintainer and a session, and is in the audit log. Someone else's run answers as a missing one | `only_who_reads_the_run_downloads_and_only_a_maintainer_removes`, the role and leak matrices |
| A download runs in the browser | Sent as `application/gzip` with `Content-Disposition: attachment`, a file name the server built, `nosniff` and `Content-Security-Policy: default-src 'none'; sandbox` | `a_step_s_archive_is_stored_downloaded_and_removed` |

Not controlled:

- **The files are whatever the build made.** Programs in them are not checked, and a build can
  put anything into them that it could read, secrets included. Whoever reads the run can
  download them. Unpack them as an ordinary user: the permissions are as the build left them,
  setuid bits included.
- The digest says the server holds what the runner sent. It does not say the build was honest.
- What a push to another ref cannot push out of the project's limit is only the newest of the
  default branch: the files of its newest run that kept any, and of its newest that passed. Its
  older ones go like any others. If those newest leave no room, the other ref's files are not
  kept. The default branch is the forge's, as the server last saw it when something changed; the
  forge is asked at most once an hour. Age (`--artifact-days`) removes these files too.
- Downloads are not written to the audit log.
- A file that only another user may read (mode 600 and not root's) cannot be packed, since the
  packing container has no capabilities: it is left out, and the step's log names it. The
  capability that would read it (`DAC_READ_SEARCH`) also opens files of the host by handle.
- Projects share `--artifact-store-mb`. A project cannot take more than its own limit, but
  enough projects at theirs fill the store, and the rest then keep nothing (their steps still
  pass).

## 4. Job isolation

There is one executor, the container one, and it isolates weakly. A second, a shell executor, is
planned for deploys, is **not built**, and would not isolate at all. Both facts are stated here so
nobody has to discover them.

### Container executor (Docker or Podman), the default

**Access to the container runtime is root on that host.** Anyone who can call the Docker API
can start a privileged container with `/` mounted. No setting makes that safe.

What the design does:

- Only the runner talks to the container API. **Step containers never get the socket.**
- Each step container runs with all capabilities dropped, `no-new-privileges`, the default
  seccomp profile, CPU, memory and PID limits, a per-run network and a per-run workspace volume.
- The pipeline file cannot ask for more. There is no "privileged: true".
- The runner connects out to the server over HTTPS. It listens on nothing.
- The clone step runs inside a container with hardened git settings (section 9).
- The operator may put every step and clone container under another OCI runtime with
  `flowgrid runner run --runtime <name>`, such as gVisor's `runsc` or Kata Containers. The
  runtime must be listed by `docker info`, else the runner does not start: it never falls back
  to the default one. A pipeline file cannot choose it. **CI runs the end-to-end tests under
  gVisor registered with `--network=host`**: without that no step can resolve a name, because gVisor's
  network stack cannot reach Docker's DNS on the run's network. With it, the host kernel handles the
  step's network traffic (in the container's own network namespace), so that part of the sandbox is
  given up. **Kata Containers does not work**: its containers start, and cannot resolve names.
  Podman has not been tried with either.
  It is off by default, and the server does not know which runtime a runner uses.

| Limit | Consequence | What to do |
|---|---|---|
| **All-in-one mode** puts the web server and the socket in one container | A bug in the server becomes root on the host | Use it for evaluation only. Fork PR builds cannot be enabled in this mode. The UI shows a permanent banner |
| **Containers share the host kernel** | A kernel or runtime escape from a job lands on the runner host | Run untrusted work on a dedicated runner VM that holds nothing else. Use rootless Docker or Podman so an escape lands as an unprivileged user. Start the runner with `--runtime` set to gVisor or Kata |
| **A runner sees the secrets of the jobs it runs** | A compromised runner leaks those secrets | Scope runners to projects. Never send secret-bearing jobs to a runner marked untrusted |
| **A runner holds the registry logins of the runs it takes** | A compromised runner can pull whatever those logins can read | Only a runner limited to named projects is sent one. Give each login its own user that may only read |
| **An image on a runner's daemon can be run by any project the runner serves**, private or not | See [Private images](#private-images-on-a-runner) | Give projects that must not share images runners with daemons of their own |
| **A cache carries files from one run to a later one** | A push to any branch could plant files in what the default branch builds and keeps | A cache is one ref's: each branch, tag and pull request has its own, and runs started by hand share one. No run reads another's. So a new ref starts with an empty cache. A runner keeps 32 of a project's cache volumes and removes those unused the longest. CI: `a_cache_is_one_ref_s_and_a_project_keeps_only_so_many`, `each_ref_has_a_cache_of_its_own` |
| **Building images inside a job** usually tempts people into socket mounts or privileged mode | We offer neither. Only `FROM scratch` and metadata-only images can be built in a step | See [below](#building-images-in-a-step) |
| **Network egress is open by default** | A job can reach whatever the runner host can, including cloud metadata | Firewall the runner host. Require IMDSv2 with hop limit 1 on cloud VMs |

### Private images on a runner

**A pull is no wall between the projects of one runner.** What one project pulled stays in the
daemon's image store, and a later step of another can run it:

- by its digest: Docker's own store (overlay2) answers with the copy it holds, without a login
  and without asking the registry (seen with Docker 29.3.1; Podman 5.8.2 asks each time);
- through a registry of its own that answers with that image's manifest digest, by tag or by
  digest, with no login (seen on the same host);
- and, not reproduced, by an image whose configuration is made to name the layers already there.

No check of an image can say whose it is, so Flowgrid makes none. Instead:

- A registry login is sent only to a runner **limited to named projects** (*Admin > Runners*).
  A runner of every project pulls without one: public images run there, private ones fail.
  CI's `an_open_runner_never_holds_a_private_image` holds this.
- **A runner that gets registry logins has a container daemon of its own. No runner serving
  other projects uses that daemon. Every project on it may run every image it has pulled.**
  The server cannot see which daemon a runner uses: this is yours to set up.
- On any runner, an image already on its daemon, whoever put it there, can be run by a project
  the runner serves.
- Widening a limited runner, or adding a project to it, hands the new projects what its daemon
  holds, and a run it has already taken keeps its login for its later steps. So, in this order:
  pause the runner, let its runs finish, remove the pulled images from its host, widen it, resume
  it.
- A private image fails whenever a runner of every project takes the run first. Give the project
  a runner label that only the limited runner has.
- `--allow-local-images` uses what is on the daemon without a pull, so by a bare name too.
- With Docker's classic image store, a configured registry mirror is signed in to with the same
  login as Docker Hub: **the mirror is sent the Docker Hub login.** The runner warns in its log
  when its daemon has a mirror and a job brings one.

### Building images in a step

Tried on 2026-12-22 (Docker 29.10.2, kernel 6.8, the hardening above) with
[osscontainertools/kaniko](https://github.com/osscontainertools/kaniko) v1.29.4, a maintained
fork of Google's archived kaniko. It builds in user space, without a daemon or a user
namespace. This pipeline works in an ordinary step, and an end-to-end test runs it:

```yaml
steps:
  - name: image
    image: martizih/kaniko@sha256:d6eb259037d7759bb0474637b5803617f3484dc417926862d5c28c89c980bf9c
    run: |
      export KANIKO_PRESERVE_CONTEXT=0 KANIKO_PRE_CLEANUP=0 KANIKO_CLEANUP=0
      /kaniko/executor --context dir:///workspace --no-push --destination app:latest \
        --tar-path /workspace/image.tar
```

| Dockerfile | Capabilities added | Result |
|---|---|---|
| `FROM scratch` + `COPY` (a static binary, a site bundle) | none | Works |
| A base image, only `ENV`, `CMD`, `LABEL` and the like | none | Works |
| A base image with `RUN` or `COPY` (alpine, busybox) | none | Fails: `chown …: operation not permitted` |
| `alpine` with `RUN apk add` | `CHOWN` | Works |
| `debian` with `RUN apt-get install` | `CHOWN` | Fails |
| `debian` with `RUN apt-get install` | `CHOWN`, `SETUID`, `SETGID`, `FOWNER`, `DAC_OVERRIDE` | Works |

The image stays a tar file in the workspace. `artifacts:` keeps the file. Pushing it needs
registry credentials, which a step can get as [secrets](#5-secrets).

BuildKit's rootless mode is not an option here: [its documentation](https://github.com/moby/buildkit/blob/master/docs/rootless.md)
asks for unconfined seccomp, AppArmor and system paths in Docker. It, and Buildah, rely on user
namespaces, which a step cannot create (`unshare -U` is refused).

**Design for `RUN`, not built (needs a decision, v0.3):** a flag on the runner, off by default
and settable only by its operator, that adds those five capabilities to steps of projects an
admin allows, on runners that never take fork pull requests, preferably together with
`--runtime`. They are inside Docker's default set, but Flowgrid drops them today, so it is a
real loosening. `no-new-privileges`, seccomp and AppArmor stay. Until then, build such images
on a host set aside for it.

### Shell executor: not built

**Nothing in this subsection exists.** No runner runs a step as a process on its host, and there
is no flag, setting or assignment that turns that on. This is the design a shell executor has to
meet before it ships. Do not rely on any of it today.

Steps would run as ordinary processes on the runner's host: how a deploy would reach a target
system, and how a build could use tools that only exist on one machine.

**It would not be a sandbox. A job on a shell runner is a shell on that host.** It could read
every file the job user can read, reach every service the host can reach, and try to leave
things behind. Assigning a project to a shell runner would be the same decision as giving its
committers an SSH login as the job user.

Guardrails it must ship with:

| Guardrail | Detail |
|---|---|
| Off by default | Only the person who operates the runner host can turn it on, with a flag on that runner. Not from the UI, not from a pipeline file |
| Dedicated unprivileged job user | Jobs run as a user that is not the runner's own. The runner refuses to start if that user is root, and warns loudly (console and UI) if it is in a root-equivalent group such as `docker`, `sudo` or `wheel` |
| The runner's credential is out of reach | Owned by the runner's user, mode 0600. The job user cannot read it |
| Never untrusted work | Fork PRs, unapproved runs and all pull-request runs are never offered to a shell runner. The server enforces it and the runner refuses such a job as well |
| Assigned on the server | A shell runner serves nothing until an admin assigns it to named projects or environments. It cannot be instance-wide. A pipeline file cannot pick it by label alone |
| Allowed branches | By default only the branches and tags named in the assignment. A new branch pushed by any writer does not qualify |
| One job at a time | So one job cannot read another's environment, and cleanup can be thorough |
| Clean start and finish | Minimal environment, a fresh per-job home and workspace, both deleted afterwards. Every process still owned by the job user is killed when the job ends |

What the guardrails would not do: stop a job from misusing whatever the job user is allowed to do.
If the deploy needs root, give the job user one narrow `sudo` rule for one script that root
owns. Do not put the job user in the `docker` group and call it unprivileged.

To switch to the job user the runner needs that right from the operating system, which is
itself a privilege close to root. A runner host is a host you have handed to CI. Give it
nothing else to guard.

Recommended production layout: server on its own host, container runners on build hosts with a
rootless runtime, and, once they exist, shell runners only on the targets they deploy to. Details in
[ARCHITECTURE.md](ARCHITECTURE.md#deployment-layouts).

v0.1 is **not** advertised as safe for hostile code. That claim needs microVM or gVisor
isolation by default plus an external review (open question 4 in PLAN.md).

### Built-in steps (`uses:`)

The runner holds the image and the command of each, as for the checkout. A value from the
pipeline is one argument or one environment variable, never part of a script. They run with the
same hardening and network as a script step, so a `webhook` reaches nothing a script could not.

- **Keys for `zscan` and `qa-sephire`** are the runner operator's, read from the runner's own
  environment, and go only to the address set beside them. A pipeline can neither name the
  address nor read the key, and only those two step types get it. Any project whose runs the
  runner takes can start scans and test plans with it: assign the runner to the projects that
  may.
- **`webhook` headers and bodies are plain text** in the pipeline, visible to anyone who can see
  the project. The audit log masks what looks like a secret; the database does not.

## 5. Secrets

- **At rest:** AEAD encryption under a master key, a fresh random nonce per value, and the
  secret's scope and name bound in as associated data so ciphertexts cannot be swapped between
  rows. The GitHub App key, the Bitbucket token and each repository's webhook secret are
  stored the same way.
- **Master key:** supplied by file or environment and never stored in the database. If none is
  given, first run generates one in the data directory. That default protects against a leaked
  database file or backup, not against theft of the whole volume. Production should mount the
  key separately. `backup` leaves the key out unless asked.
- **Write-only:** no UI or API path returns a stored value. It can only be replaced or deleted.
  Notification channels follow this: the Chat address, the SMTP password and the WhatsApp token.
  So do a project's step secrets, which a maintainer or an admin sets with a session (no API
  token reaches them). Setting, replacing and deleting one are audited without the value, and
  the event log names what each runner was sent.
- **Registry logins** (Docker Hub, ghcr.io, any registry) are an admin's, sealed under the
  registry and user name, and granted per project with a pattern of repositories. Writing one
  takes a session. A runner is given a login only if it is limited to named projects
  ([section 4](#private-images-on-a-runner)), and only for a step whose image the grant covers:
  the host must be the same, not a suffix of it, and the repository must match. It signs the pull
  and is never in a container, its environment or the pipeline file; the step's log is masked
  for it like a secret, and the event log names the registry and user sent. Runs of forks and
  runs not yet reviewed get none. Anyone who can push to a granted project can run the images
  it may pull, and read what is in them. ghcr.io takes only a classic personal access token,
  which reads every package its owner can: use a user made for this.
- **Scopes:** project secrets. Environment secrets, which would go only to deploy jobs of that
  environment (section 12), are **not built**, and neither are deploys.
- **Exposure:** a step gets a secret only if it lists it (`secrets:`, on a script or
  `browser-test` step). A secret is for every branch, tag and pull request of the repository,
  or only for listed branch and tag patterns, which pull requests and runs started by hand
  never match. Changing the patterns needs the value again, so that a limited secret cannot be
  widened and printed. Anyone who can push can read an unlimited one. A name that is not set,
  or not for this run, fails the step with the reason. A run that is given a limited secret
  gets no cache. Fork PRs get none (they are not run).
- **In transit:** secrets go to the runner only when it claims the job, over TLS. A queued run
  holds the names only.
- **On the runner host:** with the container executor, secrets become container environment
  variables: anyone with access to the runtime on that host can read them, and the runtime
  keeps them in container metadata until the runner removes the container. With the planned
  shell executor (not built) they would be in the job process's environment, readable by the job
  user.
- **In memory and logs:** secrets live in a type whose debug output is `[redacted]`. A row type
  that carries a sealed secret (the GitHub App key, a hook secret, the Jenkins token, the log
  shipper's settings) has a written `Debug` that prints `[redacted]` for it, and so has each
  generated entity model that has a BLOB column or the hash of a password or token (the
  generator writes it, and a test fails when a file differs): a `{:?}` in a log line or a failed
  assertion prints none of it (`db::debug_tests`). **Not covered:** the `ActiveModel` that SeaORM's
  macro generates derives `Debug` and cannot be changed, so none is ever formatted: the data layer
  builds one only to write it. Request bodies and headers are never logged wholesale.
- **Log masking:** the runner masks what a step prints before it uploads it (`***`), and the
  server masks again before it stores it (`*` over each byte, so that upload offsets still
  hold), also where a value is split between two uploads, in the error a run ends with, and
  after a server restart. Only what the run was given is masked, its secrets and its clone
  token, so that printing a guess says nothing about the project's other secrets. Forms: the
  exact value, URL-encoded, base64 at all three byte alignments in both alphabets,
  shell-quoted as `set -x` prints it, and backslash-escaped; forms that overlap are hidden as one.
  URL encoding includes what `encodeURIComponent` and Python's `quote` leave as it is. A value
  with spaces or newlines at its ends is masked both with and without them, and multi-line values
  also line by line. A form under 8 bytes is not hidden, which is why shorter secrets are
  refused. The list of forms follows what Jenkins' credentials binding
  masks ([JENKINS_REFERENCE.md](JENKINS_REFERENCE.md#8-credentials)).
- **What masking does not catch:** a value that is transformed or split (reversed, encrypted,
  `base64` output wrapped at 76 columns, printed a few characters at a time), or a line under 8
  bytes of a multi-line one; what a step writes to a file, an artifact or a cache, or sends over
  the network; logs stored before the value was a secret; and Docker's own log and environment
  metadata on the runner host, until the container is removed.
- **Masking is a courtesy, not a boundary.** Anyone who can change a pipeline that receives a
  secret can read it. The real control is which job gets which secret.
- **Forge credentials differ.** GitHub gives a short-lived, single-repository, read-only token
  for each clone. Bitbucket has nothing shorter-lived than a token an admin makes, so there are
  two: the **admin token** (reads, build statuses, webhooks), which stays on the server, and a
  **clone token** that only reads, which is all a runner is given. The clone token is long-lived
  and, if it is a workspace token, reads every repository of the workspace: a runner that is
  lost leaks that until it is rotated. That is why Bitbucket fork PRs are not built in v0.1.
  What Atlassian offers (read 2026-12-22 from its support pages, except where marked): access
  tokens for a repository, a project (Premium) and a workspace (Premium), not tied to a user,
  with selectable scopes. **Not verified:** that a read-only scope set can be chosen for each,
  that a repository token is available without Premium, that git over HTTPS takes them as user
  `x-token-auth`, that Bitbucket reports a token's scopes in `x-oauth-scopes` (without it the
  clone token is accepted with "could not verify"), and which scope creating a build status
  needs (that question concerns the admin token only). One clone token serves the workspace:
  a repository token therefore clones one repository, and several need a project or workspace
  token with Repository read, or per-repository clone tokens, which are not built.
- **Rotation:** replace a secret's value: queued runs get the new one, running ones keep the
  old. A `rotate-key` command to re-encrypt under a new master key is **not built**. Short-lived
  OIDC tokens for jobs, so that cloud credentials need not be stored at all, are planned for
  v0.3.
## 6. Authentication and authorisation

- **Login:** local users with Argon2id hashes and a minimum password length. No self sign-up.
  Single sign-on through OpenID Connect is in [its own subsection](#single-sign-on-openid-connect).
  An admin signed in through a provider can turn password sign-in off. It is offered again while no
  provider can be used, and the server's `--force-password-login` is the way back in when a provider
  is enabled but down.
- **Sessions:** opaque random IDs, hashed at rest, rotated at login, `HttpOnly`, `Secure`,
  `SameSite=Lax`. No JWT sessions. Redirect targets after login are relative paths only.
- **Your own sessions:** the account page lists them and ends one or all the others
  (`GET /api/v1/account/sessions`, `POST .../{id}/revoke`, `POST .../revoke_others`). A session
  row holds, besides the token's hash and expiry: `public_id` (128 random bits, what the UI and
  API call the session: it is not derived from the token and cannot be used to act as it),
  `created_at`, `last_seen_at`, the first 200 bytes of the `User-Agent` without control
  characters, and the address of the client (the connection's, or behind a proxy named by
  `--trusted-proxy` the one that proxy forwarded: `X-Forwarded-For` is read from nobody else,
  since the client chooses it). They exist so that a person can
  recognise a session that is not theirs. They are personal data, kept until the session ends
  (12 hours) and deleted with it, though an expired row stays until the next login of anyone
  sweeps it, and the list hides it meanwhile. A user lists and ends only their own sessions:
  another user's id answers exactly like one that does not exist, and the response never holds
  a token or its hash. Ending the current one is logging out. Each end is audited
  (`session_revoked`, `sessions_revoked_others`), with the first eight characters of the public
  id at most. `last_seen_at` is written at most once a minute per session (a log stream does not
  count), so a busy page costs no write per request. The browser name on the page is parsed from
  a fixed list in the UI; the `User-Agent` itself is shown beside it, as text only.
- **Another user's sessions:** an admin lists them and ends one or all
  (`GET /api/v1/users/{id}/sessions`, `POST .../{session}/revoke`, `POST .../revoke_all`), and no
  API token reaches these. They answer with the same fields as above, never a token or its hash,
  and a session is found only under the user it belongs to. Each end is audited
  (`session.revoked`, `session.all_revoked`). The admin sees each user's addresses and browsers
  while the session lives.
- **Password reset:** none by email in v0.1, which removes the reset-token attack surface. An
  admin resets another user's password in the UI, which ends that user's sessions. A host CLI
  reset for a sole admin who forgot theirs is not built.
- **Login limit:** 10 failures per account and 50 per address in 10 minutes, then 429. The
  account is the email address as typed, trimmed and lower-cased, so writing it in another case
  is no fresh budget (`another_case_is_the_same_account_and_the_same_login_limit`). Single
  sign-on counts only its failed callbacks against the address's 50, a sign-in that works costs
  nothing. Kept in memory. The address is the connection's. **Behind a reverse proxy, set
  `--trusted-proxy <network>`** (repeatable, or `FLOWGRID_TRUSTED_PROXY` with commas, for example
  `10.0.0.0/8` or the proxy's own address): a request whose connection comes from one of those
  networks is attributed to the right-most address of its `X-Forwarded-For` that is not itself
  one of them, and the header is read from nobody else. What is to the left of that address is
  what the client wrote and is never looked at, so a forged header changes nothing. That address
  is the one the login limit, the single sign-on cap, the install download limit and the audit
  log use. Without the flag the header is never read, and behind a proxy every client is the
  proxy: anyone who can reach the login page can hold a known account at 429 for ten minutes, and
  50 failures from anyone hold everyone. Do not trust a network that clients can reach directly,
  and make the proxy replace or append to `X-Forwarded-For` instead of passing the client's
  header through (nginx: `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;` appends,
  which is what is read).
- **HTTPS only for the browser:** when the server serves TLS itself (`--tls-cert`), or the URL
  people open (`--external-url`) is `https://`, every answer carries
  `Strict-Transport-Security: max-age=31536000`, so a browser that has been here once refuses to
  go back to plain http. A server on plain http with no https URL does not send it: a trial on
  loopback must not pin the browser for a year.
- **Roles, fixed:** per project viewer (read), operator (trigger, cancel, later re-run and
  deploy) and maintainer (what the project runs; later secrets and approvals). Instance admin:
  users, project access, new projects, runners, forge connections, audit. No custom roles.
  Every route names what it needs in one table, and one gate enforces it. A project the caller
  is no member of answers like one that does not exist. Nothing about a role is cached in the
  session, and an open log stream re-checks it. Run and project numbers are sequential, so a
  member can infer how busy other projects are, not what they are. The home page's read
  (`GET /api/v1/home`) starts every query from the projects the caller may see, in SQL, and is
  capped in every list; the counts of its week tiles cover those projects only.
  **A GitHub project's steps come from `.flowgrid.yml`: whoever can push there runs code on its
  runners, whatever their Flowgrid role.**
  For a project added by URL that is its maintainers, who edit the pipeline in the UI. They
  cannot change the repository or the runner labels (admin only, separate route). The pipeline
  passes the same strict parser as a repository file, a run keeps the copy it started with, and
  the audit log holds its SHA-256, never the text.
- **API tokens:** a user makes personal tokens (`fgt_…`) for scripts, under *Account*. Design and
  limits: [API.md](API.md). A token is judged by the one gate that judges sessions, and never
  has more than its user: the user's role now, the token's scope and its project list, the smallest
  of the three. A token is accepted only in `Authorization: Bearer`, and a request that has one
  is never judged by its cookie. Which routes tokens may use is declared route by route, and
  the default is none: no token can reach users, settings, runners, integrations, the audit log
  or tokens. At most 20 that work for a user, each expiring within 365 days unless an admin
  allows otherwise. Making one asks for the password again, or for an account without one a
  sign-in from the last ten minutes. A password change or an admin's reset ends the user's tokens
  by default. A rate limit for each token, limits on unknown ids for each address and on wrong
  secrets for each public id, and `last_used_at` written at most once a minute. Admin operations
  are deliberately not available.
- **Lists across projects (the Jobs list, `GET /api/v1/runs`):** the caller's access is part of
  the SQL, not a filter after it. `Access::Admin` for an admin, `Access::Member(user)` for anyone
  else, which becomes an inner join on `members` (an API token with a project list joins its list
  as well); the repository takes it as an argument and has no query without one, and its query text
  can only be fixed fragments and bound values. What that
  guarantees: the runs, the counts per state, a search, a project, branch or runner filter and
  the paging are all computed over the runs of the caller's projects, so none of them can tell a
  project the caller may not see from one that does not exist (the same bytes come back), and a
  member who loses a project loses its runs on the next request. A cursor is a
  plain run id, and for a search the id its window starts from: it hides nothing and grants
  nothing, because the scope applies inside the SQL whatever it says, so an id from another
  project only gives the caller's own runs. A malformed cursor is a 400. A search reads at most
  5,000 visible runs per request, wherever the cursor puts its window. What it does not hide: a member
  sees the name of the runner that ran a run of their project, and run numbers stay sequential.
  The route is session-only today. When API tokens declare a permission per route it needs
  `read`, with the token's project scope turned into the same `Scope` type.
  passes the same strict parser as a repository file and a run keeps the copy it started with.
  The audit log keeps the SHA-256 of each version and a line diff with what looks like a secret
  hidden (6.1), never the text. The mask is a heuristic, so **a secret must still never be
  written into a pipeline**: secrets reach steps by name ([section 5](#5-secrets)), not by being
  pasted.
- **API tokens:** per user, scoped to projects and a role no higher than the owner's, expiring.
  Each shows when it was last used, so stale ones are easy to revoke.
- **Runner credentials:** a single-use, expiring registration token becomes a per-runner
  credential, stored hashed on the server and in a 0600 file on the runner. An admin can pause
  a runner (no new work) or revoke it (credential dead at once). A runner is shared by default;
  a dedicated one serves only the projects assigned to it (environments arrive with deploys).
- **Runner versions:** every request carries the runner's protocol version. The server accepts
  only its own and refuses anything else with a clear message, so an older runner cannot run a
  step without its secrets or print them unmasked.
- **Audit log and event log:** two logs, described in [6.1](#61-the-audit-log-and-the-event-log):
  who changed what, kept and chained; and what happened in the system, kept for a while. The
  audit entries are also emitted as JSON on stdout for shipping to a log system.
- **No CORS headers, no debug routes.** `/metrics` (v0.2) needs a token or a separate listener.
- **No CORS headers, no debug routes.** `/metrics` is off (404) until a token of 32 or more
  characters is set, then needs it as a bearer credential (kept as a digest, compared in
  constant time, never logged) or an admin's session. `/healthz` and `/readyz` are open on
  purpose and say only a fixed word and the name of a failing check. The Health page's API is
  admin only. Metric labels are fixed words, so no name, URL, branch or user reaches a scraper.
  `flowgrid healthcheck` does not verify the server's certificate and sends nothing but
  `GET /readyz` (see [INTEGRATIONS.md](INTEGRATIONS.md#health-and-metrics)). Not yet through a
  security review.

### Scoped data access (row-level security, emulated)

SQLite has no row-level security, so the server has its own, in one place (`src/server/db/`).

- **Every statement is in `db/`**, and nothing outside it names `sqlx` or `sea_orm` (a test
  reads the production source and fails on it; the entities are private to `db/`). A handler
  cannot write a query of its own, so it cannot write one that forgets who is asking.
- **Every repository function that can return or change a project's data takes an `Access`**
  (`Admin`, `Member`, `Token`, `Runner`, `System`) and applies the visibility rule in its own SQL:
  a member sees the projects of their memberships, a token those of its list and no more than
  its user could, a runner the projects it serves, only an admin or the system all of them. A write
  on a project's row also needs the role its route needs (a token's role is capped by its scope).
  A project the access may not see, or may not change, answers exactly like one that does not
  exist: the same rows (none), the same "nothing changed", no error that tells them apart.
  Tables that are not a project's (users, providers, Jenkins connections, the logs, shipping)
  refuse anything but an admin or the system inside the function (`require_admin`), as a second lock
  behind the route's own gate. An API token never passes it, even an admin's with every project and
  write scope: a token acts as an operator at most and admin work is for a session. The gate
  (`Need::Admin`) refuses a token too, whatever `tokens/declared.rs` says of the route, so opening
  an admin route to tokens by mistake in the table still does nothing (a test builds that mistake).
  A change that an admin or a maintainer makes is made first and written to the audit log after:
  when the repository says "nothing changed" because the right was lost between the gate and the
  transaction, the request is refused and no entry says it happened.
- **`Access::system()` is for work no request started** (queue upkeep, the poller, the notifier,
  the shipper, log upkeep, scans, start-up). A test fails for a file that makes one and is not listed,
  with its reason, in `db/conventions_tests.rs` (and in [DATABASE.md](DATABASE.md#the-data-layer)).
- **The leak matrix proves it** (`db/leak_tests/`): three projects, five users, two runners and
  four tokens, with rows of every project-owned table in each project. Each repository function is
  run as each of twelve accesses and must return exactly the rows of the projects that access may
  see; each write is tried by every access on every project and on one that is not there. A test
  fails for a `pub async fn` of `db/` that has no entry, and the matrix is itself tested against
  functions that forget the rule.
- What this does not do: it is not the database's own enforcement. A bug inside `db/` that
  drops the condition is a leak, which is why the matrix, not review, is what keeps it out, and why
  `db/` is the trusted core (starred in the code map).

### Single sign-on (OpenID Connect)

Flowgrid is the relying party. Google, AuthBridge and any other provider with a discovery
document are one code path ([src/oidc/](../src/oidc), [src/server/sso.rs](../src/server/sso.rs)),
written on `aws-lc-rs` and `reqwest` rather than on the `openidconnect` crate
([TECH_STACK.md](TECH_STACK.md#honest-notes) says why). **Neither provider has been tried for
real by the author.** The tests use a fake provider, and the shapes of the two real discovery
documents and key sets were checked against the parser (STATUS.md).

| Step | What is enforced |
|---|---|
| Available | Only with an `https` external URL (plain `http` on `localhost` for development). The redirect address is `<external URL>/api/auth/oidc/<provider id>/callback`, built from that setting and nothing else |
| Start | Refused when the request says it is cross-site. A random `state`, `nonce` and PKCE verifier, kept in a table in memory (at most 10 an address and 2,000 in all, the oldest goes first, so a restart ends sign-ins in progress). A cookie `flowgrid_sso` (`HttpOnly`, `Secure`, `SameSite=Lax`, path `/api/auth/oidc`, ten minutes) holds a second secret for each of up to three sign-ins at once, of which the table keeps only the hash |
| Callback | Takes the flow out of the table first, so it is spent whatever happens next. Checks the provider id, the expiry and the cookie. A name sent twice, or too long, is refused. The address is held after 50 failures in 10 minutes. Success does not count |
| Discovery | `https` only. The document's `issuer` is the configured one to the byte. `code_challenge_methods_supported` must be there and list S256: a provider that does not say it does PKCE is refused. Cached for 10 minutes, a failure for 15 seconds |
| Token request | The secret goes by `client_secret_basic` when the provider offers it, else `client_secret_post`, else the request is not made. A client with no secret is public and sends only its ID. No redirect is followed. The answer's `token_type` must be Bearer |
| ID token | Section 3, rows on tokens and algorithms |
| Who | `(provider, issuer, sub)` is looked up. A first sign-in links by email only if the provider says so, the address is verified and it is that of a user who has no sign-in yet and is no admin (or the person is in an admin group), else creates a user only if the provider says so, with that verified address and only if no account has it, else is refused. To let an admin sign in through a provider, name an admin group, or make a user who signed in that way an admin. A disabled user is refused, and an existing session of a user dies at the disable as it does for a password |
| Domains | With a list, the email must be verified and its domain on it, and for Google the `hd` claim too, since any Google account can carry any address. Compared in ASCII: a domain outside it does not match (Unicode folding would turn the Kelvin sign into a `k`) |
| Groups | With allowed or admin groups: the ID token's `groups` claim, else userinfo's (at most 1,000 names of 512 bytes). Allowed groups are asked at every sign-in; admin groups set `is_admin` of an account with no password, except that the last admin stays one. With neither, the claim is not looked at |
| Session | The same cookie and the same table as a password login, bound to the user's stored password hash like any other (an SSO account's is `!`, which no password matches, and it costs as much to try as an unknown address). A session from a provider keeps the provider and its sealed ID token for the logout |
| Name and picture | For display only: nothing is decided by them. `name` and `picture` come from the verified ID token; what is missing is asked of the discovery document's `userinfo_endpoint` (same `https` rule, no redirect, 64 KiB, 10 s) with the access token, and the answer counts only if its `sub` is the ID token's. At each successful sign-in a name sent replaces the stored one (control characters removed, cut to 100 characters) and a picture fetched replaces the stored one; nothing sent, or a failed fetch, keeps what is there. Trouble here is logged and never fails a sign-in. **A provider's name therefore replaces one an admin typed.** A picture is at most 1 MiB, its type is read from its first bytes (PNG, JPEG, GIF, WebP; no SVG), and it is served with that type and `nosniff` to signed-in browsers only, never to a token. The fetch is [guarded](#3-threats-and-controls) |
| Failure | The browser is sent to the login page with a reference, and for some refusals a fixed word `why`: `access` (this person may not come in: domain or `hd` not allowed, disabled, an admin's or a taken address, no matching user, or the provider answered `access_denied`), `email` (no verified address), `retry` (state unknown, expired, used, of another provider or browser, too many attempts, or the user changed meanwhile). No `why` is a set-up fault. No reason, address or detail is in the address bar. The word tells someone who signed in at the provider which kind of refusal it was, no more. The server log has every failure, and the audit log `sso_login_failed` with the reason, the provider's name, the same reference and the verified address if there was one, for the first five failures of an address in ten minutes and then one row with a count. Nothing from a token or a response body is in either |
| Logout | Always local. The sealed ID token kept for it is bound to its session. If the provider's discovery has an `end_session_endpoint`, the browser then goes there with `id_token_hint`, `client_id` and a `post_logout_redirect_uri` of `<external URL>/login`, which has to be registered with the provider. AuthBridge keeps that list apart from the redirect addresses (`post_logout_redirect_uris`) |

What an admin decides, per provider: allowed domains, allowed groups, admin groups, create users
on first sign-in (default off), link by email (default off), enabled. And for the instance, whether
a password signs anyone in. All changes, every unlink and every sign-in or
refusal are in the audit log. Switching a provider off, deleting it or changing its issuer
ends the sessions it started.
### 6.1 The audit log and the event log

**Two logs, two purposes.** The *audit log* says who changed what and who was refused. It is
append-only, hash-chained, readable by admins only, and kept for ever unless an admin sets a
retention. The *event log* says what happened in the system, as transitions: a run was created,
started and ended, a runner went offline and came back, polling began to fail and recovered. It is
readable by admins, and by a project's members for that project's events and no others, and it is
pruned (90 days and 1,000,000 rows by default). Every id, sentence, tone and icon of both is in the
registry, `src/server/audit/registry.rs`, and listed in [AUDIT_ACTIONS.md](AUDIT_ACTIONS.md).

**What an audit entry holds.**

| Part | Content |
|---|---|
| Who | actor kind (user, runner, system, anonymous), id, name and role **at the time**, the instance-admin flag, how they got in (`session`, `sso`, `api_token`, `runner`, `system`) and the credential id when there is one. `sso` and `api_token` are reserved for the branches that add them |
| What | the action id, its category, the outcome (`success`, `denied`, `failed`) and, for a failure, an error kind from a short list: `wrong_password`, `unknown_user`, `locked_out`, `forbidden`, `not_found`, `invalid_input`, `conflict`, `upstream_error`, `internal`. Never an upstream message |
| To what | target kind, id and **name at the time**, and the project. No foreign key points at a user, project or runner, so an entry stays readable and valid when its subject is deleted. The page shows what a thing is called now when that differs |
| What changed | one row for each changed field in `audit_changes`: field, type, before, after. A text is cut at 1 KiB, a cut is flagged, an entry keeps at most 32 changes and counts the rest. A pipeline, the one long text, is never kept whole (see below) |
| Where from | request id, and, **for authentication events and refusals only**, the client address and the browser's user-agent string |

**How an entry is written.** In the transaction of the change, so that neither exists without the
other (a test makes each half fail and finds the other gone). The before is read from the database
inside that transaction, never taken from the request. A save that changes nothing writes nothing.
A secret (a password, a token, a client secret, a private key) is recorded as `secret: changed`,
with no value, and the table refuses a secret that has one. A field whose *name* says it holds a
secret (password, token, secret, private key, client secret, session, cookie, smtp, webhook) is a
secret whatever the code that records it declared, and a test fails when a registered field with
such a name is not one, so a branch cannot add one in the clear. A test plants a sentinel in every
secret field and looks for it in the database file and its journal, in every answer and export, in
search results and in the server's log.

**Pipelines.** People paste credentials into scripts, and the log keeps what it is given for ever,
so a pipeline never enters it whole. A change of one is recorded as the SHA-256 of the old and the
new text (`pipeline_sha256`) and a unified line diff of at most 8 KiB (`pipeline`) made from the two
texts *after* they were redacted: the value after `token`, `secret`, `password`, `api key`,
`authorization`, `private key`, `bearer`, `cookie`, `passphrase`, `pwd` and `_pass` followed by `:`
or `=`, tokens that start `ghp_`,
`github_pat_`, `glpat-`, `AKIA`, `xox*-`, `fgr_`, `fgt_`, private-key blocks, and any run
of 32 or more base64 or hex characters (an image digest after `sha256:` excepted: it is how images
are pinned, and public). It is a heuristic and misses what looks like none of these. A test pastes
credentials in four forms and looks for them as it does for passwords. **Audit values are for this
page and its export only: a log shipper sends the sentence and the ids, never `before_value` or
`after_value`.**

**What is recorded, and what is not.** Recorded: setup, sign-in, failed sign-in, lockout, sign-out,
password changes, user creation and every change to a user, access to a project, projects and
their settings and pipeline, runs started and cancelled, runner registration, registration tokens,
pause, resume, revocation and scope, connecting GitHub and a repository, the retention settings, an
export of the log, a prune of the log, a break of the chain, and every refused attempt to write.
Not recorded, and why: reads (they would drown the log, and the page itself would write on every
view); heartbeats, log chunks and step reports (many, and not a change anybody made; how a run ended
is an event); pipeline validation (stores nothing); the name typed in a failed sign-in for a user
that does not exist (people type passwords into that field; those attempts are counted by address in
one event row, and the first of a window leaves one entry without the name); a request with no
session (anyone can send those). The list of routes that change state, with the entry each writes or
the reason it writes none, is a test, `tests/guard.rs`: a route added without a line there fails the
build, and each listed route is called and its entry looked for.

**Floods.** What someone asks for is theirs to choose, and an entry is for ever, so each way of
filling the log is bounded, except by what a person may do anyway: starting or cancelling a run, saving a
pipeline, and the like write one entry each, and are limited by the session's own pace and the cap of
1,000 queued runs, not by a budget of entries. A refused write is one entry for each person and route in ten minutes,
whatever ids it names (the first one names its project, if there is one), at most 20 entries a
person and 200 in all in an hour, and then one entry that says the rest of the hour is only
counted; every refusal is counted in an event row. A wrong current password when changing one's own
is one entry for each person in ten minutes. Sign-in failures with unknown addresses are one entry for
each address in ten minutes, at most 200 an hour, and counted by address in an event; lockouts are
one for each account and ten minutes. The questions that decide this are seeks on an index
(`audit_entries_recent`), and a test sends a thousand refused writes to a thousand ids and finds
one entry.

**Privacy of client addresses.** An address identifies a person in some places. It is kept only
where it serves security: sign-ins, failures, lockouts and refusals. It is not kept for ordinary
changes, and an unknown name is not kept at all. Behind a proxy it is the proxy's address, unless
`--trusted-proxy` names the proxy: then it is the client's, from `X-Forwarded-For`, which is read
only from that proxy (any client could write it). Because an entry is never changed, an
address leaves the log only with the entry, by a prune after an export (below).

**Tamper evidence.** Each entry stores `prev_hash` and `entry_hash`, the SHA-256 of an explicit,
versioned encoding of its fields and of all its change rows, with the hash of the entry before it in
front. The encoding (version 1) is written out in the comment at the top of `audit/chain.rs`:
length-prefixed fields in a fixed order, so that two texts cannot trade a boundary. A verification
routine walks the entries in order, recomputes each hash and reports the first break: an entry
whose content changed, a change row added, changed or removed, an entry removed or moved, a link
that does not follow, the newest entries removed, or the
chain record altered. `audit_chain` holds the head (id and hash), how far the chain was last
verified (the watermark), its status, and the anchor of a prune. A check of the new entries runs half a
minute after start and every ten minutes, and of the whole chain once a day; **Verify integrity**
on the Audit log page checks the whole chain at once. A check never runs with a prune, which moves
where the chain starts, and entries written while it walks are no break: it then reports the chain
up to where it got, and the next goes on. An entry that an earlier check saw and that is now gone
is a break. The page says "No break was found", up to which entry, and when the whole chain was
last checked: a check says what it found, not that nobody can have changed the file. A
break is written once as an entry and as an event, shown on the page in the danger tone, and stays
until a full check finds the chain sound. Triggers refuse `UPDATE` and `DELETE` on both audit tables
(and a change to the chain record that moves it back), so a break needs someone who can write to the
file and drop them; a test does exactly that, for ten kinds of change, and finds each.
**Not provided:** the chain is not signed and not anchored outside the database. Someone who can
write the file can recompute every hash from the first change onward and the check will pass.
What defends against that is a copy elsewhere: export regularly and keep the last `entry_hash` of
each export somewhere the database's writer cannot reach (a ticket, a ledger, object storage with
a lock). The Audit log page shows the head's hash. Entries from before the chain existed (the
trial database's) are kept and protected by the triggers only; the page says how many.

**Retention and export.** The audit log is never pruned by default. An admin may set a retention
(30 days or more); the prune then removes only entries older than it **that a full export has
reached**, writes an entry saying what was removed and up to which entry, and keeps the hash of the
last removed entry as the chain's anchor, from which the check starts. A prune without that entry,
or with an anchor that does not match, is a break. The settings refuse a retention until a full
export was made. SQLite has no partitions, so pruning is a batched `DELETE` of the oldest rows
behind that anchor. To archive: *Export* on the Audit log page, with no filter, as JSON, which holds
the hashes so that the archive can be checked against the chain; an export carries at most
50,000 entries, and the next starts where the last ended (`after`). Only such a JSON export counts
as archived, and only once the connection has taken all of it: a CSV is for reading, one with a
filter is not everything, and a client that went away half way has archived nothing. Every export
is itself an entry, written before the file is sent. In a CSV a cell that starts with `=`, `+`, `-`, `@`, a tab or
a carriage return is written with a leading quote, against spreadsheet formulas.

**Who may read.** The audit log, its export, its check and its settings: admins, on routes that say
so in `routes()` and in the role-matrix test. The event log: admins everywhere, and a project's
members through that project's route. The scope is part of the statement (`project_id = ?` is
added by the data layer whatever the filter says), and a test enumerates every event id as a member
of one project and gets nothing of another's: the id of another project's event answers as one that
does not exist.
## 7. Change detection: polling first

The server is assumed to be unreachable from the forge, so it asks instead of being told.

1. On a timer, for each connected repository, the server lists branches, tags and open pull
   requests through the forge, over TLS, with the stored credential.
2. The answer is compared with what was seen last time. A new or moved branch, a new tag, or a
   pull request with a new head commit creates a run.
3. **One run per change.** The key is project, kind, name and commit. Seeing the same change
   again, in a later cycle or after a restart, creates nothing.
4. **Connecting a repository records its current state and builds nothing.** History is not
   replayed.
5. Whether a pull request comes from a fork is read from the forge's answer, never guessed.
6. Rate limits are obeyed: unchanged repositories are asked with conditional requests where the
   forge supports them, requests are made one at a time, and a "rate limited" answer pauses
   polling until the stated reset time. The delay is shown in the UI.

Limits, stated plainly: only the newest commit of a branch is built when several arrive
between two cycles, and a change is noticed up to one poll interval, plus the length of a
cycle, late. A cycle cut short by a rate limit resumes after the last repository it tried.

Forge answers are untrusted input: size-capped, strictly typed, and fuzzed. A forge whose
certificate does not verify is not polled. A private CA is used only if the operator
configured one.

**Webhooks are an accelerator only.** For installations the forge can reach, a webhook with a
valid signature triggers an immediate poll of that repository. Its payload is not read and
not trusted for anything, so the logic above stays the single path. Details:

- **Registration.** When a repository is connected and `--external-url` is an `https`
  address, the server makes a random key (in the hook's address, to find the project before
  anything is read) and a random secret (stored sealed, bound to the project), and asks the
  forge to create the hook with the API credential it has. GitHub needs the repository
  permission "Webhooks: write" in the app (the manifest asks for it; an older app must have
  it approved). Bitbucket needs the token's Webhooks scope. A refusal is shown on the project
  page and polling continues. Missing hooks are tried again hourly.
- **Delivery.** `POST /api/v1/hooks/<key>`: the body is capped at 1 MiB, the forge's own header
  is read (`X-Hub-Signature-256` for GitHub, `X-Hub-Signature` for Bitbucket; the other one and
  GitHub's SHA-1 are never accepted), and the HMAC-SHA256 is verified with the crypto
  library's constant-time call. Unknown key, no or wrong signature, a secret that cannot be
  opened and a disconnected repository all get the same `401`. A valid one is answered `202`
  and marks the repository to be polled now, at most once per 5 s (GitHub) or 30 s (Bitbucket).
- **No new trust.** Which commit, branch or pull request changed is never taken from the
  payload. The poller asks the forge, compares with `refs`, and one run per change is made by
  the same unique key as before. A forged delivery cannot pass the signature, and one that
  does (a replay) finds nothing new.
- **Polling slows down only for a hook that has proved itself.** After its first valid
  delivery a repository is polled every 15 minutes (GitHub) or hour (Bitbucket), as a safety
  net for lost deliveries. If that poll finds a change no delivery announced, or the hook is
  removed through Flowgrid (*Disconnect*), the repository returns to `--poll-secs` (Bitbucket:
  the budget's floor) until the next delivery. A hook removed at the forge, by hand, is noticed
  only by that safety poll finding a change, so up to 15 minutes or an hour late. The choice is
  one function, `interval` in `server/poll.rs`.
- **Budget and replays.** Bitbucket counts every request. A token bucket holds 700 an hour (and a
  burst of 60, twenty polls) for watching, and every poll of a Bitbucket repository, whether
  the timer or a delivery asked for it, takes three from it and waits when it is empty. The other
  300 an hour are for build statuses and the files and commits of a change. A correctly signed
  delivery seen before, byte for byte, within an hour is accepted and dropped, so a captured
  delivery cannot be used again. Distinct deliveries need the secret.
- **Cost.** The route is open to the internet: a bad signature costs a database lookup (none, for a
  key that is not 71 characters of `fghook_` (or the older `mghook_`) and hex) and, for a known key, one HMAC over at most
  1 MiB. There is no rate limit of its own; set one on that path in the proxy.
## 8. Fork and pull-request trust

| Source | Runs | Secrets | Cache | Runner |
|---|---|---|---|---|
| Push to a branch or tag an environment allows | Automatically, and may deploy | Listed ones, and that environment's | Read and write | Trusted, and that environment's runners |
| Push to any other branch, or a PR from a branch in the same repo | Automatically | Listed project secrets | Read and write | Trusted container runners. **No shell runner for PRs** |
| PR from a fork | **Only after a maintainer approves that exact commit** | **None** | Read-only | Untrusted container pool only |

The table is the design. **Today:** pushes and same-repository PRs get project secrets as
[section 5](#5-secrets) allows, each ref has a cache of its own, a run given a limited secret
gets none, and a fork PR is
recorded as skipped and not run. Approval, environments and deploys are not built.

- A PR run builds the PR's head commit with the pipeline file from that commit.
- A new push to an approved fork PR needs a new approval.
- A run of a fork, or one not yet reviewed, gets no registry login either. Once fork runs are
  built, they must never go to a runner that gets logins: what it pulled is theirs to run.
- There is no mode that runs fork code with base-repository secrets. That combination is the
  root of the well-known "pwn request" class of CI attacks, so it is not offered.
- GitHub fork runs get a read-only, single-repository checkout token that expires within the
  hour. Bitbucket fork PRs are recognised and not built in v0.1.
- Jenkins takes a different route: an untrusted PR runs the pipeline file from the trusted
  revision, and trust can follow the author's repository permission. We chose approval and
  zero secrets because a trusted pipeline still executes the PR's code. Trust by write
  permission is planned as an option in v0.3.
- Runner labels in the pipeline file only choose among the runners the server allows for that
  project and trust level. A commit cannot route a job to a more privileged runner.

## 9. Hostile repositories

Cloning is where a repository first gets to run code. The clone step is fixed by us and cannot
be edited by the pipeline:

- Fresh clone into an empty workspace on every run. No reused `.git` directory.
- Hooks disabled, `core.fsmonitor` off, file protocol off, no terminal prompts.
- Submodules are not fetched unless the project opts in on the server, because their URLs are
  attacker-controlled.
- The checkout credential is never written to `.git/config`.
- With the container executor the clone runs in a container. The planned shell executor (not
  built) would run the host's `git` as the job user, with the same settings.
- Deploy jobs do not clone at all. They receive the artifact.

**Run conditions are not a security boundary.** `when` and `[skip ci]` are in the repository, so
whoever can push can change them, or ask for nothing to be built. They say what is worth running,
never who may do what. A step left out is not part of the job, so nothing is fetched for it. A run
that leaves out every step still passes, so a required check does not show that a given step ran;
a run skipped by `[skip ci]` sends no status at all. All runs of one kind on one commit share a
status, so a success is sent only when none of the others has failed or is unfinished. When the
list of changed files is unknown or incomplete, and for a pull request into any branch but the
default one, `paths` leaves nothing out. Patterns are matched without backtracking, and the work for
one step is bounded: past the bound the list counts as unknown.

## 10. Supply chain

**Ours:**

- Lockfile committed. `cargo deny` on every PR: advisories, licences, registry sources, bans.
  No git dependencies.
- A new dependency needs a stated reason in the PR. Dependency updates wait out a minimum
  release age before merging.
- Node is used at build time only, for [web/](../web). The rules are in the front-end row of section 3.
- Every GitHub Action pinned by full commit SHA. Workflows default to read-only tokens and never
  use `pull_request_target`. zizmor checks this on every PR.
- Base image pinned by digest. The binary and the image are signed, with published checksums,
  an SBOM and a provenance attestation. The runner install instructions verify before installing.
- Scanners are a supply chain too. Their versions are pinned from the pin table in the skill's
  `fallbacks.md` and bumped by reviewed PR.
- No telemetry and no update check. The server calls out only to the forge, the identity
  providers you configure, notification and log-shipping targets you set up, a Jenkins server
  you import from, and the model endpoint of the AI assistant if you switch it on.

**Users':**

- No plugin marketplace, so no plugin supply chain. "Plugins" are container images, isolated
  like any step.
- A runner pulls a step's image before every step. That does not keep a project from an image
  already on the runner's daemon: by digest, or through a registry of its own, it can run it
  ([section 4](#private-images-on-a-runner)).
- **Not built:** requiring digests or restricting registries. A pipeline may name any image the
  runner's container daemon can pull without credentials, or with a login granted to the
  project.
## Runner install files and packages

The server serves the runner to hosts that do not have it (`/install/…`, see
[ARCHITECTURE.md](ARCHITECTURE.md#runner-install-files)). That is a new way for code to reach
the hosts that run jobs, so its threat model is written down.

| Threat | Control | Residual |
|---|---|---|
| Someone on the network swaps the script or a package | The runner side takes them over **https only** (`curl -q --proto '=https' --tlsv1.2`), and loopback `http` for a trial. **No redirect is followed**: the script lists and downloads from the server address it was configured with, and an answer other than `200` (a `3xx` included) stops the install, so a redirect cannot move the package list or a package to another host. Every download has a total time limit for each attempt (`--max-time`: 60 seconds for the list, 15 minutes for a package; a failed attempt is tried again up to three times). There is no `wget` fallback: BusyBox `wget` cannot be held to https or to a CA. A runner refuses plain `http` anyway, and the Runners page says so and shows the commands dimmed | **TLS is the integrity root.** Whoever can present a certificate that the host trusts can serve anything. A private CA is trusted only if the person passed it with `--ca-file` |
| The server is compromised and serves a bad package | None that a runner can check: the checksum list comes from the same server | **A compromised server can serve malicious packages.** It is no new power: the server already hands every runner its jobs (images, scripts, and, for the shell executor, commands as the job user). Signing, below, is what would add a check that does not depend on the server |
| A corrupted or truncated download | The script compares the package's SHA-256 with the server's `SHA256SUMS` before it installs anything, and stops on a mismatch. Tested against a proxy that flips a byte | The list and the file are one server's word. It catches damage in transit, not a server that lies |
| `curl \| sh` runs a half-downloaded script | Every command is inside functions, called by the last line: a cut-off script is a syntax error and runs nothing. Tested | |
| The server's address becomes shell code in the script | The address is `FLOWGRID_EXTERNAL_URL` only, never `Host`, and is checked for a character set that has no quote, `$`, backtick, `;`, space, newline, path or user name, at startup (the server does not start otherwise) and again when the script is made. Hostile values are tested | |
| A package name is turned into a path | Names are compared with the directory listing and never joined. `..`, encoded slashes, NUL, long names, links and directories are `404`. Tested | |
| Anyone can read the packages | They are the public binary: no secret, no registration state, no data directory. The token is not in them | The version of the server is shown. So is the configured address |
| Download flood | At most 8 downloads at once and 2 from one address, then `503`. A download older than 10 minutes is cut off and its place freed. The directory listing is kept for 3 seconds, is at most 512 entries, and names that cannot be packages are answered without reading it. Hashes are not recomputed | Behind a proxy every client has the proxy's address and shares its 2. A stalled connection stays open after its place is freed |
| The registration token is seen | It goes to the installer in the **environment** (`FLOWGRID_TOKEN=… sudo --preserve-env=FLOWGRID_TOKEN sh`) and to `flowgrid runner register` in the environment, so it is in no command line that `ps` shows and is not echoed. `sudo -E` is not used: it gives a root process the person's whole environment (`TMPDIR`, `CURL_HOME`, …). For a sudo older than 1.8.21 the page offers `sudo env FLOWGRID_TOKEN=… sh` and says that it shows the token to `ps`. It is single use and expires in an hour | It is typed, so it is in the shell history of the person who ran it, and in the page. **The script refuses `--token`** (and `--token=…`): it stops at once with a sentence that says to set `FLOWGRID_TOKEN`, before it downloads or installs anything, and does not echo what followed the option. The runner program's own `flowgrid runner register --token` still exists, and a person who types it shows the token to `ps` |
| The runner's credential is lost on upgrade | `runner.json` is not part of any package, so no package manager can replace or delete it, on upgrade or remove. `purge` and `--uninstall --purge` delete it | |
| The person's or root's own setup changes the installer | `curl -q` (no `.curlrc`), a directory that root makes with `mktemp -d /tmp/flowgrid-install.XXXXXX` whatever `TMPDIR` says, and download, check and install all done as root from it, also when the person ran the installer with sudo. Tested with a `.curlrc` that names a dead proxy and a `TMPDIR` that anyone may write | |
| An older package replaces a newer one | The server offers one version per format and CPU. apt is run without `--allow-downgrades` and dnf without `downgrade` unless `--version` names the version, and the archive is compared with the program already there. A host with a newer version than the server offers is told how to go back, and left as it is. Tested | A person who passes `--version` asks for it |
| A new build of the same version number is not installed | The installer compares the program in the package with the one installed (md5sums of the .deb, the digests of the .rpm) and installs again when they differ. CI gives each build its own version (`~git<time>.<commit>`) | |
| A package starts a service that has no credential, or one that nobody asked for | The scripts neither enable nor start it. Starting is `systemctl enable --now`, after registration | |
| `apt` or `dnf` installs Docker behind the person's back | The package only *recommends* a runtime, and the script and the page install with `--no-install-recommends` and `install_weak_deps=False` | A person who runs a plain `apt install ./file.deb` gets what apt does by default |

**Not built, and what it needs.** The packages are **unsigned**. A signature that does not depend
on the server needs a signing key (in CI, kept out of the repository, with cosign keyless or a GPG
key held offline), the signature published next to each file, and a check on the host: a public key
installed by a package or a repository file that is itself obtained a safe way, which is the
chicken and egg of every repository. An `apt` or `yum` repository would add signed metadata
(`Release.gpg`, `repomd.xml.asc`) and a place to host it, and would let hosts upgrade on their
own, which is auto-update and is deliberately out of scope. Until then the integrity of a package
is the integrity of the connection to the server.

## 11. How and when the security-review skill runs

The skill is [cdmx-in/security-review](https://github.com/cdmx-in/security-review)
(`/security-audit`). Scanners find, the model verifies each finding against source, one ranked
report comes out. It needs a person to start it in Claude Code, so CI runs the same scanners
deterministically and the skill runs at the gates.

| When | What | Gate |
|---|---|---|
| Every PR, in CI | gitleaks over full history (`fetch-depth: 0`), Semgrep, `cargo deny` plus osv-scanner on `Cargo.lock`, Trivy config and Hadolint on the Dockerfile, zizmor on workflows | Greenfield repo, so no baseline: every gate blocks from the first commit |
| Nightly, in CI | Canary run (planted fake key and vulnerable pin must be caught), dependency re-scan; on Sunday also the fuzz targets | A silent scanner is a failure |
| Before merging a change to auth, secrets, polling, artifacts, either executor or the pipeline parser | `/security-audit --diff`, with `--authz` when routes change | No confirmed High or Critical |
| End of every phase | Full `/security-audit`, with `--authz` from Phase 3 on | No confirmed High or Critical open. Secrets, SAST and dependencies all reported as assessed, none "not assessed" |
| Before every milestone tag | `/security-audit --deep --authz`, then `/security-audit-dast` against a disposable local instance | Same, plus no High from the dynamic scan |

Rules for those runs:

- Reports are written outside the repo (`--out`). STATUS.md gets the summary line only. Open
  High or Critical findings are tracked in private security advisories until fixed.
- The skill's run ledger stays outside the repo, as the skill requires, so a commit cannot
  plant a dismissal.
- The repo carries no scanner suppression without a reason and an expiry date.
- Fixes go through normal review. `/security-audit-fix` and the dynamic scan are started by a
  person, never automatically.
- The skill's LLM phase applies to the AI assistant and the MCP server (section 15). No
  `/security-audit` run has been made of either yet.

**Limits, copied from the skill because they are true:** a clean report means the checks that
ran found nothing. It is not a penetration test, results differ between runs, and it misses
more than it finds. An independent human review is planned before anyone is told this is safe
for untrusted code.

## 12. Deploying to end systems

**Not built.** There are no environments, no `deploy:` entries (the parser refuses the key) and
no shell executor. This section is the design they have to meet.

A deploy is the most dangerous thing Flowgrid does: it runs a script from a repository on a
production host. The controls are few and each is server-side.

| Question | Answer |
|---|---|
| Which host does a deploy reach? | The pipeline file names an **environment**. An admin maps each environment to runners on the server. A commit cannot name a runner or a host |
| Which code may deploy? | Only runs from branches and tags the environment allows. Never a pull request, never a fork, never an unapproved run |
| Who may start one? | A push to an allowed branch, or an operator. If the environment requires approval, a maintainer must approve each deploy. Both names go to the audit log |
| What is deployed? | The artifact the build uploaded. The runner packed it and computed its SHA-256, the server checked it on receipt, and the target runner checks it again before unpacking. A mismatch stops the deploy |
| How does it get there? | The target's runner pulls it over its own outbound HTTPS connection, using a token valid for that one job. The server never connects to a target |
| How is it unpacked? | Into an empty directory, as the job user. Entries with absolute paths, `..`, or links pointing outside are refused |
| What runs? | The deploy script from the pipeline file of that same run, as the job user, with that environment's secrets |
| How do I go back? | Redeploy an earlier successful run. Same artifact, digest checked again, same script, same approval rule. There is no automatic rollback |
| Will retention delete what is deployed? | No. Artifacts of the last five successful deploys of each environment are kept whatever their age |
| Can two deploys collide? | No. Deploys to one environment run one at a time, in order |

What this does not cover:

- **Whoever can push to an allowed branch can run commands on the targets.** Branch protection
  on the forge is therefore part of the security boundary, and Flowgrid cannot enforce it.
- **The checksum proves the artifact did not change after upload. It does not prove the build
  was honest,** and it does not protect against a compromised server, which holds both the
  file and its recorded digest. Signing by the build runner is planned for v0.3.
- A deploy that fails on the second of three hosts leaves them different. The environment page
  shows each host's state. Fixing it is a redeploy.

## 13. Known gaps accepted for v0.1

- Not safe for hostile code on a shared kernel (section 4).
- The planned shell executor (not built) would be no isolation at all (section 4).
- Nothing walls off the projects of one runner from the images on its daemon, and the server
  cannot see which daemon a runner uses (section 4).
- Image builds with `RUN` are not possible in a step (section 4).
- Artifact integrity rests on the server (section 12).
- The Bitbucket clone token is long-lived and may read every repository of the workspace
  (section 5). With the admin token accepted as the clone token it can also write.
- The webhook route is open to the internet (section 7), and its address is fixed when the hook
  is registered.
- Changes are noticed up to one poll interval late, and intermediate commits are not built.
- An authenticated user can still waste capacity within their project's limits.
- API token limits are in memory: a restart clears them, and behind a proxy that is not named by
  `--trusted-proxy` every client shares the proxy's address, which someone spraying unknown ids
  through the same proxy can use up for tokens the server has not looked up since it started.
  The server reads `X-Forwarded-For` only from a proxy it was told about.
- An account without a password proves itself to make a token with a sign-in from the last ten
  minutes, worked out from the end of its session, which assumes sessions last a fixed twelve hours.
- No disk quota per job beyond log and artifact caps. No CPU or memory limit on shell jobs.
- Side channels between jobs on one host are not addressed.
- Notification delivery is at least once (section 3, Notifications).
- Group rules are read only at sign-in: someone removed from a group at the provider keeps their
  session here for up to 12 hours, their admin flag until they next sign in, and their API tokens
  until those are revoked or the user is disabled. Changing a provider's group lists ends no session.
- Turning password sign-in off ends no session made with a password and no API token.
- A session made by single sign-on can turn passwords off even if the provider would no longer let
  its owner in; `--force-password-login` is the way back.
- Single sign-on: sign-ins in progress live in memory. There is no back-channel logout, so a
  user disabled here keeps their session at the provider, and one disabled at the provider
  keeps theirs here until it ends (12 hours). The ID token is not checked again after
  sign-in. The user's profile (name, picture) is not read. Linking by email trusts the
  provider. The first sign-in with a provider is the first test of its quirks: neither Google
  nor AuthBridge was tried by the author.
- The Jenkins importer's controls end where the address is a host name that resolves to an
  internal host, and where a secret is spelled in a way the scanner does not know (section 14).
- With log shipping on, step logs leave Flowgrid with only what section 5 masks hidden, and a cluster reader sees them. An admin can read what the shipping target is, but not a stored password.
- The shipper's connection test and setup buttons are an admin's way to ask a host whether it answers as OpenSearch (section 3, SSRF row).
## 14. Importing from Jenkins

An admin can point the server at a Jenkins ([MIGRATING_FROM_JENKINS.md](MIGRATING_FROM_JENKINS.md)).
That makes the server read what a third party sends, with a credential. **The importer is
tested against a fake Jenkins** (`tests/fake_jenkins/`) **and was run once, read-only, against
a real one** (the command line, 225 jobs, with the first version of the classification rules,
which were made stricter afterwards and not re-run there). The
reading is the same in the web wizard and in `flowgrid migrate jenkins`. Everything Jenkins
sends is hostile until read, and nothing it sends is ever executed: no Groovy, no script, no
plugin.

| Threat | Control | Verified by |
|---|---|---|
| `config.xml` with a DOCTYPE: external entities (XXE), entity expansion (billion laughs), an external DTD | The XML reader (`src/jenkins/xml.rs`, `roxmltree`) refuses any DOCTYPE before expanding anything and has no entity resolver. Only the five predefined and numeric references exist | `xml::tests::a_doctype_is_refused_before_anything_is_expanded`, samples `hostile_billion_laughs`, `hostile_xxe`, `hostile_external_dtd` |
| Huge or deeply nested XML, Groovy or JSON | 2 MiB and 100,000 nodes and 64 levels for XML; 256 KiB, 100,000 tokens and 40 levels for a script; 5 MiB for any answer; 128 levels (serde_json) for JSON; no recursion over the XML tree | `xml::tests::limits_hold`, `groovy::tests::hostile_text_ends_in_an_error_or_a_tree`, `client_tests::the_caps_hold` |
| Too many jobs, too many requests, a slow server | 5,000 jobs, 10 folder levels, 12,000 requests a scan, 30 s a request, one request at a time with a pause. One scan task per connection while it is alive, so a double click or a second admin starts nothing twice. A running scan can be cancelled (it stops at its next request), removing the connection stops it, a scan that runs longer than two hours is stopped, and a restart marks running scans failed | `client_tests::the_caps_hold`, `slow_broken_and_hostile_answers_are_errors_not_hangs`, `server::jenkins_tests::a_scan_can_be_cancelled_and_removing_the_connection_stops_it` |
| Job names that walk out of a path or break a URL (`..`, `/`, control characters, 300 bytes) | A name from the listing is used only if it is one safe segment, and is percent-encoded in a URL. The path of a job is built by us, never taken from a `url` field | `client::tests::job_paths_become_safe_segments`, `client_tests::slow_broken_and_hostile_answers_are_errors_not_hangs` |
| Job names that make a project outside the rules, or a file outside `--out` | The project name goes through the same `check_name` as the wizard and is cut and hashed when long. The command writes `<out>/<safe name>/flowgrid.yml` after canonicalising the directory, with names reduced to letters, digits, `-`, `_` and `.`, no leading dot, and writes every file as a new 0600 file moved over the old name, so nothing is written through a symbolic link and an older file with wider permissions is replaced | `server::jenkins_tests::hostile_job_names_never_make_a_project_outside_the_rules`, `cli::tests::job_names_become_directory_names_inside_the_directory`, `tests/jenkins_cli.rs` |
| Script text that becomes YAML or shell syntax (`---`, `: `, newlines, quotes, a script that looks like a second step) | Nothing is pasted. Values are double-quoted strings with every control, line-break and unusual character escaped, or block scalars. The header comment is ASCII on one line. Environment values reach the shell only as `export NAME='value'` with single-quote quoting. Then the draft is read back by the strict parser and compared with what went in, and is not produced if it differs | `draft::tests::*`, `golden_tests` (every draft passes `pipeline::parse`), `tests/jenkins_cli.rs` (`flowgrid lint` on each draft) |
| Untrusted YAML reaching a run | An edit in the wizard goes through the same parser (`projects::parse`) as a pipeline saved on a project. Import creates projects through `projects::insert`, the code of the New project wizard, with the same checks and audit entry. The scan's token never reaches a project | `server::jenkins_tests::connect_scan_preview_import_and_import_again` |
| Stealing the Jenkins token | Stored only sealed (AES-256-GCM, the master key) and bound to the connection id, the address and the user, so a copied row opens nowhere else. Never returned by an API: the list says `has_token`. A `Secret` type prints `[redacted]`. Never in an audit row, a log line or an error message. The client and the handlers hold it in zeroizing memory, which is overwritten when it is dropped (**the request body buffer that carried it is not wiped**, and neither is a copy the allocator or the kernel kept). A session-only token is never stored. The command reads it from an environment variable and refuses it as an argument. Rotate it in Jenkins when in doubt | `server::jenkins_tests::the_token_is_in_no_response_no_audit_row_no_log_line_and_not_in_the_database_file`, `client_tests`, `tests/jenkins_cli.rs` |
| SSRF: the address an admin gives is fetched by the server | Admins only. https required. Plain http only with an explicit acknowledgement that is stored with the connection (who, when) and audited. Redirects are followed only to the same address, never off it. Only `GET`. Link-local, unspecified and broadcast address literals are refused (the cloud metadata address), IPv4-mapped IPv6 literals such as `::ffff:169.254.169.254` included. Answers are size and time capped, and errors are collapsed to a few sentences (could not reach Jenkins, where a refused connection, a timeout and a bad certificate read the same; Jenkins refused the user name or token; Jenkins did not answer as expected) that never show a body, a header or the address. The test endpoint is audited every time (host and port, plain http yes or no, never the token), tests `http://` only for a saved connection that has the stored acknowledgement and the same address and user, and ignores a plain-http flag in its own request. A loopback address bypasses the proxy | `client::tests::the_address_rules`, `client_tests::a_redirect_to_another_host_is_never_followed`, `plain_http_needs_the_acknowledgement_and_is_refused_before_any_request`, `server::jenkins_tests::plain_http_needs_the_acknowledgement_and_is_audited`, `testing_a_connection_is_audited_keeps_plain_http_to_saved_connections_and_fails_in_few_ways` |
| TLS to Jenkins | The system's roots, plus a CA the admin pastes (1 to 8 certificates). There is no option to skip verification | `client_tests::https_needs_a_trusted_ca_and_a_private_one_can_be_pasted` |
| Secrets typed into scripts end up in a project, where more people can read them than may read Jenkins' settings, and in the staging table, the job page, the report and the files of the command | **A secret is taken out when the draft is made**, before it is stored, shown or written. Every text that the scanner finds is replaced by `__REDACTED_SECRET__` (a private key from header to footer, one placeholder for each of its lines, so that no line number moves), and a draft whose steps would change by it, or that would still match after it, is not produced at all (`draft_not_faithful`). What a finding quotes, such as the options of a docker agent, is cleaned the same way. The finding (`possible_secret`, a blocker) keeps the kind, the line of the draft and a preview of at most four characters, never the value. So the `jenkins_jobs.draft` column, the job page, the Markdown, CSV and JSON reports, and the drafts and the screen of `flowgrid migrate jenkins` hold no secret that the scanner can find. **The draft edit endpoint refuses a draft in which the scanner finds one** (`400`, code `possible_secret`, naming the kind and the line of each, never the text), so that the staging table cannot become a plaintext secret store by typing. A draft stored by an earlier version is cleaned on its way out of the job page, and holds its import back as a job with a finding does. **Importing the job is refused unless the admin agrees for that job** (`acknowledge_secrets`, shown as `needs_acknowledgement` in the preview): the step cannot work until its value is given to it. This matters because a project's pipeline is readable through the API by every viewer of the project, who need not be an admin. The import's audit entry says how many had their secret text taken out. The report says to create a Flowgrid secret and rotate the credential | `scan::tests::redaction_keeps_every_line_where_it_was`, `analyze::tests`, `golden_tests` (every draft and finding of every sample is clean; `a_secret_is_taken_out_when_the_draft_is_made_and_the_finding_says_where_it_was`, `a_secret_in_what_a_finding_quotes_is_taken_out_too`), `server::jenkins_tests::a_secret_in_a_job_is_in_no_stored_row_no_answer_no_report_and_no_log`, `an_edited_draft_with_a_secret_in_it_is_refused_by_kind_and_line_and_never_stored`, `a_draft_stored_by_an_earlier_version_is_shown_and_imported_without_its_secret`, `a_job_with_a_secret_is_imported_only_when_agreed_and_without_the_secret`, `tests/jenkins_cli.rs` |
| A report that attacks the reader: spreadsheet formulas, Markdown links | A CSV cell that starts with `=`, `+`, `-` or `@` is prefixed with `'` and quoted. Control characters become `?`. Markdown from Jenkins is escaped. The web page renders it as text | `report::tests` |
| A non-admin using any of it | Every route is `Admin` in the table of `routes()` and in the role-matrix test | `access_tests::the_role_matrix_holds_for_every_route`, `server::jenkins_tests::only_admins_reach_any_of_it` |

**What it does not stop.**

- **An address that resolves to an internal host.** Only address literals are checked. A host
  name that points at `10.x.x.x` or the metadata service is fetched, so an admin can use the
  importer to ask whether an internal host answers, and read the one-line error class. The
  controls above (admin only, GET only, no body shown) keep it to a reachability probe.
  Follow-up: resolve the name ourselves and refuse private, loopback and link-local results
  unless an allow list names them.
- **The token on the wire** when plain http was acknowledged.
- **The AI assistant and MCP**: what their redaction does not recognise reaches the model or the
  agent, and answers can be wrong or steered by text in a log (section 15).
- **What the scanner does not find stays in the draft.** The scanner is a net, not a scan: it
  misses secrets split over lines, built by concatenation, or in files a script reads, and in the
  rare draft that is written as one quoted line it does not see a value in double quotes. What it
  misses is not taken out, so the draft, the report and the files hold it, and so does the
  project made from it. A draft that an earlier version stored keeps its text in the database
  (and in its backups) until the next scan of the job replaces it; the page and the import
  clean it on the way out.
- **The token in process memory** beyond what zeroizing covers: the request body that carried
  it, copies made by the allocator or the operating system, a core dump.
- **Reachable or not.** The collapsed error sentences stop the details, not the difference
  between "could not reach" and "answered".
- **More than one real Jenkins, and the stricter rules there.** The tests use a fake written
  from the documentation, and one real Jenkins was read once, with the first version of the
  rules, and not again after they were made stricter. Real configuration files with plugin sections or encodings the
  samples do not have may be read wrongly. What the
  reader does not understand becomes a finding, but a misreading that looks like success is
  possible.

## 15. The AI assistant and the MCP server

Two separate things. The **AI assistant** is this server calling a model: off until an admin
saves an endpoint, and then when a signed-in operator presses a button, and after a security check
(section 16). **MCP** is an agent
calling this server with an API token; it needs no model here, and is there whenever the server
is.

### What is sent to the model

Nothing about a build without a press of *Why did it fail?* or *Why was it slow?*. The one
automatic call is about the findings of a security check, on projects where that check and the
assistant are both on: section 16. *Test* on the admin page asks for the list of models and, if a
model is named, one fixed short question with no build data in it.

- *Failed*: the run's state and error, the names of the steps that passed, the failed step's
  name, image, script and exit code, the change of the pipeline's steps since the last success,
  and the last 32 KiB of that step's log. Where the server already knows the reason (lost, timed
  out, never started, image not pulled) it says it and calls nothing.
- *Slow*: numbered sentences of measured times. No log and no script.
- *Never added by the server*: author names, email addresses, other projects' names, the commit
  message.

All of it passes through one function: terminal escapes and control characters removed, the
first, possibly half, line of a log tail dropped, private keys hidden whole (also one that is cut
off at either end) and lines over 16 KiB left out, both secret scanners (`jenkins::scan` and the
audit log's), email addresses and the run author's name replaced, then cut to size, 64 KiB for
the whole message. The page shows the message exactly as sent and how many things were hidden.

**Redaction is a heuristic. It can miss a secret**: one split over lines, encoded, short and
without a telling name, or of a kind it does not know. A person's name that stands in a log, other
than the run's author, is not recognised. Log masking (section 5) hides only what the run was
given, so for any other secret this is the only guard. If a project's logs must not reach the
model at all, switch the assistant off for that project (*Edit project*), which only an admin
can do. Where the data goes after that is up to the endpoint the admin chose and whoever runs
it.

| Threat | Control | Verified by |
|---|---|---|
| A secret or a person's address goes out in a question | The one function above | `planted_secrets_never_arrive`: ten planted values, none arrives, none in the audit log |
| A log, a step name or a pipeline tells the model what to do | A fixed system prompt; the data sits between markers it cannot know; the model is given no tools; the answer is shown as plain text, without Markdown, links or images; a quoted line is shown only if it is in what was sent; in a "slow" answer a line with a figure that no fact it cites holds is left out; nothing is applied. **The model can still be talked into a wrong or misleading answer**, which is why the page says so | `an_injected_log_changes_nothing_and_the_questions_are_counted`, `only_lines_that_were_sent_are_shown_as_quotes`, `a_figure_must_come_from_a_fact_that_is_cited` |
| SSRF through the endpoint's address | Only an admin sets it. `https`, or `http` after an acknowledgement that is in the audit log. **Private and loopback addresses are allowed on purpose**: a proxy for models on the same host or network is the usual set-up. Link-local, cloud-metadata, unspecified and broadcast addresses are refused, in the text and again for what a name resolves to. No user name, query or fragment. No redirect followed. An error's body is never shown, since it can echo the request and the key. The answer is capped at 256 KiB. With an HTTP proxy in the server's environment the proxy resolves the name, and the second check does not apply | `the_address_rule`, `a_redirect_is_not_followed_and_an_error_is_not_repeated` |
| The API key leaks | Sealed with the master key, bound to the address. No route returns it, only that one is set. A changed address needs it typed again. Not in the audit log, a log line or the database in the clear | `off_until_an_admin_saves_it_and_the_key_is_written_down_nowhere`, `a_stored_key_never_follows_a_changed_address` |
| Someone runs up the bill, or ties the server up | Operator role, a signed-in session (never an API token), 10 questions a user in 10 minutes, 2 under way on the server, both checked before a log is redacted, 55 s, no retry | `ten_calls_in_ten_minutes_and_two_at_once` |
| Who asked is not known | `ai.asked` in the audit log: who, which run, the model, bytes, things hidden, tokens used, outcome. Never the text | `planted_secrets_never_arrive` |

### MCP (`POST /mcp`)

| Threat | Control | Verified by |
|---|---|---|
| An agent reaches more than its user | An API token and nothing else: a session cookie is not looked at. The token's scope, project list and its user's role now, through the same checks as the REST API, with the same answer for "no access" as for "missing" | `the_tools_do_what_the_token_may_and_no_more` |
| A web page in a browser talks to it | A request with an `Origin` that is not this server's is refused before the token is read | `it_speaks_the_protocol_new_and_old` |
| Secrets in logs reach the agent's model | `read_step_log` removes terminal codes and hides what the two scanners recognise. **The same limits as above, and it does not remove email addresses or names.** The same token can read the raw log over the REST API | `the_tools_do_what_the_token_may_and_no_more` |
| A hostile log ties up the CPU or memory | Both scanners take time in proportion to the text, a line over 16 KiB is not looked through at all, the work is done off the threads that serve requests, and two logs at a time are gone through for agents | `a_hostile_log_of_the_largest_size_is_gone_through_quickly`, `a_hostile_line_is_redacted_in_time_that_grows_with_its_length`, `hostile_text_is_scanned_in_time_that_grows_with_its_length`, `the_tools_do_what_the_token_may_and_no_more` |
| Text in a log steers the agent | Flowgrid cannot control an agent. The server's instructions say to treat such text as data; the only tools that change anything start a run and cancel one, both need write scope and are audited. **Give an agent a read token unless it has to start or cancel runs** | Review |

The per-project AI switch is about the AI assistant only. It does not limit what an API token may
read, over MCP or the REST API: to keep a project from an agent, give it a token with a project
list that leaves it out.

## 16. The security check

A run the server makes by itself for every new commit of a project that an admin has switched it
on for. It is made before `.flowgrid.yml` is read and from a fixed list of steps, so the file's
contents, errors or absence change nothing in it. It posts its own commit status,
`flowgrid/security`. **A status only stops a merge if the forge requires it**: add the branch rule.

The verdict is the server's. It is a pass only with a report from all four scans (gitleaks, Trivy
for dependencies, Semgrep, Trivy for configuration) and no new finding that blocks: any leaked
secret, or a high or critical finding, without an unexpired exception.

**"New"** is compared with the newest check of the default branch that **passed**. Only a check made
while the commit was that branch's head is one: a fast-forward to a commit that passed on a pull
request is checked again. A red one is not
compared with, or what turned it red would pass the next time. So while the default branch is red,
every branch that has what made it red is red too, as is anything a scanner's database has learnt
since the last pass. What passed only because of an exception stays "new": when the exception ends
or is taken away, it blocks again, on the default branch too.

The head of the default branch is checked again once its verdict is a day old, or when its check
ended without one (three such a day at most). Where that commit had passed, **nothing found now is
new**: the code is the same, so it is the scanners' databases that moved. A vulnerability published
for code already on the default branch therefore turns nothing red. It is listed on the Security
tab, and that list is where to watch for it.

| Threat | Control | Verified by |
|---|---|---|
| A pipeline file skips the check or ignores its failure | The steps are the server's; the run is queued before the file is read | `nothing_in_the_repository_turns_the_check_off_or_green` |
| A commit message asks out of the check | `[skip ci]` skips the build alone | `skip_ci_skips_the_build_and_not_the_check` |
| A check reads what nobody has reviewed, and is given the project's secrets, registry logins or a cache of a build | A gate run is given none of them, whatever its job says, by any runner, one limited to the project included. Its own job lists no secret and keeps no files | `a_check_gets_no_secret_no_registry_login_and_no_cache` |
| Another run of the commit decides a check's status | A check's status is that of its newest run, also when an older one ends later. It holds back no passed build. The server's own second check of a commit that has a verdict (the daily one of the default branch) sends nothing until it has its own, so a passed commit does not turn `pending`, or `error` when it is dropped or breaks | `a_check_holds_back_no_status`, `an_older_check_that_ends_later_does_not_overwrite_the_newer_one`, `the_daily_check_says_nothing_of_a_commit_until_it_has_a_verdict` |
| A file is padded past what Semgrep reads | Semgrep does not read a file over 1 MB (its own limit; with none, a few large bundles took more than a step's 2 GB and their commit could never pass). **Each such file is a High finding, `flowgrid.not-scanned`**, so a new one fails the check until a maintainer excepts it; that holds for every large file, images and data included. gitleaks still searches them for secrets | `a_file_too_large_to_scan_is_a_finding`; the pinned image on a repository of large files |
| A file is too slow or cannot be read through | Semgrep gives a rule 30 seconds for a file. Such files, and those with a syntax error, are **counted and shown on the check, named in the step's log, and do not fail it** | `the_checks_scans_are_bounded_and_fetch_little`, `what_was_not_scanned_is_said_and_a_runners_words_are_not_published` |
| A red default branch becomes what "new" is measured against | Only a passed check is | `a_red_check_is_never_what_new_is_measured_against` |
| An exception outlives its end date | What it let through stays new | `an_exception_that_is_over_blocks_again` |
| One flagged instance is swapped for another in the same file | Semgrep hits are told apart by the line's words. Trivy's own report cannot tell two misconfiguration hits of a rule apart, so the runner asks for them in a template with the resource (or the check's message) and the first line | `real_reports_tell_the_hits_of_a_rule_apart_and_count_what_was_not_read`, on reports of the pinned images |
| A runner's error text reaches the forge | A commit status carries only the server's own words | `what_was_not_scanned_is_said_and_a_runners_words_are_not_published` |
| Checks wait for a runner that is not there | Each pool's queue has its own cap, so builds go on. Switching the check off, or disconnecting the repository, cancels what waits | `checks_that_wait_hold_back_no_build_and_end_with_the_switch` |
| One repository's pushes fill the queue, and no other project is checked | A project has at most 50 checks waiting for its refs; the rest are queued at later polls, and the poll says so. The default branch's check is not held back. "Run again" is refused while the project has 50 waiting. A waiting check of a ref that has moved to another commit is cancelled, and made again if the ref comes back; one a person asked to be run again stays. Runners take checks from the project that has waited longest, and of its own the default branch's first. **The cap is per project: an account with many projects can still fill the queue of 1000** | `one_repository_cannot_fill_the_queue_of_checks`, `running_a_check_again_cannot_fill_the_queue_of_checks`, `a_waiting_check_of_a_ref_that_moved_is_dropped_until_the_ref_is_back`, `a_second_check_the_server_made_is_dropped_when_its_ref_moves_again`, `checks_are_taken_from_each_project_in_turn`, `a_projects_turn_is_from_the_check_it_had_taken_last` |
| Another branch renames a finding of the default branch, whose title can quote the code | Once a check of the default branch has seen a finding, only such checks change its title and severity | `another_branch_does_not_rename_a_finding_of_the_default_branch` |
| A pull request's check stands for the default branch's | It does not: a fast-forward is followed by a check of the default branch's own | `a_branchs_check_is_not_the_default_branchs_pass` |
| `.gitattributes` turns the files into something no scanner reads (`working-tree-encoding=UTF-16LE-BOM`) | The prepare step overrides the conversion attributes in `.git/info/attributes`, which outranks the repository's, and checks every file out again | `preparing_a_check_removes_what_would_hide_findings`; the pinned images before and after |
| A file in the repository hides a finding | A flag keeps each scanner from the repository's own settings: gitleaks takes the server's rules with `--config` (over any `.gitleaks.toml`, and over a `.gitleaks.json` or `.gitleaks.yaml` it would otherwise read beside one), Trivy runs with `--config ''` and `--ignorefile ''` (no `trivy.yaml`, no `.trivyignore`), Semgrep with `--x-ignore-semgrepignore-files` (no `.semgrepignore`, and none of its own list of paths to leave out: only `.git`); their ignore comments are off with `--ignore-gitleaks-allow` and `--disable-nosem`. What has no flag, the prepare step renames (to `flowgrid-kept-...`, so what it holds is still scanned): the `.gitleaksignore` at the root, and every `modules.json` (a committed `.terraform/modules/modules.json` sends Trivy to another module than the one that is deployed). A name it cannot make fails the step. Trivy has no switch for its ignore comments, so every `trivy:` and `tfsec:` becomes `trivy-off:` and `tfsec-off:`: it reads a comment by that first word, whatever stands between it and `ignore`. Scanners see the workspace read-only. **A new scanner image is checked for what it reads from the repository** | `preparing_a_check_removes_what_would_hide_findings`, `a_check_looks_for_secrets_everywhere_by_its_own_rules`, `the_checks_scans_are_bounded_and_fetch_little`; the pinned images on a repository that tries each of these |
| A folder is passed over for its name | Trivy leaves out `dev`, `sys` and `proc` at the top of what it scans, and says nothing. Its two scans of a check are given the workspace one folder down and scan the folder above it, and the runner takes that folder out of the report, so paths and findings are what they were. **This is in the runner**: a security runner built before it still passes those folders over | `a_report_of_a_scan_from_above_names_the_repositorys_paths`, `trivy_reads_every_folder_of_a_repository` (the pinned image) |
| Semgrep could not run, and ends as if all was well | Its `RPC response indicated an error` (and the like) fails the step | `semgrep_that_could_not_run_fails_the_step` |
| A file is given a name a scanner passes over | gitleaks takes a file for an archive if `.gz`, `.zip`, `.br`, `.tar` or the like is anywhere in its name (`app.zip.env`, `db.browser.js`), and says nothing: it scans a copy in which that dot is another byte, and the report names the file as committed. Semgrep says nothing of a file or folder whose name is not UTF-8: such a name fails the check | `gitleaks_is_given_no_name_or_text_it_passes_over`, `a_name_semgrep_would_pass_over_fails_the_step`; the pinned images on 95,976 names (every extension of up to three characters) |
| A lock file marks a vulnerable package `"dev": true` | Trivy runs with `--include-dev-deps`: **vulnerabilities of development dependencies count**, and can block | `the_checks_scans_are_bounded_and_fetch_little`; the pinned image with and without the flag |
| A scanner crashes, is killed or sends nothing | The run fails: a success without every report is not a pass | `nothing_in_the_repository_turns_the_check_off_or_green` |
| A hostile report (from a container that has just read the repository) | Taken only from the runner that holds the run, only for a scanner step, once. 16 MiB, 10,000 distinct findings, 50,000 results, fields cut to length, one pass. Anything else is refused and the check does not pass | `a_report_is_taken_only_from_a_scanning_step_and_within_bounds` and the tests in `sarif.rs` |
| The repository makes a scanner call somewhere | gitleaks and the configuration scan run with no network (a Terraform module `source` is an address of the pusher's choosing); the dependency scan runs with `--offline-scan` (a `pom.xml` names servers it would ask), both of Trivy's with `AWS_EC2_METADATA_DISABLED=true`. See below | `the_checks_scans_are_bounded_and_fetch_little`; the pinned image with and without network and flags |
| A found secret ends up in the database | gitleaks reports a secret only as its SHA-256. The server keeps a keyed hash to tell findings apart, never a line of source. Titles go through the same redaction as the AI assistant's | `preparing_a_check_removes_what_would_hide_findings` and the `sarif.rs` tests; a run of the real scanners on a planted token |
| A repository's code runs where the check runs | Security runs go to runners of the `security` pool only, which an admin chooses at registration. The check builds nothing. **Register a machine for this pool that is not your build runner** | `pools_do_not_share_runs_and_a_fork_gets_nothing` |
| A finding is waved through | An exception needs the maintainer role, a signed-in session (no API token, no MCP), a reason and an end date of at most a year, and is in the audit log. It changes no run that has ended | `only_what_is_new_blocks_and_a_maintainers_exception_lets_it_through`, the role matrix |

### What the model is asked about findings

Where the assistant is on and allowed for the project, the server asks about findings after a check
has its verdict: at most 10 a check and 100 a day on the whole server, each one stands for 30 days,
and a default branch reads its own files again. **This sends source code to the model**: about 60
lines around each finding, with the rule and the scanner's title. The model has no tools. Its
answer is shown (would a pull request be opened, and why) and a maintainer can mark it right or
wrong. **Nothing is opened, and no answer changes a verdict**: a High finding the model calls a
false alarm blocks exactly as before, until a maintainer makes an exception. Once the default
branch has seen a finding, only its checks ask about it, so another branch cannot rewrite what is
shown there (`another_branch_is_not_asked_about_what_the_default_branch_has`).

| Threat | Control | Verified by |
|---|---|---|
| A comment in the code tells the model to dismiss a finding | The verdict does not read the model's answer. What follows from an answer is a table in the code; a false alarm on High or Critical is only a proposal | `the_model_is_told_no_secret_and_its_word_changes_no_verdict` |
| A secret goes to the provider or into the database | No question about a leaked secret. A file in which gitleaks, or a rule about secrets, found something is not sent, nor `.env*`, key files, `.tfvars`, Terraform state, `.npmrc`, `.netrc` and `.pypirc`. The rest goes through the redaction of section 15, which **can miss** a secret no scanner knew. The quoted line is checked and kept as a line number | The same test, `a_path_from_a_report_cannot_leave_its_place_in_the_address` |
| A file name in a report makes the server read something else | Every byte that means something in an address is encoded; `.` and `..` are refused | `a_path_from_a_report_cannot_leave_its_place_in_the_address` |
| A made-up answer | A fixed form, and a quoted line that must be one of the lines sent; anything else is "unsure" | `an_answer_counts_only_in_its_form_and_with_a_line_that_was_sent` |
| Cost | The limits above, one check at a time, the first failed call ends the round. **The hard limit is the gateway's budget on the key**: give Flowgrid a key of its own with one | `the_model_is_asked_only_where_it_may_be_and_not_twice` |

Each question is in the audit log as `ai.judged`, with the finding, model, bytes, things hidden and
tokens used, never the text.

**The network.** Trivy's vulnerability database and Semgrep's rules are fetched during the run, so
those two steps have a network. gitleaks and Trivy's configuration scan run with **none**: Trivy
fetches every Terraform module `source` a repository names (git, HTTP, a registry, object storage),
which is an address of the choosing of whoever can push a branch, and no flag of the pinned version
turns that off. The price: **a remote module is not scanned** (the step's log says which failed to
load, and the check can still pass), and the configuration checks are the ones built into the pinned
image, so a newer check arrives with a newer Flowgrid. There is no egress proxy. Put the security
runner where it can reach nothing internal all the same, and block the metadata address
(`169.254.169.254`) from its containers.

**What it does not do.** Pull requests from forks get no run and no status. Submodules and Git LFS
files are not fetched, so not scanned. gitleaks has its default rules without what they pass over
by path, but **does not read a file whose first bytes say it is a program, a database, a PDF or an
archive** (images it reads): a secret there is not found, also in a script that begins with those
bytes. **Nothing is unpacked**: what its first bytes do not give away as compressed (LZ4, Snappy,
Brotli, zlib) it reads as the bytes it holds. It reads UTF-16 and UTF-32 that begin with a
byte order mark, not without one. With
`--offline-scan`, Java dependencies whose versions come from a parent `pom.xml` that is not in the
repository may be missed. A scanner finds what its rules know: green means "nothing new that these
scans recognised", not "safe". Until a check of the default branch has passed, everything found on
another branch counts as new. **Only the files of the checked commit are scanned, not its history**:
a secret added in one commit and removed in a later one of the same push passes, and is still in the
repository. A file committed as UTF-16 is not read by Semgrep. A file Trivy cannot parse is left
out without a word, and so is all that is wrong in it: a key given twice, or a good document
followed by `---` and `{{{`, is enough for a configuration file to report nothing. The count of files
not read through is Semgrep's alone. Turning the check on scans the default branch at the next poll; other
branches and open pull requests only at their next push.
