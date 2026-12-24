// Admin > Authentication > Single sign-on: the providers an admin has added, and the page for one.
import { type ReactNode, useEffect, useMemo, useState } from "react";
import { api } from "./api";
import { type DataColumn, DataTable } from "./datatable";
import { ConfirmDialog, Dialog } from "./dialog";
import { useRemember } from "./entities";
import { copyText } from "./logbits";
import type { MenuEntry } from "./menu";
import { type Kind, type Listing, type Provider, kindLabel, presetFor, presets, problem } from "./sso";
import { Mark } from "./sso-parts";
import { Alert, Empty, Link, Loading, Title, go, guardLeaving, useAction, useData } from "./ui";
import "./tokens.css";
import "./sso.css";

interface Form {
  kind: Kind; name: string; issuer: string; client_id: string; client_secret: string; scopes: string;
  domains: string; allowed_groups: string; admin_groups: string; create_users: boolean; link_by_email: boolean; enabled: boolean;
}

const blank = (kind: Kind): Form => {
  const p = presetFor(kind);
  return { kind, name: p.name, issuer: p.issuer, client_id: "", client_secret: "", scopes: p.scopes, domains: "", allowed_groups: "", admin_groups: "", create_users: false, link_by_email: false, enabled: true };
};

const fromProvider = (p: Provider): Form => ({
  kind: p.kind, name: p.name, issuer: p.issuer, client_id: p.client_id, client_secret: "", scopes: p.scopes,
  domains: p.domains, allowed_groups: p.allowed_groups, admin_groups: p.admin_groups, create_users: p.create_users, link_by_email: p.link_by_email, enabled: p.enabled,
});

function Copy({ text, what }: { text: string; what: string }) {
  const [done, setDone] = useState(false);
  return (
    <button type="button" aria-label={`Copy the ${what}`} onClick={() => {
      void copyText(text).then((ok) => { if (ok) { setDone(true); setTimeout(() => setDone(false), 2000); } });
    }}>{done ? "Copied" : "Copy"}</button>
  );
}

function Address({ label, value, note }: { label: string; value: string | null; note: ReactNode }) {
  return (
    <div className="uri">
      <strong>{label}</strong>
      {value ? (
        <div className="uri-box"><code>{value}</code><Copy text={value} what={label.toLowerCase()} /></div>
      ) : <p className="muted">Not available until the server has an external URL.</p>}
      <small className="muted">{note}</small>
    </div>
  );
}

const signOut: Record<Kind, ReactNode> = {
  google: "Google has no sign-out of its own, so there is nothing to register.",
  authbridge: <>Register this in the application's <code>post_logout_redirect_uris</code>, which is a separate list from the redirect addresses.</>,
  generic: "If the provider has a sign-out, register this as a post-logout redirect address.",
};

const LIST = "/mgmt/auth/sso";

const kindText: Record<Kind, string> = {
  google: "Google accounts, personal or Workspace.",
  authbridge: "Your AuthBridge server.",
  generic: "Any other provider that speaks OpenID Connect.",
};

/** One numbered step of the form: what it is on the left, its fields on the right. */
function Step({ title, text, children }: { title: string; text: ReactNode; children: ReactNode }) {
  return (
    <section className="panel sso-step">
      <header><h2>{title}</h2><p>{text}</p></header>
      <div>{children}</div>
    </section>
  );
}

function ProviderForm({ existing, listing }: { existing?: Provider; listing: Listing }) {
  const [f, setF] = useState<Form>(() => (existing ? fromProvider(existing) : blank("google")));
  const action = useAction();
  const set = <K extends keyof Form>(key: K, value: Form[K]) => setF((old) => ({ ...old, [key]: value }));
  const preset = presetFor(f.kind);
  const groups = f.kind !== "google"; // Google sends no groups.
  // Choosing another kind alone is not unsaved work: a new form is compared with the blank one of its kind.
  const dirty = JSON.stringify(f) !== JSON.stringify(existing ? fromProvider(existing) : blank(f.kind));
  useEffect(() => guardLeaving(dirty), [dirty]);
  return (
    <>
      <Title>{existing ? `Edit ${existing.name}` : "Add a provider"}</Title>
      {listing.unavailable && <p className="notice" role="status">{listing.unavailable}</p>}
      <form className="sso-form" data-clean noValidate onSubmit={(e) => {
        e.preventDefault();
        action.run(async () => {
          const wrong = problem(f);
          if (wrong) throw new Error(wrong);
          await api(existing ? `/sso/providers/${existing.id}` : "/sso/providers", { ...f, client_secret: f.client_secret || undefined });
          guardLeaving(false);
          go(LIST);
        });
      }}>
        {!existing && (
          <Step title="Choose the provider" text="Who people will sign in with.">
            <div className="tk-choices sso-kinds" role="radiogroup" aria-label="Kind of provider">
              {presets.map((p) => (
                <label className="tk-choice" key={p.kind}>
                  <input type="radio" name="kind" checked={f.kind === p.kind}
                    onChange={() => setF({ ...blank(p.kind), client_id: f.client_id, client_secret: f.client_secret })} />
                  <strong><span className="sso-mark"><Mark kind={p.kind} /></span>{p.label}</strong>
                  <span>{kindText[p.kind]}</span>
                </label>
              ))}
            </div>
          </Step>
        )}
        <Step title={`Register Flowgrid with ${f.kind === "generic" ? "the provider" : preset.label}`} text={preset.hint}>
          <div className="uris">
            <Address label="Redirect address" value={existing ? existing.redirect_uri : listing.next_redirect_uri}
              note="Register this at the provider first, to the letter. It is where the provider sends people back." />
            <Address label="Sign-out address" value={listing.post_logout_uri} note={existing ? signOut[existing.kind] : "Where the provider sends people after it has signed them out. Register it too, if the provider asks for one."} />
          </div>
        </Step>
        <Step title="Enter its details" text="The client ID and secret it gave you, and how the button looks to people.">
          <div className="pair">
            <label>Client ID<input value={f.client_id} onChange={(e) => set("client_id", e.target.value)} maxLength={256} autoComplete="off" /></label>
            <label>Client secret<input type="password" value={f.client_secret} onChange={(e) => set("client_secret", e.target.value)} maxLength={512} autoComplete="new-password"
              placeholder={existing?.has_secret ? "Set. Type to replace it" : ""} />
              <small>{existing?.has_secret ? "Stored encrypted and never shown again. Leave empty to keep it." : "Stored encrypted and never shown again. Empty for a public client."}</small></label>
            <label>Name<input value={f.name} onChange={(e) => set("name", e.target.value)} maxLength={40} autoComplete="off" />
              <small>Shown on the sign-in button.</small></label>
            <label>Issuer address<input value={f.issuer} onChange={(e) => set("issuer", e.target.value)} maxLength={256} autoComplete="off" inputMode="url" placeholder="https://idp.example.com" />
              <small>The provider's discovery document is at this address plus <code>/.well-known/openid-configuration</code>.</small></label>
            <label>Scopes<input value={f.scopes} onChange={(e) => set("scopes", e.target.value)} maxLength={200} autoComplete="off" />
              <small>Separated by spaces. <code>openid</code> is required, and <code>email</code> to learn the address.</small></label>
            <label>Allowed email domains<input value={f.domains} onChange={(e) => set("domains", e.target.value)} maxLength={400} autoComplete="off" placeholder="example.com" />
              <small>Empty allows any. With Google, the account must also belong to one of these Workspace domains.</small></label>
          </div>
        </Step>
        <Step title="Choose who can sign in" text="What happens to a person the provider lets through.">
          {groups && (
            <div className="pair">
              <label>Allowed groups<input value={f.allowed_groups} onChange={(e) => set("allowed_groups", e.target.value)} maxLength={2600} autoComplete="off" placeholder="developers, ops" />
                <small>Comma separated. Empty allows any group.</small></label>
              <label>Admin groups<input value={f.admin_groups} onChange={(e) => set("admin_groups", e.target.value)} maxLength={2600} autoComplete="off" placeholder="platform-admins" />
                <small>Comma separated. Members are admins.</small></label>
            </div>
          )}
          <div className="option">
            <label className="check"><input type="checkbox" checked={f.create_users} onChange={(e) => set("create_users", e.target.checked)} />Create users on first sign-in</label>
            <p>Off: only people who already have an account here can sign in. On: anyone who passes the checks above gets an account with no password, {groups ? "no projects, and admin rights only through an admin group" : "no admin rights and no projects"}. An admin gives access to projects afterwards.</p>
          </div>
          <div className="option risky">
            <label className="check"><input type="checkbox" checked={f.link_by_email} onChange={(e) => set("link_by_email", e.target.checked)} />Link to an existing user with the same verified email</label>
            <p className="caution">This trusts the provider. Anyone who can make the provider say they own an address signs in as the user with that address. Turn it on only for a provider that proves who owns each address. The address is the user's email, as listed under Users, and the provider must call it verified. {groups ? "An admin is linked only if the provider puts them in an admin group" : "Admins are never linked this way"}, and a user who already signs in through a provider is never linked.</p>
          </div>
          <div className="option">
            <label className="check"><input type="checkbox" checked={f.enabled} onChange={(e) => set("enabled", e.target.checked)} />Enabled</label>
            <p>Off keeps the settings, hides the button, refuses the sign-in, and ends the sessions this provider started.</p>
          </div>
        </Step>
        <div className="sso-bar">
          <Alert>{action.error}</Alert>
          <Link to={LIST} className="btn">Cancel</Link>
          <button type="submit" className="primary" disabled={action.busy}>{existing ? "Save changes" : "Add provider"}</button>
        </div>
      </form>
    </>
  );
}

/** A provider, new or being changed, on a page of its own. */
export function SsoProviderPage({ id }: { id?: string }) {
  const { data, error } = useData<Listing>("/sso/providers");
  const existing = id ? data?.providers.find((p) => String(p.id) === id) : undefined;
  useRemember("provider", id, existing?.name);
  if (!data) return <Loading error={error} />;
  if (id && !existing) return <Empty title="No such provider" action={<Link to={LIST} className="btn">All providers</Link>} />;
  return <ProviderForm existing={existing} listing={data} />;
}

/** Asks the server to read the provider's discovery document, and says what it found. */
function CheckDialog({ provider, onClose }: { provider?: Provider; onClose: () => void }) {
  const action = useAction();
  const [result, setResult] = useState<{ ok: boolean; message: string }>();
  const close = () => { action.reset(); setResult(undefined); onClose(); };
  return (
    <Dialog open={!!provider} onClose={close} title={`Check ${provider?.name ?? ""}`} size="sm" busy={action.busy} error={action.error}
      footer={<><button type="button" disabled={action.busy} onClick={close}>Close</button>
        <button type="button" className="primary" disabled={action.busy} onClick={() => { setResult(undefined); action.run(async () => setResult(await api(`/sso/providers/${provider!.id}/check`, {}))); }}>
          {action.busy ? "Checking…" : "Check the provider"}</button></>}>
      <p>Flowgrid reads the provider's discovery document and its signing keys.</p>
      {result && <p className={result.ok ? "notice" : "alert"} role="status">{result.message}</p>}
    </Dialog>
  );
}

export function SsoSettings() {
  const { data, error, reload } = useData<Listing>("/sso/providers");
  const [checking, setChecking] = useState<Provider>();
  const [deleting, setDeleting] = useState<Provider>();
  const action = useAction();
  const columns = useMemo<DataColumn<Provider>[]>(() => [
    { id: "name", header: "Provider", accessor: (p) => p.name, sortable: true, searchable: true, hideable: false,
      render: (p) => <span className="inline"><span className="sso-mark"><Mark kind={p.kind} /></span><strong className="wrap">{p.name}</strong></span> },
    { id: "kind", header: "Kind", card: "bare", accessor: (p) => kindLabel(p.kind), sortable: true, priority: 2 },
    { id: "status", header: "Status", card: "badge", accessor: (p) => (p.enabled ? "Enabled" : "Disabled"), sortable: true,
      filter: { type: "select", label: "Status", options: [{ value: "Enabled", label: "Enabled", dot: "ok" }, { value: "Disabled", label: "Disabled", dot: "bad" }] },
      render: (p) => <span className={p.enabled ? "badge on" : "badge off"}>{p.enabled ? "Enabled" : "Disabled"}</span> },
    { id: "linked", header: "Linked sign-ins", accessor: (p) => p.identities, sortable: true, priority: 2 },
  ], []);
  if (!data) return <Loading error={error} />;
  const actions = (p: Provider): (MenuEntry | "divider")[] => [
    { id: "edit", label: "Edit", run: () => go(`${LIST}/${p.id}`) },
    { id: "check", label: "Check the provider", run: () => setChecking(p) },
    "divider",
    { id: "delete", label: "Delete", tone: "danger", run: () => { action.reset(); setDeleting(p); } },
  ];
  return (
    <>
      <Title aside={<Link to={`${LIST}/new`} className="btn primary">Add a provider</Link>}>Single sign-on</Title>
      <p className="lead">People can sign in with an identity provider that speaks OpenID Connect, such as Google or AuthBridge. Password sign-in can be turned off under <Link to="/mgmt/settings">Settings</Link>.</p>
      {data.unavailable && <p className="notice" role="status">{data.unavailable}</p>}
      <Alert>{error}</Alert>
      <DataTable tableKey="sso-providers" rows={data.providers} rowId={(p) => String(p.id)} rowLabel={(p) => p.name} columns={columns} noun={["provider", "providers"]}
        rowHref={(p) => `${LIST}/${p.id}`} rowActions={actions} defaultSort={[{ id: "name", dir: "asc" }]}
        emptyText="Add Google, AuthBridge or another OpenID Connect provider, and a sign-in button appears on the login page."
        emptyAction={<Link to={`${LIST}/new`} className="btn">Add the first provider</Link>} />
      <CheckDialog provider={checking} onClose={() => setChecking(undefined)} />
      <ConfirmDialog open={!!deleting} onClose={() => setDeleting(undefined)} title={`Delete ${deleting?.name ?? ""}?`} tone="danger" confirm="Delete" busy={action.busy} error={action.error}
        onConfirm={() => action.run(async () => { await api(`/sso/providers/${deleting!.id}/delete`, {}); setDeleting(undefined); await reload(); })}>
        <p>The {deleting?.identities} sign-in(s) linked to it are removed, and the sessions it started end. Users stay.</p>
      </ConfirmDialog>
    </>
  );
}
