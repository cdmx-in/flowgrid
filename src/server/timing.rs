//! Why a run took as long as it did, in plain code: no model is asked anything here. What was not
//! measured is `null`, never a guess.

use super::api::missing;
use super::auth::{Caller, RunAccess};
use super::db::Access;
use super::db::runs::{self, Baseline, Like, StepRow, StepTime, Timed};
use super::{App, Fail, now};
use axum::Json;
use axum::extract::{Extension, State};
use serde::Serialize;
use std::collections::HashMap;

/// How many runs before this one it is compared with.
const BASELINE: i64 = 20;
/// "Slower than usual" needs this many of them, and both of the margins below.
const MIN_SAMPLES: usize = 5;
const SLOWER_BY_SECS: i64 = 30;

/// A duration against what is usual for it.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Spread {
    pub seconds: Option<i64>,
    pub median: Option<i64>,
    pub p90: Option<i64>,
    pub samples: usize,
    pub slower: bool,
}

impl Spread {
    fn new(seconds: Option<i64>, mut usual: Vec<i64>) -> Self {
        usual.sort_unstable();
        let samples = usual.len();
        let median = super::health::percentile(&usual, 50);
        let slower = match (seconds, median) {
            // Over one and a half times the median, and half a minute longer: in whole numbers.
            (Some(s), Some(m)) => samples >= MIN_SAMPLES && s * 2 > m * 3 && s - m > SLOWER_BY_SECS,
            _ => false,
        };
        Spread {
            seconds,
            median,
            p90: super::health::percentile(&usual, 90),
            samples,
            slower,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StepTiming {
    pub idx: i64,
    pub name: String,
    pub state: String,
    /// Percent of the run's own time.
    pub share: Option<i64>,
    #[serde(flatten)]
    pub time: Spread,
}

#[derive(Debug, Serialize)]
pub struct Timing {
    pub state: String,
    /// From when the run was made to when a runner took it.
    pub queue: Spread,
    /// Why it was still queued, as last seen. Empty: it was never seen waiting.
    pub waited_for: String,
    /// From when a runner took the run to when it ended, or until now.
    pub total: Spread,
    pub steps: Vec<StepTiming>,
    /// The successful runs before this one that it is compared with.
    pub baseline_runs: usize,
    /// The runner had not run this project before: nothing was cached there.
    pub first_on_runner: Option<bool>,
    /// The pipeline differs from the newest run of the baseline. `null`: nothing to compare with.
    pub pipeline_changed: Option<bool>,
}

/// The seconds between two stamps, if both were made.
fn between(from: Option<i64>, to: Option<i64>) -> Option<i64> {
    Some((to? - from?).max(0))
}

fn analyse(
    run: &Timed,
    steps: Vec<StepRow>,
    baseline: &[Baseline],
    usual: Vec<StepTime>,
    now: i64,
) -> Timing {
    // What still runs is measured until now.
    let end = |state: &str, at: Option<i64>| at.or((state == "running").then_some(now));
    let total = between(run.started_at, end(&run.state, run.finished_at));
    let mut by_name: HashMap<String, Vec<i64>> = HashMap::new();
    for s in usual {
        by_name.entry(s.name).or_default().push(s.seconds.max(0));
    }
    let steps = steps
        .into_iter()
        .map(|s| {
            let seconds = between(s.started_at, end(&s.state, s.finished_at));
            StepTiming {
                share: match (seconds, total) {
                    (Some(s), Some(t)) if t > 0 => Some(((s * 100 + t / 2) / t).min(100)),
                    _ => None,
                },
                time: Spread::new(seconds, by_name.get(&s.name).cloned().unwrap_or_default()),
                idx: s.idx,
                name: s.name,
                state: s.state,
            }
        })
        .collect();
    let queued_until = run.started_at.or((run.state == "queued").then_some(now));
    Timing {
        state: run.state.clone(),
        queue: Spread::new(
            between(Some(run.created_at), queued_until),
            baseline
                .iter()
                .filter_map(|b| between(Some(b.created_at), b.started_at))
                .collect(),
        ),
        waited_for: run.waited.clone(),
        total: Spread::new(
            total,
            baseline
                .iter()
                .filter_map(|b| between(b.started_at, b.finished_at))
                .collect(),
        ),
        steps,
        baseline_runs: baseline.len(),
        first_on_runner: run.first_on_runner,
        pipeline_changed: baseline
            .first()
            .filter(|_| !run.job.is_empty())
            .map(|b| b.job != run.job),
    }
}

/// The timing of a run the access sees. `None`: no such run, for it.
pub async fn of(app: &App, access: &Access, run_id: i64) -> anyhow::Result<Option<Timing>> {
    let Some(run) = runs::timed(&app.store, access, run_id).await? else {
        return Ok(None);
    };
    let like = Like {
        project_id: run.project_id,
        before: run_id,
        kind: &run.kind,
        ref_name: &run.ref_name,
        gate: &run.gate,
        pool: &run.pool,
        limit: BASELINE,
    };
    let steps = runs::steps(&app.store, access, run_id).await?;
    let baseline = runs::baseline(&app.store, access, like).await?;
    let usual = runs::baseline_steps(&app.store, access, like).await?;
    Ok(Some(analyse(&run, steps, &baseline, usual, now())))
}

pub async fn get(
    Extension(user): Extension<Caller>,
    Extension(access): Extension<RunAccess>,
    State(app): State<App>,
) -> Result<Json<Timing>, Fail> {
    of(&app, &Access::of(&user), access.run_id)
        .await?
        .map(Json)
        .ok_or_else(missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slower_than_usual_needs_samples_and_both_margins() {
        let slower = |s, usual: &[i64]| Spread::new(Some(s), usual.to_vec()).slower;
        assert!(slower(200, &[100; 5]));
        assert!(!slower(200, &[100; 4]), "too few");
        assert!(!slower(150, &[100; 5]), "not over 1.5 times");
        assert!(!slower(31, &[10; 5]), "not 30 s longer");
        assert!(!slower(40, &[10; 5]), "exactly 30 s longer");
        assert!(slower(41, &[10; 5]));
        assert_eq!(Spread::new(None, vec![]), Spread::default());
    }

    fn step(name: &str, state: &str, from: Option<i64>, to: Option<i64>) -> StepRow {
        StepRow {
            idx: 0,
            name: name.into(),
            state: state.into(),
            exit_code: None,
            started_at: from,
            finished_at: to,
            skip_reason: String::new(),
        }
    }

    #[test]
    fn what_was_not_measured_is_not_made_up() {
        let run = Timed {
            project_id: 1,
            gate: String::new(),
            pool: "build".into(),
            state: "running".into(),
            kind: "manual".into(),
            ref_name: String::new(),
            job: "b".into(),
            created_at: 100,
            started_at: Some(110),
            finished_at: None,
            waited: "every matching runner is busy".into(),
            first_on_runner: Some(true),
        };
        let before = Baseline {
            sha: String::new(),
            job: "a".into(),
            created_at: 0,
            started_at: Some(2),
            finished_at: Some(12),
        };
        let steps = vec![
            step("build", "success", Some(110), Some(140)),
            step("test", "running", Some(140), None),
            step("push", "queued", None, None),
        ];
        let usual = vec![StepTime {
            name: "build".into(),
            seconds: 8,
        }];
        let t = analyse(&run, steps, &[before], usual, 170);
        assert_eq!((t.queue.seconds, t.total.seconds), (Some(10), Some(60)));
        assert_eq!(t.total.median, Some(10));
        let seen: Vec<_> = t.steps.iter().map(|s| (s.time.seconds, s.share)).collect();
        assert_eq!(
            seen,
            [(Some(30), Some(50)), (Some(30), Some(50)), (None, None)]
        );
        assert_eq!(
            (t.steps[0].time.median, t.steps[1].time.median),
            (Some(8), None)
        );
        assert_eq!(t.pipeline_changed, Some(true));
        assert_eq!(
            analyse(&run, vec![], &[], vec![], 170).pipeline_changed,
            None
        );
    }
}
