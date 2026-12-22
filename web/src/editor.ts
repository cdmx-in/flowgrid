// The logic of the pipeline editor, free of React so that `node --test` can run it.

/** Where 1-based `line` starts and ends in `text`. A line past the end gives the end. */
export function lineRange(text: string, line: number): [number, number] {
  let start = 0;
  for (let n = 1; n < line; n++) {
    const next = text.indexOf("\n", start);
    if (next < 0) return [text.length, text.length];
    start = next + 1;
  }
  const end = text.indexOf("\n", start);
  return [start, end < 0 ? text.length : end];
}

/** What a key types at `at`, where that differs from the browser's own: YAML wants spaces. */
export function insertion(key: string, text: string, at: number): string | null {
  if (key === "Tab") return "  ";
  if (key !== "Enter") return null;
  const line = text.slice(text.lastIndexOf("\n", at - 1) + 1, at);
  return "\n" + /^ */.exec(line)![0];
}

/** The pipeline with one more step, a copy of the starter's. Only right while `steps:` is last. */
export function addStep(text: string, starter: string): string {
  return text.replace(/\n*$/, "\n") + starter.slice(starter.indexOf("  - "));
}

interface Taker { labels: string; status: string; revoked: boolean; restricted: boolean; projects: number[] }

/** How many online runners would take a project with these labels. `id` is 0 for a new one. */
export function takers(runners: Taker[], labels: string, id: number): number {
  const want = labels.split(",").map((l) => l.trim().toLowerCase()).filter(Boolean);
  return runners.filter((r) => !r.revoked && r.status.startsWith("online")
    && (!r.restricted || r.projects.includes(id))
    && want.every((w) => r.labels.split(",").includes(w))).length;
}
