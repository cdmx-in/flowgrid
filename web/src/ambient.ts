// The ambient background's preference: `on` or `off`, kept in localStorage and written to <html data-ambient>,
// which style.css and ambient.css read. public/assets/ambient.js applies the same rule before the first paint.

export type Ambient = "on" | "off";
const KEY = "flowgrid.ambient";
const listeners = new Set<(value: Ambient) => void>();

const stored = (): Ambient | null => {
  try {
    const value = localStorage.getItem(KEY);
    return value === "on" || value === "off" ? value : null;
  } catch {
    return null; // storage refused
  }
};

/** What the user chose. Before a choice, `on`, unless the system asks for reduced motion. */
export const get = (): Ambient =>
  stored() ?? (matchMedia("(prefers-reduced-motion: reduce)").matches ? "off" : "on");

/** Remembers the choice, applies it to the page, and tells the subscribers. */
export function set(value: Ambient) {
  try {
    localStorage.setItem(KEY, value);
  } catch {
    // The choice still holds until the page is closed.
  }
  document.documentElement.dataset.ambient = value;
  listeners.forEach((listener) => listener(value));
}

/** Calls `listener` on every `set`. Returns the function that stops it. */
export function subscribe(listener: (value: Ambient) => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}
