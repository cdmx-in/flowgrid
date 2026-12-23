// The admin's Settings index, and the "no such page" page.
import { portalOf } from "./routes";
import type { Integrity } from "./auditlog";
import { Retention } from "./retention";
import { Empty, Link, Loading, Title, useData } from "./ui";
import { useState } from "react";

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
