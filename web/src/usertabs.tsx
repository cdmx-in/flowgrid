// The Sessions and Activity tabs of a person's page (users.tsx): their open sessions, with the ways to end
// them, and the audit and event logs narrowed to them, in the log's own table (logtable.tsx).
import { type ReactNode, useEffect, useRef, useState } from "react";
import { api, type Me, type SessionInfo, type User } from "./api";
import { type Integrity } from "./auditlog";
import { ConfirmDialog } from "./dialog";
import { Icon } from "./icons";
import { type Col, LogTable } from "./logtable";
import { SessionList } from "./sessions";
import { Alert, Empty, Link, useAction, useData, useQueryState } from "./ui";
import { displayName } from "./user";
import { Failed, Skel } from "./userui";

/** `children`: the cards about how they sign in, under the list. */
export function UserSessions({ user, me, onChanged, children }: { user: User; me: Me; onChanged: () => Promise<void>; children: ReactNode }) {
  const { data, error, reload } = useData<SessionInfo[]>(`/users/${user.id}/sessions`);
  const action = useAction();
  const [asking, setAsking] = useState(false);
  const [said, setSaid] = useState("");
  const who = displayName(user);
  const self = user.id === me.id;
  // A password reset, a disabled account and an unlinked provider end sessions too: the count on the
  // person changes then, and the list is read again.
  const seen = useRef(user.sessions);
  useEffect(() => {
    if (seen.current === user.sessions) return;
    seen.current = user.sessions;
    void reload();
  }, [user.sessions, reload]);
  const after = () => Promise.all([reload(), onChanged()]);
  const end = (r: SessionInfo) => action.run(async () => {
    setSaid("");
    try {
      await api(`/users/${user.id}/sessions/${r.id}/revoke`, {});
    } catch (e) {
      // Already over, or refused: show what there is now.
      await after();
      throw e;
    }
    // Your own current one is logout: the page asks the server who it is, and finds nobody.
    if (r.current) return location.reload();
    await after();
    setSaid("Session revoked.");
  });
  const endAll = () => action.run(async () => {
    setSaid("");
    const done = await api<{ revoked: number }>(`/users/${user.id}/sessions/revoke_all`, {});
    if (self) return location.reload();
    await after();
    setSaid(`${done.revoked} ${done.revoked === 1 ? "session" : "sessions"} revoked.`);
  });
  return (
    <div className="utab-stack">
      <section aria-label="Open sessions">
        <Alert>{action.error || (data ? error : "")}</Alert>
        {said && <p className="notice" role="status">{said}</p>}
        {!data ? (
          error ? <Failed what="the sessions" message={error} retry={reload} />
            : <div className="utab-loading" role="status" aria-label="Loading sessions"><Skel className="skel-line wide" /><Skel className="skel-line" /></div>
        ) : data.length === 0 ? <Empty title="No open sessions">{who} is not signed in anywhere right now.</Empty> : (
          <>
            <div className="ent-toolbar">
              <p>{user.sessions > data.length ? `The ${data.length} used most recently of ${user.sessions} open sessions.` : `${data.length} open ${data.length === 1 ? "session" : "sessions"}.`} Each ends 12 hours after it starts.</p>
              <button type="button" className="danger" disabled={action.busy} onClick={() => setAsking(true)}><Icon name="log_out" />Revoke all sessions</button>
            </div>
            <SessionList rows={data} verb="Revoke" busy={action.busy} onEnd={end}
              question={(r) => (r.current ? "This is the session you are using: you will be signed out." : `${who} is signed out there and needs to log in again.`)} />
          </>
        )}
      </section>
      {children}
      <ConfirmDialog open={asking} onClose={() => setAsking(false)} title="Revoke all sessions" tone="danger" confirm="Revoke all" busy={action.busy}
        onConfirm={async () => { await endAll(); setAsking(false); }}>
        <p><strong>{who}</strong> is signed out on every device at once. API tokens are not sessions, and keep working.</p>
        {self && <p>This includes the session you are using: you will be signed out.</p>}
      </ConfirmDialog>
    </div>
  );
}

const AUDIT_COLUMNS: Col[] = ["time", "action", "outcome", "from"];
// An event has no outcome of its own.
const EVENT_COLUMNS: Col[] = ["time", "action", "from"];
const VIEWS = [
  { id: "to", label: "Done to them", kind: "audit", by: "target", about: "Sign-ins, role and access changes, password resets.", empty: "Nothing has been done to them yet." },
  { id: "by", label: "Done by them", kind: "audit", by: "actor", about: "Every change they made.", empty: "They have changed nothing yet." },
  { id: "activity", label: "Their activity", kind: "events", by: "actor", about: "What happened because of them: sign-ins, runs, runners and polling.", empty: "Nothing has happened because of them yet." },
] as const;

export function UserActivity({ user, me }: { user: User; me: Me }) {
  const [picked, setView] = useQueryState("view", "to");
  const view = VIEWS.find((v) => v.id === picked) ?? VIEWS[0];
  // Whether the chain vouches for an entry is said in its dialog.
  const { data: integrity } = useData<Integrity>("/audit/integrity");
  const audit = view.kind === "audit";
  const list = audit ? "/audit" : "/events";
  const page = audit ? "/mgmt/audit" : "/mgmt/activity";
  const filter = `${view.by}:user:${user.id}`.replace(":", "=");
  return (
    <div className="utab-log">
      <div className="ent-toolbar">
        <fieldset className="views">
          <legend className="sr">Which entries</legend>
          {VIEWS.map((v) => (
            <label key={v.id}><input type="radio" name="activity-view" checked={view.id === v.id} onChange={() => setView(v.id)} />{v.label}</label>
          ))}
        </fieldset>
        <Link to={`${page}?${filter}`} className="utab-all">{audit ? "Open in the audit log" : "Open in Activity"}<Icon name="chevron_right" /></Link>
      </div>
      <p className="utab-about">{view.about}</p>
      <LogTable key={`${view.id}-${user.id}`} kind={view.kind} noun={audit ? "Audit" : "Activity"} path={list} base={page} detail={(n) => `${list}/${n}`} me={me}
        chain={audit ? integrity ?? null : null}
        features={{ facets: false, actor: false, via: false, errorKind: false, action: false, project: false, outcome: audit, from: true, views: true }}
        embed={{ preset: { [view.by]: `user:${user.id}` }, columns: audit ? AUDIT_COLUMNS : EVENT_COLUMNS, empty: view.empty }} />
    </div>
  );
}
