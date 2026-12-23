// The admin's Settings index, and the "no such page" page.
import { useId, useState } from "react";
import { api } from "./api";
import { portalOf } from "./routes";
import type { Integrity } from "./auditlog";
import { Retention } from "./retention";
import { type SignInSetting, switchLocked } from "./sso";
import { Alert, Empty, Link, Loading, Title, useAction, useData } from "./ui";
import "./sso.css";

/** Whether a password gets anyone in. The server says when it may be turned off, and refuses otherwise. */
function SignInPanel() {
  const { data, error, reload } = useData<SignInSetting>("/settings/signin");
  const action = useAction();
  const name = useId(), hint = useId();
  if (!data) return <Alert>{error}</Alert>;
  const locked = switchLocked(data);
  const on = data.password_login || data.forced_on || !data.sso_available;
  return (
    <section className="panel signin-setting" aria-label="Sign-in">
      <h2>Sign-in</h2>
      <label className="ambient-toggle">
        <input type="checkbox" role="switch" checked={on} disabled={!!locked} aria-busy={action.busy} aria-labelledby={name} aria-describedby={hint}
          onChange={(e) => {
            if (action.busy) return; // not `disabled` while saving: that drops keyboard focus
            const password_login = e.target.checked;
            action.run(async () => { try { await api("/settings/signin", { password_login }); } finally { await reload(); } });
          }} />
        <span>
          <strong id={name}>Password sign-in</strong>
          <small id={hint}>{locked || (on ? "People can sign in with an email address and password." : "Off. People sign in through single sign-on only.")}</small>
        </span>
      </label>
      <Alert>{action.error}</Alert>
    </section>
  );
}

/** The admin's Settings: how long the logs are kept, and where each other setting lives (on the page of the thing it changes). */
export function SettingsIndex() {
  const { data: integ, error, reload } = useData<Integrity>("/audit/integrity");
  const [, setAgain] = useState(0);
  const where: [string, string, string][] = [
    ["/mgmt/auth/tokens", "API tokens", "Whether a token may be made without an expiry, and every token anyone made."],
    ["/mgmt/auth/sso", "Single sign-on", "The providers people sign in with, and whether they may be created or linked by email."],
    ["/mgmt/logs/shipping", "Log shipping", "Where the step logs, the audit log and the run events are sent."],
    ["/mgmt/integrations/notifications", "Notifications", "The channels a finished run is reported to."],
    ["/mgmt/runners", "Runners", "The registration token, what each runner may take, and how to install one."],
  ];
  return (
    <>
      <Title>Settings</Title>
      <SignInPanel />
      {integ ? <Retention integ={integ} reload={reload} again={() => setAgain((n) => n + 1)} /> : <Loading error={error} />}
      <h2>More settings</h2>
      <p className="muted lead">The rest are on the page of the thing they change.</p>
      <ul className="rows">
        {where.map(([to, name, text]) => (
          <li key={to}><Link to={to} className="row"><strong>{name}</strong><span className="muted sub">{text}</span></Link></li>
        ))}
      </ul>
    </>
  );
}

/** A path with no page. Inside the admin portal it says so differently, and leads back there. */
export function NotFound({ path }: { path: string }) {
  const admin = portalOf(path) === "admin";
  return (
    <>
      <Title>{admin ? "Admin page not found" : "Page not found"}</Title>
      <Empty title={admin ? "No such admin page" : "No such page"} action={<Link to={admin ? "/mgmt" : "/projects"} className="btn">{admin ? "Back to the overview" : "Back to your projects"}</Link>}>
        The address does not lead to a page. Check it for a mistake.
      </Empty>
    </>
  );
}
