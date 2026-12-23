// The API help page: how to authenticate, the limits, and a reference drawn from the OpenAPI
// document the server serves, so that the page cannot drift from the routes.
import type { ReactNode } from "react";
import type { Me } from "./api";
import { ScopePill, Snippet } from "./tokenpages";
import { baseUrl, type Listing, TOKEN_REGEX } from "./tokens";
import { byTag, curlFor, type Operation, operations, type Spec } from "./openapi";
import { Empty, Loading, Title, useData } from "./ui";
import "./tokens.css";

const recipes = {
  wait: `#!/bin/sh
# Start a run and wait for it. FLOWGRID is the address of the server, PROJECT the project's id.
set -eu
AUTH="Authorization: Bearer $FLOWGRID_TOKEN"
run=$(curl -fsS -X POST -H "$AUTH" "$FLOWGRID/api/v1/projects/$PROJECT/runs" | jq -r .id)
echo "started run $run"
while :; do
  state=$(curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run" | jq -r .state)
  case "$state" in
    queued|running) sleep 5 ;;   # 12 requests a minute, well inside the limit
    success) echo "passed"; exit 0 ;;
    *) echo "ended: $state"; exit 1 ;;
  esac
done`,
  log: `# The log of the newest run of a project: the newest part of each step.
# "skipped" says how many bytes of a step were left out.
AUTH="Authorization: Bearer $FLOWGRID_TOKEN"
run=$(curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/projects/$PROJECT/runs?limit=1" | jq -r '.[0].id')
curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run" \\
  | jq -r '.steps[] | "=== \\(.name): \\(.state) (\\(.skipped) bytes not shown)\\n\\(.log)"'
# All of step 1, as plain text:
curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run/steps/1/log"`,
  actions: `# .github/workflows/deploy.yml: a step that starts a Flowgrid run and fails if it fails.
# Keep the token in a repository secret, never in the file.
- name: Run the Flowgrid pipeline
  env:
    FLOWGRID: https://flowgrid.example.internal
    FLOWGRID_TOKEN: \${{ secrets.FLOWGRID_TOKEN }}
    PROJECT: "3"
  run: |
    AUTH="Authorization: Bearer $FLOWGRID_TOKEN"
    run=$(curl -fsS -X POST -H "$AUTH" "$FLOWGRID/api/v1/projects/$PROJECT/runs" | jq -r .id)
    until state=$(curl -fsS -H "$AUTH" "$FLOWGRID/api/v1/runs/$run" | jq -r .state); \\
          [ "$state" != queued ] && [ "$state" != running ]; do sleep 5; done
    echo "Flowgrid run $run: $state"
    [ "$state" = success ]`,
  scan: `# gitleaks rule, in .gitleaks.toml
[[rules]]
id = "flowgrid-api-token"
description = "Flowgrid API token"
regex = '''${TOKEN_REGEX}'''`,
};

const errors: [string, string, string][] = [
  ["400", "invalid_limit, invalid_cursor, bad_request", "A parameter is wrong. The message says which."],
  ["401", "invalid_token", "The token is missing, malformed, unknown, expired or revoked, or its user is disabled. The answer is the same for all of these."],
  ["403", "insufficient_scope", "A read token on a request that needs write. Make a token with write scope."],
  ["403", "token_not_allowed", "Tokens cannot use this route at all: users, settings, runners, integrations, tokens and the audit log."],
  ["403", "forbidden", "The user's role in the project is below what the request needs. Roles apply as they are now."],
  ["404", "not_found", "There is no such thing, or this token may not see it. The answer is the same for both."],
  ["409", "conflict", "The request cannot be done now, such as a project that builds from GitHub."],
  ["429", "rate_limited", "Too many requests from this token, or too many failed attempts from this address. Wait for Retry-After seconds."],
  ["500", "internal_error", "A fault on the server. Quote the X-Request-Id header when you report it."],
];

function Table({ head, rows }: { head: string[]; rows: ReactRows }) {
  return (
    <div className="tk-scroll" role="region" aria-label={head.join(", ")} tabIndex={0}>
      <table className="tk-table">
        <thead><tr>{head.map((h) => <th key={h} scope="col">{h}</th>)}</tr></thead>
        <tbody>{rows.map((r, i) => <tr key={i}>{r.map((c, j) => <td key={j}>{c}</td>)}</tr>)}</tbody>
      </table>
    </div>
  );
}
type ReactRows = ReactNode[][];

function Method({ method }: { method: string }) {
  return <span className={"tk-method tk-" + method.toLowerCase()}>{method}</span>;
}

function Endpoint({ op }: { op: Operation }) {
  const ok = op.responses.find((r) => r.status.startsWith("2"));
  return (
    <details className="tk-op">
      <summary>
        <Method method={op.method} />
        <code className="tk-path">{op.path}</code>
        <span className="tk-what">{op.summary}</span>
        {op.scope ? <ScopePill scope={op.scope} /> : <span className="tk-pill tk-off">No token needed</span>}
      </summary>
      <div className="tk-op-body">
        <p>{op.description}</p>
        {op.params.length > 0 && (
          <>
            <h4>Parameters</h4>
            <Table head={["Name", "In", "Type", "Description"]}
              rows={op.params.map((p) => [<code key="n">{p.name}</code>, p.in + (p.required ? ", required" : ""), p.type, p.description])} />
          </>
        )}
        <h4>Example request</h4>
        <Snippet label={`${op.method} ${op.path}`} code={curlFor(op)} />
        {ok?.example !== undefined && (
          <>
            <h4>Example response, {ok.status}</h4>
            <Snippet label={`Response of ${op.method} ${op.path}`} code={JSON.stringify(ok.example, null, 2)} />
          </>
        )}
        {op.responses.filter((r) => !r.status.startsWith("2")).length > 0 && (
          <>
            <h4>Other answers</h4>
            <ul>
              {op.responses.filter((r) => !r.status.startsWith("2")).map((r) => (
                <li key={r.status}><span className="tk-status">{r.status}</span> {r.description}</li>
              ))}
            </ul>
          </>
        )}
      </div>
    </details>
  );
}

export function ApiHelp({ me }: { me: Me }) {
  const spec = useData<Spec>("/openapi.json");
  const listing = useData<Listing>("/tokens");
  if (!spec.data) return <Loading error={spec.error} />;
  const base = baseUrl(listing.data?.base_url ?? null, location.origin);
  const groups = byTag(spec.data, operations(spec.data));
  return (
    <>
      <Title>API</Title>
      <div className="tk-doc">
        <p className="tk-lead">
          Call Flowgrid from a script or another system with a personal API token. Make one under <em>API tokens</em>.
          Everything on this page comes from the document at <a href="/api/v1/openapi.json"><code>/api/v1/openapi.json</code></a>,
          which anyone can read.
        </p>

        <h2>Base URL</h2>
        <Snippet label="Base URL" code={`export FLOWGRID=${base}\nexport FLOWGRID_TOKEN=fgt_…   # your token`} />

        <h2>Authentication</h2>
        <p>
          Send the token in the <code>Authorization</code> header, and nowhere else. A token in a URL, a body or a cookie is ignored,
          and URLs end up in logs.
        </p>
        <Snippet label="Who am I" code={`curl -sS -H "Authorization: Bearer $FLOWGRID_TOKEN" "$FLOWGRID/api/v1/me"`} />
        <p>
          A request with a token is judged by the token alone: the session cookie is not looked at, so the browser's origin check does not
          apply to it. Tokens have the form <code>fgt_&lt;12 hex&gt;_&lt;64 hex&gt;</code>. Only the first part, the public id, is kept
          by the server and shown in lists. The rest is shown once, when the token is made.
        </p>

        <h2>What a token may do</h2>
        <p>
          The least of three things applies on every request: your role in the project <em>now</em>, the token's scope, and the
          projects you chose for it. A <strong>read</strong> token reads: it never acts above viewer. A <strong>write</strong> token
          can also start and cancel runs, where you are an operator or more, and never acts above operator.
        </p>
        <p>
          Tokens cannot make, list or revoke tokens, change passwords or profiles, manage users, roles or memberships, change settings,
          integrations or runners, or read the audit log. Admin operations are not part of this API. A mistake in an admin script
          reaches everyone, and a leaked token would be as powerful as a leaked admin session, so they stay in the web UI for now.
        </p>

        <h2>Limits</h2>
        <Table head={["What", "Limit"]} rows={[
          ["Requests", "60 a minute for each token, after a burst of 20. The server's operator can change the rate."],
          ["Failed attempts", "30 in ten minutes from one address, then 429 for that address. Other addresses are not affected."],
          ["Tokens", "20 that work for each user. Each expires within 365 days (default 90) unless an admin allows tokens that never do."],
        ]} />
        <p>Every answer to a token carries these headers:</p>
        <Table head={["Header", "Meaning"]} rows={[
          [<code key="a">X-RateLimit-Limit</code>, "Requests a minute for this token"],
          [<code key="b">X-RateLimit-Remaining</code>, "Requests left in the burst"],
          [<code key="c">X-RateLimit-Reset</code>, "Seconds until the burst is full again"],
          [<code key="d">Retry-After</code>, "On a 429: seconds to wait"],
          [<code key="e">X-Request-Id</code>, "On every answer. Quote it when you report a problem"],
        ]} />

        <h2>Errors</h2>
        <p>Always JSON, always this shape. Act on <code>code</code>. The <code>message</code> is for people.</p>
        <Snippet label="An error" code={'{\n  "error": {\n    "code": "insufficient_scope",\n    "message": "This API token has read scope. The request needs write scope."\n  }\n}'} />
        <Table head={["Status", "Code", "Meaning"]} rows={errors.map(([s, c, m]) => [s, <code key={c}>{c}</code>, m])} />

        <h2>Lists and pages</h2>
        <p>
          Lists are JSON arrays, newest or first by name. Ask for a page with <code>?limit=</code>, 1 to 200. If there is more, the answer
          has <code>X-Next-Cursor</code> and a <code>Link</code> header with <code>rel="next"</code>. Pass the cursor back unchanged as
          <code> ?cursor=</code>. A cursor marks where you stopped, so new runs do not shift the next page. Times are Unix seconds, UTC.
        </p>

        <h2>Endpoints</h2>
        {groups.length === 0 ? <Empty title="Nothing documented">The server sent an empty document.</Empty> : groups.map(([tag, list]) => (
          <section key={tag} aria-label={tag}>
            <h3>{tag}</h3>
            {list.map((op) => <Endpoint key={op.id} op={op} />)}
          </section>
        ))}

        <h2>Recipes</h2>
        <h3>Start a run and wait for the result</h3>
        <Snippet label="Shell script" code={recipes.wait} />
        <h3>The log of the last run</h3>
        <p>A run answers with the newest part of each step&apos;s log. The whole log of a step is its own route.</p>
        <Snippet label="Last run log" code={recipes.log} />
        <h3>From GitHub Actions</h3>
        <Snippet label="GitHub Actions step" code={recipes.actions} />
        <h3>Find leaked tokens</h3>
        <p>Add this expression to your secret scanner, and revoke any token it finds. The pattern is the same for every Flowgrid server.</p>
        <Snippet label="Token pattern" code={TOKEN_REGEX} />
        <Snippet label="gitleaks rule" code={recipes.scan} />
      </div>
    </>
  );
}
