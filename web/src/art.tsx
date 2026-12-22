// Artwork drawn for millgate. Colours and motion are in style.css.
import type { CSSProperties } from "react";
import type { State } from "./api";

const spokes = [0, 45, 90, 135, 180, 225, 270, 315];

export function Wheel({ r = 40, className = "" }: { r?: number; className?: string }) {
  return (
    <g className={"wheel " + className}>
      {spokes.map((a) => (
        <g key={a} transform={`rotate(${a})`}>
          <line x1="0" y1="0" x2="0" y2={-r} />
          <rect className="paddle" x={-r * 0.14} y={-r * 1.18} width={r * 0.28} height={r * 0.2} rx={r * 0.04} />
        </g>
      ))}
      <circle r={r} />
      <circle r={r * 0.68} />
      <circle className="hub" r={r * 0.16} />
    </g>
  );
}

export function Logo() {
  return (
    <svg className="logo" viewBox="-14 -14 28 30" aria-hidden="true">
      <Wheel r={9} />
      <path className="wave" d="M-13 13q3.25-3 6.5 0t6.5 0 6.5 0 6.5 0" />
    </svg>
  );
}

// One wave period is 120 wide, so shifting by 120 loops without a seam.
const wave = (y: number, a: number, n: number) =>
  `M-120 ${y}` + Array.from({ length: n }, () => `q30 ${-a} 60 0t60 0`).join("") + "V400H-120Z";

/** The mill at the river: the welcome picture. */
export function Scene() {
  return (
    <svg className="scene ambient" viewBox="0 0 600 400" preserveAspectRatio="xMidYMid slice"
      role="img" aria-label="A watermill beside a river, its wheel turning">
      <rect className="sky" width="600" height="400" />
      <circle className="orb" cx="432" cy="78" r="26" />
      <g className="stars">
        {[[60, 50], [130, 92], [215, 38], [300, 70], [372, 30], [540, 140], [40, 150], [250, 130]].map(
          ([x, y], i) => <circle key={i} cx={x} cy={y} r="1.6" style={{ "--i": i } as CSSProperties} />,
        )}
      </g>
      <path className="hill far" d="M0 232q90-80 190-34t200-20 210-6V400H0Z" />
      <path className="hill near" d="M0 268q110-52 230-10t200-6 170-14V400H0Z" />
      <g className="house" transform="translate(24 0)">
        <path className="wall" d="M112 180h132v112H112z" />
        <path className="roof" d="M98 184 178 122l80 62z" />
        <path className="chimney" d="M208 132h18v32l-18-14z" />
        <rect className="window" x="132" y="204" width="28" height="30" rx="14" />
        <rect className="window second" x="132" y="250" width="28" height="22" />
        <path className="door" d="M188 292v-42a16 16 0 0 1 32 0v42z" />
      </g>
      <g className="smoke" transform="translate(24 0)">
        {[0, 1, 2].map((i) => <circle key={i} cx="218" cy="122" r="9" style={{ "--i": i } as CSSProperties} />)}
      </g>
      <path className="flume" d="M268 180h72v10h-72z" />
      <path className="post" d="M300 190v104h7V190zM328 190v104h7V190z" />
      <g transform="translate(362 268)"><Wheel r={62} className="spin" /></g>
      <path className="pour" d="M340 184q26 0 28 16" />
      <path className="river back swell" d={wave(312, 16, 7)} />
      <path className="river front swell" d={wave(336, 12, 7)} />
      <g className="motes">
        {[[90, 330], [180, 300], [430, 290], [500, 240], [540, 320]].map(([x, y], i) => (
          <circle key={i} cx={x} cy={y} r="2.4" style={{ "--i": i } as CSSProperties} />
        ))}
      </g>
    </svg>
  );
}

/** Slow water along the bottom of every page. */
export function Tide() {
  return (
    <svg className="tide ambient" viewBox="0 0 600 60" preserveAspectRatio="none" aria-hidden="true">
      <path className="river back swell" d={wave(24, 14, 7)} />
      <path className="river front swell" d={wave(38, 10, 7)} />
    </svg>
  );
}

const glyphs: Record<State, string> = {
  pending: "M3 8h10",
  queued: "M4 3v10M8 3v10M12 3v10",
  running: "M8 2v12M2 8h12M3.8 3.8l8.4 8.4M12.2 3.8l-8.4 8.4",
  success: "M3 8.5 6.5 12 13 4.5",
  failure: "M4 4l8 8M12 4l-8 8",
  timed_out: "M8 4v4.5l3 2M8 1.5a6.5 6.5 0 1 0 .01 0",
  cancelled: "M4 4h8v8H4z",
  lost: "M5.5 6a2.5 2.5 0 1 1 3.5 2.3c-.7.4-1 .9-1 1.7M8 12.5v.5",
  skipped: "M3 4l5 4-5 4M9 4l5 4-5 4",
};

/** A run or step state, as shape and word, so that colour is never the only sign. */
export function Pill({ state }: { state: State }) {
  return (
    <span className={"pill s-" + state}>
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d={glyphs[state]} /></svg>
      {state.replace("_", " ")}
    </span>
  );
}

/** One step as a station of the millrace: a gate across the channel, and the wheel it drives. */
export function Station({ state }: { state: State }) {
  const open = state === "running" || state === "success" || state === "failure" || state === "timed_out";
  return (
    <svg className={`station s-${state}${open ? " open" : ""}`} viewBox="0 0 140 112" aria-hidden="true">
      <path className="bed" d="M-400 52h940" />
      <g className="water">
        <path className="stream" d={"M-400 46q10-6 20 0" + "t20 0".repeat(48) + "V52H-400Z"} />
      </g>
      <path className="frame" d="M22 4v48M48 4v48M16 6h38" />
      <rect className="gate" x="25" y="20" width="20" height="32" rx="2" />
      <g transform="translate(92 76)"><Wheel r={24} className={state === "running" ? "spin" : ""} /></g>
    </svg>
  );
}

/** An empty channel, for lists with nothing in them yet. */
export function DryRace() {
  return (
    <svg className="dry" viewBox="0 0 240 110" aria-hidden="true">
      <path className="bed" d="M4 78h232M14 78v24M226 78v24" />
      <path className="frame" d="M52 16v62M88 16v62M44 18h52" />
      <rect className="gate" x="56" y="44" width="28" height="34" rx="2" />
      <g transform="translate(168 66)"><Wheel r={30} /></g>
      <path className="crack" d="M20 92l12 4 9-5M104 90l10 6 14-3" />
    </svg>
  );
}

export function Spinner({ label = "Loading" }: { label?: string }) {
  return (
    <div className="loading" role="status">
      <svg viewBox="-24 -24 48 48" aria-hidden="true"><Wheel r={18} className="spin" /></svg>
      <span>{label}…</span>
    </div>
  );
}
