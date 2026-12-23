// What the pages have loaded so far, by name: "api-server" for project 7, "Run #42" for run 3. The route table
// reads it for titles and breadcrumbs, so that they say "api-server" and not "7". Pages tell it with `useRemember`.
import { useEffect, useSyncExternalStore } from "react";
import type { Names } from "./routes";

const labels = new Map<string, string>();
const parents = new Map<string, { type: string; id: string }>();
const listeners = new Set<() => void>();
let version = 0;

export function remember(type: string, id: string | number, label: string, parent?: { type: string; id: string | number }) {
  const key = `${type}:${id}`;
  const up = parent && { type: parent.type, id: String(parent.id) };
  if (labels.get(key) === label && parents.get(key)?.id === up?.id) return;
  labels.set(key, label);
  if (up) parents.set(key, up);
  version++;
  listeners.forEach((l) => l());
}

export const names: Names = {
  name: (type, id) => labels.get(`${type}:${id}`),
  parent: (type, id) => parents.get(`${type}:${id}`),
};

/** The names, and a new render whenever one is learned. */
export function useNames(): Names {
  useSyncExternalStore((l) => (listeners.add(l), () => void listeners.delete(l)), () => version);
  return names;
}

/** A page that has loaded `label` for the thing `type` `id` says so here. Nothing happens until there is a label. */
export function useRemember(type: string, id: string | number | undefined, label: string | undefined, parent?: { type: string; id: string | number }) {
  useEffect(() => {
    if (id !== undefined && label) remember(type, id, label, parent);
  }, [type, id, label, parent?.type, parent?.id]);
}
