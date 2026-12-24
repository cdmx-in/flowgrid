// A project's secrets: the names, where each may be used, and the ways to set, replace and delete one. A value is only
// typed here: no route returns it.
import { useState } from "react";
import { api, type Secret, type SecretRef } from "./api";
import { type DataColumn, DataTable } from "./datatable";
import { ConfirmDialog, Dialog } from "./dialog";
import { Section } from "./entity-ui";
import { Icon } from "./icons";
import { ProjectRegistries } from "./registries";
import { Select } from "./select";
import { Time } from "./timeview";
import { Choice } from "./tokenpages";
import { useAction, useData } from "./ui";

const KINDS = [{ value: "branch", label: "Branch" }, { value: "tag", label: "Tag" }];
const MAX_PATTERNS = 20;
const UNLIMITED = "Anyone who can push to this repository can read an unlimited secret.";

/** Where a secret may be used, in words. */
export const reachText = (only: SecretRef[]) => (only.length ? only.map((r) => `${r.kind} ${r.pattern}`).join(", ") : "Every branch, tag and pull request");

/** What the dialog holds. `reach` "": not chosen yet. */
export interface SecretForm { name: string; value: string; reach: "" | "every" | "only"; only: SecretRef[] }

/**
 * What is sent, or why nothing is. `url`: a project added by URL, which has no branches to limit to. "Only these" with no
 * pattern is refused here, because an empty list means every branch.
 */
export function secretBody(f: SecretForm, replace: boolean, url: boolean): string | { name: string; value: string; only: SecretRef[]; replace: boolean } {
  const name = f.name.trim();
  if (!/^[A-Z_][A-Z0-9_]{0,63}$/.test(name)) return "A name is up to 64 capital letters, digits and _, and does not start with a digit.";
  if (/^(CI|PATH|HOME)$|^(FLOWGRID_|FG_|GIT_)/.test(name)) return "That name is reserved: not CI, PATH or HOME, and nothing that starts with FLOWGRID_, FG_ or GIT_.";
  const size = new TextEncoder().encode(f.value).length;
  if (size < 8 || size > 16384) return "The value must be 8 bytes to 16 KiB.";
  if (f.value.includes("\0")) return "The value cannot hold a NUL character.";
  // The patterns of a limited secret, in a project that was since disconnected from its forge.
  if (url && replace && f.only.some((r) => r.pattern)) return "This secret is limited to branches or tags, which a project added by URL has not: delete it and add it again.";
  let only: SecretRef[] = [];
  if (!url) {
    if (!f.reach) return "Choose who may read it.";
    if (f.reach === "only") {
      only = f.only.map((r) => ({ kind: r.kind, pattern: r.pattern.trim() })).filter((r) => r.pattern);
      if (!only.length) return "Add at least one branch or tag.";
      if (only.length > MAX_PATTERNS) return `At most ${MAX_PATTERNS} branches and tags.`;
      if (new Set(only.map((r) => `${r.kind} ${r.pattern}`)).size < only.length) return "The same branch or tag is listed twice.";
    }
  }
  return { name, value: f.value, only, replace };
}

/** A new secret, or (`secret`) a new value and new limits for one. Nothing is filled in but the name and the patterns. */
export function SecretDialog({ id, url, open, secret, onClose, onSaved }: {
  id: string; url: boolean; open: boolean; secret?: Secret; onClose: () => void; onSaved: () => Promise<void>;
}) {
  const action = useAction();
  // Nothing typed yet: the form is made from the secret it is opened for.
  const [typed, setTyped] = useState<SecretForm>();
  const [wrong, setWrong] = useState("");
  const f: SecretForm = typed ?? { name: secret?.name ?? "", value: "", reach: "", only: secret?.only.length ? secret.only : [{ kind: "branch", pattern: "" }] };
  const set = (change: Partial<SecretForm>) => { setTyped({ ...f, ...change }); setWrong(""); };
  const setRow = (n: number, change: Partial<SecretRef>) => set({ only: f.only.map((r, i) => (i === n ? { ...r, ...change } : r)) });
  const close = () => { setTyped(undefined); setWrong(""); action.reset(); onClose(); };
  return (
    <Dialog open={open} onClose={close} size="lg" title={secret ? `Replace ${secret.name}` : "New secret"} busy={action.busy} dirty={!!typed} error={wrong || action.error}
      footer={<>
        <button type="button" disabled={action.busy} onClick={close}>Cancel</button>
        <button type="submit" form="secret-form" className="primary" disabled={action.busy}>{action.busy ? "Saving…" : secret ? "Replace secret" : "Add secret"}</button>
      </>}>
      <form id="secret-form" className="stack tk-form" noValidate onSubmit={(e) => {
        e.preventDefault();
        const body = secretBody(f, !!secret, url);
        if (typeof body === "string") return setWrong(body);
        action.run(async () => {
          await api(`/projects/${id}/secrets`, body);
          close();
          await onSaved();
        });
      }}>
        <label>Name
          <input value={f.name} readOnly={!!secret} required maxLength={64} placeholder="NPM_TOKEN" autoComplete="off" spellCheck={false} autoCapitalize="characters"
            onChange={(e) => set({ name: e.target.value })} />
          <small>Capital letters, digits and _. A step that lists it gets a variable of the same name.</small>
        </label>
        <label>Value
          <textarea value={f.value} required rows={4} data-autofocus={secret ? "" : undefined} autoComplete="off" spellCheck={false} autoCapitalize="off"
            onChange={(e) => set({ value: e.target.value })} />
          <small>{secret ? "The old value is not shown. Type the value again, also to change only who may read it." : "8 bytes to 16 KiB. Stored encrypted, and never shown again."}</small>
        </label>
        {url ? <p className="muted">{UNLIMITED}</p> : (
          <fieldset>
            <legend>Who may read it</legend>
            {secret && <p className="muted">Now: {reachText(secret.only)}.</p>}
            <div className="tk-choices">
              <Choice name="reach" checked={f.reach === "every"} onChange={() => set({ reach: "every" })} title="Every branch, tag and pull request of this repository" text={UNLIMITED} />
              <Choice name="reach" checked={f.reach === "only"} onChange={() => set({ reach: "only" })} title="Only these branches and tags"
                text="Tags limit nothing unless the forge protects them. Runs that get a limited secret use no cache." />
            </div>
          </fieldset>
        )}
        {!url && f.reach === "only" && (
          <fieldset className="pl-headers">
            <legend>Branches and tags</legend>
            <p className="muted pl-hint"><code>*</code> matches any text, such as <code>release/*</code>.</p>
            {f.only.map((r, n) => (
              <div className="pl-header" key={n}>
                <Select block aria-label={`Kind of pattern ${n + 1}`} options={KINDS} value={r.kind} onChange={(kind) => setRow(n, { kind: kind as SecretRef["kind"] })} />
                <input aria-label={`Pattern ${n + 1}`} value={r.pattern} maxLength={255} placeholder={r.kind === "tag" ? "v*" : "main"} spellCheck={false} autoCapitalize="off"
                  onChange={(e) => setRow(n, { pattern: e.target.value })} />
                <button type="button" className="pl-icon pl-remove" title="Remove" aria-label={`Remove pattern ${n + 1}`} disabled={f.only.length === 1}
                  onClick={() => set({ only: f.only.filter((_, i) => i !== n) })}><Icon name="trash" /></button>
              </div>
            ))}
            <button type="button" disabled={f.only.length >= MAX_PATTERNS} onClick={() => set({ only: [...f.only, { kind: "branch", pattern: "" }] })}><Icon name="plus" />Add branch or tag</button>
          </fieldset>
        )}
      </form>
    </Dialog>
  );
}

const COLUMNS: DataColumn<Secret>[] = [
  { id: "name", header: "Secret", accessor: (s) => s.name, sortable: true, searchable: true, hideable: false, render: (s) => <code className="wrap">{s.name}</code> },
  { id: "reach", header: "Who may read it", accessor: (s) => reachText(s.only), searchable: true, grow: true, card: "line", render: (s) => <span className="wrap">{reachText(s.only)}</span> },
  { id: "updated", header: "Updated", accessor: (s) => s.updated_at, sortable: true, render: (s) => <Time at={s.updated_at} relative /> },
  { id: "by", header: "By", accessor: (s) => s.updated_by, sortable: true, priority: 2, render: (s) => s.updated_by || <span className="muted">Unknown</span> },
];

/** The Secrets tab of a project, for a maintainer or an admin. */
export function ProjectSecrets({ id, url }: { id: string; url: boolean }) {
  const { data, error, reload } = useData<Secret[]>(`/projects/${id}/secrets`);
  const [editing, setEditing] = useState<Secret | "new">();
  const [deleting, setDeleting] = useState<Secret>();
  const action = useAction();
  const add = () => setEditing("new");
  return (
    <div className="stack">
      <Section icon="lock" title="Secrets" aside={<button type="button" onClick={add}><Icon name="plus" />Add secret</button>}>
        <DataTable tableKey="project-secrets" rows={data} rowId={(s) => s.name} columns={COLUMNS} noun={["secret", "secrets"]} error={error} onRetry={reload} noExport
          defaultSort={[{ id: "name", dir: "asc" }]}
          rowActions={(s) => [
            { id: "replace", label: "Replace", run: () => setEditing(s) },
            "divider",
            { id: "delete", label: "Delete", tone: "danger", run: () => { action.reset(); setDeleting(s); } },
          ]}
          emptyText="A build step that lists a secret gets it as a variable. Its value is stored encrypted and never shown again."
          emptyAction={<button type="button" onClick={add}>Add the first secret</button>} />
        <SecretDialog id={id} url={url} open={!!editing} secret={editing === "new" ? undefined : editing} onClose={() => setEditing(undefined)} onSaved={reload} />
        <ConfirmDialog open={!!deleting} onClose={() => setDeleting(undefined)} title={`Delete ${deleting?.name ?? ""}?`} tone="danger" confirm="Delete" busy={action.busy} error={action.error}
          onConfirm={() => action.run(async () => {
            await api(`/projects/${id}/secrets/${encodeURIComponent(deleting!.name)}/delete`, {});
            setDeleting(undefined);
            await reload();
          })}>
          <p>A step that lists it fails from then on. This cannot be undone.</p>
        </ConfirmDialog>
      </Section>
      <ProjectRegistries id={id} />
    </div>
  );
}
