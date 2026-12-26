// The activity pages: what happened in the system. The admin sees all of it; a member sees
// their own project's, under its Activity tab. Same table as the audit log, fewer filters.
import { type ReactNode, useEffect } from "react";
import { type Me, type Project } from "./api";
import { Pill, sentence } from "./art";
import { AuditLog } from "./auditlog";
import { type LogRoute } from "./auditlib";
import { Chip, EntityHeader, Meta, ROLE_ICON, ROLE_TONE, stateTone } from "./entity-ui";
import { Icon } from "./icons";
import { breakable } from "./logbits";
import { LogTable } from "./logtable";
import { ProjectPage } from "./pages";
import { ADMIN_PORTAL } from "./userui";
import { TabLabel } from "./tabs";
import { Empty, labelClass, Link, Title, go } from "./ui";

const ADMIN = { facets: true, actor: true, via: false, errorKind: false, action: true, project: true, outcome: false, from: true, views: true };
// A member filters by what the route gives them: search, category and time. Nothing that names
// a person or another project.
const MEMBER = { facets: false, actor: false, via: false, errorKind: false, action: false, project: false, outcome: false, from: false, views: false };
const HERE = { ...MEMBER, here: true };

export function Activity({ me, id }: { me: Me; id?: number }) {
  return (
    <>
      <Title aside={<Link to="/mgmt/audit" className="al-aside">Who changed what <Icon name="chevron_right" /></Link>}>Activity</Title>
      <p className="meta al-lead">What happened in the system: runs, runners, polling and sign-ins. Kept for a limited time; the audit log is the permanent record.</p>
      <LogTable kind="events" noun="Activity" path="/events" base="/mgmt/activity" detail={(n) => `/events/${n}`} me={me}
        openId={id} features={ADMIN} facetsPath="/audit/facets?log=events" />
    </>
  );
}

export type ProjectAt = "runs" | "pipeline" | "secrets" | "security" | "activity";

/** Runs, Pipeline, Secrets (`secrets`: for who keeps them), Security (`forge`) and Activity, the tabs of a project. They are links, drawn like the tabs of tabs.tsx. A project's runs are the newest 50. */
export function ProjectTabs({ id, at, runs, secrets, forge }: { id: string; at: ProjectAt; runs?: number; secrets?: boolean; forge?: boolean }) {
  const current = (name: string) => (at === name ? "page" : undefined);
  return (
    <nav className="tabs" aria-label="Project">
      <Link to={`/projects/${id}`} aria-current={current("runs")}><TabLabel tab={{ label: "Runs", icon: "rocket", count: runs === undefined ? undefined : runs >= 50 ? "50+" : runs }} /></Link>
      <Link to={`/projects/${id}?tab=pipeline`} aria-current={current("pipeline")}><TabLabel tab={{ label: "Pipeline", icon: "file_code" }} /></Link>
      {secrets && <Link to={`/projects/${id}?tab=secrets`} aria-current={current("secrets")}><TabLabel tab={{ label: "Secrets", icon: "lock" }} /></Link>}
      {forge && <Link to={`/projects/${id}?tab=security`} aria-current={current("security")}><TabLabel tab={{ label: "Security", icon: "shield_check" }} /></Link>}
      <Link to={`/projects/${id}/activity`} aria-current={current("activity")}><TabLabel tab={{ label: "Activity", icon: "history" }} /></Link>
    </nav>
  );
}

/** What a project is, at the head of each of its pages: its name, role, where it comes from, how it runs, and its tabs. */
/** `noBuilder`: no runner would take a run. Said here, on the line of facts, and on every tab. */
export function ProjectHeader({ p, at, actions, noBuilder }: { p: Project; at: ProjectAt; actions?: ReactNode; noBuilder?: boolean }) {
  const last = p.runs[0]?.state;
  const tone = stateTone(last);
  return (
    <EntityHeader tone={tone === "muted" ? "accent" : tone} tile={<Icon name="folder" />} title={p.name}
      chips={<>
        <Chip tone={ROLE_TONE[p.role]} icon={ROLE_ICON[p.role]}>{sentence(p.role)}</Chip>
        {p.forge && <Chip icon={p.forge === "github" ? "github" : "link"}>{p.forge === "github" ? "GitHub" : "Bitbucket"}</Chip>}
      </>}
      summary={<>
        <Meta icon="link"><span className="wrap">{p.repo_url ? breakable(p.repo_url) : "No repository"}</span></Meta>
        {last && <Meta icon="history">Last run <Pill state={last} /></Meta>}
        {noBuilder && <li id="no-builder" className="ent-warn"><Icon name="alert_triangle" /><Link to={`${ADMIN_PORTAL}/runners`}>No runner can build</Link></li>}
        {p.github && <Meta icon="file_code">Steps from <code>.flowgrid.yml</code></Meta>}
        {p.forge && <Meta icon="plug">Webhook: {p.hook === "active" ? "working" : p.hook === "waiting" ? "registered, nothing received yet" : "none, polling"}</Meta>}
        {p.labels && <Meta icon="tag">Labels {p.labels.split(",").filter(Boolean).map((l) => <span key={l} className={`tag ${labelClass(l)}`}>{l}</span>)}</Meta>}
      </>}
      actions={actions} tabs={<ProjectTabs id={String(p.id)} at={at} runs={p.runs.length} secrets={p.role === "admin" || p.role === "maintainer"} forge={!!p.forge} />} />
  );
}

export function ProjectActivity({ me, id, eventId }: { me: Me; id: string; eventId?: number }) {
  return (
    <ProjectPage me={me} id={id} activity={<>
      <p className="meta al-lead">What happened in this project: runs created, started and finished, and polling.</p>
      <LogTable kind="events" noun="Activity" path={`/projects/${id}/events`} base={`/projects/${id}/activity`}
        detail={(n) => `/projects/${id}/events/${n}`} me={me} openId={eventId} features={HERE} />
    </>} />
  );
}

/** Which of the log pages the address names. See `logRoute` for who gets which. */
export function LogPage({ route, me }: { route: LogRoute; me: Me }) {
  useEffect(() => { if (route.page === "redirect") go(route.to + location.search, true); }, [route]);
  switch (route.page) {
    case "audit": return <AuditLog key="audit" me={me} id={route.id} />;
    case "activity": return <Activity key="activity" me={me} id={route.id} />;
    case "project-activity": return <ProjectActivity key={route.project} me={me} id={route.project} eventId={route.id} />;
    case "redirect": return null;
    default: return <Empty title="No such page"><Link to="/">Back to your projects</Link></Empty>;
  }
}
