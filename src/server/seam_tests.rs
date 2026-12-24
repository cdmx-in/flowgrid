//! Where run conditions, secrets and kept files meet. A step `when` left out is not there for any
//! of them, and the runner's step numbers are then not the run's.

use super::queue::{self, NewRun, Plan};
use super::tests::{form, log_in, page, test_app};
use super::{App, auth, fixtures, router};
use crate::pipeline::{self, Change, Pipeline};
use crate::protocol::{Job, VERSION};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use std::path::PathBuf;
use tower::ServiceExt;

const RUNNER: &str = "fgr_seam";
const TOKEN: &str = "not-a-real-token-value";
const DEPLOY: &str = "not-a-real-deploy-value";

/// Two steps left out of a push to `dev`, then the one that runs. The first of the two holds as
/// many bytes of secrets as a run is given, the second a secret limited to `dev`.
const PIPELINE: &str = "cache: [target]
steps:
  - {name: big, image: alpine, run: a, when: {tag: 'v*'}, secrets: [S0, S1, S2, S3, S4, S5, S6, S7], artifacts: [big]}
  - {name: prs, image: alpine, run: b, when: {trigger: pull_request}, secrets: [DEPLOY], artifacts: [prs]}
  - {name: build, image: alpine, run: c, secrets: [TOKEN], artifacts: [dist]}
";

struct World {
    app: App,
    dir: PathBuf,
    admin: String,
    project: i64,
    runner: i64,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn send(app: &App, request: Request<Body>) -> anyhow::Result<(StatusCode, Vec<u8>)> {
    let response = router(app.clone()).oneshot(request).await?;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 22).await?;
    Ok((status, bytes.to_vec()))
}

/// An admin, a project of GitHub (so a secret can be limited), a runner, and the secrets.
async fn world() -> anyhow::Result<World> {
    let (app, dir) = test_app().await?;
    let admin = log_in(&app, "").await?;
    let project = fixtures::github_project(&app.db, "o/r", 7, 8).await?;
    let runner = fixtures::runner(&app.db, "r", "", 20, &auth::hash_token(RUNNER)).await?;
    let w = World {
        app,
        dir,
        admin,
        project,
        runner,
    };
    for i in 0..8 {
        w.secret(&format!("S{i}"), &format!("{i:02}").repeat(8 * 1024), "[]")
            .await?;
    }
    w.secret("TOKEN", TOKEN, "[]").await?;
    w.secret("DEPLOY", DEPLOY, r#"[{"kind":"branch","pattern":"dev"}]"#)
        .await?;
    Ok(w)
}

impl World {
    async fn secret(&self, name: &str, value: &str, only: &str) -> anyhow::Result<()> {
        let uri = format!("/api/v1/projects/{}/secrets", self.project);
        let body = format!(r#"{{"name":"{name}","value":"{value}","only":{only}}}"#);
        let (status, answer) = send(&self.app, form(&uri, &self.admin, body)?).await?;
        let answer = String::from_utf8_lossy(&answer);
        anyhow::ensure!(status == StatusCode::NO_CONTENT, "{name}: {answer}");
        Ok(())
    }

    /// A push to `dev`, queued as the poller queues it, and taken by the runner.
    async fn push(&self, steps: &str) -> anyhow::Result<Job> {
        let pipeline: Pipeline = pipeline::parse(steps.as_bytes(), 3600)
            .map_err(|e| anyhow::anyhow!("line {}: {}", e.line, e.message))?;
        let skips = pipeline.skips(Change {
            kind: "branch",
            ref_name: "dev",
            files: None,
        });
        let run = NewRun {
            project_id: self.project,
            kind: "branch",
            ref_name: "dev".to_owned(),
            branch: "dev".to_owned(),
            sha: auth::random_token("sha")?,
            skips,
            ..NewRun::default()
        };
        let tx = self.app.store.begin().await?;
        queue::insert(&tx, &run, &Plan::Run(pipeline)).await?;
        tx.commit().await?;
        let claimed = queue::claim(&self.app, self.runner).await?;
        Ok(claimed.ok_or_else(|| anyhow::anyhow!("no job"))?.job)
    }

    /// A request of the runner, which says it can keep files or says nothing.
    async fn runner(
        &self,
        path: &str,
        features: &str,
        body: Vec<u8>,
    ) -> anyhow::Result<StatusCode> {
        let request = Request::post(format!("/api/v1/runner/{path}"))
            .header("flowgrid-protocol", VERSION.to_string())
            .header("flowgrid-features", features)
            .header("authorization", format!("Bearer {RUNNER}"))
            .header("content-type", "application/json")
            .header(header::CONTENT_LENGTH, body.len())
            .body(Body::from(body))?;
        Ok(send(&self.app, request).await?.0)
    }

    async fn running(&self, run: i64, step: i64) -> anyhow::Result<StatusCode> {
        let body = br#"{"state":"running","exit_code":null}"#.to_vec();
        self.runner(&format!("runs/{run}/steps/{step}"), "artifacts", body)
            .await
    }

    async fn page_of(&self, run: i64) -> anyhow::Result<serde_json::Value> {
        let uri = format!("/api/v1/runs/{run}");
        let (_, body) = send(&self.app, page(&uri, &self.admin)?).await?;
        Ok(serde_json::from_slice(&body)?)
    }
}

#[tokio::test]
async fn a_step_left_out_gets_no_secret_counts_for_nothing_and_keeps_nothing() -> anyhow::Result<()>
{
    let w = world().await?;
    let job = w.push(PIPELINE).await?;
    assert_eq!(job.steps.len(), 1);
    let step = &job.steps[0];
    // `big` would have taken the run's 128 KiB, and `prs` would have cost it its cache.
    assert_eq!(step.refused, "");
    let names: Vec<&str> = step.secrets.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["TOKEN"]);
    assert_eq!(step.artifacts, ["dist"]);
    assert_eq!(job.cache, ["target"]);

    // After a restart the server works out the same: TOKEN is hidden, and what was not given is
    // not. The runner's step 1 is the run's step 3.
    w.app.maskers.forget(job.run_id);
    let line = format!("{TOKEN} {DEPLOY}").into_bytes();
    let log = format!("runs/{}/steps/1/log?offset=0", job.run_id);
    assert_eq!(w.runner(&log, "", line).await?, StatusCode::OK);
    let stored = std::fs::read_to_string(w.dir.join(format!("logs/{}-3.log", job.run_id)))?;
    assert_eq!(stored, format!("{} {DEPLOY}", "*".repeat(TOKEN.len())));
    Ok(())
}

#[tokio::test]
async fn files_go_up_by_the_runner_s_number_and_down_by_the_run_s() -> anyhow::Result<()> {
    let w = world().await?;
    let run = w.push(PIPELINE).await?.run_id;
    for step in [0, 1] {
        assert_eq!(w.running(run, step).await?, StatusCode::OK);
    }
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    let mut entry = tar::Header::new_gnu();
    entry.set_entry_type(tar::EntryType::Regular);
    entry.set_size(1);
    entry.set_mode(0o644);
    tar.append_data(&mut entry, "dist/app", &b"x"[..])?;
    let data = tar.into_inner()?.finish()?;
    let sha = crate::hash::sha256_hex(&data);
    let upload = |step: i64| format!("runs/{run}/steps/{step}/artifact?sha256={sha}");
    // The job has one step: the runner knows no 2, and 3 is the run's number, not its own.
    for step in [2, 3] {
        let status = w.runner(&upload(step), "artifacts", data.clone()).await?;
        assert_eq!(status, StatusCode::NOT_FOUND, "{step}");
    }
    let status = w.runner(&upload(1), "artifacts", data.clone()).await?;
    assert_eq!(status, StatusCode::OK);

    let page_of = w.page_of(run).await?;
    let steps = &page_of["steps"];
    for skipped in [1, 2] {
        assert_eq!(steps[skipped]["state"], "skipped");
        assert_eq!(steps[skipped]["artifacts"], serde_json::json!([]));
        assert!(steps[skipped]["artifact"].is_null());
    }
    assert_eq!(steps[3]["artifacts"], serde_json::json!(["dist"]));
    assert_eq!(steps[3]["artifact"]["sha256"], sha.as_str());
    let uri = format!("/api/v1/runs/{run}/steps/3/artifact");
    let (status, body) = send(&w.app, page(&uri, &w.admin)?).await?;
    assert_eq!((status, body), (StatusCode::OK, data));
    let uri = format!("/api/v1/runs/{run}/steps/1/artifact");
    let (status, _) = send(&w.app, page(&uri, &w.admin)?).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    Ok(())
}

/// A cache is withheld from a run with a limited secret; what such a run keeps is not.
#[tokio::test]
async fn a_run_without_its_cache_still_keeps_its_files() -> anyhow::Result<()> {
    let w = world().await?;
    let steps = "cache: [target]
steps: [{name: a, image: alpine, run: a, secrets: [DEPLOY], artifacts: [target/out]}]";
    let job = w.push(steps).await?;
    assert_eq!(job.steps[0].secrets.len(), 1);
    assert!(job.cache.is_empty());
    assert_eq!(job.steps[0].artifacts, ["target/out"]);
    Ok(())
}

#[tokio::test]
async fn an_old_runner_is_not_told_of_files_only_a_step_left_out_keeps() -> anyhow::Result<()> {
    let w = world().await?;
    let steps = "steps:
  - {name: a, image: alpine, run: a, when: {tag: 'v*'}, artifacts: [dist]}
  - {name: b, image: alpine, run: b}";
    let run = w.push(steps).await?.run_id;
    let done = br#"{"state":"success","error":""}"#.to_vec();
    let path = format!("runs/{run}/finish");
    assert_eq!(w.runner(&path, "", done).await?, StatusCode::OK);
    let note = w.page_of(run).await?["note"].to_string();
    assert!(!note.contains("Upgrade the runner"), "{note}");
    Ok(())
}
