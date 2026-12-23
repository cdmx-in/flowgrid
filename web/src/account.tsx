// Your account: profile, security (password, sessions), your access and your preferences.
// The sections are tabs held in the address after `#`, so that each can be linked to.
import { type ReactNode, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { api, type Me, type ProjectRow, type SessionInfo } from "./api";
import { setPrefs, setTheme, useTheme, usePrefs } from "./appearance";
import { Select } from "./select";
import { setTimePrefs } from "./time";
import { Time, useTimePrefs } from "./timeview";
import { describeAgent } from "./format";
import { type Role, asRole, explain, roleName } from "./roles";
import { PasswordForm } from "./settings";
import { hasPassword, signInLabel } from "./signin";
import { AmbientToggle } from "./ambient-toggle";
import { Alert, Empty, Link, Title, useAction, useData } from "./ui";
import { ConfirmAction, Failed, Section, Skel } from "./userui";
import { ROW_CHOICES, type ThemePref } from "./prefs";
import { Avatar } from "./shell";
import { displayName } from "./user";

const TABS = [["profile", "Profile"], ["security", "Security"], ["access", "Your access"], ["preferences", "Preferences"]] as const;
type Tab = (typeof TABS)[number][0];

const hashOf = () => location.hash.slice(1);
const watchHash = (f: () => void) => {
  addEventListener("hashchange", f);
  return () => removeEventListener("hashchange", f);
};

interface Linked { provider: string; email: string; last_login_at: number }

/** The single sign-on providers linked to the account: read-only, an admin links and unlinks. */
function LinkedSignIns() {
  const { data, error, reload } = useData<Linked[]>("/account/sign-ins");
  if (!data) return error ? <Failed what="your linked sign-ins" message={error} retry={reload} /> : <Skel className="skel-line wide" />;
  if (data.length === 0) return <p className="muted">No single sign-on provider is linked to your account.</p>;
  return (
    <ul className="ulist">
      {data.map((l) => (
        <li key={l.provider} className="ucard srow">
          <div className="srow-main">
            <h4 className="wrap">{l.provider}</h4>
            <dl className="srow-meta muted">
              <div><dt>Address</dt><dd>{l.email || "none from the provider"}</dd></div>
              <div><dt>Last signed in</dt><dd><Time at={l.last_login_at} relative /></dd></div>
            </dl>
          </div>
        </li>
      ))}
    </ul>
  );
}

function Profile({ me }: { me: Me }) {
  return (
    <>
      <Section id="profile" title="Profile">
        <div className="ucard">
          <div className="person">
            <Avatar user={me} large />
            <div><strong className="wrap">{displayName(me)}</strong>{me.name && <span className="muted wrap">{me.email}</span>}</div>
          </div>
          <dl className="kv">
            <dt>Name</dt><dd>{me.name || <span className="muted">Not set</span>}</dd>
            <dt>Email</dt><dd>{me.email}</dd>
            <dt>Role</dt><dd>{me.admin ? "Instance administrator" : "Member"}
              <small className="muted"> {me.admin ? "Admin in every project." : "Your role in each project is under Your access."}</small></dd>
            <dt>Instance admin</dt><dd>{me.admin ? "Yes" : "No"}</dd>
            <dt>How you sign in</dt><dd>{signInLabel(me)}</dd>
          </dl>
        </div>
        <p className="muted">These details are read-only. {hasPassword(me) ? <>You can change your password under <a href="#security">Security</a>.</> : "An administrator of this server can change your name and email."}</p>
      </Section>
      <Section id="linked" title="Linked sign-ins">
        <LinkedSignIns />
      </Section>
    </>
  );
}

function SessionRows({ rows, reload }: { rows: SessionInfo[]; reload: () => Promise<void> }) {
  const action = useAction();
  const [said, setSaid] = useState("");
  const others = rows.filter((r) => !r.current).length;
  const end = (r: SessionInfo) => action.run(async () => {
    setSaid("");
    await api(`/account/sessions/${r.id}/revoke`, {});
    // This one is logout: the page asks the server who it is, and finds nobody.
    if (r.current) return location.reload();
    await reload();
    setSaid("Signed out of that session.");
  });
  return (
    <>
      <Alert>{action.error}</Alert>
      <ul className="ulist">
        {rows.map((r) => (
          <li key={r.id} className="ucard srow">
            <div className="srow-main">
              <h4 className="wrap">{describeAgent(r.user_agent)} {r.current && <span className="badge">This device</span>}</h4>
              <dl className="srow-meta muted">
                <div><dt>Address</dt><dd>{r.address || "unknown"}</dd></div>
                <div><dt>Signed in</dt><dd><Time at={r.created_at} relative /></dd></div>
                <div><dt>Last active</dt><dd><Time at={r.last_seen_at} relative /></dd></div>
                <div><dt>Expires</dt><dd><Time at={r.expires_at} /></dd></div>
              </dl>
            </div>
            <button type="button" disabled={action.busy} aria-label={`Sign out ${r.current ? "this device" : describeAgent(r.user_agent)}`} onClick={() => end(r)}>Sign out</button>
          </li>
        ))}
      </ul>
      {said && <p className="notice" role="status">{said}</p>}
      {others > 0 && (
        <ConfirmAction label="Sign out all other sessions" confirm="Yes, sign them out" busy={action.busy}
          question={`Sign out ${others} other session${others === 1 ? "" : "s"}? Each will need to log in again.`}
          onConfirm={() => action.run(async () => {
            const done = await api<{ revoked: number }>("/account/sessions/revoke_others", {});
            await reload();
            setSaid(`Signed out ${done.revoked} other session${done.revoked === 1 ? "" : "s"}.`);
          })} />
      )}
    </>
  );
}

function Sessions({ sessions: { data, error, reload } }: { sessions: ReturnType<typeof useData<SessionInfo[]>> }) {
  return (
    <Section id="sessions" title="Active sessions">
      <p className="muted">Where you are signed in now. A session ends 12 hours after it starts, or when you sign out.</p>
      {!data ? (
        error ? <Failed what="your sessions" message={error} retry={reload} />
          : <ul className="ulist" role="status" aria-label="Loading sessions">{[0, 1].map((i) => <li key={i} className="ucard"><Skel className="skel-line" /><Skel className="skel-line short" /></li>)}</ul>
      ) : <SessionRows rows={data} reload={async () => { await reload(); }} />}
    </Section>
  );
}

function Security({ me }: { me: Me }) {
  const sessions = useData<SessionInfo[]>("/account/sessions");
  return (
    <>
      <Section id="password" title="Password">
        {/* A new password ends every other session and starts this one afresh: ask again. */}
        {hasPassword(me) ? <PasswordForm onChanged={() => void sessions.reload()} /> : (
          <p className="notice">You sign in with single sign-on{me.sso_provider ? <> ({me.sso_provider})</> : null} and have no password here, so there is none to change.</p>
        )}
      </Section>
      <Sessions sessions={sessions} />
      <Section id="tokens" title="API tokens">
        <p>Tokens let a script or a tool act as you without your password. <Link to="/account/tokens">Manage your API tokens</Link>.</p>
      </Section>
    </>
  );
}

function Access({ me }: { me: Me }) {
  const { data, error, reload } = useData<ProjectRow[]>("/projects");
  const prefs = usePrefs();
  const [shown, setShown] = useState(0);
  if (!data) return error ? <Failed what="your projects" message={error} retry={reload} /> : <Skel className="skel-line wide" />;
  const limit = Math.max(shown, prefs.rows);
  const rows = data.slice(0, limit);
  return (
    <Section id="access" title="Your access" aside={<span className="muted">{data.length} project{data.length === 1 ? "" : "s"}</span>}>
      {me.admin && <p className="notice">You are an instance administrator: you are an admin in every project, which includes everything below.</p>}
      {data.length === 0 ? <Empty title="You are not a member of any project yet">Ask an administrator to add you.</Empty> : (
        <ul className="ulist">
          {rows.map((p) => <AccessRow key={p.id} p={p} />)}
        </ul>
      )}
      {data.length > limit && (
        <button type="button" onClick={() => setShown(limit + prefs.rows)}>Show {Math.min(prefs.rows, data.length - limit)} more of {data.length - limit}</button>
      )}
    </Section>
  );
}

function AccessRow({ p }: { p: ProjectRow }) {
  const role: Role = asRole(p.role);
  const { can, cannot } = explain(role);
  return (
    <li className="ucard arow">
      <div className="arow-top">
        <h3 className="wrap"><Link to={`/projects/${p.id}`}>{p.name}</Link></h3>
        <span className="badge">{roleName[role]}</span>
      </div>
      <p>You can {can.join("; ")}.</p>
      {cannot.length > 0 && <p className="muted">You cannot {cannot.join("; ")}.</p>}
    </li>
  );
}

const THEMES: [ThemePref, string][] = [["system", "Same as the system"], ["light", "Light"], ["dark", "Dark"]];

function Preferences() {
  const { pref } = useTheme();
  const prefs = usePrefs();
  const times = useTimePrefs();
  const now = Math.floor(Date.now() / 1000);
  return (
    <Section id="preferences" title="Preferences">
      <p className="muted">Kept in this browser only. They are not sent to the server, and do not follow you to another browser.</p>
      <fieldset className="ucard fs">
        <legend>Theme</legend>
        {THEMES.map(([value, label]) => (
          <label key={value} className="check"><input type="radio" name="theme" checked={pref === value} onChange={() => setTheme(value)} />{label}</label>
        ))}
        <small className="muted">The quick theme button changes this same setting.</small>
      </fieldset>
      <fieldset className="ucard fs">
        <legend>Time zone for dates and times</legend>
        {([["local", "Your own time zone"], ["utc", "UTC"]] as const).map(([value, label]) => (
          <label key={value} className="check"><input type="radio" name="zone" checked={times.zone === value} onChange={() => setTimePrefs({ zone: value })} />{label}</label>
        ))}
      </fieldset>
      <fieldset className="ucard fs">
        <legend>How times look</legend>
        <label className="check"><input type="checkbox" checked={times.relative} onChange={(e) => setTimePrefs({ relative: e.target.checked })} />
          Relative, such as “3 hours ago”. Off shows the date and time.</label>
        <small className="muted">Example: <Time at={now - 3 * 3600 - 120} relative />. Hover a time to see the exact moment.</small>
      </fieldset>
      <fieldset className="ucard fs">
        <legend>Background</legend>
        <AmbientToggle />
      </fieldset>
      <fieldset className="ucard fs">
        <legend>Rows per page</legend>
        <label>How many rows a long list shows before “Show more”
          <Select value={String(prefs.rows)} onChange={(v) => setPrefs({ rows: Number(v) })}
            options={ROW_CHOICES.map((n) => ({ value: String(n), label: String(n) }))} />
        </label>
      </fieldset>
    </Section>
  );
}

export function Account({ me }: { me: Me }) {
  const hash = useSyncExternalStore(watchHash, hashOf, () => "");
  const tab: Tab = TABS.find(([id]) => id === hash)?.[0] ?? "profile";
  const body = useRef<HTMLDivElement>(null);
  const first = useRef(true);
  // After the first draw, a new section takes the keyboard to its start.
  useEffect(() => {
    if (first.current) { first.current = false; return; }
    body.current?.querySelector<HTMLElement>("h2")?.focus({ preventScroll: true });
  }, [tab]);
  const content: Record<Tab, ReactNode> = {
    profile: <Profile me={me} />, security: <Security me={me} />, access: <Access me={me} />, preferences: <Preferences />,
  };
  return (
    <div className="up">
      <Title>Your account</Title>
      <nav className="tabs utabs" aria-label="Account sections">
        {TABS.map(([id, label]) => <a key={id} href={`#${id}`} aria-current={tab === id ? "page" : undefined}>{label}</a>)}
      </nav>
      <div ref={body} className="utab">{content[tab]}</div>
    </div>
  );
}
