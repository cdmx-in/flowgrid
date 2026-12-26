// The Projects list: one row for each project the person may see, in the shared table (search, filters, sorting, pages).
import { type Me, type ProjectRow, type State } from "./api";
import { Pill } from "./art";
import { type DataColumn, DataTable } from "./datatable";
import { Chip, RepoAddress, ROLE_ICON, ROLE_TONE, stateTone } from "./entity-ui";
import { stateView } from "./jobs-logic";
import { Icon } from "./icons";
import { asRole, roleName } from "./roles";
import { Time } from "./timeview";
import { Alert, labelClass, Link, Loading, Title, useData } from "./ui";

/** A row of `/projects`. The last three are optional: a server may not send them. */
export type Row = ProjectRow & { last_number?: number | null; last_at?: number | null; steps?: number | null };

const STATES = ["running", "queued", "pending", "success", "failure", "timed_out", "lost", "cancelled", "skipped", "none"];
const stateName = (s: string) => (s === "none" ? "No runs yet" : stateView(s).label);
const labelsOf = (p: Row) => p.labels.split(",").filter(Boolean);

/** The server's security check, in a column of its own so that it is not read as a build. */
export const checkColumn: DataColumn<ProjectRow> = {
  id: "check", header: "Security check", accessor: (p) => p.check_state ?? "none", sortable: true,
  filter: { type: "select", label: "Security check", options: ["running", "queued", "success", "failure", "timed_out", "lost", "none"].map((s) => ({ value: s, label: s === "none" ? "None" : stateName(s), dot: stateTone(s as State) })) },
  // Empty, not "None" on most rows: the filter still has the word.
  render: (p) => (p.check_state ? <Pill state={p.check_state} /> : null),
};

/** `labels`: every runner label in use, for its filter. An instance admin is an admin in every project: no role column for one. */
export function projectColumns(labels: string[], admin = false): DataColumn<Row>[] {
  const columns: DataColumn<Row>[] = [
    { id: "name", header: "Project", accessor: (p) => p.name, sortable: true, searchable: true, hideable: false, grow: true, render: (p) => <strong className="one-line lead-name" title={p.name}>{p.name}</strong> },
    { id: "repository", header: "Repository", accessor: (p) => p.repo_url, sortable: true, searchable: true, grow: true, card: "line",
      render: (p) => (p.repo_url ? <RepoAddress url={p.repo_url} /> : <span className="muted">No repository</span>) },
    { id: "state", header: "Last run", accessor: (p) => p.last_state ?? "none", sortable: true, card: "badge",
      filter: { type: "select", label: "State", options: STATES.map((s) => ({ value: s, label: stateName(s), dot: stateTone(s as State) })) },
      render: (p) => (p.last_state ? <Pill state={p.last_state} /> : <span className="muted">{p.check_state ? "No builds yet" : "No runs yet"}</span>) },
    checkColumn,
    { id: "when", header: "When", accessor: (p) => p.last_at ?? 0, sortable: true, priority: 2, card: "bare",
      render: (p) => (p.last_at != null ? <span className="muted">Run {p.last_number} · <Time at={p.last_at} relative /></span> : null) },
    { id: "labels", header: "Runner labels", accessor: labelsOf, searchable: true, priority: 2,
      filter: { type: "multi", label: "Label", options: labels.map((l) => ({ value: l, label: l, dot: labelClass(l) })) },
      render: (p) => (p.labels ? <span className="chips">{labelsOf(p).map((l) => <span key={l} className={`tag ${labelClass(l)}`}>{l}</span>)}</span> : null) },
    { id: "steps", header: "Steps", accessor: (p) => p.steps ?? 0, sortable: true, align: "end", priority: 3, render: (p) => p.steps },
    { id: "role", header: "Your role", accessor: (p) => roleName[asRole(p.role)], sortable: true, priority: 3,
      render: (p) => { const role = asRole(p.role); return <Chip tone={ROLE_TONE[role]} icon={ROLE_ICON[role]}>{roleName[role]}</Chip>; } },
  ];
  return admin ? columns.filter((c) => c.id !== "role") : columns;
}

export function Projects({ me }: { me: Me }) {
  const { data, error, status } = useData<Row[]>("/projects", 5000);
  if (!data) return <Loading error={error} status={status} />;
  const labels = [...new Set(data.flatMap(labelsOf))].sort();
  // Both pages are the admin's (routes.ts).
  const add = (primary: string) => me.admin && (
    <>
      <Link to="/mgmt/integrations/jenkins" className="btn"><Icon name="download" />Import from Jenkins</Link>
      <Link to="/mgmt/projects/new" className={`btn${primary}`}><Icon name="plus" />New project</Link>
    </>
  );
  return (
    <>
      <Title aside={data.length > 0 && me.admin && <div className="actions">{add(" primary")}</div>}>Projects</Title>
      <Alert>{error}</Alert>
      <DataTable tableKey="my-projects" rows={data} rowId={(p) => String(p.id)} rowLabel={(p) => p.name} rowHref={(p) => `/projects/${p.id}`}
        columns={projectColumns(labels, me.admin).filter((c) => c.id !== "when" || data.some((p) => p.last_at != null))} noun={["project", "projects"]} defaultSort={[{ id: "name", dir: "asc" }]} noExport
        emptyText={me.admin ? "Create one, or bring your jobs over from Jenkins." : "Ask an administrator to add you to one."}
        emptyAction={add("")} />
    </>
  );
}
