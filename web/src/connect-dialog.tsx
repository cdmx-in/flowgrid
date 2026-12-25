// Connects projects added by URL to repositories, in place: one dialog for one project or for many. The admin chooses
// each repository; a suggestion is a button, never a choice already made.
import { useEffect, useState } from "react";
import { api, type Bitbucket, type Github } from "./api";
import { fill, hint, type Repo, repos } from "./connect";
import "./connect.css";
import { Dialog } from "./dialog";
import { RepoAddress } from "./entity-ui";
import { Select } from "./select";
import { Link } from "./ui";

export interface Connectable { id: number; name: string; repo_url: string; /** Stored steps, if the list knows. */ steps?: number | null }
interface Said { ok: boolean; text: string }
const FORGE = { github: "GitHub", bitbucket: "Bitbucket" };

/** `projects`: those to connect, or null while the dialog is closed. `onDone` after anything was connected. */
export function ConnectDialog({ projects, onClose, onDone }: { projects: Connectable[] | null; onClose: () => void; onDone: () => void }) {
  const open = !!projects;
  const [found, setFound] = useState<{ repos: Repo[]; notes: string[] }>();
  const [error, setError] = useState("");
  const [chosen, setChosen] = useState<Record<number, string>>({});
  const [secrets, setSecrets] = useState("default_branch");
  const [said, setSaid] = useState<Record<number, Said>>({});
  const [now, setNow] = useState(0);

  useEffect(() => {
    if (!open) return;
    setFound(undefined); setError(""); setChosen({}); setSecrets("default_branch"); setSaid({});
    let gone = false;
    Promise.all([api<Github>("/github"), api<Bitbucket>("/bitbucket")]).then(([g, b]) => {
      if (!gone) setFound({ repos: repos(g.repos, b.repos), notes: [g.note, b.note, g.paused, b.paused].filter(Boolean) });
    }, (e: Error) => { if (!gone) setError(e.message); });
    return () => { gone = true; };
  }, [open]);

  const list = projects ?? [];
  const byValue = new Map(found?.repos.map((r) => [r.value, r]));
  const todo = list.filter((p) => chosen[p.id] && !said[p.id]?.ok);
  const done = list.some((p) => said[p.id]?.ok) && todo.length === 0;
  const holder = new Map(list.filter((p) => chosen[p.id]).map((p) => [chosen[p.id]!, p]));
  const filled = found ? fill(list, found.repos, chosen) : chosen;
  const hints = Object.keys(filled).length - Object.keys(chosen).filter((id) => chosen[+id]).length;

  // One at a time: each is a change of its own, and one that fails leaves the others connected.
  const connect = async () => {
    let any = false;
    for (const [i, p] of todo.entries()) {
      setNow(i + 1);
      const repo = byValue.get(chosen[p.id]!)!;
      let result: Said;
      try {
        const r = await api<{ limited: string[]; branch: string }>(`/projects/${p.id}/connect`, { ...repo.target, secrets });
        result = { ok: true, text: `Connected to ${repo.name}.${r.limited.length ? ` Now only for ${r.branch}: ${r.limited.join(", ")}.` : ""}` };
        any = true;
      } catch (e) {
        result = { ok: false, text: (e as Error).message };
      }
      setSaid((all) => ({ ...all, [p.id]: result }));
    }
    setNow(0);
    if (any) onDone();
  };

  return (
    <Dialog open={open} onClose={onClose} size="lg" busy={now > 0} error={error} dirty={todo.length > 0}
      title={list.length === 1 ? `Connect ${list[0]!.name}` : `Connect ${list.length} projects`}
      footer={done
        ? <button type="button" className="primary" onClick={onClose}>Done</button>
        : <>
          <button type="button" disabled={now > 0} onClick={onClose}>Cancel</button>
          <button type="button" className="primary" disabled={now > 0 || todo.length === 0} onClick={connect}>
            {now > 0 ? `Connecting ${now} of ${todo.length}…` : todo.length > 1 ? `Connect ${todo.length} projects` : "Connect"}
          </button>
        </>}>
      <div className="stack">
        <p>
          A connected project reads its steps from <code>.flowgrid.yml</code> in its repository, so whoever can push there
          decides what runs, with the project's runners, secrets and registry logins. What is in the repository now is not
          built, and the security check stays off until you switch it on. Stored steps are kept, but no longer run.
        </p>
        <div className="cx-secrets">
          <span>Secrets that have no limit</span>
          <Select aria-label="Secrets that have no limit" block value={secrets} onChange={setSecrets} disabled={now > 0} options={[
            { value: "default_branch", label: "Only the default branch", description: "Builds that use them start without a cache" },
            { value: "all", label: "Every branch and pull request", description: "Anyone who can push can read them" },
          ]} />
        </div>
        {found?.notes.map((n) => <p key={n} className="notice">{n}</p>)}
        {!found && !error && <p className="muted" role="status">Asking GitHub and Bitbucket for their repositories…</p>}
        {found && found.repos.length === 0 && (
          <p className="notice">
            No repository is free to connect. See <Link to="/mgmt/integrations/github">GitHub</Link> or <Link to="/mgmt/integrations/bitbucket">Bitbucket</Link>.
          </p>
        )}
        {hints > 0 && (
          <p><button type="button" disabled={now > 0} onClick={() => setChosen(filled)}>Fill in {hints} {hints === 1 ? "suggestion" : "suggestions"}</button></p>
        )}
        {found && found.repos.length > 0 && (
          <ul className="cx-rows">
            {list.map((p) => {
              const result = said[p.id];
              const suggested = !chosen[p.id] ? hint(p, found.repos) : undefined;
              return (
                <li key={p.id}>
                  <div className="cx-what">
                    <strong>{p.name}</strong>
                    <span className="muted">
                      {p.repo_url ? <RepoAddress url={p.repo_url} /> : "No repository address"}
                      {p.steps ? <span>{p.steps} stored {p.steps === 1 ? "step" : "steps"}</span> : null}
                    </span>
                  </div>
                  <div className="cx-pick">
                    {result?.ok ? null : (
                      <Select block searchable clearable disabled={now > 0} aria-label={`Repository for ${p.name}`} placeholder="Leave as it is"
                        value={chosen[p.id] ?? ""} onChange={(v) => setChosen((all) => ({ ...all, [p.id]: v }))}
                        options={found.repos.map((r) => {
                          const other = holder.get(r.value);
                          return { value: r.value, label: r.name, group: FORGE[r.forge], disabled: other && other.id !== p.id ? `Chosen for ${other.name}` : false };
                        })} />
                    )}
                    {suggested && !result && !holder.has(suggested.repo.value) && (
                      <button type="button" className="ghost cx-hint" disabled={now > 0} onClick={() => setChosen((all) => ({ ...all, [p.id]: suggested.repo.value }))}>
                        {/* One run of text, so that the reason wraps with the name and is not squeezed beside it. */}
                        <span>Use {suggested.repo.name} <span className="muted">({suggested.why})</span></span>
                      </button>
                    )}
                    {result && <p className={result.ok ? "notice" : "alert"} role={result.ok ? "status" : "alert"}>{result.text}</p>}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </Dialog>
  );
}
