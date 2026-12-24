// The admin portal's Runners: the table, a dialog for a registration token, and a page for one runner (/mgmt/runners/:id).
import { useMemo, useState } from "react";
import { api, type ProjectRow, type Runner } from "./api";
import { sentence } from "./art";
import { type DataColumn, DataTable } from "./datatable";
import { ConfirmDialog, Dialog } from "./dialog";
import { useRemember } from "./entities";
import { Chip, EntityHeader, Fact, FactCard, FactGrid, FactList, Meta, type Tone, Usage, When } from "./entity-ui";
import { runnerStates } from "./format";
import { Icon } from "./icons";
import type { MenuEntry } from "./menu";
import { RunnerInstall } from "./runner_install";
import { Time } from "./timeview";
import { Alert, Empty, EntityLink, labelClass, Link, Loading, navigate, Title, useAction, useData } from "./ui";
import { Select } from "./select";

const states = (r: Runner) => runnerStates(r.status);
const tone = (r: Runner) => (r.revoked ? "bad" : states(r).includes("online") ? "ok" : states(r).includes("outdated") ? "violet" : "muted");
const labels = (r: Runner) => r.labels.split(",").filter(Boolean);
const NONE: ProjectRow[] = [];

function TokenDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [dedicated, setDedicated] = useState(false);
  const [pool, setPool] = useState("build");
  const [token, setToken] = useState("");
  const action = useAction();
  const close = () => { setToken(""); setDedicated(false); setPool("build"); action.reset(); onClose(); };
  return (
    // The token is shown once: while it is on the screen, closing asks first.
    <Dialog open={open} onClose={close} title="New registration token" size={token ? "lg" : "md"} busy={action.busy} dirty={!!token} error={action.error}
      footer={token ? <button type="button" className="primary" onClick={close}>Done</button> : (
        <><button type="button" onClick={close} disabled={action.busy}>Cancel</button>
          <button type="button" className="primary" disabled={action.busy} onClick={() => action.run(async () => setToken((await api<{ token: string }>("/runners/token", { restricted: dedicated, pool })).token))}>Create token</button></>
      )}>
      {token ? (
        <RunnerInstall key={token} server={location.origin} token={token} dedicated={dedicated} />
      ) : (
        <div className="stack">
          <Select label="Runs it takes" value={pool} onChange={setPool} options={[
            { value: "build", label: "Builds", description: "The pipelines of your projects" },
            { value: "security", label: "Security checks", description: "Scans commits, and never runs a repository's code" },
          ]} />
          <label className="check"><input type="checkbox" checked={dedicated} onChange={(e) => setDedicated(e.target.checked)} />Dedicated: the runner takes only the projects you pick later</label>
          <p className="muted">Runners call this server; nothing connects to them.</p>
        </div>
      )}
    </Dialog>
  );
}

/** A limited runner that would serve more: what it pulled for its projects is still on its host, for the new ones to run. */
export const widens = (runner: Pick<Runner, "restricted" | "projects">, restricted: boolean, picked: number[]) =>
  runner.restricted && (!restricted || picked.some((id) => !runner.projects.includes(id)));

export function ScopeDialog({ runner, projects, onClose, onSaved }: { runner: Runner | null; projects: ProjectRow[]; onClose: () => void; onSaved: () => Promise<void> }) {
  const [restricted, setRestricted] = useState(false);
  const [picked, setPicked] = useState<number[]>([]);
  const [seen, setSeen] = useState<number | null>(null);
  const action = useAction();
  if (runner && seen !== runner.id) { setSeen(runner.id); setRestricted(runner.restricted); setPicked(runner.projects); }
  const dirty = !!runner && (restricted !== runner.restricted || picked.slice().sort().join() !== runner.projects.slice().sort().join());
  const close = () => { setSeen(null); action.reset(); onClose(); };
  return (
    <Dialog open={!!runner} onClose={close} title={`Scope of ${runner?.name ?? ""}`} busy={action.busy} dirty={dirty} error={action.error}
      footer={<><button type="button" onClick={close} disabled={action.busy}>Cancel</button>
        <button type="button" className="primary" disabled={action.busy} onClick={() => action.run(async () => { await api(`/runners/${runner!.id}/projects`, { restricted, projects: picked }); await onSaved(); close(); })}>Save</button></>}>
      <div className="stack">
        <p className="muted">Only a runner limited to named projects is sent registry logins. Projects that share a runner can run each other's private images.</p>
        <label className="check"><input type="checkbox" checked={restricted} onChange={(e) => setRestricted(e.target.checked)} />Only the projects ticked below</label>
        <fieldset className="grants" disabled={!restricted}><legend>Projects</legend>
          {projects.map((p) => (
            <label key={p.id} className="check"><input type="checkbox" checked={picked.includes(p.id)} onChange={(e) => setPicked(e.target.checked ? [...picked, p.id] : picked.filter((x) => x !== p.id))} />{p.name}</label>
          ))}
        </fieldset>
        {runner && widens(runner, restricted, picked) && <p className="notice" role="status">Before you save: pause the runner, let its runs finish, then remove the pulled images from its host.</p>}
      </div>
    </Dialog>
  );
}

const POOL = { build: "Builds", security: "Security checks" } as const;

/** What a runner's state says, as a chip: a colour, an icon and a word. */
const STATE: Record<string, { tone: Tone; icon: string }> = {
  online: { tone: "ok", icon: "wifi" }, offline: { tone: "muted", icon: "wifi_off" }, paused: { tone: "warn", icon: "pause" },
  outdated: { tone: "violet", icon: "refresh" }, revoked: { tone: "bad", icon: "ban" },
};
const headTone = (r: Runner): Tone => (r.revoked ? "bad" : states(r).includes("online") ? "ok" : states(r).includes("outdated") ? "violet" : states(r).includes("paused") ? "warn" : "muted");
const StateChips = ({ runner }: { runner: Runner }) => <>{states(runner).map((v) => <Chip key={v} tone={STATE[v]?.tone ?? "muted"} icon={STATE[v]?.icon ?? "circle"}>{sentence(v)}</Chip>)}</>;

export function Runners() {
  const runners = useData<Runner[]>("/runners", 5000);
  const projects = useData<ProjectRow[]>("/projects");
  const [token, setToken] = useState(false);
  const [scope, setScope] = useState<Runner | null>(null);
  const [revoke, setRevoke] = useState<Runner | null>(null);
  const action = useAction();
  const all = projects.data ?? NONE;
  const list = runners.data;
  const labelSet = useMemo(() => [...new Set((list ?? []).flatMap(labels))].sort(), [list]);
  const columns = useMemo<DataColumn<Runner>[]>(() => [
    { id: "name", header: "Name", accessor: (r) => r.name, sortable: true, searchable: true, hideable: false, grow: true, render: (r) => <strong className="one-line" title={r.name}>{r.name}</strong> },
    { id: "status", header: "Status", card: "badge", accessor: (r) => states(r), sortBy: (r) => r.status, sortable: true,
      filter: { type: "select", label: "Status", options: ["online", "paused", "offline", "outdated", "revoked"].map((v) => ({ value: v, label: sentence(v), dot: v === "online" ? "ok" : v === "outdated" ? "violet" : v === "revoked" ? "bad" : "muted" })) },
      render: (r) => <span className={`tag ${tone(r)}`}>{sentence(r.status.replaceAll(",", ", "))}</span> },
    { id: "pool", header: "Takes", accessor: (r) => r.pool, sortable: true,
      filter: { type: "select", label: "Takes", options: Object.entries(POOL).map(([value, label]) => ({ value, label })) },
      render: (r) => POOL[r.pool] },
    { id: "labels", header: "Labels", card: "line", accessor: labels, searchable: true, priority: 2, grow: true,
      filter: { type: "multi", label: "Label", options: labelSet.map((l) => ({ value: l, label: l, dot: labelClass(l) })) },
      render: (r) => r.labels ? <span className="chips">{labels(r).map((l) => <span key={l} className={`tag ${labelClass(l)}`}>{l}</span>)}</span> : <span className="muted">Any</span> },
    { id: "capacity", header: "In use", accessor: (r) => r.in_use, sortable: true, align: "end", priority: 2, render: (r) => `${r.in_use} of ${r.capacity}` },
    { id: "protocol", header: "Protocol", accessor: (r) => r.protocol, sortable: true, align: "end", priority: 3, defaultHidden: true },
    { id: "seen", header: "Last seen", accessor: (r) => r.last_seen, sortable: true, priority: 3, render: (r) => (r.last_seen ? <Time at={r.last_seen} relative /> : <span className="muted">Never</span>) },
    { id: "scope", header: "Projects", card: "line", accessor: (r) => (r.restricted ? "dedicated" : "all"), priority: 3, sortBy: (r) => (r.restricted ? r.projects.length : 1e6),
      filter: { type: "select", label: "Scope", options: [{ value: "all", label: "Every project" }, { value: "dedicated", label: "Dedicated" }] },
      render: (r) => !r.restricted ? <span className="muted">Every project</span> : <span>{r.projects.length === 0 ? "No projects" : r.projects.length === 1 ? "1 project" : `${r.projects.length} projects`}</span> },
  ], [labelSet]);
  if (!list) return <Loading error={runners.error} status={runners.status} />;
  const send = (r: Runner, verb: string) => action.run(async () => { await api(`/runners/${r.id}/${verb}`, {}); await runners.reload(); });
  const actions = (r: Runner): (MenuEntry | "divider")[] => r.revoked ? [{ id: "view", label: "View details", run: () => navigate(`/mgmt/runners/${r.id}`) }] : [
    { id: "view", label: "View details", run: () => navigate(`/mgmt/runners/${r.id}`) },
    { id: "pause", label: r.paused ? "Resume" : "Pause", run: () => send(r, r.paused ? "resume" : "pause") },
    { id: "scope", label: "Edit scope", run: () => setScope(r) },
    "divider",
    { id: "revoke", label: "Revoke", tone: "danger", run: () => { action.reset(); setRevoke(r); } },
  ];
  return (
    <>
      <Title aside={<button type="button" className="primary" onClick={() => setToken(true)}>New registration token</button>}>Runners</Title>
      {!revoke && action.error && <Alert>{action.error}</Alert>}
      <section className="panel" aria-labelledby="add-runner">
        <h3 id="add-runner">Add a runner</h3>
        <RunnerInstall server={location.origin} />
      </section>
      <DataTable tableKey="runners" rows={list} rowId={(r) => String(r.id)} rowLabel={(r) => r.name} columns={columns} noun={["runner", "runners"]} csvName="flowgrid-runners"
        error={runners.error && !runners.data ? runners.error : undefined} onRetry={runners.reload} rowActions={actions} rowHref={(r) => `/mgmt/runners/${r.id}`}
        defaultSort={[{ id: "name", dir: "asc" }]}
        emptyText="Create a registration token, then run the command it shows on a machine that should build. Runners call this server; nothing connects to them."
        emptyAction={<button type="button" onClick={() => setToken(true)}>Create a registration token</button>} />
      <TokenDialog open={token} onClose={() => setToken(false)} />
      <ScopeDialog runner={scope} projects={all} onClose={() => setScope(null)} onSaved={runners.reload} />
      <RevokeDialog runner={revoke} busy={action.busy} error={action.error} onClose={() => setRevoke(null)}
        onConfirm={() => action.run(async () => { await api(`/runners/${revoke!.id}/revoke`, {}); await runners.reload(); setRevoke(null); })} />
    </>
  );
}

const RevokeDialog = ({ runner, busy, error, onClose, onConfirm }: { runner: Runner | null; busy: boolean; error: string; onClose: () => void; onConfirm: () => void }) => (
  <ConfirmDialog open={!!runner} onClose={onClose} title="Revoke runner" tone="danger" confirm="Revoke" requireText={runner?.name} busy={busy} error={error} onConfirm={onConfirm}>
    <p>Its credential stops working at once and its runs are lost. A revoked runner cannot be used again.</p>
  </ConfirmDialog>
);

/** One runner, on a page of its own: /mgmt/runners/:id. */
export function RunnerPage({ id }: { id: string }) {
  const runners = useData<Runner[]>("/runners", 5000);
  const projects = useData<ProjectRow[]>("/projects");
  const [scope, setScope] = useState(false);
  const [revoke, setRevoke] = useState(false);
  const action = useAction();
  const runner = runners.data?.find((r) => String(r.id) === id);
  useRemember("runner", id, runner?.name);
  if (!runners.data) return <Loading error={runners.error} status={runners.status} />;
  if (!runner) {
    return (
      <>
        <Title>Runner not found</Title>
        <Empty title="No such runner" action={<Link to="/mgmt/runners" className="btn">Back to runners</Link>}>There is no runner with this address. It may have been removed.</Empty>
      </>
    );
  }
  const send = (verb: string) => action.run(async () => { await api(`/runners/${runner.id}/${verb}`, {}); await runners.reload(); });
  const all = projects.data ?? NONE;
  const named = all.filter((p) => runner.projects.includes(p.id));
  return (
    <>
      <EntityHeader back={{ to: "/mgmt/runners", label: "Back to runners" }} tone={headTone(runner)} tile={<Icon name="server" />} title={runner.name}
        chips={<>
          <StateChips runner={runner} />
          {runner.restricted && <Chip tone="accent" icon="folder">Dedicated</Chip>}
          {runner.pool === "security" && <Chip tone="teal" icon="shield_check">Security checks</Chip>}
        </>}
        summary={<>
          <Meta icon="clock">{runner.last_seen ? <>Last seen <Time at={runner.last_seen} relative /></> : "Never seen"}</Meta>
          <Meta icon="gauge">{runner.in_use} of {runner.capacity} {runner.capacity === 1 ? "slot" : "slots"} in use</Meta>
          <Meta icon="hash" title="The protocol it speaks">Protocol {runner.protocol}</Meta>
        </>}
        actions={runner.revoked ? undefined : <>
          <button type="button" className="primary" onClick={() => setScope(true)}><Icon name="folder" />Edit scope</button>
          <button type="button" disabled={action.busy} onClick={() => send(runner.paused ? "resume" : "pause")}><Icon name={runner.paused ? "play" : "pause"} />{runner.paused ? "Resume" : "Pause"}</button>
          <button type="button" className="danger" onClick={() => { action.reset(); setRevoke(true); }}><Icon name="ban" />Revoke</button>
        </>} />
      {!revoke && action.error && <Alert>{action.error}</Alert>}
      <FactGrid fill>
        <FactCard icon="wifi" tone={headTone(runner)} title="Status">
          <FactList>
            <Fact label="State"><StateChips runner={runner} /></Fact>
            <Fact label="Last seen" none="Never connected">{runner.last_seen ? <When at={runner.last_seen} /> : null}</Fact>
            <Fact label="Protocol">{runner.protocol}</Fact>
          </FactList>
        </FactCard>
        <FactCard icon="gauge" tone="warn" title="Capacity">
          <div className="ent-bar-row">
            <Usage used={runner.in_use} of={runner.capacity} label="Slots in use" tone="warn" />
            <div className="ent-bar-text"><span>In use</span><span>{runner.in_use} of {runner.capacity}</span></div>
          </div>
          <FactList>
            <Fact label="Capacity">{`${runner.capacity} ${runner.capacity === 1 ? "slot" : "slots"}`}</Fact>
            <Fact label="Free" none="All slots are in use">{runner.capacity > runner.in_use ? `${runner.capacity - runner.in_use} ${runner.capacity - runner.in_use === 1 ? "slot" : "slots"}` : null}</Fact>
          </FactList>
        </FactCard>
        <FactCard icon="folder" tone="accent" title="Scope">
          <FactList>
            <Fact label="Takes">{POOL[runner.pool]}</Fact>
            <Fact label="Projects" none="None: it takes no runs">{!runner.restricted ? "Every project" : runner.projects.length === 0 ? null : named.length ? <ul className="ent-list">{named.map((p) => <li key={p.id}><EntityLink type="project" id={p.id}>{p.name}</EntityLink></li>)}</ul> : `${runner.projects.length} ${runner.projects.length === 1 ? "project" : "projects"}`}</Fact>
            <Fact label="Labels" none="Takes runs with any label">{runner.labels ? labels(runner).map((l) => <Chip key={l} icon="tag" className={labelClass(l)}>{l}</Chip>) : null}</Fact>
          </FactList>
        </FactCard>
      </FactGrid>
      <ScopeDialog runner={scope ? runner : null} projects={projects.data ?? NONE} onClose={() => setScope(false)} onSaved={runners.reload} />
      <RevokeDialog runner={revoke ? runner : null} busy={action.busy} error={action.error} onClose={() => setRevoke(false)}
        onConfirm={() => action.run(async () => { await api(`/runners/${runner.id}/revoke`, {}); await runners.reload(); setRevoke(false); })} />
    </>
  );
}
