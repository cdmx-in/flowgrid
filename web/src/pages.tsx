import { useState } from "react";
import { api, type Github, type Me, type Project, type ProjectRow, type Runner } from "./api";
import { Logo, Pill, Scene, sentence } from "./art";
import { SettingsNav } from "./settings";
import { Alert, Empty, fields, go, Link, Loading, nth, Title, useAction, useData } from "./ui";

function Welcome({ title, lead, children }: { title: string; lead: string; children: React.ReactNode }) {
  return (
    <main className="welcome" id="main">
      <div className="welcome-art"><Scene /></div>
      <div className="welcome-form">
        <p className="wordmark"><Logo />MillGate</p>
        <h1>{title}</h1>
        <p className="muted">{lead}</p>
        {children}
      </div>
    </main>
  );
}

export function Login({ signedIn }: { signedIn: () => void }) {
  const { busy, error, run } = useAction();
  return (
    <Welcome title="Sign in" lead="Log in to run and watch your builds.">
      <form onSubmit={(e) => {
        const form = fields(e);
        run(async () => { await api("/login", form); signedIn(); });
      }}>
        <Alert>{error}</Alert>
        <label>Username<input name="username" required autoComplete="username" autoFocus /></label>
        <label>Password<input name="password" type="password" required autoComplete="current-password" /></label>
        <button className="primary" disabled={busy}>{busy ? "Logging in…" : "Log in"}</button>
      </form>
    </Welcome>
  );
}

export function Setup({ done }: { done: () => void }) {
  const { busy, error, run } = useAction();
  return (
    <Welcome title="Create the admin" lead="The server printed a one-time setup token in its log.">
      <form onSubmit={(e) => {
        const form = fields(e);
        run(async () => { await api("/setup", form); done(); });
      }}>
        <Alert>{error}</Alert>
        <label>Setup token<input name="token" required autoComplete="off" autoFocus /></label>
        <label>Username<input name="username" required maxLength={64} autoComplete="username" /></label>
        <label>Password<input name="password" type="password" required minLength={12} maxLength={256} autoComplete="new-password" />
          <small>12 characters or more.</small></label>
        <button className="primary" disabled={busy}>{busy ? "Creating…" : "Create the admin"}</button>
      </form>
    </Welcome>
  );
}

export function Projects({ me }: { me: Me }) {
  const { data, error } = useData<ProjectRow[]>("/projects", 5000);
  const [adding, setAdding] = useState(false);
  const action = useAction();
  if (!data) return <Loading error={error} />;
  return (
    <>
      <Title aside={me.admin &&
        <button className="primary" aria-expanded={adding} onClick={() => setAdding(!adding)}>
          {adding ? "Close" : "Add a public repository"}
        </button>
      }>Projects</Title>
      <Alert>{error}</Alert>
      {adding && (
        <form className="panel unfold" onSubmit={(e) => {
          const form = fields(e);
          action.run(async () => go(`/projects/${(await api<{ id: number }>("/projects", form)).id}`));
        }}>
          <Alert>{action.error}</Alert>
          <div className="pair">
            <label>Name<input name="name" required maxLength={64} autoFocus /></label>
            <label>Repository URL<input name="repo_url" type="url" required maxLength={512} placeholder="https://" /></label>
          </div>
          <div className="pair">
            <label>Image for both steps<input name="image" required maxLength={256} placeholder="alpine:3" /></label>
            <label>Runner labels, optional<input name="labels" /></label>
          </div>
          <div className="pair">
            <label>Step 1 (shell)<textarea name="step1" required rows={4} /></label>
            <label>Step 2 (shell)<textarea name="step2" required rows={4} /></label>
          </div>
          <button className="primary" disabled={action.busy}>{action.busy ? "Adding…" : "Add project"}</button>
        </form>
      )}
      {data.length === 0 ? (
        <Empty title="No projects yet">
          {me.admin ? <>Add a public repository, or <a href="/github">connect GitHub</a>.</> : "Ask an admin for access."}
        </Empty>
      ) : (
        <ul className="rows">
          {data.map((p, i) => (
            <li key={p.id} style={nth(i)}>
              <Link to={`/projects/${p.id}`} className="row">
                <strong>{p.name}</strong>
                <span className="muted clip">{!me.admin && <span className="badge">{sentence(p.role)}</span>} {p.repo_url}</span>
                {p.last_state ? <Pill state={p.last_state} /> : <span className="muted">No runs yet</span>}
              </Link>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

export function ProjectPage({ id }: { id: string }) {
  const { data: p, error } = useData<Project>(`/projects/${id}`, 3000);
  const action = useAction();
  if (!p) return <Loading error={error} />;
  return (
    <>
      <Title aside={!p.github && p.role !== "viewer" && (
        <button className="primary" disabled={action.busy} onClick={() => action.run(async () =>
          go(`/runs/${(await api<{ id: number }>(`/projects/${id}/runs`, {})).id}`))}>
          Run now
        </button>
      )}>{p.name}</Title>
      <Alert>{action.error || error}</Alert>
      <p className="meta">
        <span className="badge">{sentence(p.role)}</span>
        <span className="wrap">{p.repo_url}</span>
        {p.github ? <span>steps from <code>.millgate.yml</code></span> : <span>image <code>{p.image}</code></span>}
        {p.labels && <span>labels <code>{p.labels}</code></span>}
      </p>
      {p.github && !p.baselined && <p className="notice">Waiting for the first poll. What exists now will not be built.</p>}
      {p.paused && <p className="notice">{p.paused}</p>}
      {p.poll_error && <p className="alert">Last poll failed: {p.poll_error}</p>}
      {!p.github && (
        <div className="pair">
          {[p.step1, p.step2].map((script, i) => (
            <section className="script" key={i}>
              <h3>Step {i + 1}</h3>
              <pre tabIndex={0}>{script}</pre>
            </section>
          ))}
        </div>
      )}
      <h2>Runs</h2>
      {p.runs.length === 0 ? (
        <Empty title="Nothing has run yet">{p.github ? "Push a commit, and a run starts within one poll." : p.role === "viewer" ? "An operator can start one." : "Press Run now to start one."}</Empty>
      ) : (
        <ul className="rows">
          {p.runs.map((r, i) => (
            <li key={r.id} style={nth(i)}>
              <Link to={`/runs/${r.id}`} className="row">
                <strong>Run {r.number}</strong>
                <span className="clip">{r.message || r.trigger}<span className="muted">{r.message && ` · ${r.trigger}`}</span></span>
                <Pill state={r.state} />
              </Link>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

function Copy({ text }: { text: string }) {
  const [done, setDone] = useState(false);
  // Only a secure context has a clipboard. Elsewhere the text is selected by hand.
  if (!navigator.clipboard) return null;
  return (
    <button type="button" onClick={() => navigator.clipboard.writeText(text).then(() => setDone(true))}>
      {done ? "Copied" : "Copy"}
    </button>
  );
}

function Scope({ runner, projects, reload }: { runner: Runner; projects: ProjectRow[]; reload: () => Promise<void> }) {
  const action = useAction();
  return (
    <details className="card scope">
      <summary>{runner.restricted ? `Dedicated to ${runner.projects.length} project${runner.projects.length === 1 ? "" : "s"}` : "Serves every project"}</summary>
      {/* The key redraws the boxes when the server's answer differs from them. */}
      <form className="body" key={`${runner.restricted}:${runner.projects}`} onSubmit={(e) => {
        e.preventDefault();
        const form = new FormData(e.currentTarget);
        action.run(async () => {
          await api(`/runners/${runner.id}/projects`, {
            restricted: form.has("restricted"), projects: form.getAll("project").map(Number),
          });
          await reload();
        });
      }}>
        <Alert>{action.error}</Alert>
        <label className="check"><input type="checkbox" name="restricted" defaultChecked={runner.restricted} />Only the projects ticked below</label>
        {projects.map((p) => (
          <label className="check" key={p.id}>
            <input type="checkbox" name="project" value={p.id} defaultChecked={runner.projects.includes(p.id)} />{p.name}
          </label>
        ))}
        <button disabled={action.busy}>Save</button>
      </form>
    </details>
  );
}

export function Runners() {
  const { data, error, reload } = useData<Runner[]>("/runners", 5000);
  const [token, setToken] = useState("");
  const [dedicated, setDedicated] = useState(false);
  const projects = useData<ProjectRow[]>("/projects");
  const action = useAction();
  if (!data) return <Loading error={error} />;
  const act = (r: Runner, verb: string) => action.run(async () => {
    await api(`/runners/${r.id}/${verb}`, {});
    await reload();
  });
  const command = `millgate runner register --server ${location.origin} --token ${token}`;
  return (
    <>
      <Title aside={
        <span className="inline">
          <label className="check"><input type="checkbox" checked={dedicated} onChange={(e) => setDedicated(e.target.checked)} />Dedicated</label>
          <button className="primary" disabled={action.busy} onClick={() => action.run(async () =>
            setToken((await api<{ token: string }>("/runners/token", { restricted: dedicated })).token))}>
            New registration token
          </button>
        </span>
      }>Runners</Title>
      <Alert>{action.error || error}</Alert>
      {token && (
        <section className="panel unfold" aria-live="polite">
          <h3>Register a runner</h3>
          <p>Single use, valid for one hour, shown once. Run this on the runner host:</p>
          <div className="command"><code id="token">{command}</code><Copy text={command} /></div>
        </section>
      )}
      {data.length === 0 ? (
        <Empty title="No runners yet">Create a registration token and register a runner. Runners call this server; nothing connects to them.</Empty>
      ) : (
        <ul className="rows">
          {data.map((r, i) => (
            <li key={r.id} style={nth(i)} className={"row runner is-" + r.status.split(",")[0]}>
              <strong>{r.name}</strong>
              <span className="muted">
                {r.labels ? <>labels <code>{r.labels}</code> · </> : null}capacity {r.capacity}
              </span>
              <span className="status">{sentence(r.status)}</span>
              <span className="actions">
                {!r.revoked && (
                  <>
                    <button disabled={action.busy} onClick={() => act(r, r.paused ? "resume" : "pause")}>
                      {r.paused ? "Resume" : "Pause"}
                    </button>
                    <button className="danger" disabled={action.busy} onClick={() => {
                      if (confirm(`Revoke ${r.name}? Its credential stops working at once and its runs are lost.`)) act(r, "revoke");
                    }}>Revoke</button>
                  </>
                )}
              </span>
              {!r.revoked && <Scope runner={r} projects={projects.data ?? []} reload={reload} />}
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

/** Posts the app manifest from this browser to GitHub, the one request that leaves MillGate. */
function postToGithub({ action, manifest }: { action: string; manifest: string }) {
  if (!action.startsWith("https://github.com/")) throw new Error("unexpected address");
  const form = document.createElement("form");
  form.method = "post";
  form.action = action;
  const input = document.createElement("input");
  input.type = "hidden";
  input.name = "manifest";
  input.value = manifest;
  form.append(input);
  document.body.append(form);
  form.submit();
}

export function GithubPage({ me }: { me: Me }) {
  const { data, error } = useData<Github>("/github");
  const action = useAction();
  if (!data) return <Loading error={error} />;
  return (
    <>
      <Title>Settings</Title>
      <SettingsNav me={me} at="github" />
      <h2>GitHub</h2>
      <Alert>{action.error || error || data.note}</Alert>
      {data.paused && <p className="notice">{data.paused}</p>}
      {!data.slug ? (
        <form className="panel" onSubmit={(e) => {
          const form = fields(e);
          action.run(async () => postToGithub(await api("/github/connect", form)));
        }}>
          <p>MillGate registers a GitHub App of its own through your browser. The app may read code and pull requests and set commit statuses. It has no webhook: the server asks GitHub, and nothing connects to it.</p>
          <label>Organization, or empty for your own account<input name="organization" maxLength={39} /></label>
          <button className="primary" disabled={action.busy}>Continue to GitHub</button>
        </form>
      ) : (
        <>
          <p className="meta">
            <span>Connected as the app <code>{data.slug}</code></span>
            <a href={`https://github.com/apps/${encodeURIComponent(data.slug)}/installations/new`} rel="noreferrer">
              Install it on repositories
            </a>
            <span>then reload this page</span>
          </p>
          <h2>Repositories</h2>
          {data.repos.length === 0 ? (
            <Empty title="No repository left to connect">Install the app on another repository to add it here.</Empty>
          ) : (
            <ul className="rows">
              {data.repos.map((r, i) => (
                <li key={r.id} style={nth(i)}>
                  <form className="row repo" onSubmit={(e) => {
                    const { labels } = fields(e);
                    const body = { installation: r.installation, repo: r.id, labels };
                    action.run(async () => go(`/projects/${(await api<{ id: number }>("/github/projects", body)).id}`));
                  }}>
                    <strong>{r.full_name}</strong>
                    <input name="labels" aria-label={`Runner labels for ${r.full_name}, optional`} placeholder="Runner labels, optional" />
                    <button disabled={action.busy}>Connect</button>
                  </form>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </>
  );
}
