// Which repository a project added by URL is likely to be: a hint the admin takes or leaves. Nothing here connects
// anything. A pure file: node runs it.
import { shortSource } from "./format.ts"; // .ts: node runs this file too

/** What the server is told to connect to. */
export type Target = { forge: "github"; installation: number; repo: number } | { forge: "bitbucket"; repo: string };
/** A repository no project follows yet. `value` names it in a Select. */
export interface Repo { value: string; forge: "github" | "bitbucket"; name: string; target: Target }
export interface Hint { repo: Repo; why: "same address" | "same name" }
interface Named { id: number; name: string; repo_url: string }

export const repos = (
  github: { installation: number; id: number; full_name: string }[],
  bitbucket: { uuid: string; full_name: string }[],
): Repo[] => [
  ...github.map((r): Repo => ({ value: `github:${r.id}`, forge: "github", name: r.full_name, target: { forge: "github", installation: r.installation, repo: r.id } })),
  ...bitbucket.map((r): Repo => ({ value: `bitbucket:${r.uuid}`, forge: "bitbucket", name: r.full_name, target: { forge: "bitbucket", repo: r.uuid } })),
];

const HOST = { github: "github.com", bitbucket: "bitbucket.org" };
const plain = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");

/**
 * The repository of the project's own address; or, for a project whose address is on neither forge (or that has none),
 * the one repository of its name: "team/billing-api" is "acme/billing_api". Two of that name are no hint.
 */
export function hint(project: Named, all: Repo[]): Hint | undefined {
  const at = shortSource(project.repo_url).toLowerCase().replace(/^www\./, "");
  if (Object.values(HOST).some((host) => at.startsWith(`${host}/`))) {
    const repo = all.find((r) => at === `${HOST[r.forge]}/${r.name.toLowerCase()}`);
    return repo && { repo, why: "same address" };
  }
  const whole = plain(project.name), last = plain(project.name.split("/").pop() ?? "");
  const named = all.filter((r) => {
    const short = plain(r.name.split("/").pop() ?? "");
    return short !== "" && (short === last || short === whole || plain(r.name) === whole);
  });
  return named.length === 1 ? { repo: named[0]!, why: "same name" } : undefined;
}

/** The choices with each empty one filled by its hint, but for a repository that two projects would get. */
export function fill(projects: Named[], all: Repo[], chosen: Record<number, string>): Record<number, string> {
  const open = projects.filter((p) => !chosen[p.id]).map((p) => [p.id, hint(p, all)?.repo.value] as const);
  const taken = new Set(Object.values(chosen));
  const out = { ...chosen };
  for (const [id, value] of open) {
    if (value && !taken.has(value) && open.filter((o) => o[1] === value).length === 1) out[id] = value;
  }
  return out;
}
