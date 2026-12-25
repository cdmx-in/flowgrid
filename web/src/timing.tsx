// How long a run took, against what is usual for it. The server measures and compares: this draws.
import type { Run, Spread, Timing } from "./api";
import { Chip, Usage } from "./entity-ui";
import { Explain } from "./explain";
import { Icon } from "./icons";
import { reveal } from "./run";
import { formatDuration } from "./time";
import { Alert } from "./ui";

export const took = (seconds: number | null) => (seconds === null ? "not measured" : formatDuration(seconds));

function Usual({ of }: { of: Spread }) {
  if (of.median === null) return <span className="muted">Usual time not measured</span>;
  return <span className="muted">Usually {formatDuration(of.median)}, 9 in 10 within {formatDuration(of.p90)}</span>;
}

const Slower = ({ of }: { of: Spread }) => (of.slower ? <Chip tone="rose" icon="clock">Slower than usual</Chip> : null);

function Fact({ label, of, note }: { label: string; of: Spread; note?: string }) {
  return (
    <div>
      <dt>{label}</dt>
      <dd><strong>{took(of.seconds)}</strong><Slower of={of} /><Usual of={of} />{note && <span className="muted">Seen waiting because {note}</span>}</dd>
    </div>
  );
}

export function TimingPanel({ run, data, error }: { run: Run; data?: Timing; error: string }) {
  if (!data) return <Alert>{error}</Alert>;
  const named = (idx: number, stored: string) => run.steps.find((s) => s.idx === idx)?.name ?? stored;
  const runs = data.baseline_runs;
  const slow = data.total.slower || data.queue.slower || data.steps.some((s) => s.slower);
  return (
    <details className="card timing" open={data.total.slower || undefined}>
      <summary>
        <Icon name="clock" />
        <strong>Timing: {took(data.total.seconds)}</strong>
        <Slower of={data.total} />
      </summary>
      <div className="body">
        <dl className="timing-facts">
          <Fact label="Waited for a runner" of={data.queue} note={data.waited_for} />
          <Fact label="Run time" of={data.total} />
        </dl>
        {data.steps.length > 0 && (
          <ul className="timing-steps" aria-label="Time of each step">
            {data.steps.map((s) => (
              <li key={s.idx}>
                <span className="timing-name"><a href={`#step-${s.idx}`} onClick={() => reveal(s.idx)}>{named(s.idx, s.name)}</a><Slower of={s} /></span>
                <strong>{took(s.seconds)}</strong>
                <Usage used={s.share ?? 0} of={100} label={`${named(s.idx, s.name)}: ${s.share === null ? "share not measured" : `${s.share}% of the run`}`} />
                <span className="muted">{s.share === null ? "" : `${s.share}% of the run. `}</span>
                <Usual of={s} />
              </li>
            ))}
          </ul>
        )}
        <ul className="timing-notes muted">
          <li>{runs === 0 ? "No earlier successful run to compare with." : `Compared with the last ${runs === 1 ? "successful run" : `${runs} successful runs`} of the same trigger.`}</li>
          {data.first_on_runner && <li>First run of this project on this runner, so nothing was cached there.</li>}
          {data.pipeline_changed && <li>The pipeline changed since the last successful run.</li>}
        </ul>
        {run.ai && !run.live && data.total.seconds !== null && (
          <Explain key={run.id} runId={run.id} about="slow" label={slow ? "Why was it slow?" : "What took the time?"} />
        )}
      </div>
    </details>
  );
}
