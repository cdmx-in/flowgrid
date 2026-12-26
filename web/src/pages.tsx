import { useEffect, useRef, useState } from "react";
import { api, type Bitbucket, type Github, type Me, type Project } from "./api";
import { Logo, Pill, Scene, sentence } from "./art";
import { ConnectDialog } from "./connect-dialog";
import { ConfirmDialog } from "./dialog";
import { useRemember } from "./entities";
import { Chip } from "./entity-ui";
import { Icon } from "./icons";
import { began } from "./jobs-logic";
import { ProjectNotifications } from "./notify";
import { nextOf, signInFailure, type Button } from "./sso";
import { SignInButtons } from "./sso-parts";
import { type ProjectAt, ProjectHeader } from "./activity";
import { ProjectPipeline } from "./pipeline-ui";
import { SecurityTab } from "./security";
import { ProjectSecrets } from "./secrets";
import { formatDuration } from "./time";
import { Time } from "./timeview";
import { Alert, Empty, fields, go, Link, Loading, nth, Title, useAction, useData, useQueryState } from "./ui";
import { Builders } from "./userui";
import { EMAIL_MAX, emailProblem } from "./userlogic";

function Welcome({ title, lead, wide, children }: { title: string; lead: string; wide?: boolean; children: React.ReactNode }) {
  return (
    <main className="welcome" id="main">
      <div className="welcome-art"><Scene /></div>
      <div className={wide ? "welcome-form wide" : "welcome-form"}>
        <p className="wordmark"><Logo />Flowgrid</p>
        <h1>{title}</h1>
        <p className="muted">{lead}</p>
        {children}
      </div>
    </main>
  );
}

/** The form on the left and the providers on the right, or whichever one of them there is. */
export function Login({ signedIn, providers, password }: { signedIn: () => void; providers: Button[]; password: boolean }) {
  const { busy, error, run } = useAction();
  // With no provider there is no other way in, so the form stays whatever the server said.
  const form = password || providers.length === 0;
  const both = form && providers.length > 0;
  return (
    <Welcome title="Log in" lead="Log in to run and watch your builds." wide={both}>
      <Alert>{signInFailure(location.search)}</Alert>
      <div className={both ? "signin split" : "signin"}>
        {form && (
          <form onSubmit={(e) => {
            const typed = fields(e);
            run(async () => { await api("/login", typed); signedIn(); });
          }}>
            <Alert>{error}</Alert>
            <label>Email<input name="email" type="email" required autoComplete="username" autoFocus /></label>
            <label>Password<input name="password" type="password" required autoComplete="current-password" /></label>
            <button type="submit" className="primary" disabled={busy}>{busy ? "Logging in…" : "Log in"}</button>
          </form>
        )}
        {both && <p className="or" role="separator"><span>or</span></p>}
        <SignInButtons providers={providers} next={nextOf(location.search)} />
      </div>
    </Welcome>
  );
}

export function Setup({ done }: { done: () => void }) {
  const { busy, error, run } = useAction();
  return (
    <Welcome title="Create the admin" lead="The server printed a one-time setup token in its log.">
      <form onSubmit={(e) => {
        const form = fields(e);
        run(async () => {
          const wrong = emailProblem(form.email ?? "");
          if (wrong) throw new Error(wrong);
          await api("/setup", form);
          done();
        });
      }}>
        <Alert>{error}</Alert>
        <label>Setup token<input name="token" required autoComplete="off" autoFocus /></label>
        <label>Email<input name="email" type="email" required maxLength={EMAIL_MAX} autoComplete="username" /></label>
        <label>Password<input name="password" type="password" required minLength={12} maxLength={256} autoComplete="new-password" />
          <small>12 characters or more.</small></label>
        <button type="submit" className="primary" disabled={busy}>{busy ? "Creating…" : "Create the admin"}</button>
      </form>
    </Welcome>
  );
}

/** `activity`: what the Activity tab shows (activity.tsx), under the same header and buttons as the other tabs. */
export function ProjectPage({ me, id, activity }: { me: Me; id: string; activity?: React.ReactNode }) {
  const { data: p, error, status, reload } = useData<Project>(`/projects/${id}`, 3000);
  const action = useAction();
  const [disconnecting, setDisconnecting] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [said, setSaid] = useState("");
  const [tab] = useQueryState("tab");
  useRemember("project", id, p?.name);
  if (!p) return <Loading error={error} status={status} />;
  // Who may see the secrets and the notifications of the project.
  const keeps = p.role === "admin" || p.role === "maintainer";
  const at: ProjectAt = activity ? "activity" : tab === "pipeline" ? "pipeline" : tab === "security" && !!p.forge ? "security" : tab === "secrets" && keeps ? "secrets" : "runs";
  // `builds` false: no runner would take a run. Only an admin is told, as only an admin may ask about runners.
  const page = (builds?: boolean) => {
    const runs = (
      <section>
        {/* The tab says it to the eye. */}
        <h2 className="sr">Runs</h2>
        {p.runs.length === 0 ? (
          <Empty title="Nothing has run yet">{p.github ? "Push a commit, and a run starts within one poll." : p.role === "viewer" ? "An operator can start one." : builds === false ? null : "Press Run now to start one."}</Empty>
        ) : (
          <ul className="rows">
            {p.runs.map((r, i) => (
              <li key={r.id} style={nth(i)}>
                <Link to={`/runs/${r.id}`} className="row run">
                  <strong>Run {r.number}</strong>
                  {/* A commit's subject line: its body is on the run's page. */}
                  <span className="sub">{r.gate && <Chip tone="teal" icon="shield_check">Security check</Chip>} {r.message.split("\n", 1)[0] || sentence(r.trigger)}<span className="muted">
                    {r.message && ` · ${r.trigger}`} · <Time at={began(r)} relative />
                    {r.started_at !== null && r.finished_at !== null && ` · Took ${formatDuration(r.finished_at - r.started_at)}`}
                  </span></span>
                  <Pill state={r.state} />
                </Link>
              </li>
            ))}
          </ul>
        )}
      </section>
    );
    return (
      <>
        <ProjectHeader p={p} at={at} noBuilder={builds === false} actions={<>
          {!p.github && p.role !== "viewer" && (
            <button type="button" disabled={action.busy || builds === false} aria-describedby={builds === false ? "no-builder" : undefined} onClick={() => action.run(async () =>
              go(`/runs/${(await api<{ id: number }>(`/projects/${id}/runs`, {})).id}`))}>
              <Icon name="play" />Run now
            </button>
          )}
          {(p.role === "admin" || (p.role === "maintainer" && !p.github)) && <Link to={`/projects/${id}/edit`} className="btn"><Icon name="pencil" />Edit</Link>}
          {p.forge && p.role === "admin" && (
            <button type="button" disabled={action.busy} onClick={() => setDisconnecting(true)}><Icon name="plug" />Disconnect</button>
          )}
          {!p.forge && p.role === "admin" && (
            <button type="button" disabled={action.busy} onClick={() => { setSaid(""); setConnecting(true); }}><Icon name="plug" />Connect repository</button>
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
          <p>Its runs stay, and its webhook is removed.{p.former_pipeline && " The steps it had before it was connected come back."}</p>
        </ConfirmDialog>
        <ConnectDialog projects={connecting ? [{ id: p.id, name: p.name, repo_url: p.repo_url, steps: p.check?.steps.length }] : null} onClose={() => setConnecting(false)} onDone={reload} />
        {p.github && !p.baselined && <p className="notice">Waiting for the first poll. What exists now will not be built.</p>}
        {p.paused && <p className="notice">{p.paused}</p>}
        {p.poll_error && <p className="alert">Last poll failed: {p.poll_error}</p>}
        {p.clone_warning && <p className="notice">{p.clone_warning}</p>}
        {p.forge && p.hook === "none" && p.hook_error && <p className="notice">No webhook: {p.hook_error}</p>}
        {activity ?? (at === "pipeline" ? <ProjectPipeline p={p} /> : at === "secrets" ? <ProjectSecrets id={id} url={!p.github} /> : at === "security" ? <SecurityTab p={p} /> : runs)}
        {at === "runs" && keeps && <ProjectNotifications id={id} />}
      </>
    );
  };
  return me.admin && !p.github && p.role !== "viewer" ? <Builders>{page}</Builders> : page();
}

/**
 * Posts the app manifest from this browser to GitHub, the one request that leaves Flowgrid. The server gives only the page
 * `/github/handoff` a policy that lets a form go to github.com, so the GitHub page keeps the manifest for it and moves there
 * with a full page load (see FULL_LOAD in routes.ts). The manifest lives in this tab's session storage until then.
 */
const HANDOFF = "flowgrid.github.handoff";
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
          <p>Flowgrid registers a GitHub App of its own through your browser. The app may read code and pull requests and set commit statuses. It has no webhook of its own. When Flowgrid has an https address, it adds one to each repository you connect, so that a push is noticed at once. Polling stays, as the fallback.</p>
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
          Paste a workspace access token (Bitbucket: Workspace settings, Access tokens). Flowgrid keeps it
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
            <>
              <p>
                <button type="button" disabled={action.busy} onClick={() => {
                  if (data.clone_with !== "admin") setAccepting(true);
                  else action.run(async () => { await api("/bitbucket/clone-fallback", { accept: false }); await reload(); });
                }}>
                  {data.clone_with === "admin" ? "Stop giving runners the access token" : "Let runners use the access token for now"}
                </button>
              </p>
              {/* Outside the paragraph: a dialog may not sit in one. */}
              <ConfirmDialog open={accepting} onClose={() => setAccepting(false)} title="Give runners the access token?" tone="danger" confirm="Accept" busy={action.busy} error={action.error}
                onConfirm={() => action.run(async () => { await api("/bitbucket/clone-fallback", { accept: true }); await reload(); setAccepting(false); })}>
                <p>Runners will receive a token that can change repositories and webhooks. Accept that?</p>
              </ConfirmDialog>
            </>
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
