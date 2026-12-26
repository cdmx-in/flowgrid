// API tokens: yours (Account), and everyone's (the admin's). What is hidden here is also refused
// by the server: these pages only call routes that take a session.
import { useEffect, useState } from "react";
import { api, type Me, type User } from "./api";
import { ConfirmDialog, Dialog } from "./dialog";
import { Fact, FactList, type Tone } from "./entity-ui";
import { Icon } from "./icons";
import { FilterSelect } from "./select";
import { formatDate } from "./time";
import {
  ago, baseUrl, body, curlExample, expiryText, expiryTone, filterTokens, type Created, type Form, lastUsed, type Listing,
  type AdminListing, type ProjectRef, scopeText, type Scope, shown, type Shown, SOON_DAYS, tokenPrefix, type TokenRow, validate,
} from "./tokens";
import { Alert, Empty, Link, Loading, Title, useAction, useData } from "./ui";
import { displayName } from "./user";
import "./tokens.css";

const glyphs = {
  check: "M5 12.5 10 17.5 19 7.5",
  clock: "M12 7v5l3 2M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18",
  ban: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M5.6 5.6l12.8 12.8",
  eye: "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6",
  pencil: "M4 20l4-1 11-11-3-3L5 16l-1 4zM14 6l3 3",
  warn: "M12 3 2.5 20h19L12 3zM12 10v4M12 17.5v.01",
};
export const Glyph = ({ name }: { name: keyof typeof glyphs }) => (
  <svg viewBox="0 0 24 24" aria-hidden="true"><path d={glyphs[name]} /></svg>
);

const nowSeconds = () => Math.floor(Date.now() / 1000);
const date = formatDate;

/** Copies where the browser allows it, and by the old way where it does not (plain http beyond localhost). */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch { /* no clipboard in this context */ }
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.className = "sr";
  document.body.append(area);
  area.select();
  try { return document.execCommand("copy"); } catch { return false; } finally { area.remove(); }
}

export function CopyButton({ text, what }: { text: string; what: string }) {
  const [state, setState] = useState<"" | "done" | "failed">("");
  useEffect(() => {
    if (state !== "done") return;
    const timer = setTimeout(() => setState(""), 2500);
    return () => clearTimeout(timer);
  }, [state]);
  return (
    <>
      <button type="button" onClick={async () => setState((await copyText(text)) ? "done" : "failed")}>
        {state === "done" ? "Copied" : "Copy"}<span className="sr"> {what}</span>
      </button>
      {/* Always in the page, so that a screen reader hears the change. */}
      <span role="status" className={state === "failed" ? "tk-error" : "sr"}>
        {state === "done" ? `${what} copied to the clipboard` : state === "failed" ? "Could not copy. Select the text and copy it by hand." : ""}
      </span>
    </>
  );
}

export function Snippet({ code, label }: { code: string; label: string }) {
  return (
    <div className="tk-snippet">
      <span className="tk-label">{label}</span>
      <div className="tk-box">
        <pre tabIndex={0} aria-label={label}><code>{code}</code></pre>
        <CopyButton text={code} what={label} />
      </div>
    </div>
  );
}

const states: Record<Shown, { word: string; tone: string; glyph: keyof typeof glyphs; tile: Tone }> = {
  active: { word: "Active", tone: "tk-ok", glyph: "check", tile: "ok" },
  expiring: { word: "Expires soon", tone: "tk-warn", glyph: "clock", tile: "accent" },
  expired: { word: "Expired", tone: "tk-bad", glyph: "clock", tile: "bad" },
  revoked: { word: "Revoked", tone: "tk-off", glyph: "ban", tile: "muted" },
};

function StatePill({ state }: { state: Shown }) {
  const s = states[state];
  return <span className={"tk-pill " + s.tone}><Glyph name={s.glyph} />{s.word}</span>;
}

export function ScopePill({ scope }: { scope: Scope }) {
  return <span className={"tk-pill tk-" + scope}><Glyph name={scope === "read" ? "eye" : "pencil"} />{scope === "read" ? "Read" : "Read and write"}</span>;
}

/** One token, as the detail card of the pages: an icon tile in the colour of its state, the name, its pills, and its facts. */
function TokenCard({ t, now, admin, busy, onRevoke }: { t: TokenRow; now: number; admin: boolean; busy: boolean; onRevoke: () => void }) {
  const state = shown(t, now);
  const dead = state === "revoked" || state === "expired";
  const tone = expiryTone(t.expires_at, now);
  const from = t.last_used_address ? `from ${t.last_used_address}${t.last_used_location ? ` (${t.last_used_location})` : ""}` : "";
  const [asking, setAsking] = useState(false);
  return (
    <li className={`tk-card ent-t-${states[state].tile}`} data-dead={dead || undefined}>
      <div className="tk-top">
        <span className="ent-ico" aria-hidden="true"><Icon name="key" /></span>
        <div className="tk-id">
          <strong className="tk-name">{t.name}</strong>
          <code className="tk-prefix">{tokenPrefix(t.public_id)}</code>
        </div>
        <span className="tk-pills">
          <ScopePill scope={t.scope} />
          <StatePill state={state} />
        </span>
        {!dead && (
          <span className="tk-grow">
            <button type="button" className="danger" disabled={busy} onClick={() => setAsking(true)}>
              <Icon name="ban" />Revoke<span className="sr"> {t.name}</span>
            </button>
            <ConfirmDialog open={asking} title={`Revoke ${t.name}?`} tone="danger" confirm="Revoke" busy={busy} onClose={() => setAsking(false)}
              onConfirm={() => { setAsking(false); onRevoke(); }}>
              <p>Scripts that use this token stop at once. This cannot be undone.</p>
            </ConfirmDialog>
          </span>
        )}
      </div>
      <FactList cols>
        {admin && <Fact label="Owner" icon="user"><span title={t.owner}>{t.owner_name || t.owner}</span></Fact>}
        <Fact label="Projects" icon="folder">
          {t.all_projects ? (admin ? "Every project the owner can reach" : "All your projects") : t.projects.length === 0 ? (
            <span className="tk-tone-danger">None left. This token reaches nothing.</span>
          ) : (
            <ul className="tk-chips">{t.projects.map((p) => <li className="tk-chip" key={p.id}>{p.name}</li>)}</ul>
          )}
        </Fact>
        <Fact label="Created" icon="calendar">{date(t.created_at)}</Fact>
        <Fact label="Last used" icon="clock">
          <span title={from || undefined}>
            {lastUsed(t.last_used_at, now)}
            {from && <span className="sr"> {from}</span>}
          </span>
        </Fact>
        <Fact label="Expiry" icon="history">
          <span className={tone === "neutral" ? undefined : "tk-tone-" + tone}>
            {tone !== "neutral" && <Glyph name={tone === "danger" ? "clock" : "warn"} />}
            {t.revoked_at !== null && state === "revoked" ? `Revoked ${ago(t.revoked_at, now)}` : expiryText(t.expires_at, now)}
          </span>
          {t.expires_at !== null && state !== "revoked" && <small>{date(t.expires_at)}</small>}
        </Fact>
      </FactList>
    </li>
  );
}

export function Choice({ checked, onChange, name, title, text }: { checked: boolean; onChange: () => void; name: string; title: string; text?: string }) {
  return (
    <label className="tk-choice">
      <input type="radio" name={name} checked={checked} onChange={onChange} />
      <strong>{title}</strong>
      {text && <span>{text}</span>}
    </label>
  );
}

/**
 * Making a token, and then, once, seeing it: one dialog, as every other create flow and every
 * secret that is shown once (a runner's registration token). While the token is on the screen,
 * closing asks first.
 */
function TokenDialog({ open, listing, base, onClose, onMade }: { open: boolean; listing: Listing; base: string; onClose: () => void; onMade: () => Promise<void> }) {
  const { limits, projects } = listing;
  const fresh = (): Form => ({ name: "", scope: "read", days: limits.default_days, allProjects: true, projects: [], password: "" });
  const [form, setForm] = useState<Form>(fresh);
  const [tried, setTried] = useState(false);
  const [created, setCreated] = useState<Created | null>(null);
  const needsPassword = listing.proof === "password";
  const action = useAction();
  const problems = validate(form, limits, needsPassword);
  const show = (k: keyof Form) => tried && problems[k] ? <p className="tk-error" id={`tk-${k}-error`}>{problems[k]}</p> : null;
  const set = (change: Partial<Form>) => setForm({ ...form, ...change });
  const close = () => { setForm(fresh()); setTried(false); setCreated(null); action.reset(); onClose(); };
  return (
    <Dialog open={open} onClose={close} size="lg" title={created ? `Token created: ${created.name}` : "New API token"} busy={action.busy}
      dirty={!!created || form.name !== ""} error={action.error}
      footer={created ? (
        <><Link to="/help/api" className="btn">How to use the API</Link><button type="button" className="primary" onClick={close}>I have saved it</button></>
      ) : (
        <><button type="button" onClick={close} disabled={action.busy}>Cancel</button>
          <button type="submit" form="tk-new" className="primary" disabled={action.busy}>Create token</button></>
      )}>
      {created ? <Reveal token={created} base={base} /> : (
        <form id="tk-new" className="tk-form" noValidate aria-label="New API token" onSubmit={(e) => {
          e.preventDefault();
          setTried(true);
          if (Object.keys(problems).length > 0) return;
          action.run(async () => { setCreated(await api<Created>("/tokens", body(form))); await onMade(); });
        }}>
          <label>Name
            <input value={form.name} onChange={(e) => set({ name: e.target.value })} maxLength={64} autoComplete="off"
              aria-invalid={tried && !!problems.name} aria-describedby={tried && problems.name ? "tk-name-error" : undefined}
              placeholder="Deploy pipeline" />
            <small>What it is for, so that you know which to revoke later.</small>
            {show("name")}
          </label>
          <fieldset>
            <legend>What it may do</legend>
            <div className="tk-choices">
              {(["read", "write"] as const).map((scope) => (
                <Choice key={scope} name="scope" checked={form.scope === scope} onChange={() => set({ scope })}
                  title={scopeText[scope].title} text={scopeText[scope].text} />
              ))}
            </div>
            <p className="tk-hint">A token never does more than you can: your role in each project always applies, and a demotion applies at once.</p>
          </fieldset>
          <fieldset>
            <legend>Projects</legend>
            <div className="tk-choices">
              <Choice name="reach" checked={form.allProjects} onChange={() => set({ allProjects: true })} title="All projects I can access" />
              <Choice name="reach" checked={!form.allProjects} onChange={() => set({ allProjects: false })} title="Only the projects I choose" />
            </div>
            {!form.allProjects && (
              projects.length === 0 ? <p className="tk-hint">You have no projects to choose from.</p> : (
                <div className="tk-picker" role="group" aria-label="Projects this token may reach">
                  {projects.map((p: ProjectRef) => (
                    <label className="check" key={p.id}>
                      <input type="checkbox" checked={form.projects.includes(p.id)}
                        onChange={(e) => set({ projects: e.target.checked ? [...form.projects, p.id] : form.projects.filter((x) => x !== p.id) })} />
                      {p.name}
                    </label>
                  ))}
                </div>
              )
            )}
            {show("projects")}
          </fieldset>
          <fieldset>
            <legend>Expires after</legend>
            <div className="tk-presets">
              {limits.presets.map((days) => (
                <Choice key={days} name="days" checked={form.days === days} onChange={() => set({ days })}
                  title={days === limits.default_days ? `${days} days (default)` : `${days} days`} />
              ))}
              {limits.allow_no_expiry && <Choice name="days" checked={form.days === "never"} onChange={() => set({ days: "never" })} title="Never" />}
            </div>
            {form.days === "never" && <p className="tk-hint">A token that never expires is a standing key to your account. An admin allowed it. Revoke it when it is not needed.</p>}
            {show("days")}
          </fieldset>
          {needsPassword ? (
            <label>Your password
              <input type="password" value={form.password} onChange={(e) => set({ password: e.target.value })}
                autoComplete="current-password" maxLength={256}
                aria-invalid={tried && !!problems.password} aria-describedby={tried && problems.password ? "tk-password-error" : undefined} />
              <small>A token outlives your session, so making one asks for your password again.</small>
              {show("password")}
            </label>
          ) : !listing.recent && (
            <p className="notice" role="note">
              This account has no password. To make a token, sign in again first: a sign-in from the last 10 minutes is the proof.
            </p>
          )}
        </form>
      )}
    </Dialog>
  );
}

function Reveal({ token, base }: { token: Created; base: string }) {
  return (
    <div className="tk-reveal">
      <div className="tk-notice" role="alert">
        <Glyph name="warn" />
        <span>Copy it now. You will not see this token again. Anyone who has it can act as you, within its limits.</span>
      </div>
      <div className="tk-secret">
        <code>{token.token}</code>
        <CopyButton text={token.token} what="API token" />
      </div>
      <p className="muted">
        {token.scope === "read" ? "Read" : "Read and write"} · {token.all_projects ? "all your projects" : token.projects.map((p) => p.name).join(", ")} · {expiryText(token.expires_at, nowSeconds()).toLowerCase()}.
        Send it only as <code>Authorization: Bearer …</code>, never in a URL.
      </p>
      <Snippet label="Check it works" code={curlExample(base, token.token)} />
      <Snippet label="List your projects" code={curlExample(base, token.token, "/api/v1/projects")} />
    </div>
  );
}

function RevokeAll({ count, busy, run }: { count: number; busy: boolean; run: () => void }) {
  const [asking, setAsking] = useState(false);
  if (count === 0) return null;
  return (
    <>
      <button type="button" className="danger" disabled={busy} onClick={() => setAsking(true)}>Revoke all</button>
      <ConfirmDialog open={asking} title="Revoke all tokens?" tone="danger" confirm="Revoke all" busy={busy} onClose={() => setAsking(false)}
        onConfirm={() => { setAsking(false); run(); }}>
        <p>Revoke all {count} that work? Scripts using them stop at once.</p>
      </ConfirmDialog>
    </>
  );
}

/** Account, API tokens: yours. */
export function ApiTokens({ me }: { me: Me }) {
  const { data, error, reload } = useData<Listing>("/tokens");
  const [creating, setCreating] = useState(false);
  const action = useAction();
  if (!data) return <Loading error={error} />;
  const now = nowSeconds();
  const base = baseUrl(data.base_url, location.origin);
  const revoke = (t: TokenRow) => action.run(async () => { await api(`/tokens/${t.id}/revoke`, {}); await reload(); });
  const full = data.active >= data.limits.max_active;
  return (
    <>
      <Title aside={<button type="button" className="primary" disabled={full} onClick={() => setCreating(true)}>New token</button>}>API tokens</Title>
      <p className="tk-lead">
        A token lets a script or another system call the Flowgrid API as you, with no more access than you have. {" "}
        <Link to="/help/api">How to use the API</Link>.
        Changing your password ends your tokens too, unless you untick the box there. Use <em>Revoke all</em> if you think one has leaked.
      </p>
      <Alert>{action.error || error}</Alert>
      {full && <p className="notice">You have {data.limits.max_active} tokens that work, the most allowed. Revoke one to make another.</p>}
      <TokenDialog open={creating} listing={data} base={base} onClose={() => setCreating(false)} onMade={reload} />
      <div className="tk-head">
        <h2>Your tokens</h2>
        <span className="tk-tools">
          <span className="tk-count">{data.active} of {data.limits.max_active} in use</span>
          <RevokeAll count={data.active} busy={action.busy} run={() => action.run(async () => { await api("/tokens/revoke-all", {}); await reload(); })} />
        </span>
      </div>
      {data.tokens.length === 0 ? (
        <Empty title="No API tokens yet">Make one to call Flowgrid from a script, or to start a run from another CI system.</Empty>
      ) : (
        <ul className="tk-list">
          {data.tokens.map((t) => <TokenCard key={t.id} t={t} now={now} admin={false} busy={action.busy} onRevoke={() => revoke(t)} />)}
        </ul>
      )}
    </>
  );
}

const statuses: [string, string][] = [["", "Any status"], ["active", "Active"], ["expiring", `Expires within ${SOON_DAYS} days`], ["expired", "Expired"], ["revoked", "Revoked"]];

function AllTokens({ owner, status, text, users }: { owner: string; status: string; text: string; users: User[] }) {
  const query = new URLSearchParams({ limit: "50" });
  const user = users.find((u) => u.email === owner);
  if (user) query.set("user", String(user.id));
  if (status) query.set("state", status === "expiring" ? "active" : status);
  const first = useData<AdminListing>(`/admin/tokens?${query}`);
  const [more, setMore] = useState<TokenRow[]>([]);
  const [after, setAfter] = useState<string | null | undefined>(undefined);
  const action = useAction();
  if (!first.data) return <Loading error={first.error} />;
  const next = after === undefined ? first.data.next_cursor : after;
  const now = nowSeconds();
  const names = new Map(users.map((u) => [u.id, u.name]));
  const rows = [...first.data.tokens, ...more].map((t) => ({ ...t, owner_name: names.get(t.user_id) }));
  const all = filterTokens(rows, now, { shown: status === "expiring" ? "expiring" : undefined, text });
  return (
    <>
      <Alert>{action.error}</Alert>
      {all.length === 0 ? (owner || status || text
        ? <Empty title="No tokens match">Change the filters.</Empty>
        : <Empty title="No tokens yet">Nobody has made one.</Empty>) : (
        <ul className="tk-list">
          {all.map((t) => (
            <TokenCard key={t.id} t={t} now={now} admin busy={action.busy} onRevoke={() => action.run(async () => {
              await api(`/admin/tokens/${t.id}/revoke`, {});
              setMore([]);
              setAfter(undefined);
              await first.reload();
            })} />
          ))}
        </ul>
      )}
      {next && (
        <p><button type="button" disabled={action.busy} onClick={() => action.run(async () => {
          const page = await api<AdminListing>(`/admin/tokens?${query}&cursor=${encodeURIComponent(next)}`);
          setMore([...more, ...page.tokens]);
          setAfter(page.next_cursor);
        })}>Load more</button></p>
      )}
    </>
  );
}

/** The admin's view: every user's tokens, and the one instance setting. */
export function AdminTokens({ me }: { me: Me }) {
  const users = useData<User[]>("/users");
  const setting = useData<AdminListing>("/admin/tokens?limit=1");
  const [owner, setOwner] = useState("");
  const [status, setStatus] = useState("");
  const [text, setText] = useState("");
  const [asking, setAsking] = useState(false);
  const action = useAction();
  if (!users.data || !setting.data) return <Loading error={users.error || setting.error} />;
  const allowed = setting.data.allow_no_expiry;
  const change = (allow: boolean) => action.run(async () => {
    await api("/admin/api-settings", { allow_no_expiry: allow });
    setAsking(false);
    await setting.reload();
  });
  return (
    <>
      <Title>API tokens</Title>
      <p className="tk-lead">Every user's tokens. Revoking one stops it at once and is written to the audit log. The secret is never kept, so it cannot be shown.</p>
      <section className="panel tk-setting" aria-labelledby="tk-setting-title">
        <h3 id="tk-setting-title">Tokens without an expiry</h3>
        <p>
          Off by default. Every token must expire within 365 days. Turn this on to let people make tokens that never do. Turning it off again
          gives every token that never expires an expiry 30 days away. Both changes are audited.
        </p>
        <Alert>{action.error}</Alert>
        <label className="check">
          <input type="checkbox" checked={allowed} disabled={action.busy} onChange={(e) => e.target.checked ? change(true) : setAsking(true)} />
          Allow tokens that never expire
        </label>
        <ConfirmDialog open={asking} title="Turn off tokens without an expiry?" tone="danger" confirm="Turn it off" busy={action.busy} onClose={() => setAsking(false)}
          onConfirm={() => change(false)}>
          <p>Give every token without an end 30 days left?</p>
        </ConfirmDialog>
      </section>
      {/* Nothing to narrow until somebody has made a token. */}
      {setting.data.tokens.length > 0 && <form className="tk-filters" role="search" aria-label="Filter tokens" onSubmit={(e) => e.preventDefault()}>
        <FilterSelect label="Owner" allLabel="Everyone" value={owner} onChange={setOwner} options={users.data.map((u) => ({ value: u.email, label: displayName(u) }))} />
        <FilterSelect label="Status" allLabel="Any status" value={status} onChange={setStatus} options={statuses.filter(([value]) => value).map(([value, label]) => ({ value, label }))} />
        <input type="search" aria-label="Search tokens" value={text} onChange={(e) => setText(e.target.value)} placeholder="Search name, owner or id" />
      </form>}
      <AllTokens key={`${owner}|${status}`} owner={owner} status={status} text={text} users={users.data} />
    </>
  );
}

