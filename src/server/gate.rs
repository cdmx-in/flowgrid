//! The security check: the server's own run on a commit. The repository's pipeline file has no
//! say in it, whether it skips steps, ignores failures or is not there at all. A runner of the
//! security pool scans with three scanners and sends each one's report; the server reads it,
//! keeps what was found (never source text or a secret), compares it with the default branch
//! and gives the verdict. Anything short of every report is not a pass.

use super::db::Access;
use super::db::gate::{self, Judged};
use super::{App, now, sarif};
use crate::pipeline::{Pipeline, Step};
use crate::protocol::State;
use anyhow::Context;

/// `runs.gate`, `runs.pool` and `runners.pool` of the check.
pub const SECURITY: &str = "security";

/// Each scanner: the step's name, the runner's built-in step, and the tool whose report it is.
const SCANNERS: [(&str, &str, &str); 4] = [
    ("secrets (gitleaks)", "gate-gitleaks", "gitleaks"),
    ("dependencies (Trivy)", "gate-trivy", "trivy"),
    ("code (Semgrep)", "gate-semgrep", "semgrep"),
    ("configuration (Trivy)", "gate-trivy-config", "trivy"),
];

/// The steps of a check, after the checkout. Each scanner runs even when another failed: what
/// the others find is still worth having, and the check does not pass either way.
pub fn pipeline() -> Pipeline {
    let step = |name: &str, uses: &str, on_failure: &str| Step {
        name: name.to_owned(),
        uses: uses.to_owned(),
        on_failure: on_failure.to_owned(),
        ..Step::default()
    };
    let prepare = step("prepare", "gate-prepare", "");
    Pipeline {
        depth: 1,
        cache: Vec::new(),
        steps: std::iter::once(prepare)
            .chain(SCANNERS.map(|(name, uses, _)| step(name, uses, "continue")))
            .collect(),
    }
}

/// The tool whose report step `step_index` of this job gives. The checkout is step 0.
fn tool_of(job: &str, step_index: i64) -> anyhow::Result<Option<&'static str>> {
    let job: Pipeline = serde_json::from_str(job).context("the run's job")?;
    let step = usize::try_from(step_index - 1)
        .ok()
        .and_then(|i| job.steps.get(i));
    Ok(step.and_then(|s| SCANNERS.iter().find(|x| x.1 == s.uses).map(|x| x.2)))
}

/// A report that will not be taken, and why, for the step's log.
#[derive(Debug)]
pub enum Report {
    Taken,
    Refused(&'static str),
    /// The step is not one that reports.
    NoSuchStep,
}

/// Reads and keeps one scanner's report of a run the runner holds (the route has checked that).
pub async fn report(
    app: &App,
    access: &Access,
    run_id: i64,
    step_index: i64,
    body: axum::body::Bytes,
) -> anyhow::Result<Report> {
    let Some(run) = gate::reporting(&app.store, access, run_id, step_index).await? else {
        return Ok(Report::NoSuchStep);
    };
    let Some(tool) = tool_of(&run.job, step_index)? else {
        return Ok(Report::NoSuchStep);
    };
    // The runner asks again when an answer was lost: the first report counts.
    if run.reported {
        return Ok(Report::Taken);
    }
    let held = app.clone();
    // Megabytes of JSON and a redaction for each title: off the request's thread.
    let parsed =
        tokio::task::spawn_blocking(move || sarif::parse(tool, &body, |data| held.key.tag(data)))
            .await?;
    let (found, unscanned) = match parsed {
        Ok(parsed) => parsed,
        Err(why) => return Ok(Report::Refused(why)),
    };
    let found = serde_json::to_string(&found)?;
    let tx = app.store.begin().await?;
    // Again under the transaction, so that two reports of one step cannot both be kept.
    match gate::reporting(&tx, access, run_id, step_index).await? {
        Some(run) if !run.reported => {}
        Some(_) => return Ok(Report::Taken),
        None => return Ok(Report::NoSuchStep),
    }
    let scanned = gate::Scanned {
        tool,
        found: &found,
        unscanned,
    };
    if !gate::record(&tx, access, run_id, step_index, scanned, now()).await? {
        return Ok(Report::NoSuchStep);
    }
    tx.commit().await?;
    Ok(Report::Taken)
}

/// What a run ends as, when its runner says `state`. For a check the server decides: a success
/// stands only with every report in and nothing new that blocks. Everything else the runner
/// says (failed, timed out, cancelled) stands, and is not a pass.
pub async fn verdict(
    app: &App,
    run_id: i64,
    state: State,
    error: &str,
) -> anyhow::Result<(State, String)> {
    if state != State::Success {
        return Ok((state, error.to_owned()));
    }
    // On the queue's behalf: the route has checked that the runner holds the run.
    let access = Access::system();
    let tx = app.store.begin().await?;
    let reports = i64::try_from(SCANNERS.len())?;
    let judged = gate::judge(&tx, &access, run_id, reports, now()).await?;
    tx.commit().await?;
    Ok(match judged {
        None | Some(Judged::Blocking(0)) => (State::Success, error.to_owned()),
        Some(Judged::Blocking(1)) => (State::Failure, "1 new finding blocks this commit".into()),
        Some(Judged::Blocking(n)) => (
            State::Failure,
            format!("{n} new findings block this commit"),
        ),
        Some(Judged::Incomplete) => (
            State::Failure,
            "the security check did not finish: a scanner gave no report".into(),
        ),
    })
}
