// Preferences kept in this browser only. Pure: the store is passed in, so `node --test` can
// run it with a plain object, and a stored value that is not one of ours is ignored.
export type ThemePref = "system" | "light" | "dark";

export interface Prefs {
  /** Rows a long list shows before "Show more". How times look is time.ts's. */
  rows: number;
}

export const ROW_CHOICES = [10, 25, 50, 100];
export const DEFAULTS: Prefs = { rows: 25 };

/** The key of the theme is the one the top bar's toggle has always used. */
export const THEME_KEY = "theme";
export const PREFS_KEY = "millgate.prefs";

type Reader = { getItem(key: string): string | null };
type Store = Reader & { setItem(key: string, value: string): void; removeItem(key: string): void };

export function readTheme(store: Reader): ThemePref {
  let value: string | null = null;
  try { value = store.getItem(THEME_KEY); } catch { /* storage is blocked */ }
  return value === "light" || value === "dark" ? value : "system";
}

export function writeTheme(store: Store, pref: ThemePref): void {
  try {
    if (pref === "system") store.removeItem(THEME_KEY);
    else store.setItem(THEME_KEY, pref);
  } catch { /* storage is blocked: the choice lasts until the page is closed */ }
}

/** The theme to draw. `systemLight`: whether the system asks for a light one. */
export function resolveTheme(pref: ThemePref, systemLight: boolean): "light" | "dark" {
  return pref === "system" ? (systemLight ? "light" : "dark") : pref;
}

/** The theme a quick toggle switches to, from the one on screen. It sets a choice of its own. */
export const opposite = (shown: "light" | "dark"): "light" | "dark" => (shown === "dark" ? "light" : "dark");

/** Stored preferences, each one checked on its own: a bad one falls back to its default. */
export function readPrefs(store: Reader): Prefs {
  let parsed: unknown = null;
  try {
    const text = store.getItem(PREFS_KEY);
    parsed = text ? JSON.parse(text) : null;
  } catch { /* not JSON, or storage is blocked */ }
  const p = parsed && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : {};
  return {
    rows: typeof p.rows === "number" && ROW_CHOICES.includes(p.rows) ? p.rows : DEFAULTS.rows,
  };
}

export function writePrefs(store: Store, prefs: Prefs): void {
  try { store.setItem(PREFS_KEY, JSON.stringify(prefs)); } catch { /* as above */ }
}
