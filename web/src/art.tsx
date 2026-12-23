// Artwork drawn for Flowgrid. Colours and motion are in style.css.
import { useEffect, useRef } from "react";
import type { State } from "./api";
import { mill } from "./scene";

/** The mark: a sluice gate, lifted, with the water running under it. */
export function Logo() {
  return (
    <svg className="logo" viewBox="0 0 32 32" aria-hidden="true">
      <rect width="32" height="32" rx="3" />
      <path className="frame" d="M7 7v19M25 7v19M4.5 8h23" />
      <path className="stem" d="M16 8v4" />
      <path className="flow" d="M10.5 21.5q2.75-2 5.5 0t5.5 0M10.5 25.5q2.75-2 5.5 0t5.5 0" />
      <rect className="leaf" x="10.5" y="11" width="11" height="7" />
    </svg>
  );
}

/** The welcome picture: the mill, by night or by day, its gate open and its wheel turning. */
export function Scene() {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => mill(ref.current!), []);
  return <canvas ref={ref} className="scene" role="img" aria-label="A watermill, water falling onto its turning wheel" />;
}

export const glyphs: Record<State, string> = {
  pending: "M3 8h10",
  queued: "M4 3v10M8 3v10M12 3v10",
  running: "M8 2a6 6 0 1 1-6 6",
  success: "M3 8.5 6.5 12 13 4.5",
  failure: "M4 4l8 8M12 4l-8 8",
  timed_out: "M8 4v4.5l3 2M8 1.5a6.5 6.5 0 1 0 .01 0",
  cancelled: "M4 4h8v8H4z",
  lost: "M5.5 6a2.5 2.5 0 1 1 3.5 2.3c-.7.4-1 .9-1 1.7M8 12.5v.5",
  skipped: "M3 4l5 4-5 4M9 4l5 4-5 4",
};

/** "timed out" becomes "Timed out". */
export const sentence = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** A run or step state, as shape and word, so that colour is never the only sign. */
export function Pill({ state }: { state: State }) {
  return (
    <span className={"pill s-" + state}>
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d={glyphs[state]} /></svg>
      {sentence(state.replace("_", " "))}
    </span>
  );
}

/** An empty list. */
export function EmptyIcon() {
  return (
    <svg className="void" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M4 13h4l2 3h4l2-3h4M4 13l3-8h10l3 8v6H4z" />
    </svg>
  );
}

export function Spinner({ label = "Loading" }: { label?: string }) {
  return (
    <div className="loading" role="status">
      <span className="ring" aria-hidden="true" />
      <span>{label}…</span>
    </div>
  );
}
