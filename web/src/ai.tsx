// The admin's page of the AI assistant: one OpenAI-compatible endpoint. The stored key is never
// sent to the browser: an empty field keeps it, and a new address asks for it again.
import { useState } from "react";
import { formOf, type Saved } from "./ailogic";
import { api } from "./api";
import { Select } from "./select";
import { Alert, Loading, Title, useAction, useData } from "./ui";

interface Tested { ok: boolean; error: string; models: string[] }

function Form({ saved, onSaved }: { saved: Saved; onSaved: () => Promise<void> }) {
  const [form, setForm] = useState(() => formOf(saved));
  const [tested, setTested] = useState<Tested & { asked: string }>();
  const [done, setDone] = useState(false);
  const action = useAction();
  const set = (patch: Partial<typeof form>) => { setForm((f) => ({ ...f, ...patch })); setDone(false); };
  const { key_set } = saved;
  const moved = key_set && form.base_url.trim().replace(/\/+$/, "") !== saved.base_url;
  return (
    <form className="panel ai-form" onSubmit={(e) => {
      e.preventDefault();
      action.run(async () => {
        await api("/ai/settings", form);
        set({ key: "", remove_key: false });
        setDone(true);
        await onSaved();
      });
    }}>
      <Alert>{action.error}</Alert>
      <label>Address
        <input required type="url" maxLength={512} autoComplete="off" spellCheck={false} placeholder="https://llm.example.com/v1"
          value={form.base_url} onChange={(e) => { set({ base_url: e.target.value }); setTested(undefined); }} />
        <small>The base address of an OpenAI-compatible API, such as LiteLLM, vLLM, Ollama or a hosted one.</small>
      </label>
      <label className="check">
        <input type="checkbox" checked={form.allow_plain_http} onChange={(e) => set({ allow_plain_http: e.target.checked })} />
        Accept plain http: the key and the logs then travel unencrypted
      </label>
      <label>API key
        <input type="password" maxLength={1024} autoComplete="new-password" value={form.key}
          disabled={form.remove_key} onChange={(e) => set({ key: e.target.value })} />
        <small>{moved ? "The address changed: type the key again."
          : key_set ? "Stored, and never shown again. Leave empty to keep it."
            : "Leave empty for an endpoint that takes none. Stored encrypted, and never shown again."}</small>
      </label>
      {key_set && (
        <label className="check">
          <input type="checkbox" checked={form.remove_key} onChange={(e) => set({ remove_key: e.target.checked, key: "" })} />
          Remove the stored key
        </label>
      )}
      <label>Model
        <input maxLength={200} autoComplete="off" spellCheck={false} value={form.model} onChange={(e) => set({ model: e.target.value })} />
        <small>Its name as the endpoint knows it. Test the connection to choose from a list.</small>
      </label>
      {tested && tested.models.length > 0 && (
        <label>Models the endpoint lists
          <Select block value={tested.models.includes(form.model) ? form.model : ""} onChange={(model) => set({ model })}
            placeholder="Choose a model" options={tested.models.map((m) => ({ value: m, label: m }))} />
        </label>
      )}
      <label className="check">
        <input type="checkbox" checked={form.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
        Switch the assistant on
      </label>
      {tested && !action.busy && (tested.ok
        ? <p className="notice" role="status">{!form.model ? "Connected. Choose a model."
          : tested.asked === form.model ? "Connected, and the model answered." : "Connected. Test again to try this model."}</p>
        : <p className="alert" role="alert">{tested.error}</p>)}
      {done && <p className="notice" role="status">Saved.</p>}
      <div className="actions">
        <button type="button" disabled={action.busy || !form.base_url} onClick={() => action.run(async () => {
          setTested(undefined);
          setTested({ ...await api<Tested>("/ai/test", form), asked: form.model });
        })}>{action.busy ? "Working…" : "Test"}</button>
        <button type="submit" className="primary" disabled={action.busy}>Save</button>
      </div>
    </form>
  );
}

export function AiSettings() {
  const { data, error, reload } = useData<Saved>("/ai/settings");
  if (!data) return <Loading error={error} />;
  return (
    <>
      <Title>AI assistant</Title>
      <p className="lead">Explains why a run failed or was slow, when someone asks. It also gives an opinion on security check findings, unasked. It is off until you switch it on.</p>
      <p className="notice">
        A question sends redacted log excerpts, the step's script and pipeline changes to the endpoint you choose. A security finding sends the code around it.
        Redaction can miss a secret, and an answer can be wrong. A project can be left out under Edit project.
      </p>
      <Form saved={data} onSaved={reload} />
    </>
  );
}
