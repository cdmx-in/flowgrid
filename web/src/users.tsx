// The admin portal's Users: a table you can search, filter, sort and export, a dialog to add someone, and a page for one person.
// The pieces are shared (datatable.tsx, dialog.tsx, menu.tsx, select.tsx, tabs.tsx).
import { type FormEvent, useId, useMemo, useState } from "react";
import { api, type Me, type ProjectRow, type User } from "./api";
import { sentence } from "./art";
import { type DataColumn, DataTable } from "./datatable";
import { ConfirmDialog, Dialog } from "./dialog";
import { useRemember } from "./entities";
import { BigNumber, Chip, EntityHeader, Fact, FactCard, FactGrid, FactList, LinkCard, Meta, ROLE_ICON, ROLE_TONE, When } from "./entity-ui";
import { Icon } from "./icons";
import type { MenuEntry } from "./menu";
import { asRole, summary } from "./roles";
import { buildQuery, parseQuery } from "./routes";
import { Select } from "./select";
import { Avatar } from "./shell";
import { SignIns, useIdentities } from "./sso-parts";
import { panelId, type TabItem, Tabs } from "./tabs";
import { Time } from "./timeview";
import { Alert, Empty, EntityLink, Link, Loading, navigate, Title, useAction, useData, useLocation, useQueryState } from "./ui";
import { displayName, fullName } from "./user";
import { addUserWhy, generatePassword, lengthMeter, nameProblem, NAME_MAX, passwordProblem, PASSWORD_MAX, emailProblem, EMAIL_MAX, userChanges, whyNot } from "./userlogic";

const ROLE_OPTIONS = [
  { value: "viewer", label: "Viewer", description: "Read the project, its runs and logs." },
  { value: "operator", label: "Operator", description: "Also start and cancel runs." },
  { value: "maintainer", label: "Maintainer", description: "Also change what the project runs." },
];
const projectIds = (u: User, all: ProjectRow[]) => (u.admin ? all.map((p) => String(p.id)) : u.access.map((a) => String(a.project_id)));
const NONE: ProjectRow[] = [];

const Tag = ({ tone, children }: { tone: "ok" | "bad" | "muted" | "violet"; children: string }) => <span className={`tag ${tone}`}>{children}</span>;

/** A password field: show or hide, generate, copy, and a meter that only knows the server's real rule (its length). */
function PasswordField({ value, onChange, label = "Password" }: { value: string; onChange: (v: string) => void; label?: string }) {
  const id = useId();
  const [show, setShow] = useState(false);
  const [copied, setCopied] = useState(false);
  const problem = value ? passwordProblem(value) : "";
  const level = lengthMeter(value);
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <div className="pw-row">
        <input id={id} type={show ? "text" : "password"} value={value} maxLength={PASSWORD_MAX} autoComplete="new-password" spellCheck={false}
          aria-describedby={`${id}-hint`} aria-invalid={!!problem} onChange={(e) => { onChange(e.target.value); setCopied(false); }} />
        <button type="button" aria-pressed={show} aria-label={show ? "Hide password" : "Show password"} onClick={() => setShow(!show)}>{show ? "Hide" : "Show"}</button>
        <button type="button" onClick={() => { onChange(generatePassword()); setShow(true); setCopied(false); }}>Generate</button>
        <button type="button" disabled={!value || !navigator.clipboard} onClick={() => navigator.clipboard.writeText(value).then(() => setCopied(true))}>{copied ? "Copied" : "Copy"}</button>
      </div>
      <div className="meter" aria-hidden="true">{[1, 2, 3, 4].map((n) => <span key={n} className={n <= level ? `on l${level}` : ""} />)}</div>
      <small id={`${id}-hint`} className={problem ? "bad" : ""}>{value.length} characters. {problem || (value ? "Long enough." : "12 characters or more.")}</small>
    </div>
  );
}

/** What the person is called. It may be left empty; a provider that sends one fills it in. */
function NameField({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const id = useId();
  const bad = nameProblem(value);
  return (
    <div className="field">
      <label htmlFor={id}>Name</label>
      <input id={id} data-autofocus value={value} maxLength={NAME_MAX * 2} autoComplete="off" spellCheck={false} aria-invalid={!!bad}
        aria-describedby={`${id}-hint`} onChange={(e) => onChange(e.target.value)} />
      <small id={`${id}-hint`} className={bad ? "bad" : ""}>{bad || "Optional."}</small>
    </div>
  );
}

/** The address a person logs in with. `problem` is said only once something is typed, or at once with `eager` (an edit). */
function EmailField({ value, onChange, problem, hint, eager }: { value: string; onChange: (v: string) => void; problem: string; hint: string; eager?: boolean }) {
  const id = useId();
  const bad = value || eager ? problem : "";
  return (
    <div className="field">
      <label htmlFor={id}>Email</label>
      <input id={id} type="email" value={value} maxLength={EMAIL_MAX + 8} autoComplete="off" spellCheck={false} aria-invalid={!!bad}
        aria-describedby={`${id}-hint`} onChange={(e) => onChange(e.target.value)} />
      <small id={`${id}-hint`} className={bad ? "bad" : ""}>{bad || hint}</small>
    </div>
  );
}

/** The password, once, with the way to hand it over. */
function Shown({ password }: { password: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="stack">
      <div className="command"><code>{password}</code>
        {navigator.clipboard && <button type="button" onClick={() => navigator.clipboard.writeText(password).then(() => setCopied(true))}>{copied ? "Copied" : "Copy"}</button>}
      </div>
      <p className="muted">Share this password securely. It will not be shown again.</p>
    </div>
  );
}

/** The projects a new user joins: a search and how many are chosen, over a list that fills the pane. A chosen one has its role. */
function ProjectPicker({ projects, grants, onGrant }: { projects: ProjectRow[]; grants: Record<number, string>; onGrant: (id: number, role: string | null) => void }) {
  const [query, setQuery] = useState("");
  const q = query.trim().toLocaleLowerCase();
  const shown = q ? projects.filter((p) => p.name.toLocaleLowerCase().includes(q)) : projects;
  const chosen = projects.filter((p) => p.id in grants).length;
  if (!projects.length) return <p className="muted">There are no projects yet. You can add this user to one later.</p>;
  return (
    <>
      <div className="picker-head">
        <p className="muted" role="status">{chosen} of {projects.length} selected</p>
        <input type="search" aria-label="Search projects" placeholder="Search projects" value={query} autoComplete="off" spellCheck={false}
          onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") e.preventDefault(); }} />
      </div>
      {shown.length === 0 ? <p className="muted">No project matches.</p> : (
        <ul className="picker-list">
          {shown.map((p) => (
            <li key={p.id} className={p.id in grants ? "grant on" : "grant"}>
              <label className="check"><input type="checkbox" checked={p.id in grants} onChange={(e) => onGrant(p.id, e.target.checked ? "viewer" : null)} /><span className="wrap">{p.name}</span></label>
              {p.id in grants && <Select size="sm" aria-label={`Role on ${p.name}`} value={grants[p.id]} options={ROLE_OPTIONS} onChange={(role) => onGrant(p.id, role)} />}
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

function AddUserDialog({ open, onClose, users, projects, onCreated }: {
  open: boolean; onClose: () => void; users: User[]; projects: ProjectRow[]; onCreated: (id: number) => Promise<void>;
}) {
  const blank = { name: "", email: "", password: "", admin: false, grants: {} as Record<number, string> };
  const [form, setForm] = useState(blank);
  const [made, setMade] = useState<{ email: string; password: string; note: string } | null>(null);
  const action = useAction();
  const heading = useId();
  const email = form.email.trim().toLowerCase();
  const problem = emailProblem(form.email, users.map((u) => u.email));
  const why = addUserWhy(form.name, form.email, form.password, users.map((u) => u.email));
  const dirty = !!(form.name || form.email || form.password || form.admin || Object.keys(form.grants).length);
  const close = () => { setForm(blank); setMade(null); action.reset(); onClose(); };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (why) return;
    action.run(async () => {
      const { id } = await api<{ id: number }>("/users", { email, name: form.name.trim() || undefined, password: form.password, admin: form.admin });
      const failed: string[] = [];
      for (const [pid, role] of Object.entries(form.admin ? {} : form.grants)) {
        try { await api(`/users/${id}/access`, { project_id: Number(pid), role }); } catch (err) { failed.push(`${projects.find((p) => p.id === Number(pid))?.name ?? pid}: ${(err as Error).message}`); }
      }
      await onCreated(id);
      setMade({ email, password: form.password, note: failed.length ? `The user was added, but access was refused for ${failed.join("; ")}.` : "" });
      setForm(blank);
    });
  };
  const setGrant = (id: number, role: string | null) => setForm((f) => {
    const grants = { ...f.grants };
    if (role) grants[id] = role; else delete grants[id];
    return { ...f, grants };
  });
  return (
    <Dialog open={open} onClose={close} title={made ? "User added" : "Add user"} size={made ? "md" : "xl"} busy={action.busy} dirty={dirty && !made} error={made ? "" : action.error}
      footer={made ? (
        <><button type="button" onClick={() => setMade(null)}>Add another</button><button type="button" className="primary" onClick={close}>Done</button></>
      ) : (
        <>
          {why && <p className="foot-why" id="add-user-why">{why}</p>}
          <button type="button" disabled={action.busy} onClick={close}>Cancel</button>
          <button type="submit" form="add-user" className="primary" disabled={!!why || action.busy} aria-describedby={why ? "add-user-why" : undefined}>{action.busy ? "Adding…" : "Add user"}</button>
        </>
      )}>
      {made ? (
        <div className="stack">
          <p><strong>{made.email}</strong> can now log in.</p>
          {made.note && <p className="notice">{made.note}</p>}
          <Shown password={made.password} />
        </div>
      ) : (
        <form id="add-user" className="panes" onSubmit={submit} noValidate>
          <div className="stack">
            <NameField value={form.name} onChange={(name) => setForm({ ...form, name })} />
            <EmailField value={form.email} onChange={(email) => setForm({ ...form, email })} problem={problem} hint="They log in with this address." />
            <PasswordField value={form.password} onChange={(password) => setForm({ ...form, password })} />
            <label className="check"><input type="checkbox" checked={form.admin} onChange={(e) => setForm({ ...form, admin: e.target.checked })} />Administrator of this server</label>
          </div>
          <section className="pane-side" aria-labelledby={heading}>
            <h3 id={heading}>Add to projects</h3>
            {form.admin
              ? <p className="notice">An administrator sees every project, so there is nothing to choose. They can also manage users, runners and integrations.</p>
              : <ProjectPicker projects={projects} grants={form.grants} onGrant={setGrant} />}
          </section>
        </form>
      )}
    </Dialog>
  );
}

function ResetDialog({ user, onClose, onDone }: { user: User | null; onClose: () => void; onDone: () => Promise<void> }) {
  const [password, setPassword] = useState("");
  const [revokeTokens, setRevokeTokens] = useState(true);
  const [done, setDone] = useState("");
  const action = useAction();
  const close = () => { setPassword(""); setDone(""); setRevokeTokens(true); action.reset(); onClose(); };
  return (
    <Dialog open={!!user} onClose={close} title={done ? "Password reset" : `Reset password for ${user ? displayName(user) : ""}`} size="md" busy={action.busy} dirty={!!password && !done} error={done ? "" : action.error}
      footer={done ? <button type="button" className="primary" onClick={close}>Done</button> : (
        <><button type="button" disabled={action.busy} onClick={close}>Cancel</button>
          <button type="submit" form="reset-password" className="primary" disabled={!!passwordProblem(password) || action.busy}>{action.busy ? "Saving…" : "Reset password"}</button></>
      )}>
      {done ? (
        <div className="stack"><p>The password of <strong>{user?.email}</strong> is changed. Their other sessions are signed out.</p><Shown password={done} /></div>
      ) : (
        <form id="reset-password" className="stack" noValidate onSubmit={(e) => { e.preventDefault(); action.run(async () => { await api(`/users/${user!.id}`, { password, revoke_tokens: revokeTokens }); await onDone(); setDone(password); setPassword(""); }); }}>
          <PasswordField value={password} onChange={setPassword} label="New password" />
          <label className="check"><input type="checkbox" checked={revokeTokens} onChange={(e) => setRevokeTokens(e.target.checked)} />Also revoke their API tokens</label>
        </form>
      )}
    </Dialog>
  );
}

/** Changes someone's name, and the address they log in with. Only what changed is sent. */
function EditDialog({ user, users, onClose, onDone }: { user: User | null; users: User[]; onClose: () => void; onDone: () => Promise<void> }) {
  const [typed, setTyped] = useState<{ name?: string; email?: string }>({});
  const action = useAction();
  const name = typed.name ?? user?.name ?? "";
  const email = typed.email ?? user?.email ?? "";
  const changes = user ? userChanges(user, name, email) : {};
  const changed = Object.keys(changes).length > 0;
  // An address that stays as it is was accepted once: it is not judged again, and does not stop a change of name.
  const problem = changes.email === undefined ? "" : emailProblem(email, users.filter((u) => u.id !== user?.id).map((u) => u.email));
  const ok = changed && !problem && !nameProblem(name);
  const close = () => { setTyped({}); action.reset(); onClose(); };
  return (
    <Dialog open={!!user} onClose={close} title="Edit user" size="sm" busy={action.busy} dirty={changed} error={action.error}
      footer={<><button type="button" disabled={action.busy} onClick={close}>Cancel</button>
        <button type="submit" form="edit-user" className="primary" disabled={!ok || action.busy}>{action.busy ? "Saving…" : "Save changes"}</button></>}>
      <form id="edit-user" className="stack" noValidate onSubmit={(e) => {
        e.preventDefault();
        if (!ok) return;
        action.run(async () => { await api(`/users/${user!.id}`, changes); await onDone(); close(); });
      }}>
        <NameField value={name} onChange={(name) => setTyped((t) => ({ ...t, name }))} />
        <EmailField value={email} onChange={(email) => setTyped((t) => ({ ...t, email }))} problem={problem} eager hint="They log in with this address." />
      </form>
    </Dialog>
  );
}

/** Who has which role on which project: change a role, take a project away, add one. */
function AccessDialog({ user, projects, onClose, onChanged }: { user: User | null; projects: ProjectRow[]; onClose: () => void; onChanged: () => Promise<void> }) {
  const action = useAction();
  const [pick, setPick] = useState({ project: "", role: "viewer" });
  const [remove, setRemove] = useState<{ project_id: number; project: string } | null>(null);
  const grant = (project_id: number, role: string | null) => action.run(async () => { await api(`/users/${user!.id}/access`, { project_id, role }); await onChanged(); });
  const free = projects.filter((p) => !user?.access.some((a) => a.project_id === p.id));
  const close = () => { action.reset(); onClose(); };
  return (
    <Dialog open={!!user} onClose={close} title={`Access of ${user ? displayName(user) : ""}`} size="md" busy={action.busy} error={action.error}
      footer={<button type="button" className="primary" disabled={action.busy} onClick={close}>Done</button>}>
      {user && (
        <div className="stack">
          {user.admin ? <p className="muted">Administrators can reach every project.</p> : (
            <>
              {user.access.length === 0 && <p className="muted">No projects yet.</p>}
              <ul className="plain">
                {user.access.map((a) => (
                  <li key={a.project_id} className="inline">
                    <span className="grow"><EntityLink type="project" id={a.project_id}>{a.project}</EntityLink></span>
                    <Select size="sm" aria-label={`Role on ${a.project}`} value={a.role} disabled={action.busy} options={ROLE_OPTIONS} onChange={(role) => grant(a.project_id, role)} />
                    <button type="button" className="danger" disabled={action.busy} onClick={() => setRemove(a)}>Remove</button>
                  </li>
                ))}
              </ul>
              <form className="inline" onSubmit={(e) => { e.preventDefault(); if (pick.project) { grant(Number(pick.project), pick.role); setPick({ ...pick, project: "" }); } }}>
                <span className="grow"><Select block searchable aria-label="Project" placeholder="Add a project…" value={pick.project} options={free.map((p) => ({ value: String(p.id), label: p.name }))} onChange={(project) => setPick({ ...pick, project })} /></span>
                <Select aria-label="Role" value={pick.role} options={ROLE_OPTIONS} onChange={(role) => setPick({ ...pick, role })} />
                <button type="submit" disabled={!pick.project || action.busy}>Grant</button>
              </form>
            </>
          )}
          <ConfirmDialog open={!!remove} onClose={() => setRemove(null)} title="Remove access" tone="danger" confirm="Remove" busy={action.busy}
            onConfirm={async () => { await grant(remove!.project_id, null); setRemove(null); }}>
            <p>Remove <strong>{fullName(user)}</strong> from <strong>{remove?.project}</strong>? They lose access at once.</p>
          </ConfirmDialog>
        </div>
      )}
    </Dialog>
  );
}

interface Ask { title: string; body: string; confirm: string; tone: "default" | "danger"; run: () => Promise<unknown> }
const roleAsk = (u: User, me: Me, change: (b: object) => Promise<unknown>): Ask => u.admin
  ? { title: "Remove admin", body: u.id === me.id ? "You are about to remove your own admin role. You will lose the admin portal, and only another admin can give it back." : `${fullName(u)} will no longer be able to manage the server.`, confirm: "Remove admin", tone: "danger", run: () => change({ admin: false }) }
  : { title: "Make admin", body: `${fullName(u)} will be able to do everything on this server, and to see every project.`, confirm: "Make admin", tone: "default", run: () => change({ admin: true }) };
const disableAsk = (u: User, change: (b: object) => Promise<unknown>): Ask => ({ title: "Disable user", body: `${fullName(u)} is signed out at once and cannot log in until they are enabled again.`, confirm: "Disable", tone: "danger", run: () => change({ disabled: true }) });

/** How a person gets in: a password, and the providers linked to them. A person with no password signs in through a provider only. */
const signIns = (u: User): string[] => (u.providers.length ? u.providers : ["Password"]);

/** The tabs of a person's page: each with its icon, and a count where there is one (the projects, the open sessions). */
const tabsOf = (u: User): TabItem[] => [
  { id: "overview", label: "Overview", icon: "user" },
  { id: "access", label: "Access", icon: "shield", count: u.admin ? "All" : u.access.length },
  { id: "sessions", label: "Sessions", icon: "monitor", count: u.sessions },
  { id: "activity", label: "Activity", icon: "history" },
];

/** One person, on a page of their own: /mgmt/users/:id. */
export function UserPage({ me, id }: { me: Me; id: string }) {
  const users = useData<User[]>("/users");
  const projects = useData<ProjectRow[]>("/projects");
  const { search } = useLocation();
  const [tab, setTab] = useQueryState("tab", "overview");
  const [reset, setReset] = useState(false);
  const [manage, setManage] = useState(false);
  const [editing, setEditing] = useState(false);
  const [asked, setAsked] = useState<Ask | null>(null);
  const action = useAction();
  const sso = useIdentities();
  const user = users.data?.find((u) => String(u.id) === id);
  useRemember("user", id, user && displayName(user));
  if (!users.data || !projects.data) return <Loading error={users.error || projects.error} status={users.status} />;
  const back = `/mgmt/users${/^\?[\w.~%,=&+*!'()-]{0,600}$/.test(parseQuery(search).from ?? "") ? parseQuery(search).from : ""}`;
  if (!user) {
    return (
      <>
        <Title>User not found</Title>
        <Empty title="No such user" action={<Link to={back} className="btn">Back to users</Link>}>There is no such user. They may have been removed.</Empty>
      </>
    );
  }
  const list = users.data;
  const who = displayName(user);
  const change = (body: object) => api(`/users/${user.id}`, body).then(() => users.reload());
  const ask = (a: Ask) => { action.reset(); setAsked(a); };
  const demote = whyNot("demote", user, me, list), disable = whyNot("disable", user, me, list);
  const tabs = tabsOf(user);
  const tabName = tabs.some((t) => t.id === tab) ? tab : "overview";
  const panel = (name: string) => ({ role: "tabpanel", id: panelId("user", name), "aria-labelledby": `user-tab-${name}`, tabIndex: 0, className: "ent-body" }) as const;
  const methods = signIns(user);
  const projectsText = user.admin ? "All projects" : user.access.length ? `${user.access.length} ${user.access.length === 1 ? "project" : "projects"}` : "";
  return (
    <>
      <EntityHeader back={{ to: back, label: "Back to users" }} tone={user.disabled ? "bad" : user.admin ? "violet" : "accent"}
        tile={<Avatar user={user} large />} title={who}
        chips={<>
          <Chip tone={user.admin ? "violet" : "muted"} icon={user.admin ? "shield_check" : "user"}>{user.admin ? "Admin" : "Member"}</Chip>
          <Chip tone={user.disabled ? "bad" : "ok"} icon={user.disabled ? "ban" : "check_circle"}>{user.disabled ? "Disabled" : "Active"}</Chip>
          {user.id === me.id && <Chip tone="accent" icon="user">You</Chip>}
        </>}
        summary={<>
          {user.name && <Meta icon="mail" title="Email">{user.email}</Meta>}
          <Meta icon="key" title="How they sign in">Signs in with {methods.join(", ")}</Meta>
          <Meta icon="clock">{user.last_login_at ? <>Last sign-in <Time at={user.last_login_at} relative /></> : "Never signed in"}</Meta>
          <Meta icon="calendar">{user.created_at ? <>Created <Time at={user.created_at} /></> : "Creation date not recorded"}</Meta>
        </>}
        actions={<>
          {user.disabled
            ? <button type="button" className="primary" disabled={action.busy} onClick={() => action.run(() => change({ disabled: false }))}><Icon name="play" />Enable</button>
            : <button type="button" className="primary" onClick={() => setManage(true)}><Icon name="shield" />Manage access</button>}
          <button type="button" onClick={() => setEditing(true)}><Icon name="pencil" />Edit user</button>
          <button type="button" onClick={() => setReset(true)}><Icon name="key" />Reset password</button>
          <button type="button" disabled={!!demote} title={demote || undefined} onClick={() => ask(roleAsk(user, me, change))}><Icon name={user.admin ? "shield_alert" : "shield_check"} />{user.admin ? "Remove admin" : "Make admin"}</button>
          {!user.disabled && <button type="button" className="danger" disabled={!!disable} title={disable || undefined} onClick={() => ask(disableAsk(user, change))}><Icon name="ban" />Disable</button>}
        </>}
        tabs={<Tabs prefix="user" label="About this user" tabs={tabs} value={tabName} onChange={setTab} />} />
      {!asked && action.error && <Alert>{action.error}</Alert>}
      {tabName === "overview" && (
        <div {...panel("overview")}>
          <FactGrid fill>
            <FactCard icon="user" tone="accent" title="Account">
              <FactList>
                <Fact label="Name" none="No name given">{user.name}</Fact>
                <Fact label="Email">{user.email}</Fact>
                <Fact label="Sign-in">{methods.map((m) => <Chip key={m} icon={m === "Password" ? "lock" : "plug"}>{m}</Chip>)}</Fact>
                <Fact label="Status">
                  <Chip tone={user.disabled ? "bad" : "ok"} icon={user.disabled ? "ban" : "check_circle"}>{user.disabled ? "Disabled" : "Active"}</Chip>
                  {user.disabled && <span className="ent-sub">Cannot log in</span>}
                </Fact>
              </FactList>
            </FactCard>
            <FactCard icon="shield" tone="violet" title="Access">
              <FactList>
                <Fact label="Role"><Chip tone={user.admin ? "violet" : "muted"} icon={user.admin ? "shield_check" : "user"}>{user.admin ? "Admin" : "Member"}</Chip></Fact>
                <Fact label="Projects" none="Not added to any project yet">{projectsText}</Fact>
              </FactList>
              <p className="ent-note">{user.admin ? "Can do everything, on every project." : "Reaches the projects they are added to, with the role given in each."}</p>
              {!user.admin && user.access.length > 0 && (
                <ul className="ent-list">{user.access.map((a) => <li key={a.project_id}><EntityLink type="project" id={a.project_id}>{a.project}</EntityLink></li>)}</ul>
              )}
            </FactCard>
            <FactCard icon="activity" tone="teal" title="Activity">
              <FactList>
                <Fact label="Created" none="Not recorded">{user.created_at ? <When at={user.created_at} /> : null}</Fact>
                <Fact label="Last sign-in" none="Never signed in">{user.last_login_at ? <When at={user.last_login_at} /> : null}</Fact>
                <Fact label="Sessions" none="No open sessions">{user.sessions ? `${user.sessions} open` : ""}</Fact>
              </FactList>
            </FactCard>
          </FactGrid>
        </div>
      )}
      {tabName === "access" && (
        <div {...panel("access")}>
          {user.admin ? (
            <FactGrid><FactCard icon="shield_check" tone="violet" title="Administrator"><p className="ent-note">Administrators can reach every project, so there are no roles to set one by one.</p></FactCard></FactGrid>
          ) : user.access.length === 0 ? (
            <Empty title="No projects yet" action={<button type="button" onClick={() => setManage(true)}>Manage access</button>}>{who} cannot see any project until they are added to one.</Empty>
          ) : (
            <>
              <div className="ent-toolbar">
                <p>{user.access.length} {user.access.length === 1 ? "project" : "projects"}, each with its own role.</p>
                <button type="button" onClick={() => setManage(true)}><Icon name="pencil" />Manage access</button>
              </div>
              <FactGrid>
                {user.access.map((a) => (
                  <FactCard key={a.project_id} icon="folder" tone={ROLE_TONE[a.role]} title={<EntityLink type="project" id={a.project_id}>{a.project}</EntityLink>}>
                    <FactList><Fact label="Role"><Chip tone={ROLE_TONE[a.role]} icon={ROLE_ICON[a.role]}>{sentence(a.role)}</Chip></Fact></FactList>
                    <p className="ent-note">{summary[asRole(a.role)]}</p>
                  </FactCard>
                ))}
              </FactGrid>
            </>
          )}
        </div>
      )}
      {tabName === "sessions" && (
        <div {...panel("sessions")}>
          <FactGrid fill>
            <FactCard icon="monitor" tone="warn" title="Open sessions">
              <BigNumber value={user.sessions} unit={user.sessions === 1 ? "session open now" : "sessions open now"} />
              <p className="ent-note">Disabling the account, or resetting the password, ends them all at once.</p>
            </FactCard>
            <FactCard icon="key" tone="accent" title="Sign-in">
              <FactList>
                <Fact label="Methods">{methods.map((m) => <Chip key={m} icon={m === "Password" ? "lock" : "plug"}>{m}</Chip>)}</Fact>
                <Fact label="Last sign-in" none="Never signed in">{user.last_login_at ? <When at={user.last_login_at} /> : null}</Fact>
              </FactList>
            </FactCard>
            <SignIns user={user} sso={sso} />
          </FactGrid>
        </div>
      )}
      {tabName === "activity" && (
        <div {...panel("activity")}>
          <FactGrid fill>
            <LinkCard to={`/mgmt/audit?target=user:${user.id}`} icon="shield_check" tone="rose" title={`What was done to ${who}`}>Sign-ins, role and access changes, password resets.</LinkCard>
            <LinkCard to={`/mgmt/audit?actor=user:${user.id}`} icon="pencil" tone="accent" title={`What ${who} did`}>Every change they made.</LinkCard>
            <LinkCard to={`/mgmt/activity?actor=user:${user.id}`} icon="activity" tone="teal" title="Their activity">What happened because of them: runs, runners and polling.</LinkCard>
          </FactGrid>
        </div>
      )}
      {/* Your own name and address are also in the top bar, which reads the session: load the page again. */}
      <EditDialog user={editing ? user : null} users={list} onClose={() => setEditing(false)}
        onDone={async () => { if (user.id === me.id) location.reload(); else await users.reload(); }} />
      <ResetDialog user={reset ? user : null} onClose={() => setReset(false)} onDone={users.reload} />
      <AccessDialog user={manage ? user : null} projects={projects.data} onClose={() => setManage(false)} onChanged={users.reload} />
      <ConfirmDialog open={!!asked} onClose={() => setAsked(null)} title={asked?.title ?? ""} tone={asked?.tone} confirm={asked?.confirm} busy={action.busy} error={action.error}
        onConfirm={() => action.run(async () => { await asked!.run(); setAsked(null); })}>
        <p>{asked?.body}</p>
      </ConfirmDialog>
    </>
  );
}

export function Users({ me }: { me: Me }) {
  const users = useData<User[]>("/users");
  const projects = useData<ProjectRow[]>("/projects");
  const [adding, setAdding] = useState(false);
  const [made, setMade] = useState("");
  const [reset, setReset] = useState<User | null>(null);
  const [asked, setAsked] = useState<Ask | null>(null);
  const [notice, setNotice] = useState("");
  const action = useAction();
  const { search } = useLocation();
  const all = projects.data ?? NONE;
  const providerNames = useMemo(() => [...new Set((users.data ?? []).flatMap((u) => u.providers))].sort(), [users.data]);
  const columns = useMemo<DataColumn<User>[]>(() => [
    { id: "user", header: "User", accessor: displayName, searchBy: (u) => [u.name, u.email], sortable: true, hideable: false,
      csvColumns: [{ header: "Name", value: (u) => u.name }, { header: "Email", value: (u) => u.email }],
      render: (u) => (
        <span className="who" title={fullName(u)}>
          <Avatar user={u} />
          <span className="who-text"><strong className="clip">{displayName(u)}</strong>{u.name && <span className="clip muted">{u.email}</span>}</span>
          {u.id === me.id && <span className="badge">You</span>}
        </span>
      ) },
    { id: "role", header: "Role", card: "bare", accessor: (u) => (u.admin ? "admin" : "member"), sortable: true,
      filter: { type: "select", label: "Role", options: [{ value: "admin", label: "Admin", dot: "violet" }, { value: "member", label: "Member", dot: "muted" }] },
      render: (u) => <Tag tone={u.admin ? "violet" : "muted"}>{u.admin ? "Admin" : "Member"}</Tag> },
    { id: "status", header: "Status", card: "badge", accessor: (u) => (u.disabled ? "disabled" : "active"), sortable: true,
      filter: { type: "select", label: "Status", options: [{ value: "active", label: "Active", dot: "ok" }, { value: "disabled", label: "Disabled", dot: "bad" }] },
      render: (u) => <Tag tone={u.disabled ? "bad" : "ok"}>{u.disabled ? "Disabled" : "Active"}</Tag> },
    { id: "signin", header: "Sign-in", accessor: signIns, priority: 2,
      filter: { type: "multi", label: "Sign-in", options: [{ value: "Password", label: "Password" }, ...providerNames.map((n) => ({ value: n, label: n }))] },
      render: (u) => signIns(u).join(", ") },
    { id: "projects", header: "Projects", accessor: (u) => projectIds(u, all), sortBy: (u) => (u.admin ? 1e6 : u.access.length), searchBy: (u) => (u.admin ? "all projects" : u.access.map((a) => a.project)), sortable: true, priority: 2,
      filter: { type: "select", label: "Project", options: all.map((p) => ({ value: String(p.id), label: p.name })) },
      render: (u) => u.admin ? <span className="muted">All projects</span>
        : u.access.length === 0 ? <span className="muted">None</span>
        : <span title={u.access.map((a) => `${a.project} (${a.role})`).join(", ")}>{u.access.length} {u.access.length === 1 ? "project" : "projects"}</span> },
    { id: "created", header: "Created", accessor: (u) => u.created_at ?? 0, sortable: true, priority: 3, defaultHidden: true, render: (u) => (u.created_at ? <Time at={u.created_at} /> : <span className="muted">Not recorded</span>) },
    { id: "last", header: "Last sign-in", accessor: (u) => u.last_login_at ?? 0, sortable: true, priority: 3, render: (u) => (u.last_login_at ? <Time at={u.last_login_at} relative /> : <span className="muted">Never</span>) },
    { id: "sessions", header: "Sessions", accessor: (u) => u.sessions, sortable: true, align: "end", priority: 3, defaultHidden: true },
  ], [all, me.id, providerNames]);
  if (!users.data || !projects.data) return <Loading error={users.error || projects.error} status={users.status} />;
  const list = users.data;
  const change = (u: User, body: object) => api(`/users/${u.id}`, body).then(() => users.reload());
  const ask = (a: Ask) => { action.reset(); setAsked(a); };
  const href = (u: User) => `/mgmt/users/${u.id}${buildQuery({ from: search })}`;

  const actions = (u: User): (MenuEntry | "divider")[] => {
    const demote = whyNot("demote", u, me, list), disable = whyNot("disable", u, me, list);
    return [
      { id: "view", label: "View details", run: () => navigate(href(u)) },
      { id: "access", label: "Manage access", run: () => navigate(`${href(u)}${href(u).includes("?") ? "&" : "?"}tab=access`) },
      { id: "reset", label: "Reset password", run: () => setReset(u) },
      "divider",
      { id: "role", label: u.admin ? "Remove admin" : "Make admin", disabled: u.admin ? demote : false, run: () => ask(roleAsk(u, me, (b) => change(u, b))) },
      u.disabled
        ? { id: "enable", label: "Enable", run: () => { action.run(() => change(u, { disabled: false })); } }
        : { id: "disable", label: "Disable", tone: "danger", disabled: disable, run: () => ask(disableAsk(u, (b) => change(u, b))) },
    ];
  };
  const bulk = (disabled: boolean) => (rows: User[]) => ask({
    title: disabled ? `Disable ${rows.length} users` : `Enable ${rows.length} users`,
    body: disabled ? "They are signed out at once and cannot log in until they are enabled again." : "They can log in again.",
    confirm: disabled ? "Disable" : "Enable", tone: disabled ? "danger" : "default",
    run: async () => {
      const refused: string[] = [];
      for (const u of rows.filter((r) => r.id !== me.id && r.disabled !== disabled)) {
        try { await api(`/users/${u.id}`, { disabled }); } catch (e) { refused.push(`${u.email}: ${(e as Error).message}`); }
      }
      await users.reload();
      if (refused.length) setNotice(`Refused by the server: ${refused.join("; ")}.`);
    },
  });
  return (
    <>
      <Title aside={<span className="inline"><span className="muted" aria-hidden="true">{list.length} {list.length === 1 ? "user" : "users"}</span><button type="button" className="primary" onClick={() => setAdding(true)}>Add user</button></span>}>Users</Title>
      {notice && <p className="notice" role="status">{notice} <button type="button" className="ghost" onClick={() => setNotice("")}>Dismiss</button></p>}
      {!asked && action.error && <Alert>{action.error}</Alert>}
      <DataTable tableKey="users" rows={list} rowId={(u) => String(u.id)} rowLabel={fullName} columns={columns} noun={["user", "users"]} csvName="flowgrid-users"
        error={users.error && !users.data ? users.error : undefined} onRetry={users.reload} highlightId={made} onHighlighted={() => setTimeout(() => setMade(""), 2600)}
        rowActions={actions} rowHref={href} selectable={(u) => u.id !== me.id} bulkActions={[{ id: "disable", label: "Disable", tone: "danger", run: bulk(true) }, { id: "enable", label: "Enable", run: bulk(false) }]}
        defaultSort={[{ id: "user", dir: "asc" }]}
        emptyText="Add the people who will log in, and give them the projects they work on."
        emptyAction={<button type="button" onClick={() => setAdding(true)}>Add the first user</button>} />
      <AddUserDialog open={adding} onClose={() => setAdding(false)} users={list} projects={all} onCreated={async (id) => { setMade(String(id)); await users.reload(); }} />
      <ResetDialog user={reset} onClose={() => setReset(null)} onDone={users.reload} />
      <ConfirmDialog open={!!asked} onClose={() => setAsked(null)} title={asked?.title ?? ""} tone={asked?.tone} confirm={asked?.confirm} busy={action.busy} error={action.error}
        onConfirm={() => action.run(async () => { await asked!.run(); setAsked(null); })}>
        <p>{asked?.body}</p>
      </ConfirmDialog>
    </>
  );
}
