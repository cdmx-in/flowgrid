// The design of a detail page, one for all of them: a person (users.tsx), a runner (runners.tsx), a project (pages.tsx, activity.tsx)
// and an API token (tokenpages.tsx). A header card says who or what it is (a tile, the name, chips, one line of facts, the actions, the tabs).
// Under it, soft cards of facts, each with an icon tile in its own colour. The look is in entity.css; nothing here sets a style.
import { type ReactNode, useEffect, useId, useRef } from "react";
import type { Role, State } from "./api";
import { Icon } from "./icons";
import { formatDateTime, formatDate, formatExact, formatRelative, isoOf } from "./time";
import { useTimePrefs } from "./timeview";
import { Link } from "./ui";
import { shortSource } from "./format";
import "./entity.css";

/** The colours that mean something: ok, bad, warn (blue, running), violet (queued, admin), accent, teal, rose, sand. */
export type Tone = "muted" | "ok" | "bad" | "warn" | "violet" | "accent" | "teal" | "rose" | "sand";

/** The tone of a run or step state. */
export const stateTone = (state: State | null | undefined): Tone =>
  state === "success" ? "ok" : state === "failure" || state === "lost" || state === "timed_out" ? "bad" : state === "running" ? "warn" : state === "queued" ? "violet" : "muted";

/** A role in a project: its colour and its icon, wherever it is shown. */
export const ROLE_TONE: Record<Role, Tone> = { viewer: "muted", operator: "teal", maintainer: "accent", admin: "violet" };
export const ROLE_ICON: Record<Role, string> = { viewer: "eye", operator: "play", maintainer: "tools", admin: "shield_check" };

/** A state or a role as a soft chip: the `tag` of the tables, with an icon, in a tone. */
export const Chip = ({ tone = "muted", icon, className = "", children }: { tone?: Tone; icon?: string; className?: string; children: ReactNode }) => (
  <span className={`tag ent-chip ent-t-${tone}${className && ` ${className}`}`}>{icon && <Icon name={icon} />}{children}</span>
);

/** The header card. `tile` is what the page is about: an avatar, or an `Icon`. `tabs` sit along its foot. */
export function EntityHeader({ back, tile, tone = "accent", title, chips, summary, actions, tabs }: {
  back?: { to: string; label: string }; tile: ReactNode; tone?: Tone; title: string; chips?: ReactNode; summary?: ReactNode; actions?: ReactNode; tabs?: ReactNode;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  // As Title does: focus goes to the new page's heading, so that keyboard and screen reader users land there.
  useEffect(() => heading.current?.focus({ preventScroll: true }), []);
  return (
    <>
      {back && <p className="ent-back"><Link to={back.to}><Icon name="chevron_left" />{back.label}</Link></p>}
      <header className={`ent-head ent-t-${tone}`}>
        <div className="ent-id">
          <div className="ent-tile">{tile}</div>
          <div className="ent-main">
            <div className="ent-titlerow">
              <h1 ref={heading} tabIndex={-1}>{title}</h1>
              {chips && <div className="ent-chips">{chips}</div>}
            </div>
            {summary && <ul className="ent-meta">{summary}</ul>}
          </div>
          {actions && <div className="ent-actions" role="group" aria-label="Actions">{actions}</div>}
        </div>
        {tabs}
      </header>
    </>
  );
}

/** One fact of the header's line: a small icon and the words. */
export const Meta = ({ icon, title, children }: { icon: string; title?: string; children: ReactNode }) => (
  <li title={title}><Icon name={icon} />{children}</li>
);

/** The cards of a tab: as many columns as the width holds, and no empty half. `fill`: a last card alone in a row takes the whole row. */
export const FactGrid = ({ children, fill = false }: { children: ReactNode; fill?: boolean }) => (
  <div className="ent-wrap"><div className={fill ? "ent-grid fill" : "ent-grid"}>{children}</div></div>
);

/** A soft card in its own colour, with its icon in a tile. `level` is the heading's: 2 under the page's title, 3 inside a section. */
export function FactCard({ icon, tone = "accent", title, aside, level = 2, children }: {
  icon: string; tone?: Tone; title: ReactNode; aside?: ReactNode; level?: 2 | 3; children: ReactNode;
}) {
  const id = useId();
  const Heading = level === 2 ? "h2" : "h3";
  return (
    <section className={`ent-card ent-t-${tone}`} aria-labelledby={id}>
      <div className="ent-card-head">
        <span className="ent-ico" aria-hidden="true"><Icon name={icon} /></span>
        <Heading id={id}>{title}</Heading>
        {aside && <div className="ent-card-aside">{aside}</div>}
      </div>
      {children}
    </section>
  );
}

/** A titled part of a page that is not a card (the runs of a project, its pipeline): the tile, the title, what goes beside it. */
export function Section({ icon, tone = "accent", title, aside, children }: { icon: string; tone?: Tone; title: string; aside?: ReactNode; children: ReactNode }) {
  const id = useId();
  return (
    <section className={`ent-sec ent-t-${tone}`} aria-labelledby={id}>
      <div className="ent-card-head">
        <span className="ent-ico" aria-hidden="true"><Icon name={icon} /></span>
        <h2 id={id}>{title}</h2>
        {aside && <div className="ent-card-aside">{aside}</div>}
      </div>
      {children}
    </section>
  );
}

/** Label and value rows. `cols`: the label above the value, in as many columns as fit (a card across the width). */
export const FactList = ({ children, cols = false }: { children: ReactNode; cols?: boolean }) => <dl className={cols ? "ent-facts cols" : "ent-facts"}>{children}</dl>;

const missing = (v: ReactNode) => v === null || v === undefined || v === false || v === "";

/** The label muted and the value bright. A value that is missing reads as a muted dash and the reason (`none`), never as a blank. */
export function Fact({ label, icon, none, children }: { label: string; icon?: string; none?: string; children?: ReactNode }) {
  return (
    <div className="ent-fact">
      <dt>{icon && <Icon name={icon} />}{label}</dt>
      <dd>{missing(children) ? <span className="ent-none"><span aria-hidden="true">–</span> {none ?? "Not set"}</span> : children}</dd>
    </div>
  );
}

/** A time as it reads on a card: the date and the 12-hour time, and the relative form beside it (when it is not the date again). The exact time is the tooltip. */
export function When({ at }: { at: number | null | undefined }) {
  const relative = useTimePrefs().relative;
  const rel = formatRelative(at);
  return (
    <>
      <time dateTime={isoOf(at)} title={formatExact(at)}>{formatDateTime(at)}</time>
      {relative && rel !== formatDate(at) && <span className="ent-rel">{rel}</span>}
    </>
  );
}

/** A way to somewhere else, as a card: an icon tile, what it is, what you find there. */
export function LinkCard({ to, icon, tone = "accent", title, children }: { to: string; icon: string; tone?: Tone; title: string; children: ReactNode }) {
  return (
    <Link to={to} className={`ent-link ent-t-${tone}`}>
      <span className="ent-ico" aria-hidden="true"><Icon name={icon} /></span>
      <span className="ent-link-text"><strong>{title}</strong><span>{children}</span></span>
      <Icon name="chevron_right" className="ent-go" />
    </Link>
  );
}

/** A number that matters, big, with what it counts. */
export const BigNumber = ({ value, unit }: { value: number | string; unit: string }) => <p className="ent-big">{value}<small>{unit}</small></p>;

/** How much of something is used: a bar and its words for those who cannot see it. */
export const Usage = ({ used, of, label, tone = "accent" }: { used: number; of: number; label: string; tone?: Tone }) => (
  <progress className={`ent-bar ent-t-${tone}`} max={Math.max(of, 1)} value={Math.min(used, Math.max(of, 1))} aria-label={label}>{used} of {of}</progress>
);

/** A repository's address on one line. What does not fit is cut at its start: addresses that share a host and a group differ at their ends. */
export const RepoAddress = ({ url, className = "" }: { url: string; className?: string }) => (
  <span className={`one-line cut-start ${className}`} title={url}><bdi dir="ltr">{shortSource(url)}</bdi></span>
);
