// Logins to container registries: the admins' page, and what a project's maintainers see of it. A token is only
// typed here: no route returns it.
import { useState } from "react";
import { api, type ProjectRegistry, type ProjectRow, type RegistryLogin } from "./api";
import { type DataColumn, DataTable } from "./datatable";
import { ConfirmDialog, Dialog } from "./dialog";
import { Section } from "./entity-ui";
import { Select } from "./select";
import { Time } from "./timeview";
import { Alert, Loading, Title, useAction, useData } from "./ui";

export const registryName = (host: string) => (host === "docker.io" ? "Docker Hub" : host === "ghcr.io" ? "GitHub (ghcr.io)" : host);
const SHARED = "Anyone who can push to a granted project's repository can read the images it may pull.";
/** What a grant does not fence off: a login reaches only a limited runner, and everyone on that runner sees what it pulled. */
const ON_A_RUNNER = "A login is sent only to a runner that is limited to named projects. Projects that share a runner can run each other's private images.";

const KINDS = [
  { value: "docker.io", label: "Docker Hub" },
  { value: "ghcr.io", label: "GitHub (ghcr.io)" },
  { value: "other", label: "Another registry" },
];
/** What token to make, for each kind: a login reaches all that its user can, so a user made for this is best. */
const ADVICE: Record<string, string> = {
  "docker.io": "A personal access token with Repository Read-only permission, or an organization access token. It reads every repository its user can, so make a user for this.",
  "ghcr.io": "A classic personal access token (ghp_) with read:packages. It reads every package its owner can, so make a user for this. Fine-grained and GitHub App tokens do not work with ghcr.io.",
  other: "A password or token that may only read, of a user made for this.",
};

/** A new login, or (`login`) a new user and token for one. The token is never filled in. */
export function LoginDialog({ open, login, onClose, onSaved }: {
  open: boolean; login?: RegistryLogin; onClose: () => void; onSaved: (added?: number) => Promise<void>;
}) {
  const action = useAction();
  const [typed, setTyped] = useState<{ kind: string; host: string; username: string; password: string }>();
  const f = typed ?? { kind: "docker.io", host: "", username: login?.username ?? "", password: "" };
  const kind = !login ? f.kind : login.registry in ADVICE ? login.registry : "other";
  const set = (change: Partial<typeof f>) => { setTyped({ ...f, ...change }); action.reset(); };
  const close = () => { setTyped(undefined); action.reset(); onClose(); };
  return (
    <Dialog open={open} onClose={close} size="lg" title={login ? `Replace the login for ${registryName(login.registry)}` : "New registry login"}
      busy={action.busy} dirty={!!typed} error={action.error}
      footer={<>
        <button type="button" disabled={action.busy} onClick={close}>Cancel</button>
        <button type="submit" form="registry-form" className="primary" disabled={action.busy}>{action.busy ? "Saving…" : login ? "Replace login" : "Add login"}</button>
      </>}>
      {/* The server says what is wrong with what was typed. */}
      <form id="registry-form" className="stack tk-form" noValidate onSubmit={(e) => {
        e.preventDefault();
        action.run(async () => {
          const sent = { username: f.username.trim(), password: f.password.trim() };
          let added: number | undefined;
          if (login) await api(`/registries/${login.id}`, sent);
          else added = (await api<{ id: number }>("/registries", { registry: f.kind === "other" ? f.host.trim() : f.kind, ...sent })).id;
          close();
          await onSaved(added);
        });
      }}>
        {!login && (
          <label>Registry
            <Select block options={KINDS} value={f.kind} onChange={(kind) => set({ kind })} />
          </label>
        )}
        {!login && f.kind === "other" && (
          <label>Host
            <input value={f.host} maxLength={255} placeholder="registry.example.com:5000" autoComplete="off" spellCheck={false} autoCapitalize="off"
              onChange={(e) => set({ host: e.target.value })} />
            <small>As an image names it, with the port if it has one.</small>
          </label>
        )}
        <label>User name
          <input value={f.username} maxLength={255} autoComplete="off" spellCheck={false} autoCapitalize="off" onChange={(e) => set({ username: e.target.value })} />
        </label>
        <label>Token or password
          <input type="password" value={f.password} maxLength={4096} autoComplete="new-password" data-autofocus={login ? "" : undefined}
            onChange={(e) => set({ password: e.target.value })} />
          <small>{login ? "The old one is not shown. Type it again, also to change only the user name." : "Stored encrypted, and never shown again."}</small>
        </label>
        <p className="muted">{ADVICE[kind]}</p>
      </form>
    </Dialog>
  );
}

/** Which projects may pull with a login, and which repositories each. */
export function GrantsDialog({ login, projects, onClose, onChanged }: {
  login?: RegistryLogin; projects: ProjectRow[]; onClose: () => void; onChanged: () => Promise<void>;
}) {
  const action = useAction();
  const [project, setProject] = useState("");
  const [pull, setPull] = useState("");
  const granted = (id: string) => login?.grants.find((g) => String(g.project_id) === id);
  const close = () => { setProject(""); setPull(""); action.reset(); onClose(); };
  return (
    <Dialog open={!!login} onClose={close} size="lg" title={login ? `Projects that pull as ${login.username} from ${registryName(login.registry)}` : ""}
      busy={action.busy} dirty={!!(project || pull)} error={action.error}
      footer={<>
        <button type="button" data-autofocus="" disabled={action.busy} onClick={close}>Done</button>
        <button type="submit" form="grant-form" className="primary" disabled={action.busy || !project || !pull.trim()}>{granted(project) ? "Change" : "Grant"}</button>
      </>}>
      <div className="stack">
        <p className="muted">{SHARED}</p>
        <p className="muted">{ON_A_RUNNER}</p>
        {login?.grants.length ? (
          <ul className="rows">
            {login.grants.map((g) => (
              <li key={g.project_id} className="row rg-grant">
                <strong className="wrap">{g.project}</strong>
                <code className="wrap">{g.pull}</code>
                <button type="button" className="danger" disabled={action.busy} aria-label={`Revoke from ${g.project}`}
                  onClick={() => action.run(async () => { await api(`/registries/${login.id}/grants/${g.project_id}/delete`, {}); await onChanged(); })}>Revoke</button>
              </li>
            ))}
          </ul>
        ) : <p>No project may pull with it yet.</p>}
        <form id="grant-form" className="stack tk-form" noValidate onSubmit={(e) => {
          e.preventDefault();
          if (!login || !project || !pull.trim()) return;
          action.run(async () => {
            await api(`/registries/${login.id}/grants`, { project_id: Number(project), pull: pull.trim() });
            setProject("");
            setPull("");
            await onChanged();
          });
        }}>
          <label>Project
            <Select block placeholder="Choose a project" value={project} options={projects.map((p) => ({ value: String(p.id), label: p.name }))}
              onChange={(id) => { setProject(id); setPull(granted(id)?.pull ?? ""); action.reset(); }} />
          </label>
          <label>May pull
            <input value={pull} maxLength={255} placeholder="acme/*" autoComplete="off" spellCheck={false} autoCapitalize="off"
              onChange={(e) => { setPull(e.target.value); action.reset(); }} />
            <small>A repository, such as <code>acme/app</code>. <code>*</code> matches any text: <code>acme/*</code> is every repository of acme.</small>
          </label>
        </form>
      </div>
    </Dialog>
  );
}

const grantsText = (l: RegistryLogin) => l.grants.map((g) => `${g.project}: ${g.pull}`).join(", ");
/** How many grants a row names; the dialog has them all. */
const NAMED = 3;
const COLUMNS: DataColumn<RegistryLogin>[] = [
  // The registry and its user in one cell: two logins of one registry differ only by the user.
  { id: "login", header: "Login", accessor: (l) => `${registryName(l.registry)} ${l.username}`, sortable: true, searchable: true, hideable: false, grow: true,
    render: (l) => <span className="rg-lines"><strong className="wrap">{registryName(l.registry)}</strong><span className="muted wrap">{l.username}</span></span> },
  { id: "projects", header: "Projects that may pull", accessor: grantsText, searchable: true, grow: true, card: "line",
    render: (l) => (l.grants.length ? (
      <span className="rg-lines">
        {l.grants.slice(0, NAMED).map((g) => <span key={g.project_id} className="wrap">{g.project}: <code>{g.pull}</code></span>)}
        {l.grants.length > NAMED && <span className="muted">and {l.grants.length - NAMED} more</span>}
      </span>
    ) : <span className="muted">None yet</span>) },
  { id: "updated", header: "Updated", accessor: (l) => l.updated_at, sortable: true, priority: 2, render: (l) => <Time at={l.updated_at} relative /> },
  { id: "by", header: "By", accessor: (l) => l.updated_by, sortable: true, priority: 3, render: (l) => l.updated_by || <span className="muted">Unknown</span> },
];

/** Admin > Integrations > Registries. */
export function Registries() {
  const { data, error, reload } = useData<RegistryLogin[]>("/registries");
  const projects = useData<ProjectRow[]>("/projects");
  const [editing, setEditing] = useState<RegistryLogin | "new">();
  const [granting, setGranting] = useState<number>();
  const [deleting, setDeleting] = useState<RegistryLogin>();
  const action = useAction();
  if (!data || !projects.data) return <Loading error={error || projects.error} />;
  const add = () => setEditing("new");
  return (
    <>
      <Title aside={<button type="button" className="primary" onClick={add}>New login</button>}>Registries</Title>
      <p className="muted lead">
        Logins to Docker Hub, GitHub and other container registries, so that a build step can run a private image.
        A project pulls with a login only once you grant it here, and only on a runner that is limited to named projects.
        The token signs the pull and is never in a step's container.
      </p>
      <Alert>{error}</Alert>
      <DataTable tableKey="registry-logins" rows={data} rowId={(l) => String(l.id)} rowLabel={(l) => `${registryName(l.registry)} as ${l.username}`}
        columns={COLUMNS} noun={["login", "logins"]} noExport defaultSort={[{ id: "login", dir: "asc" }]}
        onRowClick={(l) => setGranting(l.id)}
        rowActions={(l) => [
          { id: "projects", label: "Projects", run: () => setGranting(l.id) },
          { id: "replace", label: "Replace", run: () => setEditing(l) },
          "divider",
          { id: "delete", label: "Delete", tone: "danger", run: () => { action.reset(); setDeleting(l); } },
        ]}
        emptyText="Add a login, then grant it to the projects whose steps run its private images."
        emptyAction={<button type="button" onClick={add}>Add the first login</button>} />
      {/* A login does nothing until a project has it, so a new one goes on to its projects. */}
      <LoginDialog open={!!editing} login={editing === "new" ? undefined : editing} onClose={() => setEditing(undefined)}
        onSaved={async (added) => { await reload(); setGranting(added); }} />
      <GrantsDialog login={data.find((l) => l.id === granting)} projects={projects.data} onClose={() => setGranting(undefined)} onChanged={reload} />
      <ConfirmDialog open={!!deleting} onClose={() => setDeleting(undefined)} title="Delete this login?" tone="danger" confirm="Delete" busy={action.busy} error={action.error}
        onConfirm={() => action.run(async () => {
          await api(`/registries/${deleting!.id}/delete`, {});
          setDeleting(undefined);
          await reload();
        })}>
        <p>
          {deleting && <>{registryName(deleting.registry)} as <strong>{deleting.username}</strong>. </>}
          Its projects pull without a login from then on, so their private images fail. This cannot be undone.
        </p>
      </ConfirmDialog>
    </>
  );
}

/** On a project's Secrets tab, for a maintainer: what its steps can pull with. Read-only. */
export function ProjectRegistries({ id }: { id: string }) {
  const { data, error } = useData<ProjectRegistry[]>(`/projects/${id}/registries`);
  return (
    <Section icon="lock" title="Registries">
      <Alert>{error}</Alert>
      {data && !data.length && <p className="muted">No registry login is granted to this project, so its steps pull public images only. An administrator grants one.</p>}
      {!!data?.length && (
        <>
          <ul className="rows">
            {data.map((r) => (
              <li key={r.registry} className="row rg-grant">
                <strong className="wrap">{registryName(r.registry)}</strong>
                <span className="muted wrap">as {r.username}</span>
                <span className="wrap">may pull <code>{r.pull}</code></span>
              </li>
            ))}
          </ul>
          <p className="muted">Anyone who can push to this repository can read these images. They are pulled only on a runner limited to named projects.</p>
        </>
      )}
    </Section>
  );
}
