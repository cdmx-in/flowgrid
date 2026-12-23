// Admin > Authentication > Single sign-on: the providers an admin has added, and the form for one.
import { type ReactNode, useMemo, useState } from "react";
import { api } from "./api";
import { type DataColumn, DataTable } from "./datatable";
import { ConfirmDialog, Dialog } from "./dialog";
import type { MenuEntry } from "./menu";
import { Select } from "./select";
import { type Kind, type Listing, type Provider, kindLabel, presetFor, presets, problem } from "./sso";
import { Mark } from "./sso-parts";
import { Alert, Loading, Title, useAction, useData } from "./ui";
import "./sso.css";

interface Form {
  kind: Kind; name: string; issuer: string; client_id: string; client_secret: string; scopes: string;
  domains: string; create_users: boolean; link_by_email: boolean; enabled: boolean;
}

const blank = (kind: Kind): Form => {
  const p = presetFor(kind);
  return { kind, name: p.name, issuer: p.issuer, client_id: "", client_secret: "", scopes: p.scopes, domains: "", create_users: false, link_by_email: false, enabled: true };
};

const fromProvider = (p: Provider): Form => ({
  kind: p.kind, name: p.name, issuer: p.issuer, client_id: p.client_id, client_secret: "", scopes: p.scopes,
  domains: p.domains, create_users: p.create_users, link_by_email: p.link_by_email, enabled: p.enabled,
});

function Copy({ text, what }: { text: string; what: string }) {
  const [done, setDone] = useState(false);
  return (
    <button type="button" aria-label={`Copy the ${what}`} onClick={() => {
      navigator.clipboard?.writeText(text).then(() => { setDone(true); setTimeout(() => setDone(false), 2000); }, () => {});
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

/** A provider, new or being changed, in a dialog. */
function ProviderDialog({ open, existing, listing, onClose, onSaved }: {
  open: boolean; existing?: Provider; listing: Listing; onClose: () => void; onSaved: () => Promise<void>;
}) {
  const [f, setF] = useState<Form>(() => (existing ? fromProvider(existing) : blank("google")));
  const action = useAction();
  const set = <K extends keyof Form>(key: K, value: Form[K]) => setF((old) => ({ ...old, [key]: value }));
  const preset = presetFor(f.kind);
  const wrong = problem(f);
  const close = () => { action.reset(); onClose(); };
  return (
    <Dialog open={open} onClose={close} title={existing ? `Edit ${existing.name}` : "Add a provider"} size="lg" busy={action.busy} error={action.error}
      dirty={open && JSON.stringify(f) !== JSON.stringify(existing ? fromProvider(existing) : blank("google"))}
      footer={<><button type="button" disabled={action.busy} onClick={close}>Cancel</button>
        <button type="submit" form="provider-form" className="primary" disabled={action.busy}>{existing ? "Save changes" : "Add provider"}</button></>}>
      <form id="provider-form" className="stack" noValidate onSubmit={(e) => {
        e.preventDefault();
        if (wrong) return action.run(async () => { throw new Error(wrong); });
        action.run(async () => {
          await api(existing ? `/sso/providers/${existing.id}` : "/sso/providers", { ...f, client_secret: f.client_secret || undefined });
          await onSaved();
          close();
        });
      }}>
        {!existing && (
          <label>Kind of provider
            <Select value={f.kind} block onChange={(kind) => setF({ ...blank(kind as Kind), client_id: f.client_id, client_secret: f.client_secret })}
              options={presets.map((p) => ({ value: p.kind, label: p.label }))} />
          </label>
        )}
        <div className="uris">
          <Address label="Redirect address" value={existing ? existing.redirect_uri : listing.next_redirect_uri}
            note="Register this at the provider first, to the letter. It is where the provider sends people back." />
          <Address label="Sign-out address" value={listing.post_logout_uri} note={existing ? signOut[existing.kind] : "Where the provider sends people after it has signed them out. Register it too, if the provider asks for one."} />
        </div>
        <p className="muted hint">{preset.hint}</p>
        <div className="pair">
          <label>Name<input value={f.name} onChange={(e) => set("name", e.target.value)} maxLength={40} autoComplete="off" />
            <small>Shown on the sign-in button.</small></label>
          <label>Issuer address<input value={f.issuer} onChange={(e) => set("issuer", e.target.value)} maxLength={256} autoComplete="off" inputMode="url" placeholder="https://idp.example.com" />
            <small>The provider's discovery document is at this address plus <code>/.well-known/openid-configuration</code>.</small></label>
          <label>Client ID<input value={f.client_id} onChange={(e) => set("client_id", e.target.value)} maxLength={256} autoComplete="off" /></label>
          <label>Client secret<input type="password" value={f.client_secret} onChange={(e) => set("client_secret", e.target.value)} maxLength={512} autoComplete="new-password"
            placeholder={existing?.has_secret ? "Set. Type to replace it" : ""} />
            <small>{existing?.has_secret ? "Stored encrypted and never shown again. Leave empty to keep it." : "Stored encrypted and never shown again. Empty for a public client."}</small></label>
          <label>Scopes<input value={f.scopes} onChange={(e) => set("scopes", e.target.value)} maxLength={200} autoComplete="off" />
            <small>Separated by spaces. <code>openid</code> is required, and <code>email</code> to learn the address.</small></label>
          <label>Allowed email domains<input value={f.domains} onChange={(e) => set("domains", e.target.value)} maxLength={400} autoComplete="off" placeholder="example.com" />
            <small>Empty allows any. With Google, the account must also belong to one of these Workspace domains.</small></label>
        </div>
        <div className="option">
          <label className="check"><input type="checkbox" checked={f.create_users} onChange={(e) => set("create_users", e.target.checked)} />Create users on first sign-in</label>
          <p>Off: only people who already have an account here, linked below, can sign in. On: anyone who passes the checks above gets an account with no password, no admin rights and no projects. An admin gives access afterwards.</p>
        </div>
        <div className="option risky">
          <label className="check"><input type="checkbox" checked={f.link_by_email} onChange={(e) => set("link_by_email", e.target.checked)} />Link to an existing user with the same verified email</label>
          <p className="caution">This trusts the provider. Anyone who can make the provider say they own an address signs in as the user with that address. Turn it on only for a provider that proves who owns each address. The address is the one you set on the user under Users, and the provider must call it verified. Admins are never linked this way, and neither is a user who already signs in through a provider.</p>
        </div>
        <div className="option">
          <label className="check"><input type="checkbox" checked={f.enabled} onChange={(e) => set("enabled", e.target.checked)} />Enabled</label>
          <p>Off keeps the settings, hides the button, refuses the sign-in, and ends the sessions this provider started.</p>
        </div>
      </form>
    </Dialog>
  );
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
      <p>MillGate reads the provider's discovery document and its signing keys.</p>
      {result && <p className={result.ok ? "notice" : "alert"} role="status">{result.message}</p>}
    </Dialog>
  );
}

export function SsoSettings() {
  const { data, error, reload } = useData<Listing>("/sso/providers");
  const [editing, setEditing] = useState<Provider | "new" | null>(null);
  const [checking, setChecking] = useState<Provider>();
  const [deleting, setDeleting] = useState<Provider>();
  const action = useAction();
  const columns = useMemo<DataColumn<Provider>[]>(() => [
    { id: "name", header: "Provider", accessor: (p) => p.name, sortable: true, searchable: true, hideable: false,
      render: (p) => <span className="inline"><span className="sso-mark"><Mark kind={p.kind} /></span><strong className="wrap">{p.name}</strong></span> },
    { id: "kind", header: "Kind", accessor: (p) => kindLabel(p.kind), sortable: true, priority: 2 },
    { id: "status", header: "Status", accessor: (p) => (p.enabled ? "Enabled" : "Disabled"), sortable: true,
      filter: { type: "select", label: "Status", options: [{ value: "Enabled", label: "Enabled" }, { value: "Disabled", label: "Disabled" }] },
      render: (p) => <span className={p.enabled ? "badge" : "badge off"}>{p.enabled ? "Enabled" : "Disabled"}</span> },
    { id: "linked", header: "Linked sign-ins", accessor: (p) => p.identities, sortable: true, priority: 2 },
  ], []);
  if (!data) return <Loading error={error} />;
  const actions = (p: Provider): (MenuEntry | "divider")[] => [
    { id: "edit", label: "Edit", run: () => setEditing(p) },
    { id: "check", label: "Check the provider", run: () => setChecking(p) },
    "divider",
    { id: "delete", label: "Delete", tone: "danger", run: () => { action.reset(); setDeleting(p); } },
  ];
  return (
    <>
      <Title aside={<button type="button" className="primary" onClick={() => setEditing("new")}>Add a provider</button>}>Single sign-on</Title>
      <p className="lead">People can sign in with an identity provider that speaks OpenID Connect, such as Google or AuthBridge. The admin password login stays, as the way in when a provider is down.</p>
      {data.unavailable && <p className="notice" role="status">{data.unavailable}</p>}
      <Alert>{error}</Alert>
      <DataTable tableKey="sso-providers" rows={data.providers} rowId={(p) => String(p.id)} rowLabel={(p) => p.name} columns={columns} noun={["provider", "providers"]}
        onRowClick={(p) => setEditing(p)} rowActions={actions} defaultSort={[{ id: "name", dir: "asc" }]}
        emptyText="Add Google, AuthBridge or another OpenID Connect provider, and a sign-in button appears on the login page."
        emptyAction={<button type="button" onClick={() => setEditing("new")}>Add the first provider</button>} />
      <ProviderDialog key={editing === "new" ? "new" : editing ? editing.id : "none"} open={editing !== null} existing={editing && editing !== "new" ? editing : undefined}
        listing={data} onClose={() => setEditing(null)} onSaved={reload} />
      <CheckDialog provider={checking} onClose={() => setChecking(undefined)} />
      <ConfirmDialog open={!!deleting} onClose={() => setDeleting(undefined)} title={`Delete ${deleting?.name ?? ""}?`} tone="danger" confirm="Delete" busy={action.busy} error={action.error}
        onConfirm={() => action.run(async () => { await api(`/sso/providers/${deleting!.id}/delete`, {}); setDeleting(undefined); await reload(); })}>
        <p>The {deleting?.identities} sign-in(s) linked to it are removed, and the sessions it started end. Users stay.</p>
      </ConfirmDialog>
    </>
  );
}
