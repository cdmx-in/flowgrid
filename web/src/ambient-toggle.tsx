import { useId, useSyncExternalStore } from "react";
import { get, set, subscribe } from "./ambient";

/** The switch for the background animation, for Account > Preferences. */
export function AmbientToggle() {
  const on = useSyncExternalStore(subscribe, get) === "on";
  const name = useId(), hint = useId();
  return (
    <label className="ambient-toggle">
      <input type="checkbox" role="switch" checked={on} aria-labelledby={name} aria-describedby={hint}
        onChange={(event) => set(event.target.checked ? "on" : "off")} />
      <span>
        <strong id={name}>Background animation</strong>
        <small id={hint}>Soft moving light behind pages. Turns itself off if your system asks for reduced motion.</small>
      </span>
    </label>
  );
}
