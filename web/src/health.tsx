// The health page: what the server, its queue, runners and forges are doing, for an admin.
// The numbers come from one call, `/health/stats`. What they mean is decided in stats.ts.
import { type ReactNode, useEffect, useState } from "react";
import {
  BAR_WIDTH, type Bucket, type Forge, type Reason, type RunnerRow, SLOT, type Stats, change, count, dayLabel,
  deriveStatus, diskFree, formatBytes, formatDuration, hourLabel, niceMax, percent, relativeTime, stackBars,
  staleAfter, staleness, successRate, total, untilTime,
} from "./stats";
import type { Runner } from "./api";
import { sentence } from "./art";
import { Time } from "./timeview";
import { labelClass, Link, Loading, Title, useData } from "./ui";

const glyphs = {
  ok: "M4 12.5l5 5L20 6.5",
  degraded: "M12 4l9 16H3zM12 10v4M12 17h.01",
  not_ready: "M12 3a9 9 0 1 0 .01 0M8.5 8.5l7 7M15.5 8.5l-7 7",
  info: "M12 3a9 9 0 1 0 .01 0M12 11v5M12 8h.01",
  online: "M4 12.5l5 5L20 6.5",
  paused: "M9 6v12M15 6v12",
  offline: "M12 4a8 8 0 1 0 .01 0",
  outdated: "M12 4l9 16H3zM12 10v4M12 17h.01",
};
const Glyph = ({ name }: { name: keyof typeof glyphs }) => (
  <svg className="h-glyph" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d={glyphs[name]} /></svg>
);

/** Ticks while the page is visible, so that "3s ago" moves. Only what shows it re-renders. */
function useAge(since: number) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => document.hidden || setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return Math.max(0, Math.round((now - since) / 1000));
}

/** True once data that arrived at `fetched` is too old, and false again at the next. Flips once, not every second. */
function useLate(fetched: number) {
  const [late, setLate] = useState(false);
  useEffect(() => {
    setLate(false);
    const wait = (staleAfter() + 1) * 1000 - (Date.now() - fetched);
    const timer = setTimeout(() => setLate(true), Math.max(0, wait));
    return () => clearTimeout(timer);
  }, [fetched]);
  return late;
}


type Tone = "ok" | "warn" | "bad";

function Tile({ label, value, caption, tone }: { label: string; value: ReactNode; caption: ReactNode; tone?: Tone }) {
  return (
    <div className={"h-tile" + (tone ? " tone-" + tone : "")}>
      <dt>
        {label}
        {(tone === "warn" || tone === "bad") && (
          <span className="h-mark"><Glyph name="degraded" /><span className="sr">{tone === "bad" ? "Serious problem" : "Warning"}</span></span>
        )}
      </dt>
      <dd className="h-value">{value}</dd>
      <dd className="h-caption">{caption}</dd>
    </div>
  );
}

function Card({ title, aside, children, wide }: { title: string; aside?: ReactNode; children: ReactNode; wide?: boolean }) {
  return (
    <section className={"h-card" + (wide ? " wide" : "")}>
      <header><h2>{title}</h2>{aside}</header>
      {children}
    </section>
  );
}

/** What to do about what is wrong in this card. */
function Hint({ reasons }: { reasons: Reason[] }) {
  return (
    <>
      {reasons.map((r) => (
        <p key={r.id} className={"h-hint sev-" + r.severity}>
          <Glyph name={r.severity === "info" ? "info" : "degraded"} />
          <span><strong>{r.severity === "info" ? "Next step: " : "What to do: "}</strong>{r.hint}{" "}
            {r.to && <Link to={r.to}>Open</Link>}</span>
        </p>
      ))}
    </>
  );
}

function Banner({ level, reasons, stale }: { level: "ok" | "degraded" | "not_ready"; reasons: Reason[]; stale: boolean }) {
  const words = { ok: "Everything is healthy", degraded: "Degraded", not_ready: "Not ready" };
  const issues = reasons.filter((r) => r.severity !== "info");
  const notes = reasons.filter((r) => r.severity === "info");
  return (
    <section className={"h-banner is-" + level} role="status" aria-label="Overall status">
      <Glyph name={level} />
      <div>
        <h2>{words[level]}{level === "degraded" && ` \u2013 ${issues.length} ${issues.length === 1 ? "issue" : "issues"}`}</h2>
        {level === "ok" && notes.length === 0 && <p>The server answers, the queue moves, and nothing needs attention.</p>}
        {level === "ok" && notes.length > 0 && <p>Nothing is wrong. {notes.length === 1 ? "One note" : `${notes.length} notes`} below.</p>}
        {level === "not_ready" && <p>The server is running but cannot do its work. A load balancer would stop sending it traffic.</p>}
        {issues.length > 0 && (
          <ul>
            {issues.map((r) => (
              <li key={r.id} className={"sev-" + r.severity}><strong>{r.severity === "bad" ? "Serious" : "Warning"}</strong> {r.title}
                {r.action && r.to && <> · <Link to={r.to}>{r.action}</Link></>}</li>
            ))}
          </ul>
        )}
        {stale && <p className="h-stale-note">These numbers may be out of date, see the notice above.</p>}
      </div>
    </section>
  );
}

/** One chart: stacked bars of finished runs, a legend, and the same numbers as a table. */
function RunsChart({ heading, caption, per, buckets, label }: {
  heading: string; caption: string; per: "hour" | "day"; buckets: Bucket[]; label: (t: number) => string;
}) {
  const max = niceMax(Math.max(0, ...buckets.map(total)));
  const bars = stackBars(buckets, 100, max);
  const sum = (k: "success" | "failure" | "other") => buckets.reduce((n, b) => n + b[k], 0);
  const [passed, failed, other] = [sum("success"), sum("failure"), sum("other")];
  const all = passed + failed + other;
  const summary = all === 0
    ? `${heading}: no runs finished.`
    : `${heading}: ${count(all)} runs finished, ${count(passed)} passed, ${count(failed)} failed, ${count(other)} cancelled or skipped. The busiest ${per} had ${count(Math.max(...buckets.map(total)))}.`;
  const width = buckets.length * SLOT;
  return (
    <figure className="h-card h-chart">
      <figcaption>
        <h2>{heading}</h2>
        <p className="h-sub">{caption}</p>
        <p className="h-sub">The scale goes up to {max} {max === 1 ? "run" : "runs"} per {per}.</p>
      </figcaption>
      <div className="h-plot">
        <svg className="h-bars" viewBox={`0 0 ${width} 100`} preserveAspectRatio="none" role="img" aria-label={summary}>
          <line className="h-grid" x1="0" x2={width} y1="0.5" y2="0.5" />
          <line className="h-grid" x1="0" x2={width} y1="50" y2="50" />
          <line className="h-axis-line" x1="0" x2={width} y1="99.5" y2="99.5" />
          {bars.map((bar, i) => {
            const b = buckets[i]!;
            const n = total(b);
            return (
              <g key={b.t}>
                <title>{`${label(b.t)}: ${n === 0 ? "no runs" : `${n} ${n === 1 ? "run" : "runs"}, ${b.success} passed, ${b.failure} failed, ${b.other} other`}`}</title>
                <rect className="h-hit" x={i * SLOT} y="0" width={SLOT} height="100" />
                {bar.segments.map((s) => (
                  <rect key={s.kind} className={"seg seg-" + s.kind} x={bar.x} y={s.y} width={BAR_WIDTH} height={s.h} />
                ))}
              </g>
            );
          })}
        </svg>
        {all === 0 && <p className="h-plot-empty">No runs finished in this period</p>}
      </div>
      <div className="h-axis" aria-hidden="true">
        <span>{label(buckets[0]!.t)}</span>
        <span>{per === "hour" ? "Now" : "Today"}</span>
      </div>
      <ul className="h-legend">
        <li><svg viewBox="0 0 10 10" aria-hidden="true"><rect className="seg seg-success" width="10" height="10" /></svg>Passed <b>{count(passed)}</b></li>
        <li><svg viewBox="0 0 10 10" aria-hidden="true"><rect className="seg seg-failure" width="10" height="10" /></svg>Failed <b>{count(failed)}</b></li>
        <li><svg viewBox="0 0 10 10" aria-hidden="true"><rect className="seg seg-other" width="10" height="10" /></svg>Cancelled or skipped <b>{count(other)}</b></li>
      </ul>
      <details className="h-details">
        <summary>Show as a table</summary>
        <div className="h-scroll" tabIndex={0} role="region" aria-label={`${heading}, as a table`}>
        <table className="h-table h-plain">
          <caption className="sr">{summary}</caption>
          <thead><tr><th scope="col">{per === "hour" ? "Hour" : "Day"}</th><th scope="col">Passed</th><th scope="col">Failed</th><th scope="col">Other</th></tr></thead>
          <tbody>
            {[...buckets].reverse().map((b) => (
              <tr key={b.t}><th scope="row">{label(b.t)}</th><td>{b.success}</td><td>{b.failure}</td><td>{b.other}</td></tr>
            ))}
          </tbody>
        </table>
        </div>
      </details>
    </figure>
  );
}

function Meter({ value, max, tone, label }: { value: number; max: number; tone: Tone; label: string }) {
  return <progress className={"h-meter tone-" + tone} value={value} max={max} aria-label={label} />;
}

function RunnerTable({ rows }: { rows: RunnerRow[] }) {
  return (
    <table className="h-table h-runners">
      <caption className="sr">Runners, not counting those that were revoked</caption>
      <thead>
        <tr><th scope="col">Runner</th><th scope="col">State</th><th scope="col">Last seen</th><th scope="col">Slots in use</th><th scope="col">Labels</th></tr>
      </thead>
      <tbody>
        {rows.map((r) => (
          <tr key={r.id}>
            <th scope="row">
              <span className="wrap">{r.name}</span>
              {r.restricted && <span className="h-tag">Dedicated</span>}
            </th>
            <td data-label="State"><span className={"h-chip state-" + r.state}><Glyph name={r.state} />{sentence(r.state)}</span></td>
            <td data-label="Last seen">{r.seen_secs_ago == null ? "Never" : relativeTime(r.seen_secs_ago)}</td>
            <td data-label="Slots in use">
              <span className="h-num">{r.in_use} of {r.capacity}</span>
              <Meter value={r.in_use} max={Math.max(1, r.capacity)} tone="ok" label={`${r.name}: ${r.in_use} of ${r.capacity} slots in use`} />
            </td>
            <td data-label="Labels">
              {r.labels ? r.labels.split(",").map((l, i) => <span key={`${i}-${l}`} className={`h-tag ${labelClass(l)}`}>{l}</span>) : <span className="muted">None</span>}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function ForgeCard({ forge, now, reasons }: { forge: Forge; now: number; reasons: Reason[] }) {
  const name = forge.name === "github" ? "GitHub" : sentence(forge.name);
  if (!forge.connected) {
    return (
      <Card title={`${name} and polling`}>
        <p className="h-empty">{name} is not connected, so nothing is polled. Connect it to build on push, tag and pull request.</p>
        {/* A full page load on purpose, as in Settings: only that page's own security policy lets its form reach github.com. */}
        <p><a href="/github">Connect {name}</a></p>
      </Card>
    );
  }
  const ago = (at: number | null) => (at == null ? "Not yet" : relativeTime(now - at));
  return (
    <Card title={`${name} and polling`}>
      <dl className="h-facts">
        <div><dt>Repositories</dt><dd>{count(forge.projects)}{forge.failing_projects > 0 && <span className="h-bad"> ({forge.failing_projects} failing)</span>}</dd></div>
        <div><dt>Last poll</dt><dd>{ago(forge.last_poll_at)}{forge.last_poll_at != null && <span className="muted">, took {forge.last_poll_millis < 1000 ? "under 1s" : formatDuration(forge.last_poll_millis / 1000)}</span>}</dd></div>
        <div><dt>Last clean poll</dt><dd>{ago(forge.last_clean_at)}</dd></div>
        <div><dt>Next poll</dt><dd>{forge.next_poll_at == null ? "Soon" : untilTime(forge.next_poll_at - now)}</dd></div>
        <div><dt>Rate limit</dt><dd>{forge.paused_secs > 0 ? <span className="h-bad">Paused for {formatDuration(forge.paused_secs)}</span> : "Not limited"}{forge.budget_left != null && <span className="muted">, {count(forge.budget_left)} requests left</span>}</dd></div>
        <div><dt>Rounds with errors</dt><dd>{count(forge.errors)}<span className="muted"> since start</span></dd></div>
      </dl>
      <Hint reasons={reasons} />
    </Card>
  );
}

export function Health() {
  const { data, error, reload } = useData<Stats>("/health/stats", 10_000);
  const fleet = useData<Runner[]>("/runners", 10_000);
  const [fetched, setFetched] = useState(Date.now);
  useEffect(() => { if (data) setFetched(Date.now()); }, [data]);
  // Coming back to the tab is a reason to look again at once, not in up to ten seconds.
  useEffect(() => {
    const back = () => { if (!document.hidden) reload(); };
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  }, [reload]);
  const late = useLate(fetched);
  // Both, so that the page never says "healthy" before it knows what the runners take.
  if (!data || !(fleet.data || fleet.error)) return <Loading error={error} />;

  const stale = staleness(late ? Infinity : 0, Boolean(error)) === "stale";
  const status = deriveStatus(data, fleet.data);
  const about = (area: Reason["area"]) => status.reasons.filter((r) => r.area === area);
  const { server, queue, runs, runners, security } = data;
  const day = runs.day;
  const dayTotal = total(day);
  const rate = successRate(day);
  const free = diskFree(server);
  const registered = runners.online + runners.paused + runners.offline + runners.outdated;
  const diskTone: Tone = about("server").some((r) => r.id === "disk" && r.severity === "bad") ? "bad" : about("server").some((r) => r.id === "disk") ? "warn" : "ok";
  const waitTone: Tone = queue.oldest_wait_secs == null ? "ok" : about("queue").some((r) => r.severity === "bad") ? "bad" : about("queue").length ? "warn" : "ok";
  const runnerTone: Tone = runners.online === 0 && registered > 0 ? "bad" : runners.offline + runners.outdated > 0 ? "warn" : "ok";

  return (
    <div className="health">
      <svg className="h-defs" aria-hidden="true" focusable="false">
        <defs>
          <pattern id="h-hatch" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
            <rect className="hatch-back" width="6" height="6" />
            <rect className="hatch-line" width="2.5" height="6" />
          </pattern>
        </defs>
      </svg>
      <Title aside={<Updated fetched={fetched} stale={stale} />}>Health</Title>
      {stale && <StaleNotice fetched={fetched} error={error} reload={reload} />}
      <Banner level={status.level} reasons={status.reasons} stale={stale} />

      <dl className="h-tiles">
        <Tile label="Runs, last 24 hours" value={count(dayTotal)}
          caption={dayTotal === 0 && runs.day_before === 0 ? "No runs have finished yet" : change(dayTotal, runs.day_before, "24 hours")} />
        <Tile label="Success rate" value={rate == null ? "\u2014" : `${rate}%`}
          caption={rate == null ? "Nothing has passed or failed in 24 hours" : `${count(day.success)} passed of ${count(day.success + day.failure)}`}
          tone={rate == null ? undefined : rate < 50 ? "bad" : rate < 80 ? "warn" : "ok"} />
        <Tile label="Median duration" value={formatDuration(day.p50_secs)}
          caption={day.p95_secs == null ? "No finished runs to time" : `95th percentile ${formatDuration(day.p95_secs)}`} />
        <Tile label="Queue" value={count(queue.queued)} tone={waitTone}
          caption={queue.oldest_wait_secs == null ? "Nothing is waiting" : `Oldest has waited ${formatDuration(queue.oldest_wait_secs)}`} />
        <Tile label="Runners online" value={count(runners.online)} tone={runnerTone}
          caption={registered === 0 ? "None registered" : `${count(registered)} registered, ${runners.in_use} of ${runners.capacity} slots in use`} />
        <Tile label="Uptime" value={formatDuration(server.uptime_secs)} caption={`Version ${server.version}`} />
        <Tile label="Memory" value={formatBytes(server.memory_bytes)} caption={server.memory_bytes == null ? "Not reported on this system" : "Resident, this process"} />
        <Tile label="Database" value={formatBytes(server.db_bytes + server.wal_bytes)} caption={`Write-ahead log ${formatBytes(server.wal_bytes)}`} />
      </dl>

      <div className="h-cards two">
        <RunsChart heading="Runs, last 24 hours" per="hour" buckets={runs.hourly} label={(t) => hourLabel(t)}
          caption="Finished runs by hour. Each bar is one UTC hour, named by when it starts in your time zone. The last bar is this hour so far." />
        <RunsChart heading="Runs, last 7 days" per="day" buckets={runs.daily} label={dayLabel}
          caption="Finished runs by day, cut at midnight UTC. The last bar is today so far." />
      </div>

      <Card title="Runners" wide aside={<Link to="/mgmt/runners">Manage runners</Link>}>
        {runners.listed.length === 0
          ? <p className="h-empty">No runner is registered. Runners call this server, so they can sit behind a firewall. Create a registration token on the Runners page to add one.</p>
          : <RunnerTable rows={runners.listed} />}
        <p className="h-sub">
          {registered === 0 ? "" : `Online ${runners.online}, paused ${runners.paused}, offline ${runners.offline}, outdated ${runners.outdated}`}
          {runners.revoked > 0 && `${registered === 0 ? "Revoked" : ", revoked"} ${runners.revoked}`}
          {registered > 0 && `. Slots: ${runners.in_use} in use of ${runners.capacity} on runners that can take work.`}
        </p>
        {runners.listed.length >= 100 && <p className="h-sub">Showing the first 100.</p>}
        <Hint reasons={about("runners")} />
        <Hint reasons={about("queue")} />
      </Card>

      <div className="h-cards three">
        <Card title="Server">
          <dl className="h-facts">
            <div><dt>Version</dt><dd>{server.version}</dd></div>
            <div><dt>Started</dt><dd><Time at={server.started_at} /></dd></div>
            <div><dt>Uptime</dt><dd>{formatDuration(server.uptime_secs)}</dd></div>
            <div><dt>Database file</dt><dd>{formatBytes(server.db_bytes)}<span className="muted">, log {formatBytes(server.wal_bytes)}</span></dd></div>
            <div><dt>Logs on disk</dt><dd>{server.log_bytes == null ? "Measuring" : formatBytes(server.log_bytes)}</dd></div>
            <div><dt>Data directory</dt><dd className="h-path"><code>{server.data_dir}</code></dd></div>
          </dl>
          <div className="h-disk">
            <p>
              <strong>Disk</strong>{" "}
              {free == null ? <span className="muted">not reported on this system</span>
                : <>{formatBytes(server.disk_free_bytes)} free of {formatBytes(server.disk_total_bytes)} <span className="muted">({percent(server.disk_free_bytes ?? 0, server.disk_total_bytes ?? 0)}% free)</span></>}
            </p>
            {free != null && <Meter value={(server.disk_total_bytes ?? 0) - (server.disk_free_bytes ?? 0)} max={server.disk_total_bytes ?? 1} tone={diskTone} label="Disk used" />}
          </div>
          <Hint reasons={about("server")} />
        </Card>
        {data.forges.map((f) => <ForgeCard key={f.name} forge={f} now={data.now} reasons={about("forges")} />)}
        <Card title="Security">
          <dl className="h-facts">
            <div><dt>Failed logins</dt><dd>{count(security.login_failures)}<span className="muted"> since start</span></dd></div>
            <div><dt>Turned away</dt><dd>{count(security.lockouts)}<span className="muted"> since start</span></dd></div>
            <div><dt>Password hashing</dt><dd>{security.hashing_in_use} of {security.hashing_limit} in use</dd></div>
          </dl>
          <p className="h-sub">After ten wrong passwords for one name, or fifty from one address, further tries are refused for ten minutes. The counters start again when the server restarts.</p>
          <Hint reasons={about("security")} />
        </Card>
      </div>
    </div>
  );
}

function Updated({ fetched, stale }: { fetched: number; stale: boolean }) {
  const age = useAge(fetched);
  return (
    <p className={"h-updated" + (stale ? " is-stale" : "")}>
      {stale && <span className="h-chip state-outdated"><Glyph name="degraded" />Stale</span>}
      <span>Updated {relativeTime(age)}</span>
    </p>
  );
}

function StaleNotice({ fetched, error, reload }: { fetched: number; error: string; reload: () => Promise<void> }) {
  const age = useAge(fetched);
  return (
    <p className="h-stale" role="alert">
      <Glyph name="degraded" />
      <span>{error ? `Could not refresh: ${error}. ` : "The page has not refreshed for a while. "}
        Showing what the server said {relativeTime(age)}.</span>
      <button type="button" onClick={reload}>Try again</button>
    </p>
  );
}
