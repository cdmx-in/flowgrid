// Settings: your account for everyone; users, GitHub and the audit log for admins.
// What is hidden here is also refused by the server.
import { type ReactNode, useState } from "react";
import { api, type AuditRow, type Me, type ProjectRow, type Role, type User } from "./api";
import { sentence } from "./art";
import { Alert, Empty, fields, Link, Loading, nth, Title, useAction, useData } from "./ui";

export function SettingsNav({ me, at }: { me: Me; at: "account" | "users" | "github" | "audit" }) {
  if (!me.admin) return null;
  const current = (name: string) => (at === name ? "page" : undefined);
  return (
    <nav className="tabs" aria-label="Settings">
      <Link to="/settings" aria-current={current("account")}>Account</Link>
      <Link to="/settings/users" aria-current={current("users")}>Users</Link>
      {/* A full load: only this page's policy lets the form reach github.com. */}
      <a href="/github" aria-current={current("github")}>GitHub</a>
      <Link to="/settings/audit" aria-current={current("audit")}>Audit</Link>
    </nav>
  );
}

const can: Record<Exclude<Role, "admin">, string> = {
  viewer: "Read the project, its runs and logs.",
  operator: "Also start and cancel runs.",
  maintainer: "Also change what the project runs.",
};

export function Account({ me }: { me: Me }) {
  const { data, error } = useData<ProjectRow[]>("/projects");
  const action = useAction();
  const [done, setDone] = useState(false);
  return (
    <>
      <Title>Settings</Title>
      <SettingsNav me={me} at="account" />
      <p className="meta">
        <span>Signed in as <code>{me.username}</code></span>
        <span className="badge">{me.admin ? "Admin" : "Member"}</span>
      </p>
      <h2>Your access</h2>
      <Alert>{error}</Alert>
      {me.admin ? <p className="muted">An admin can do everything, on every project.</p> : data && (
        data.length === 0 ? <Empty title="No projects yet">Ask an admin for access.</Empty> : (
          <ul className="rows">
            {data.map((p, i) => (
              <li key={p.id} style={nth(i)}>
                <Link to={`/projects/${p.id}`} className="row">
                  <strong>{p.name}</strong>
                  <span className="muted">{p.role !== "admin" && can[p.role]}</span>
                  <span className="badge">{sentence(p.role)}</span>
                </Link>
              </li>
            ))}
          </ul>
        )
      )}
      <h2>Password</h2>
      <form className="panel narrow" onSubmit={(e) => {
        const element = e.currentTarget;
        const form = fields(e);
        setDone(false);
        action.run(async () => { await api("/password", form); element.reset(); setDone(true); });
      }}>
        <Alert>{action.error}</Alert>
        {done && <p className="notice" role="status">Password changed. Your other sessions are signed out.</p>}
        <label>Current password<input name="current" type="password" required autoComplete="current-password" /></label>
        <label>New password<input name="new" type="password" required minLength={12} maxLength={256} autoComplete="new-password" />
          <small>12 characters or more.</small></label>
        <button className="primary" disabled={action.busy}>Change password</button>
      </form>
    </>
  );
}

function UserCard({ user, me, projects, reload }: { user: User; me: Me; projects: ProjectRow[]; reload: () => Promise<void> }) {
  const action = useAction();
  const post = (path: string, body: unknown) => action.run(async () => {
    await api(`/users/${user.id}${path}`, body);
    await reload();
  });
  const grant = (project_id: number, role: string | null) => post("/access", { project_id, role });
  const roles = Object.keys(can);
  return (
    <details className="card">
      <summary>
        <strong>{user.username}</strong>
        {user.id === me.id && <span className="muted">you</span>}
        {user.admin && <span className="badge">Admin</span>}
        {user.disabled && <span className="badge off">Disabled</span>}
        <span className="muted end">{user.admin ? "all projects" : `${user.access.length} project${user.access.length === 1 ? "" : "s"}`}</span>
      </summary>
      <div className="body">
        <Alert>{action.error}</Alert>
        <div className="actions start">
          <button disabled={action.busy} onClick={() => post("", { admin: !user.admin })}>
            {user.admin ? "Remove admin" : "Make admin"}
          </button>
          <button className={user.disabled ? "" : "danger"} disabled={action.busy} onClick={() => {
            if (user.disabled || confirm(`Disable ${user.username}? Their sessions end at once.`)) post("", { disabled: !user.disabled });
          }}>{user.disabled ? "Enable" : "Disable"}</button>
        </div>
        <form className="inline" onSubmit={(e) => {
          const element = e.currentTarget;
          const { password } = fields(e);
          post("", { password }).then(() => element.reset());
        }}>
          <input name="password" type="password" required minLength={12} maxLength={256} autoComplete="new-password"
            aria-label={`New password for ${user.username}`} placeholder="New password" />
          <button disabled={action.busy}>Reset password</button>
        </form>
        {!user.admin && (
          <>
            <h3>Project access</h3>
            {user.access.map((a) => (
              <div className="inline" key={a.project_id}>
                <span className="grow">{a.project}</span>
                <select value={a.role} disabled={action.busy} aria-label={`Role on ${a.project}`}
                  onChange={(e) => grant(a.project_id, e.target.value)}>
                  {roles.map((r) => <option key={r} value={r}>{sentence(r)}</option>)}
                </select>
                <button disabled={action.busy} onClick={() => grant(a.project_id, null)}>Remove</button>
              </div>
            ))}
            <form className="inline" onSubmit={(e) => {
              const { project, role } = fields(e);
              grant(Number(project), role!);
            }}>
              <select name="project" required aria-label="Project" className="grow" defaultValue="">
                <option value="" disabled>Add a project…</option>
                {projects.filter((p) => !user.access.some((a) => a.project_id === p.id))
                  .map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
              </select>
              <select name="role" aria-label="Role">
                {roles.map((r) => <option key={r} value={r}>{sentence(r)}</option>)}
              </select>
              <button disabled={action.busy}>Grant</button>
            </form>
          </>
        )}
      </div>
    </details>
  );
}

export function Users({ me }: { me: Me }) {
  const users = useData<User[]>("/users");
  const projects = useData<ProjectRow[]>("/projects");
  const action = useAction();
  if (!users.data || !projects.data) return <Loading error={users.error || projects.error} />;
  return (
    <>
      <Title>Settings</Title>
      <SettingsNav me={me} at="users" />
      <h2>New user</h2>
      <form className="panel" onSubmit={(e) => {
        const element = e.currentTarget;
        const { admin, ...form } = fields(e);
        action.run(async () => {
          await api("/users", { ...form, admin: admin === "on" });
          element.reset();
          await users.reload();
        });
      }}>
        <Alert>{action.error}</Alert>
        <div className="pair">
          <label>Username<input name="username" required maxLength={64} pattern="[a-z0-9._\-]+" autoComplete="off" />
            <small>a-z, 0-9, dot, dash, underscore.</small></label>
          <label>First password<input name="password" type="password" required minLength={12} maxLength={256} autoComplete="new-password" />
            <small>12 characters or more.</small></label>
        </div>
        <label className="check"><input name="admin" type="checkbox" />Admin of this server</label>
        <button className="primary" disabled={action.busy}>Add user</button>
      </form>
      <h2>Users</h2>
      {users.data.map((u) => <UserCard key={u.id} user={u} me={me} projects={projects.data!} reload={users.reload} />)}
    </>
  );
}

function row(a: AuditRow): ReactNode {
  const what = [a.user, a.project, a.runner].filter(Boolean).join(" · ");
  return (
    <li key={a.id} className="row audit">
      <time className="muted">{new Date(a.at * 1000).toLocaleString()}</time>
      <span className="wrap">{a.actor || "—"}</span>
      <span className="wrap">{sentence(a.action.replaceAll("_", " "))} <span className="muted">{what} {a.detail}</span></span>
    </li>
  );
}

export function Audit({ me }: { me: Me }) {
  const { data, error } = useData<AuditRow[]>("/audit");
  const [older, setOlder] = useState<AuditRow[]>([]);
  const [end, setEnd] = useState(false);
  const action = useAction();
  if (!data) return <Loading error={error} />;
  const all = [...data, ...older];
  return (
    <>
      <Title>Settings</Title>
      <SettingsNav me={me} at="audit" />
      <Alert>{action.error || error}</Alert>
      <ul className="rows">{all.map(row)}</ul>
      {!end && data.length === 100 && (
        <button disabled={action.busy} onClick={() => action.run(async () => {
          const more = await api<AuditRow[]>(`/audit?before=${all[all.length - 1]!.id}`);
          setOlder([...older, ...more]);
          if (more.length < 100) setEnd(true);
        })}>Load older</button>
      )}
    </>
  );
}
