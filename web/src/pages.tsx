import { useEffect, useRef, useState } from "react";
import { api, type Bitbucket, type Github, type Me, type Project, type ProjectRow } from "./api";
import { Logo, Pill, Scene, sentence } from "./art";
import { ConfirmDialog } from "./dialog";
import { useRemember } from "./entities";
import { Section, Split } from "./entity-ui";
import { Icon } from "./icons";
import { ProjectNotifications } from "./notify";
import { failureReference, nextOf, type Button } from "./sso";
import { SignInButtons } from "./sso-parts";
import { ProjectHeader } from "./activity";
import { Editor } from "./wizard";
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

export function Login({ signedIn, providers }: { signedIn: () => void; providers: Button[] }) {
  const { busy, error, run } = useAction();
  // A provider sign-in that failed comes back here with a reference, and no reason.
  const failed = failureReference(location.search);
  return (
    <Welcome title="Log in" lead="Log in to run and watch your builds.">
      <Alert>{failed && `Sign-in failed. Ask your administrator. Reference: ${failed}`}</Alert>
      <SignInButtons providers={providers} next={nextOf(location.search)} />
      <form onSubmit={(e) => {
        const form = fields(e);
        run(async () => { await api("/login", form); signedIn(); });
      }}>
        <Alert>{error}</Alert>
        <label>Username<input name="username" required autoComplete="username" autoFocus /></label>
        <label>Password<input name="password" type="password" required autoComplete="current-password" /></label>
        <button type="submit" className="primary" disabled={busy}>{busy ? "Logging in…" : "Log in"}</button>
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
        <button type="submit" className="primary" disabled={busy}>{busy ? "Creating…" : "Create the admin"}</button>
      </form>
    </Welcome>
  );
}

export function Projects({ me }: { me: Me }) {
  const { data, error } = useData<ProjectRow[]>("/projects", 5000);
  if (!data) return <Loading error={error} />;
  return (
    <>
      <Title>Projects</Title>
      <Alert>{error}</Alert>
      {data.length === 0 ? (
        <Empty title="No projects yet">
          {me.admin ? <>Add one in the <Link to="/mgmt/projects">admin portal</Link>.</> : "Ask an admin for access."}
        </Empty>
      ) : (
        <ul className="rows">
          {data.map((p, i) => (
            <li key={p.id} style={nth(i)}>
              <Link to={`/projects/${p.id}`} className="row">
                <strong>{p.name}</strong>
                <span className="muted sub">{!me.admin && <span className="badge">{sentence(p.role)}</span>} {p.repo_url}</span>
                {p.last_state ? <Pill state={p.last_state} /> : <span className="muted end">No runs yet</span>}
              </Link>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

export function ProjectPage({ id }: { id: string }) {
  const { data: p, error, status } = useData<Project>(`/projects/${id}`, 3000);
  const action = useAction();
  const [disconnecting, setDisconnecting] = useState(false);
  const [said, setSaid] = useState("");
  useRemember("project", id, p?.name);
  if (!p) return <Loading error={error} status={status} />;
  const runs = (
    <Section icon="rocket" tone="accent" title="Runs">
      {p.runs.length === 0 ? (
        <Empty title="Nothing has run yet">{p.github ? "Push a commit, and a run starts within one poll." : p.role === "viewer" ? "An operator can start one." : "Press Run now to start one."}</Empty>
      ) : (
        <ul className="rows">
          {p.runs.map((r, i) => (
            <li key={r.id} style={nth(i)}>
              <Link to={`/runs/${r.id}`} className="row">
                <strong>Run {r.number}</strong>
                <span className="sub">{r.message || r.trigger}<span className="muted">{r.message && ` · ${r.trigger}`}</span></span>
                <Pill state={r.state} />
              </Link>
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
  return (
    <>
      <ProjectHeader p={p} at="runs" actions={<>
        {!p.github && p.role !== "viewer" && (
          <button type="button" className="primary" disabled={action.busy} onClick={() => action.run(async () =>
            go(`/runs/${(await api<{ id: number }>(`/projects/${id}/runs`, {})).id}`))}>
            <Icon name="play" />Run now
          </button>
        )}
        {(p.role === "admin" || (p.role === "maintainer" && !p.github)) && <Link to={`/projects/${id}/edit`} className="btn"><Icon name="pencil" />Edit</Link>}
        {p.forge && p.role === "admin" && (
          <button type="button" disabled={action.busy} onClick={() => setDisconnecting(true)}><Icon name="plug" />Disconnect</button>
        )}
      </>} />
      <Alert>{(!disconnecting && action.error) || error}</Alert>
      {said && <p className="notice" role="status">{said}</p>}
      <ConfirmDialog open={disconnecting} onClose={() => setDisconnecting(false)} title="Stop following this repository?" tone="danger" confirm="Disconnect" busy={action.busy} error={action.error}
        onConfirm={() => action.run(async () => {
          const { note } = await api<{ note: string }>(`/projects/${id}/disconnect`, {});
          setSaid(note);
          setDisconnecting(false);
        })}>
        <p>Its runs stay, and its webhook is removed.</p>
      </ConfirmDialog>
      {p.github && !p.baselined && <p className="notice">Waiting for the first poll. What exists now will not be built.</p>}
      {p.paused && <p className="notice">{p.paused}</p>}
      {p.poll_error && <p className="alert">Last poll failed: {p.poll_error}</p>}
      {p.clone_warning && <p className="notice">{p.clone_warning}</p>}
      {p.forge && p.hook === "none" && p.hook_error && <p className="notice">No webhook: {p.hook_error}</p>}
      {p.github ? runs : <Split>{runs}<Section icon="file_code" tone="teal" title="Pipeline"><Editor value={p.pipeline} /></Section></Split>}
      {(p.role === "admin" || p.role === "maintainer") && <ProjectNotifications id={id} admin={p.role === "admin"} />}
    </>
  );
}

/**
 * Posts the app manifest from this browser to GitHub, the one request that leaves MillGate. The server gives only the page
 * `/github/handoff` a policy that lets a form go to github.com, so the GitHub page keeps the manifest for it and moves there
 * with a full page load (see FULL_LOAD in routes.ts). The manifest lives in this tab's session storage until then.
 */
const HANDOFF = "millgate.github.handoff";
function postToGithub({ action, manifest }: { action: string; manifest: string }) {
  if (!action.startsWith("https://github.com/")) throw new Error("unexpected address");
  sessionStorage.setItem(HANDOFF, JSON.stringify({ action, manifest }));
  go("/github/handoff");
}

/** The page with the policy that allows the form to GitHub: it sends what the GitHub page kept, at once. */
export function GithubHandoff() {
  const [failed, setFailed] = useState(false);
  const once = useRef(false);
  useEffect(() => {
    if (once.current) return;
    once.current = true;
    const kept = sessionStorage.getItem(HANDOFF);
    sessionStorage.removeItem(HANDOFF);
    try {
      const { action, manifest } = JSON.parse(kept ?? "") as { action: string; manifest: string };
      if (!action.startsWith("https://github.com/") || typeof manifest !== "string") throw new Error("unexpected address");
      submitToGithub(action, manifest);
    } catch { setFailed(true); }
  }, []);
  return (
    <>
      <Title>GitHub</Title>
      {failed
        ? <Empty title="Nothing to send to GitHub" action={<Link to="/mgmt/integrations/github" className="btn">Back to GitHub</Link>}>Start again from the GitHub page.</Empty>
        : <p className="muted" role="status">Taking you to GitHub…</p>}
    </>
  );
}

function submitToGithub(action: string, manifest: string) {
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
      <Title>GitHub</Title>
      <Alert>{action.error || error || data.note}</Alert>
      {data.paused && <p className="notice">{data.paused}</p>}
      {!data.slug ? (
        <form className="panel" onSubmit={(e) => {
          const form = fields(e);
          action.run(async () => postToGithub(await api("/github/connect", form)));
        }}>
          <p>MillGate registers a GitHub App of its own through your browser. The app may read code and pull requests and set commit statuses. It has no webhook of its own. When MillGate has an https address, it adds one to each repository you connect, so that a push is noticed at once. Polling stays, as the fallback.</p>
          <label>Organization<input name="organization" maxLength={39} /><small>Leave empty for your own account.</small></label>
          <button type="submit" className="primary" disabled={action.busy}>Continue to GitHub</button>
        </form>
      ) : (
        <>
          <p className="meta">
            <span>Connected as the app <code>{data.slug}</code></span>
            <a href={`https://github.com/apps/${encodeURIComponent(data.slug)}/installations/new`} rel="noreferrer">
              Install it on repositories
            </a>
            <span>Then reload this page</span>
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
                    <button type="submit" disabled={action.busy}>Connect</button>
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

export function BitbucketPage({ me }: { me: Me }) {
  const { data, error, reload } = useData<Bitbucket>("/bitbucket");
  const action = useAction();
  const [warning, setWarning] = useState("");
  const [accepting, setAccepting] = useState(false);
  if (!data) return <Loading error={error} />;
  return (
    <>
      <Title>Bitbucket</Title>
      <Alert>{(!accepting && action.error) || error || data.note}</Alert>
      {data.paused && <p className="notice">{data.paused}</p>}
      {warning && <p className="notice">{warning}</p>}
      <form className="panel" onSubmit={(e) => {
        const form = fields(e);
        action.run(async () => {
          setWarning((await api<{ warning: string }>("/bitbucket/connect", form)).warning);
          (e.target as HTMLFormElement).reset();
          await reload();
        });
      }}>
        <p>
          Paste a workspace access token (Bitbucket: Workspace settings, Access tokens). MillGate keeps it
          encrypted and never shows it again. It needs to read repositories and pull requests and to manage
          webhooks, and no more: it is also what the runner clones with. Pasting another replaces it.
          {data.workspace ? <> Connected to <code>{data.workspace}</code>.</> : null}
        </p>
        <label>Workspace<input name="workspace" defaultValue={data.workspace} maxLength={100} required /></label>
        <label>Access token<input name="token" type="password" autoComplete="off" maxLength={4096} required /></label>
        <button type="submit" className="primary" disabled={action.busy}>{data.workspace ? "Replace token" : "Connect"}</button>
      </form>
      {data.workspace && (
        <>
          <h2>Clone token</h2>
          <p>
            Runners clone with their own token, which only reads, so that the access token above, which can
            set build statuses and webhooks, never leaves this server. Make it in Bitbucket with the
            Repository read scope and nothing else. A token that Bitbucket says can write is refused.
            {data.clone_with === "token" && <> Set{data.clone_scopes ? <> (scopes <code>{data.clone_scopes}</code>)</> : <> (scopes could not be verified)</>}.</>}
          </p>
          {data.clone_note && <p className="notice">{data.clone_note}</p>}
          <form className="panel" onSubmit={(e) => {
            const form = fields(e);
            action.run(async () => {
              setWarning((await api<{ warning: string }>("/bitbucket/clone-token", form)).warning);
              (e.target as HTMLFormElement).reset();
              await reload();
            });
          }}>
            <label>Read-only token<input name="token" type="password" autoComplete="off" maxLength={4096} required /></label>
            <button type="submit" className="primary" disabled={action.busy}>{data.clone_with === "token" ? "Replace clone token" : "Set clone token"}</button>
          </form>
          {data.clone_with !== "token" && (
            <p>
              <button type="button" disabled={action.busy} onClick={() => {
                if (data.clone_with !== "admin") setAccepting(true);
                else action.run(async () => { await api("/bitbucket/clone-fallback", { accept: false }); await reload(); });
              }}>
                {data.clone_with === "admin" ? "Stop giving runners the access token" : "Let runners use the access token for now"}
              </button>
              <ConfirmDialog open={accepting} onClose={() => setAccepting(false)} title="Give runners the access token?" tone="danger" confirm="Accept" busy={action.busy} error={action.error}
                onConfirm={() => action.run(async () => { await api("/bitbucket/clone-fallback", { accept: true }); await reload(); setAccepting(false); })}>
                <p>Runners will receive a token that can change repositories and webhooks. Accept that?</p>
              </ConfirmDialog>
            </p>
          )}
          <h2>Repositories</h2>
          {data.repos.length === 0 ? (
            <Empty title="No repository left to connect">Every repository this token can see is connected already.</Empty>
          ) : (
            <ul className="rows">
              {data.repos.map((r, i) => (
                <li key={r.uuid} style={nth(i)}>
                  <form className="row repo" onSubmit={(e) => {
                    const { labels } = fields(e);
                    const body = { repo: r.uuid, labels };
                    action.run(async () => go(`/projects/${(await api<{ id: number }>("/bitbucket/projects", body)).id}`));
                  }}>
                    <strong>{r.full_name}</strong>
                    <input name="labels" aria-label={`Runner labels for ${r.full_name}, optional`} placeholder="Runner labels, optional" />
                    <button type="submit" disabled={action.busy}>Connect</button>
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
