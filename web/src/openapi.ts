// Reads the OpenAPI document the server serves, for the API help page. Pure, so node can test it.

type Json = { [key: string]: any };

export interface Spec extends Json { paths: Json; components: Json }
export interface Param { name: string; in: string; required: boolean; description: string; type: string }
export interface Operation {
  method: string; path: string; id: string; summary: string; description: string; tag: string;
  /** `read`, `write`, or null for an operation that needs no token. */
  scope: "read" | "write" | null;
  params: Param[];
  responses: { status: string; description: string; example: unknown }[];
}

const METHODS = ["get", "post", "put", "patch", "delete"];

/** Follows a `#/components/...` reference. */
export function resolve(spec: Spec, node: Json | undefined): Json {
  let at = node ?? {};
  for (let i = 0; i < 5 && typeof at.$ref === "string"; i++) {
    at = at.$ref.slice(2).split("/").reduce((x: Json | undefined, k: string) => x?.[k], spec) ?? {};
  }
  return at;
}

export function operations(spec: Spec): Operation[] {
  const out: Operation[] = [];
  for (const [path, item] of Object.entries<Json>(spec.paths)) {
    for (const method of METHODS) {
      const op = item[method];
      if (!op) continue;
      const need: string[] | undefined = op.security?.[0]?.bearerToken;
      out.push({
        method: method.toUpperCase(), path, id: op.operationId, summary: op.summary ?? "",
        description: op.description ?? "", tag: op.tags?.[0] ?? "",
        scope: need?.[0] === "write" ? "write" : need?.[0] === "read" ? "read" : null,
        params: (op.parameters ?? []).map((p: Json) => {
          const r = resolve(spec, p);
          return { name: r.name, in: r.in, required: !!r.required, description: r.description ?? "", type: r.schema?.type ?? "string" };
        }),
        responses: Object.entries<Json>(op.responses ?? {}).map(([status, r]) => {
          const x = resolve(spec, r);
          return { status, description: x.description ?? "", example: x.content?.["application/json"]?.example };
        }),
      });
    }
  }
  return out;
}

/** Groups by tag, in the order the document names the tags. */
export function byTag(spec: Spec, ops: Operation[]): [string, Operation[]][] {
  const order: string[] = (spec.tags ?? []).map((t: Json) => t.name);
  return order.map((tag) => [tag, ops.filter((o) => o.tag === tag)] as [string, Operation[]]).filter(([, list]) => list.length > 0);
}

/** `/api/v1/runs/{id}` with its parameters in: `/api/v1/runs/42`. Other parameters are left out. */
export function samplePath(op: Operation): string {
  let path = op.path;
  for (const p of op.params.filter((q) => q.in === "path")) path = path.replace(`{${p.name}}`, "1");
  return path;
}

/** The command for an operation, with the token as `$FLOWGRID_TOKEN` and the address as `$FLOWGRID`. */
export function curlFor(op: Operation): string {
  const post = op.method === "POST" ? " -X POST" : "";
  return `curl -sS${post} -H "Authorization: Bearer $FLOWGRID_TOKEN" "$FLOWGRID${samplePath(op)}"`;
}
