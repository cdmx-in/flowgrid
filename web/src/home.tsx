// Home: a personal dashboard of what needs attention, what runs now, your projects and the week.
// One call, `/home`, scoped on the server to the projects the signed-in user may see.
import { useMemo } from "react";
import { api, type HomeData, type Me } from "./api";
import { Pill, sentence } from "./art";
import { Chip } from "./entity-ui";
import { clockFrom, elapsed, percent, serverNow, shortSource, stripMarks, stripSummary, successLine, weekLabel } from "./format";
import { breakable } from "./logbits";
import { asRole, ROLES, roleName, summary } from "./roles";
import { Empty, go, Link, Title, useAction, useData } from "./ui";
import { formatDuration } from "./time";
import { Time, useTimePrefs } from "./timeview";
import { ADMIN_PORTAL, Builders, Failed, Mark, NoBuilderWarning, Section, Skel, useTick } from "./userui";

type Card = HomeData["projects"][number];

/** Says that a row is the server's security check, not a build. */
const CheckChip = () => <Chip tone="teal" icon="shield_check">Security check</Chip>;

const FORGES = { github: "GitHub", bitbucket: "Bitbucket" };

function ProjectCard({ p, now, admin, builds }: { p: Card; now: number; admin: boolean; builds: boolean | undefined }) {
  const action = useAction();
  const marks = stripMarks(p.strip, now);
  // A project that has never run has one line that says so, beside its button.
  const idle = !p.last && !p.check;
  return (
    <li className="ucard pcard">
      <div className="pcard-top">
        <h3 className="wrap"><Link to={`/projects/${p.id}`}>{breakable(p.name)}</Link></h3>
        {/* An admin is an admin of every project: the badge would say so on every card. */}
        {!admin && <span className="badge">{roleName[asRole(p.role)]}</span>}
      </div>
      {p.source && <p className="muted cut-start" title={p.source}><bdi dir="ltr">{p.forge ? `${FORGES[p.forge]} · ` : ""}{shortSource(p.source)}</bdi></p>}
      {!idle && (
        <div className="pcard-state">
          <p className="pcard-last">
            {p.last ? (
              <>
                <Pill state={p.last.state} />
                <Link to={`/runs/${p.last.run_id}`}>Run {p.last.number}</Link>
                <span className="muted"><Time at={p.last.at} relative /></span>
              </>
            ) : <span className="muted">No builds yet</span>}
          </p>
          {p.check && (
            <p className="pcard-last">
              <CheckChip />
              <Pill state={p.check.state} />
              <Link to={`/runs/${p.check.run_id}`}>Run {p.check.number}</Link>
              <span className="muted"><Time at={p.check.at} relative /></span>
            </p>
          )}
        </div>
      )}
      {marks.length > 0 && <ol className="strip" aria-label={stripSummary(p.strip) + ", oldest first"}>{marks.map((m) => <Mark key={m.key} state={m.state} label={m.label} />)}</ol>}
      <div className={idle ? "pcard-foot pcard-idle" : "pcard-foot"}>
        {idle && <span className="muted">No runs yet</span>}
        {p.can_run && (
          <button type="button" disabled={action.busy || builds === false} aria-describedby={builds === false ? "no-builder" : undefined}
            title={builds === false ? "No runner can build" : undefined} onClick={() => action.run(async () =>
              go(`/runs/${(await api<{ id: number }>(`/projects/${p.id}/runs`, {})).id}`))}>
            {action.busy ? "Starting…" : "Run now"}
          </button>
        )}
        {action.error && <p className="alert" role="alert">{action.error}</p>}
      </div>
    </li>
  );
}

function Tiles({ data }: { data: HomeData }) {
  const zone = useTimePrefs().zone;
  const t = data.tiles;
  return (
    <Section id="week" title="This week" aside={<span className="muted">The last 7 days, {weekLabel(data.now)}{zone === "utc" ? " (UTC)" : ""}</span>}>
      <dl className="tiles">
        {/* The server counts builds only in all four: the words say so. */}
        <div className="tile"><dt>Builds</dt><dd>{t.runs}</dd><small>{t.runs === 0 ? "None yet this week" : "not counting skipped ones or security checks"}</small></div>
        <div className="tile"><dt>Success rate</dt><dd>{percent(t.success_rate)}</dd>
          <small>{successLine(t.succeeded, t.finished)}</small></div>
        <div className="tile"><dt>Median duration</dt><dd>{formatDuration(t.median_secs)}</dd>
          <small>{t.median_secs == null ? "No finished build to measure" : "of builds that succeeded, failed or timed out"}</small></div>
        <div className={"tile" + (t.failed > 0 ? " tile-bad" : "")}><dt>Failures</dt><dd>{t.failed}</dd>
          <small>{t.failed === 0 ? "None" : "failed, timed out or lost"}</small></div>
      </dl>
    </Section>
  );
}

function Attention({ data, builds }: { data: HomeData; builds: boolean | undefined }) {
  const items = data.attention;
  const clear = items.length === 0 && <p className="u-ok"><svg className="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7.500" /></svg>Nothing needs your attention.</p>;
  return (
    <Section id="attention" title="Needs attention">
      {builds === false ? <NoBuilderWarning /> : builds && clear}
      {items.length > 0 && (
        <ul className="ulist">
          {items.map((a) => (
            <li key={`${a.kind}-${a.run_id}`} className="ucard urow">
              <Pill state={a.state} />
              <span className="wrap">
                <strong><Link to={`/projects/${a.project_id}`}>{a.project}</Link></strong>{" "}
                {a.check && <><CheckChip />{" "}</>}
                {a.kind === "failed" ? (a.check ? "failed" : "latest build failed") : "has a run that is not starting"}
                {a.reason && <span className="muted"> · {a.kind === "stuck" ? sentence(a.reason) : a.reason}</span>}
              </span>
              <span className="muted urow-end"><Link to={`/runs/${a.run_id}`}>Run {a.number}</Link> · <Time at={a.at} relative /></span>
            </li>
          ))}
        </ul>
      )}
      {data.attention_total > items.length && <p className="muted">Showing {items.length} of {data.attention_total}. The newest failures and the longest waits come first.</p>}
    </Section>
  );
}

function Active({ data, now }: { data: HomeData; now: number }) {
  const rows = data.active;
  return (
    <Section id="active" title="Running and queued now" aside={data.active_total > 0 && <span className="muted">{data.active_total} in all</span>}>
      {rows.length === 0 ? <p className="muted">Nothing is running or waiting.</p> : (
        <ul className="ulist">
          {rows.map((r) => {
            const running = r.state === "running";
            const secs = elapsed(running ? r.started_at ?? r.created_at : r.created_at, now);
            return (
              <li key={r.run_id} className="ucard urow">
                <Pill state={r.state} />
                <span className="wrap">
                  <strong><Link to={`/projects/${r.project_id}`}>{r.project}</Link></strong>{" "}
                  <Link to={`/runs/${r.run_id}`}>Run {r.number}</Link>
                  {r.check && <>{" "}<CheckChip /></>}
                  {r.reason && <span className="muted"> · Waiting: {r.reason}</span>}
                </span>
                <span className="muted urow-end">{running ? "Running for " : "Waiting "}<b className="tick">{formatDuration(secs)}</b></span>
              </li>
            );
          })}
        </ul>
      )}
      {data.active_total > rows.length && <p className="muted">and {data.active_total - rows.length} more.</p>}
    </Section>
  );
}

function NoProjects({ admin }: { admin: boolean }) {
  return admin ? (
    <Empty title="There are no projects yet">
      Add one in the <Link to={ADMIN_PORTAL}>admin portal</Link>, or connect GitHub there.
    </Empty>
  ) : (
    <Empty title="You are not a member of any project yet">
      Ask an administrator to add you.
    </Empty>
  );
}

/** What each role can do, for a person who has none yet. */
function WhatRolesCanDo() {
  return (
    <Section id="roles" title="What an administrator can give you">
      <ul className="ulist">
        {ROLES.filter((r) => r !== "admin").map((r) => (
          <li key={r} className="ucard urow"><span className="badge">{roleName[r]}</span><span>{summary[r]}</span></li>
        ))}
      </ul>
    </Section>
  );
}

function Skeleton() {
  return (
    <div aria-busy="true" aria-label="Loading your dashboard" role="status">
      <Skel className="skel-line wide" />
      <div className="tiles">{[0, 1, 2, 3].map((i) => <div key={i} className="tile"><Skel className="skel-line short" /><Skel className="skel-big" /></div>)}</div>
      <ul className="cards">{[0, 1, 2].map((i) => <li key={i} className="ucard"><Skel className="skel-line" /><Skel className="skel-line short" /><Skel className="skel-strip" /></li>)}</ul>
    </div>
  );
}

/** "You are an operator in 3 projects.", or the highest role when they differ. */
function roleLine(data: HomeData) {
  const roles = new Set(data.projects.map((p) => asRole(p.role)));
  const n = data.projects_total;
  const projects = `${n} project${n === 1 ? "" : "s"}`;
  const top = ROLES[Math.max(...[...roles].map((r) => ROLES.indexOf(r)))]!;
  const name = roleName[top].toLowerCase();
  if (roles.size === 1 && n === data.projects.length) return <>You are {/^[aeiou]/.test(name) ? "an" : "a"} <strong>{name}</strong> in {projects}.</>;
  return <>You are in {projects}. Your highest role is <strong>{name}</strong>.</>;
}

export function Home({ me }: { me: Me }) {
  const { data, error, reload } = useData<HomeData>("/home", 5000);
  const live = !!data && data.active.length > 0;
  const tick = useTick(live);
  // The server's clock, taken once per answer. The tick only asks for a new render: the time is
  // read here, so that it moves on between answers.
  void tick;
  const clock = useMemo(() => clockFrom(data?.now ?? 0, Date.now()), [data]);
  const now = serverNow(clock, Date.now());
  /** `builds`: whether a runner can build, or `undefined` until the server has said. */
  const dashboard = (data: HomeData, builds: boolean | undefined) => (
    <>
      <Tiles data={data} />
      <Attention data={data} builds={builds} />
      <Active data={data} now={now} />
      <Section id="projects" title={me.admin ? "All projects" : "My projects"}
        aside={<Link to="/projects">All projects as a list</Link>}>
        <ul className="cards">{data.projects.map((p) => <ProjectCard key={p.id} p={p} now={now} admin={me.admin} builds={builds} />)}</ul>
        {data.projects_total > data.projects.length && (
          <p className="muted">Showing the first {data.projects.length} of {data.projects_total}, by name. <Link to="/projects">See them all</Link>.</p>
        )}
        {data.projects.length > 8 && <p className="muted u-phone">Showing 8 of {data.projects_total}. <Link to="/projects">See them all</Link>.</p>}
      </Section>
    </>
  );
  return (
    <div className="up">
      <Title>Hello, {me.name || me.email}</Title>
      {!data ? (
        error ? <Failed what="your dashboard" message={error} retry={reload} /> : <Skeleton />
      ) : (
        <>
          {(me.admin || data.projects.length > 0) && <p className="lead">
            {me.admin ? <>You are an administrator and see every project here. Users, runners and settings are in the <Link to={ADMIN_PORTAL}>admin portal</Link>.</>
              : data.projects.length === 0 ? null
              : <>{roleLine(data)}</>}
          </p>}
          {error && <p className="alert" role="alert">Could not refresh: {error}. Showing the last answer. <button type="button" onClick={reload}>Try again</button></p>}
          {data.projects.length === 0 ? (
            <>
              <NoProjects admin={me.admin} />
              {!me.admin && <WhatRolesCanDo />}
            </>
          ) : me.admin ? <Builders>{(builds) => dashboard(data, builds)}</Builders> : dashboard(data, true)}
        </>
      )}
    </div>
  );
}
