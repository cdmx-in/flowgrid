// The admin portal's Projects page: every project, who is in it, and the way to add one.
import { useMemo } from "react";
import { type DataColumn, DataTable } from "./datatable";
import { Pill } from "./art";
import { stateView } from "./jobs-logic";
import type { MenuEntry } from "./menu";
import type { ProjectRow, State, User } from "./api";
import { RepoAddress, stateTone } from "./entity-ui";
import { checkColumn } from "./projects";
import { labelClass, Link, Loading, navigate, Title, useData } from "./ui";

const source = (url: string): "github" | "bitbucket" | "other" => {
  try {
    const host = new URL(url).hostname;
    return host === "github.com" || host.endsWith(".github.com") ? "github" : host === "bitbucket.org" ? "bitbucket" : "other";
  } catch { return "other"; }
};
const SOURCE = { github: "GitHub", bitbucket: "Bitbucket", other: "Other URL" };

export function ProjectsAdmin() {
  const projects = useData<ProjectRow[]>("/projects", 5000);
  const users = useData<User[]>("/users");
  // How many people are in each project, worked out once for all of them.
  const members = useMemo(() => {
    const n = new Map<number, number>();
    for (const u of users.data ?? []) for (const a of u.access) n.set(a.project_id, (n.get(a.project_id) ?? 0) + 1);
    return n;
  }, [users.data]);
  const labelSet = useMemo(() => [...new Set((projects.data ?? []).flatMap((p) => p.labels.split(",").filter(Boolean)))].sort(), [projects.data]);
  const columns = useMemo<DataColumn<ProjectRow>[]>(() => [
    { id: "name", header: "Name", accessor: (p) => p.name, sortable: true, searchable: true, hideable: false, grow: true, render: (p) => <strong className="one-line lead-name" title={p.name}>{p.name}</strong> },
    { id: "source", header: "Source", card: "line", accessor: (p) => source(p.repo_url), sortable: true, searchBy: (p) => p.repo_url, grow: true,
      filter: { type: "select", label: "Source", options: Object.entries(SOURCE).map(([value, label]) => ({ value, label })) },
      render: (p) => <span className="source" title={p.repo_url}><span className="tag">{SOURCE[source(p.repo_url)]}</span> <RepoAddress url={p.repo_url} className="muted" /></span> },
    { id: "state", header: "Last run", card: "badge", accessor: (p) => p.last_state ?? "none", sortable: true,
      filter: { type: "select", label: "State", options: ["success", "failure", "running", "queued", "timed_out", "cancelled", "lost", "skipped", "none"].map((v) => ({ value: v, dot: stateTone(v as State), label: v === "none" ? "No runs" : stateView(v).label })) },
      render: (p) => p.last_state ? <Pill state={p.last_state} /> : <span className="muted">{p.check_state ? "No builds yet" : "No runs yet"}</span> },
    checkColumn,
    { id: "labels", header: "Runner labels", accessor: (p) => p.labels.split(",").filter(Boolean), searchable: true, priority: 2,
      filter: { type: "multi", label: "Label", options: labelSet.map((l) => ({ value: l, label: l, dot: labelClass(l) })) },
      render: (p) => (p.labels ? <span className="chips">{p.labels.split(",").filter(Boolean).map((l) => <span key={l} className={`tag ${labelClass(l)}`}>{l}</span>)}</span> : <span className="muted">Any</span>) },
    { id: "members", header: "Members", accessor: (p) => members.get(p.id) ?? 0, sortable: true, align: "end", priority: 2, render: (p) => (users.data ? (members.get(p.id) ?? 0) : "…") },
  ], [members, users.data, labelSet]);
  if (!projects.data) return <Loading error={projects.error} status={projects.status} />;
  const actions = (p: ProjectRow): (MenuEntry | "divider")[] => [
    { id: "open", label: "Open", run: () => navigate(`/projects/${p.id}`) },
    { id: "edit", label: "Edit", run: () => navigate(`/projects/${p.id}/edit`) },
    // The users table, filtered by this project (its Project filter, in the address).
    { id: "members", label: "Members", run: () => navigate(`/mgmt/users?f.projects=${p.id}`) },
  ];
  return (
    <>
      <Title aside={<Link to="/mgmt/projects/new" className="btn primary">New project</Link>}>Projects</Title>
      <DataTable tableKey="projects" rows={projects.data} rowId={(p) => String(p.id)} rowLabel={(p) => p.name} columns={columns} noun={["project", "projects"]} csvName="flowgrid-projects"
        error={projects.error && !projects.data ? projects.error : undefined} onRetry={projects.reload} rowActions={actions} rowHref={(p) => `/projects/${p.id}`} defaultSort={[{ id: "name", dir: "asc" }]}
        emptyText={<>Add a project from a repository URL, or <a href="/mgmt/integrations/github">connect GitHub</a>.</>}
        emptyAction={<Link to="/mgmt/projects/new" className="btn">Add the first project</Link>} />
    </>
  );
}
