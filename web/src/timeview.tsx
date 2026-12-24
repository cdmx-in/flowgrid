// A time on the page: a <time datetime> with the exact moment in its tooltip. Draws again when the person changes how times are shown.
import { useSyncExternalStore } from "react";
import { formatDateTime, formatExact, formatRelative, getTimePrefs, isoOf, subscribeTimePrefs, type TimePrefs } from "./time";

export const useTimePrefs = (): TimePrefs => useSyncExternalStore(subscribeTimePrefs, getTimePrefs, getTimePrefs);

/** `at`: epoch seconds. `relative`: "4 minutes ago" when the preference is on (the date itself after a week). */
export function Time({ at, relative = false }: { at: number | null | undefined; relative?: boolean }) {
  const prefs = useTimePrefs();
  const text = relative && prefs.relative ? formatRelative(at) : formatDateTime(at);
  return <time dateTime={isoOf(at)} title={formatExact(at)}>{text}</time>;
}
