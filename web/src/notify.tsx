// Notifications: the channels an admin sets up, and the choice a maintainer makes on a project.
// Where a channel sends to is write-only: the server never returns the Chat address, the SMTP
// password or the WhatsApp token, so the forms leave those fields empty and an empty field keeps
// what is stored. The one exception is moving a channel: an email channel to another server, a
// WhatsApp channel to another sending number. The secret is typed again then, and the server
// refuses the change otherwise.
import { type FormEvent, useMemo, useState } from "react";
import { api } from "./api";
import type { ProjectRow } from "./api";
import { type DataColumn, DataTable } from "./datatable";
import { ConfirmDialog, Dialog } from "./dialog";
import type { MenuEntry } from "./menu";
import { Icon } from "./icons";
import {
  type Channel, DEFAULT_LANGUAGE, type Kind, MAX_RECIPIENTS, TEMPLATE_PARAMETERS, TEMPLATE_TEXT,
  body, kindIcons, kinds, moved, problem,
} from "./notifylogic";
import { Select } from "./select";
import { Alert, Link, Loading, Title, useAction, useData } from "./ui";

type Tested = { ok: boolean; note: string; error: string };

/** The kinds of channel, as the dropdown lists them: the icon of each is the one the table and the project page use. */
export const kindOptions = (Object.keys(kinds) as Kind[]).map((value) => ({ value, label: kinds[value], icon: <Icon name={kindIcons[value]} /> }));
const outcomes = [
  ["success", "Succeeded"], ["failure", "Failed"], ["cancelled", "Cancelled"],
  ["timed_out", "Timed out"], ["lost", "Lost"],
] as const;
const rules = [
  ["all", "Every finish"],
  ["failures", "Failures only"],
  ["recovery", "Failures and the first success after one"],
] as const;

/** Who may connect the channel to a project: a maintainer, only where this says so. */
function Scope({ channel, projects }: { channel?: Channel; projects: ProjectRow[] }) {
  const [all, setAll] = useState(channel?.all_projects ?? false);
  return (
    <fieldset className="channel-scope">
      <legend>Which projects may use it</legend>
      <label className="check">
        <input type="checkbox" name="all_projects" checked={all} onChange={(e) => setAll(e.target.checked)} />
        Every project
      </label>
      {!all && (
        <>
          <p className="muted">Otherwise only the projects ticked here. An admin can always connect any project.</p>
          {projects.length === 0 && <p className="muted">There are no projects yet.</p>}
          {projects.map((p) => (
            <label className="check" key={p.id}>
              <input type="checkbox" name="project" value={p.id} defaultChecked={channel?.allowed.includes(p.id)} />
              {p.name}
            </label>
          ))}
        </>
      )}
    </fieldset>
  );
}

/** The template an admin registers in Meta, with the order of its parameters, and a button to copy it. */
function TemplateHelp({ open }: { open: boolean }) {
  const [copied, setCopied] = useState(false);
  // Only a secure page has a clipboard. Elsewhere the text is selected by hand.
  const clipboard = typeof navigator !== "undefined" ? navigator.clipboard : undefined;
  return (
    <details className="template-help" open={open}>
      <summary>The template to register in Meta</summary>
      <p className="muted">
        A business may start a conversation only with an approved template, so Flowgrid always sends one. In WhatsApp Manager,
        make a template in the Utility category with this body, and give an example for each of the four parameters.
      </p>
      <pre className="code"><code>{TEMPLATE_TEXT}</code></pre>
      <dl className="template-params">
        {TEMPLATE_PARAMETERS.map(([name, what]) => (
          <div key={name}><dt><code>{name}</code></dt><dd>{what}</dd></div>
        ))}
      </dl>
      {clipboard && (
        <button type="button" onClick={() => { void clipboard.writeText(TEMPLATE_TEXT).then(() => setCopied(true)); }}>
          <Icon name={copied ? "check_circle" : "copy"} />{copied ? "Copied" : "Copy the template"}
        </button>
      )}
      <p className="muted">Meta charges for each message, by its own price list. Anyone who is messaged must have agreed to it.</p>
    </details>
  );
}

export function Fields({ kind, channel, projects, again }: {
  kind: Kind; channel?: Channel; projects: ProjectRow[]; again?: boolean;
}) {
  const email = channel?.kind === "email" ? channel : undefined;
  const chat = channel?.kind === "chat" ? channel : undefined;
  const whatsapp = channel?.kind === "whatsapp" ? channel : undefined;
  const editing = Boolean(channel);
  return (
    <>
      <label>Name<input name="name" required maxLength={64} defaultValue={channel?.name} autoComplete="off" /></label>
      {kind === "whatsapp" ? (
        <>
          <div className="pair">
            <label>Phone number ID
              <input name="phone_number_id" required inputMode="numeric" pattern="[0-9]{5,24}" maxLength={24} autoComplete="off"
                defaultValue={whatsapp?.phone_number_id} placeholder="109876543210987" />
              <small>In Meta's WhatsApp API setup: the ID of the number that sends. It is not the phone number itself.</small>
            </label>
            <label>Access token
              <input name="access_token" type="password" required={!editing || again} maxLength={1024} autoComplete="new-password" />
              <small>{again
                ? "The phone number ID changed: type the token again."
                : editing ? "Stored, not shown. Leave empty to keep it."
                  : <>A system user's token with the <code>whatsapp_business_messaging</code> permission. Stored encrypted, not shown again.</>}</small>
            </label>
          </div>
          <div className="pair">
            <label>Template name
              <input name="template" required maxLength={512} pattern="[a-z0-9_]+" autoComplete="off"
                defaultValue={whatsapp?.template ?? "flowgrid_run_finished"} />
              <small>The approved template to send. It takes the four parameters below.</small>
            </label>
            <label>Template language
              <input name="language" required maxLength={8} pattern="[a-z]{2,3}(_[A-Z]{2})?" autoComplete="off"
                defaultValue={whatsapp?.language ?? DEFAULT_LANGUAGE} />
              <small>The code it was registered in, such as <code>en_US</code> or <code>pt_BR</code>.</small>
            </label>
          </div>
          <label>Recipients
            <textarea name="to" required rows={3} spellCheck={false} defaultValue={whatsapp?.to.join(", ")}
              placeholder="+919876543210, +14155552671" />
            <small>Up to {MAX_RECIPIENTS} numbers in international form: a plus sign, the country code, the number. Separate them with commas or new lines.</small>
          </label>
          <TemplateHelp open={!editing} />
        </>
      ) : kind === "chat" ? (
        <label>Webhook address
          <input name="webhook_url" type="password" required={!editing} maxLength={512} autoComplete="off"
            placeholder="https://chat.googleapis.com/v1/spaces/…" />
          <small>{editing
            ? <>Stored, and never shown again{chat?.hint && <>. It ends <code>{chat.hint}</code></>}. Leave empty to keep it.</>
            : <>In the space: Apps and integrations, Webhooks. Only <code>chat.googleapis.com</code> is accepted.</>}</small>
        </label>
      ) : (
        <>
          <div className="pair">
            <label>Mail server<input name="host" required maxLength={253} defaultValue={email?.host} autoComplete="off" placeholder="smtp.example.com" /></label>
            <label>Port<input name="port" type="number" required min={1} max={65535} defaultValue={email?.port ?? 587} /></label>
          </div>
          <div className="pair">
            <label>Encryption
              <Select name="tls" defaultValue={email?.tls ?? "starttls"} block options={[
                { value: "starttls", label: "STARTTLS, usually port 587" },
                { value: "tls", label: "TLS from the start, usually port 465" },
                { value: "none", label: "None, for a relay on this server only" },
              ]} />
            </label>
            <label>Username<input name="username" required maxLength={256} defaultValue={email?.username} autoComplete="off" /></label>
          </div>
          <label>Password
            <input name="password" type="password" required={!editing || again} maxLength={256} autoComplete="new-password" />
            <small>{again
              ? "The server, port, encryption, username or certificate changed: type the password again."
              : editing ? "Stored, and never shown again. Leave empty to keep it." : "Stored encrypted, and never shown again."}</small>
          </label>
          <label>Certificate authority, optional
            <textarea name="ca_pem" rows={3} maxLength={16384} defaultValue={email?.ca_pem} spellCheck={false}
              placeholder="-----BEGIN CERTIFICATE-----" />
            <small>For a mail server whose certificate a private authority signed. Paste the authority's certificate, not a key. Otherwise this host's own trusted authorities are used.</small>
          </label>
          <div className="pair">
            <label>From address<input name="from" type="email" required maxLength={254} defaultValue={email?.from} placeholder="ci@example.com" /></label>
            <label>Reply-to address, optional<input name="reply_to" type="email" maxLength={254} defaultValue={email?.reply_to} /></label>
          </div>
          <label>Recipients
            <input name="to" required defaultValue={email?.to.join(", ")} placeholder="dev@example.com, ops@example.com" />
            <small>Up to 10 addresses, separated by commas.</small>
          </label>
        </>
      )}
      <Scope channel={channel} projects={projects} />
    </>
  );
}

const state = (c: Channel) => (c.enabled ? "Enabled" : "Disabled");

/** The form of one channel, in a dialog: a new one (`channel` absent, the kind is chosen) or the edit of one. */
function ChannelDialog({ open, channel, projects, onClose, onSaved }: {
  open: boolean; channel?: Channel; projects: ProjectRow[]; onClose: () => void; onSaved: () => Promise<void>;
}) {
  const action = useAction();
  const [kind, setKind] = useState<Kind>("chat");
  const [again, setAgain] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [wrong, setWrong] = useState("");
  const shown = channel?.kind ?? kind;
  const close = () => { action.reset(); setAgain(false); setDirty(false); setWrong(""); onClose(); };
  return (
    <Dialog open={open} onClose={close} title={channel ? `Edit ${channel.name}` : "New channel"} size="lg" busy={action.busy} dirty={dirty} error={action.error || wrong}
      footer={<><button type="button" disabled={action.busy} onClick={close}>Cancel</button>
        <button type="submit" form="channel-form" className="primary" disabled={action.busy}>{action.busy ? "Saving…" : channel ? "Save changes" : "Add channel"}</button></>}>
      <form id="channel-form" className="stack channel-form" key={channel ? JSON.stringify(channel) : shown}
        onChange={(e: FormEvent<HTMLFormElement>) => {
          setDirty(true);
          setWrong("");
          if (channel) setAgain(moved(channel, new FormData(e.currentTarget)));
        }}
        onSubmit={(e) => {
          e.preventDefault();
          const data = new FormData(e.currentTarget);
          const wrongness = problem(shown, data);
          if (wrongness) { setWrong(wrongness); return; }
          action.run(async () => {
            await api(channel ? `/channels/${channel.id}` : "/channels", channel ? body(channel.kind, data) : { kind, ...body(kind, data) });
            await onSaved();
            close();
          });
        }}>
        {!channel && (
          <label>Kind
            <Select value={kind} onChange={(k) => setKind(k as Kind)} block options={kindOptions} />
          </label>
        )}
        <Fields kind={shown} channel={channel} projects={projects} again={again} />
      </form>
    </Dialog>
  );
}

/** Sends a sample message to a channel, shown as a finish of the chosen kind. */
function TestDialog({ channel, onClose }: { channel?: Channel; onClose: () => void }) {
  const action = useAction();
  const [outcome, setOutcome] = useState("success");
  const [result, setResult] = useState<Tested>();
  const close = () => { action.reset(); setResult(undefined); onClose(); };
  return (
    <Dialog open={!!channel} onClose={close} title={`Send a test to ${channel?.name ?? ""}`} size="sm" busy={action.busy}
      error={action.error || (result && !result.ok ? result.error : "")}
      footer={<><button type="button" disabled={action.busy} onClick={close}>Close</button>
        <button type="button" className="primary" disabled={action.busy} onClick={() => {
          setResult(undefined);
          action.run(async () => setResult(await api<Tested>(`/channels/${channel!.id}/test`, { outcome })));
        }}>{action.busy ? "Sending…" : "Send test notification"}</button></>}>
      <div className="stack">
        {channel?.kind === "whatsapp" && (
          <p className="muted">
            Sends the template <code>{channel.template}</code> ({channel.language}) to {channel.to.length} number{channel.to.length === 1 ? "" : "s"},
            with four parameters: the project, the run number, what happened and the link. Meta must have approved it with the text shown in the channel's
            settings, or it refuses. Meta charges for each message.
          </p>
        )}
        <label>Show it as
          <Select value={outcome} onChange={setOutcome} block options={outcomes.map(([value, label]) => ({ value, label }))} />
        </label>
        {result?.ok && <p className="notice" role="status">Sent. {result.note}</p>}
      </div>
    </Dialog>
  );
}

export function Notifications() {
  const { data, error, reload } = useData<Channel[]>("/channels", 10000);
  const projects = useData<ProjectRow[]>("/projects");
  const [editing, setEditing] = useState<Channel | "new" | null>(null);
  const [testing, setTesting] = useState<Channel>();
  const [deleting, setDeleting] = useState<Channel>();
  const action = useAction();
  const columns = useMemo<DataColumn<Channel>[]>(() => [
    { id: "name", header: "Channel", accessor: (c) => c.name, sortable: true, searchable: true, hideable: false, render: (c) => <strong className="wrap">{c.name}</strong> },
    { id: "kind", header: "Kind", card: "bare", accessor: (c) => kinds[c.kind], sortable: true, render: (c) => <span className="inline"><Icon name={kindIcons[c.kind]} />{kinds[c.kind]}</span>, filter: { type: "select", label: "Kind", options: kindOptions.map(({ label }) => ({ value: label, label })) } },
    { id: "status", header: "Status", card: "badge", accessor: state, sortable: true, filter: { type: "select", label: "Status", options: [{ value: "Enabled", label: "Enabled", dot: "ok" }, { value: "Disabled", label: "Disabled", dot: "bad" }] },
      render: (c) => (
        <span className="inline">
          <span className={c.enabled ? "badge on" : "badge off"}>{state(c)}</span>
          {c.failed > 0 && <span className="badge off">{c.failed} not delivered</span>}
          {c.dropped > 0 && <span className="badge off">{c.dropped} dropped</span>}
          {c.pending > 0 && <span className="muted">{c.pending} waiting</span>}
        </span>
      ) },
    { id: "projects", header: "Used by", accessor: (c) => c.projects, sortable: true, priority: 2, render: (c) => `${c.projects} project${c.projects === 1 ? "" : "s"}` },
  ], []);
  if (!data || !projects.data) return <Loading error={error || projects.error} />;
  const actions = (c: Channel): (MenuEntry | "divider")[] => [
    { id: "edit", label: "Edit", run: () => setEditing(c) },
    { id: "test", label: "Send a test", run: () => setTesting(c) },
    { id: "toggle", label: c.enabled ? "Disable" : "Enable", run: () => { void action.run(async () => { await api(`/channels/${c.id}`, { enabled: !c.enabled }); await reload(); }); } },
    "divider",
    { id: "delete", label: "Delete", tone: "danger", run: () => { action.reset(); setDeleting(c); } },
  ];
  const problems = data.filter((c) => c.dropped > 0 || c.last_error);
  return (
    <>
      <Title aside={<button type="button" className="primary" onClick={() => setEditing("new")}>New channel</button>}>Notifications</Title>
      <p className="muted lead">
        A channel gets a message when a run ends. Each project then chooses which channels it uses, and for which finishes, on its own page,
        but a maintainer can only choose a channel that is open to their project. Addresses, passwords and tokens are stored encrypted and are never shown again.
      </p>
      <Alert>{error}</Alert>
      {!deleting && <Alert>{action.error}</Alert>}
      {problems.map((c) => (
        <p key={c.id} className={c.dropped > 0 ? "alert channel-state" : "notice channel-state"} role={c.dropped > 0 ? "alert" : "status"}>
          <strong>{c.name}.</strong>{" "}
          {c.dropped > 0 && <>{c.dropped} message{c.dropped === 1 ? " was" : "s were"} dropped because 200 were already waiting to be sent. The channel is not accepting what it is sent. Fix the problem, or disable the channel. Saving a change starts the count again. </>}
          {c.last_error && <>Last problem: {c.last_error}.</>}
        </p>
      ))}
      <DataTable tableKey="notify-channels" rows={data} rowId={(c) => String(c.id)} rowLabel={(c) => c.name} columns={columns} noun={["channel", "channels"]}
        onRowClick={(c) => setEditing(c)} rowActions={actions} defaultSort={[{ id: "name", dir: "asc" }]}
        emptyText="Add a Google Chat space, a list of email recipients or WhatsApp numbers, and the projects that report to it."
        emptyAction={<button type="button" onClick={() => setEditing("new")}>Add the first channel</button>} />
      <ChannelDialog open={editing !== null} channel={editing && editing !== "new" ? editing : undefined} projects={projects.data}
        onClose={() => setEditing(null)} onSaved={reload} />
      <TestDialog channel={testing} onClose={() => setTesting(undefined)} />
      <ConfirmDialog open={!!deleting} onClose={() => setDeleting(undefined)} title={`Delete ${deleting?.name ?? ""}?`} tone="danger" confirm="Delete" busy={action.busy} error={action.error}
        onConfirm={() => action.run(async () => { await api(`/channels/${deleting!.id}/delete`, {}); setDeleting(undefined); await reload(); })}>
        <p>Projects stop using it and messages waiting for it are dropped.</p>
      </ConfirmDialog>
    </>
  );
}

type Choice = { id: number; name: string; kind: Kind; enabled: boolean; rule: string | null };

/** On the project page, for a maintainer or an admin. */
export function ProjectNotifications({ id, admin }: { id: string; admin: boolean }) {
  const { data, error, reload } = useData<Choice[]>(`/projects/${id}/notifications`);
  const action = useAction();
  if (!data) return error ? <Alert>{error}</Alert> : null;
  return (
    <>
      <h2>Notifications</h2>
      <Alert>{action.error || error}</Alert>
      {data.length === 0 ? (
        <p className="muted">
          No channel is open to this project. {admin
            ? <>Add one, or open one to it, in <Link to="/mgmt/integrations/notifications">Integrations, Notifications</Link>.</>
            : "Ask an admin to add Google Chat, email or WhatsApp, or to open one to this project."}
        </p>
      ) : (
        <>
          <p className="muted lead">
            When a run of this project ends, these channels are told.
            <em> Failures and the first success after one</em> compares runs of the same branch, tag or pull request by their number.
            If two runs overlap and both pass, only the one that finishes first is reported as the recovery.
          </p>
          <ul className="rows">
            {data.map((c) => (
              <li key={c.id} className="row notify">
                <strong>{c.name}</strong>
                <span className="muted inline"><Icon name={kindIcons[c.kind]} />{kinds[c.kind]}{!c.enabled && ", disabled"}</span>
                <Select value={c.rule ?? ""} disabled={action.busy} aria-label={`When ${c.name} is told about a run`}
                  onChange={(rule) => action.run(async () => {
                    await api(`/projects/${id}/notifications`, { channel_id: c.id, rule: rule || null });
                    await reload();
                  })}
                  options={[{ value: "", label: "Off" }, ...rules.map(([value, label]) => ({ value, label }))]} />
              </li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}
