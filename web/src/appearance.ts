// The browser's side of the preferences: one place that sets the theme, used by the
// account page and by the top bar's quick toggle, so that the two cannot disagree.
import { useSyncExternalStore } from "react";
import { DEFAULTS, opposite, PREFS_KEY, type Prefs, readPrefs, readTheme, resolveTheme, type ThemePref, writePrefs, writeTheme } from "./prefs";

const listeners = new Set<() => void>();
const changed = () => listeners.forEach((l) => l());
const store = () => localStorage;
const query = () => matchMedia("(prefers-color-scheme: light)");

/** What is drawn now, from the stored choice and the system. */
export const shownTheme = () => resolveTheme(readTheme(store()), query().matches);

/** Puts the theme on the page. Called once at start, and by every change. */
export function applyTheme() {
  document.documentElement.dataset.theme = shownTheme();
}

export function setTheme(pref: ThemePref) {
  writeTheme(store(), pref);
  applyTheme();
  changed();
}

/** The quick toggle: the other of light and dark, as a choice of its own. */
export const toggleTheme = () => setTheme(opposite(shownTheme()));

// A change in another tab, or of the system's setting while the choice is "system".
addEventListener("storage", () => { applyTheme(); changed(); });
query().addEventListener("change", () => { applyTheme(); changed(); });

const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l); }; };

/** The theme choice and what it shows now. Re-renders when either changes. */
export function useTheme(): { pref: ThemePref; shown: "light" | "dark" } {
  const pref = useSyncExternalStore(subscribe, () => readTheme(store()), () => "system" as ThemePref);
  const shown = useSyncExternalStore(subscribe, shownTheme, () => "dark" as const);
  return { pref, shown };
}

// The other preferences. The snapshot is kept so that React sees the same object until it changes.
let prefs: Prefs = DEFAULTS;
let loaded = "";
function snapshot(): Prefs {
  let raw = "";
  try { raw = localStorage.getItem(PREFS_KEY) ?? ""; } catch { /* blocked */ }
  if (raw !== loaded || prefs === DEFAULTS) { loaded = raw; prefs = readPrefs(store()); }
  return prefs;
}

export function setPrefs(next: Partial<Prefs>) {
  writePrefs(store(), { ...snapshot(), ...next });
  changed();
}

export const usePrefs = (): Prefs => useSyncExternalStore(subscribe, snapshot, () => DEFAULTS);
