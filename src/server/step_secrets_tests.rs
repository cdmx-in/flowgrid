//! Secrets, from the form to the log: what is refused, who is given what, and where a value is
//! not to be found.

use super::access_tests::user;
use super::db::Access;
use super::queue::{self, NewRun, Plan};
use super::step_secrets::{For, Taken, masker, resolve};
use super::tests::{captured_logs, form, page, test_app};
use super::{App, auth, fixtures, logs, router};
use crate::protocol::{Job, LOG_CAP, State, VERSION};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::prelude::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tower::ServiceExt;

const VALUE: &str = "not-a-real-value-1234";
/// One step that lists `TOKEN`, one that lists nothing.
const STEPS: &str = "cache: [target]\nsteps: [{name: a, image: alpine, run: a, secrets: [TOKEN]}, \
                     {name: b, image: alpine, run: b}]";
const RUNNER: &str = "fgr_test_runner";

struct World {
    app: App,
    dir: PathBuf,
    admin: String,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// An admin, project 1 (by URL), project 2 (of GitHub, so its secrets can be limited) and a
/// runner.
async fn world() -> anyhow::Result<World> {
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    fixtures::project(&app.db, "url", "https://example.com/r", "", STEPS).await?;
    fixtures::github_project(&app.db, "o/r", 7, 8).await?;
    fixtures::runner(&app.db, "r", "", 20, &auth::hash_token(RUNNER)).await?;
    Ok(World { app, dir, admin })
}

async fn send(app: &App, request: Request<Body>) -> anyhow::Result<(StatusCode, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 32 << 20).await?;
    Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
}

impl World {
    async fn set(&self, project: i64, body: Value) -> anyhow::Result<(StatusCode, String)> {
        let uri = format!("/api/v1/projects/{project}/secrets");
        send(&self.app, form(&uri, &self.admin, body.to_string())?).await
    }

    /// Sets `TOKEN`, limited to these.
    async fn token(&self, project: i64, value: &str, only: &[(&str, &str)]) -> anyhow::Result<()> {
        let only: Vec<Value> = only
            .iter()
            .map(|(kind, pattern)| json!({"kind": kind, "pattern": pattern}))
            .collect();
        let body = json!({"name": "TOKEN", "value": value, "only": only, "replace": true});
        let (status, answer) = self.set(project, body).await?;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        Ok(())
    }

    async fn list(&self, project: i64) -> anyhow::Result<String> {
        let uri = format!("/api/v1/projects/{project}/secrets");
        Ok(send(&self.app, page(&uri, &self.admin)?).await?.1)
    }

    /// Queues a run of a change of project 2.
    async fn push(&self, kind: &'static str, ref_name: &str, steps: &str) -> anyhow::Result<()> {
        let pipeline = crate::pipeline::parse(steps.as_bytes(), 3600)
            .map_err(|e| anyhow::anyhow!("line {}: {}", e.line, e.message))?;
        let run = NewRun {
            project_id: 2,
            kind,
            ref_name: ref_name.to_owned(),
            branch: ref_name.to_owned(),
            sha: auth::random_token("sha")?,
            ..NewRun::default()
        };
        let tx = self.app.store.begin().await?;
        queue::insert(&tx, &run, &Plan::Run(pipeline)).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn runner(
        &self,
        uri: &str,
        version: u32,
        body: impl Into<Body>,
    ) -> anyhow::Result<(StatusCode, String)> {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/runner/{uri}"))
            .header("flowgrid-protocol", version.to_string())
            .header("authorization", format!("Bearer {RUNNER}"))
            .header("content-type", "application/json")
            .body(body.into())?;
        send(&self.app, request).await
    }

    /// Queues a run of project 1 and takes it as the runner does.
    async fn claim(&self) -> anyhow::Result<Job> {
        queue::create(&self.app, 1).await?;
        let (status, body) = self.runner("claim", VERSION, Body::empty()).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        Ok(serde_json::from_str(&body)?)
    }

    async fn post_log(&self, run: i64, offset: u64, data: &[u8]) -> anyhow::Result<u64> {
        let uri = format!("runs/{run}/steps/1/log?offset={offset}");
        let (status, body) = self.runner(&uri, VERSION, data.to_vec()).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        Ok(serde_json::from_str::<Value>(&body)?["next"]
            .as_u64()
            .unwrap_or_default())
    }

    fn stored(&self, run: i64) -> anyhow::Result<String> {
        let path = self.dir.join(format!("logs/{run}-1.log"));
        Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
    }
}

fn stars(value: &str) -> String {
    "*".repeat(value.len())
}

#[tokio::test]
async fn short_long_and_reserved_are_refused() -> anyhow::Result<()> {
    let w = world().await?;
    let set = |name: &str, value: &str, only: Value| {
        let body = json!({"name": name, "value": value, "only": only});
        let w = &w;
        async move { anyhow::Ok(w.set(2, body).await?.0) }
    };
    let long = "x".repeat(16 * 1024);
    for (name, value) in [("EIGHT", "12345678"), ("LONGEST", long.as_str())] {
        assert_eq!(
            set(name, value, json!([])).await?,
            StatusCode::NO_CONTENT,
            "{name}"
        );
    }
    let longer = "x".repeat(16 * 1024 + 1);
    for value in [
        "1234567",
        "1234567 ",
        " 1234567\r\n",
        longer.as_str(),
        "nul\0in-the-middle",
    ] {
        assert_eq!(set("A", value, json!([])).await?, StatusCode::BAD_REQUEST);
    }
    for name in [
        "",
        "lower",
        "1A",
        "CI",
        "PATH",
        "HOME",
        "FG_A",
        "GIT_A",
        "FLOWGRID_A",
    ] {
        assert_eq!(
            set(name, VALUE, json!([])).await?,
            StatusCode::BAD_REQUEST,
            "{name:?}"
        );
    }
    let limit = |kind: &str, pattern: &str| json!({"kind": kind, "pattern": pattern});
    let many: Vec<Value> = (0..21).map(|i| limit("branch", &i.to_string())).collect();
    for only in [
        json!([limit("pr", "1")]),
        json!([limit("branch", "")]),
        json!([limit("tag", "a\nb")]),
        json!(many),
    ] {
        assert_eq!(
            set("A", VALUE, only.clone()).await?,
            StatusCode::BAD_REQUEST,
            "{only}"
        );
    }
    // Who it reaches is said, not defaulted; and a project by URL has no refs to say.
    let (status, _) = w.set(2, json!({"name": "A", "value": VALUE})).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let only = json!({"name": "A", "value": VALUE, "only": [limit("branch", "main")]});
    assert_eq!(w.set(1, only).await?.0, StatusCode::BAD_REQUEST);

    for i in 2..100 {
        let status = set(&format!("S{i}"), VALUE, json!([])).await?;
        assert_eq!(status, StatusCode::NO_CONTENT, "{i}");
    }
    assert_eq!(set("A", VALUE, json!([])).await?, StatusCode::BAD_REQUEST);
    // At the limit a value can still be replaced, on purpose.
    assert_eq!(set("S2", VALUE, json!([])).await?, StatusCode::CONFLICT);
    let replace = json!({"name": "S2", "value": VALUE, "only": [], "replace": true});
    assert_eq!(w.set(2, replace).await?.0, StatusCode::NO_CONTENT);
    Ok(())
}

#[tokio::test]
async fn limits_change_only_with_the_value() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(2, VALUE, &[("branch", "main")]).await?;
    // No route takes limits alone: that would hand an old value to a ref of one's choosing.
    let wider = json!({"name": "TOKEN", "only": [], "replace": true});
    assert_eq!(w.set(2, wider).await?.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(w.list(2).await?.contains(r#""pattern":"main""#));
    w.token(2, VALUE, &[("tag", "v*")]).await?;
    let listed = w.list(2).await?;
    assert!(listed.contains(r#""pattern":"v*""#) && !listed.contains("main"));
    Ok(())
}

#[tokio::test]
async fn a_replace_after_a_disconnect_does_not_remove_the_limits() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(2, VALUE, &[("branch", "main")]).await?;
    let disconnect = form("/api/v1/projects/2/disconnect", &w.admin, "{}")?;
    let (status, answer) = send(&w.app, disconnect).await?;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let replace = json!({"name": "TOKEN", "value": VALUE, "only": [], "replace": true});
    let (status, answer) = w.set(2, replace.clone()).await?;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(answer.contains("delete it and add it again"), "{answer}");
    assert!(w.list(2).await?.contains(r#""pattern":"main""#));
    // Deleted and added again, it reaches what was then said.
    let delete = form("/api/v1/projects/2/secrets/TOKEN/delete", &w.admin, "")?;
    assert_eq!(send(&w.app, delete).await?.0, StatusCode::NO_CONTENT);
    assert_eq!(w.set(2, replace).await?.0, StatusCode::NO_CONTENT);
    Ok(())
}

/// Every file under `dir` that holds `needle`: the database and its WAL, and the logs.
fn holding(dir: &Path, needle: &[u8], found: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            holding(&path, needle, found)?;
        } else if std::fs::read(&path)?
            .windows(needle.len())
            .any(|w| w == needle)
        {
            found.push(path);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_secret_is_in_no_answer_log_line_audit_entry_or_database_file() -> anyhow::Result<()> {
    let tracing = captured_logs();
    // Of this test alone: the captured log is every test's.
    let value = "seen-nowhere-but-at-the-runner";
    let w = world().await?;
    let mut answers = Vec::new();
    let body = json!({"name": "TOKEN", "value": value, "only": []});
    answers.push(w.set(1, body.clone()).await?.1);
    answers.push(w.set(1, body).await?.1);
    w.token(1, value, &[]).await?;
    answers.push(w.list(1).await?);
    let job = w.claim().await?;
    // The one answer that has it.
    assert_eq!(job.steps[0].secrets[0].value, value);
    w.post_log(job.run_id, 0, format!("it is {value}\n").as_bytes())
        .await?;
    let finish = json!({"state": "failure", "error": format!("bad token {value}")});
    let uri = format!("runs/{}/finish", job.run_id);
    answers.push(w.runner(&uri, VERSION, finish.to_string()).await?.1);
    for uri in [
        "/api/v1/audit",
        "/api/v1/events",
        "/api/v1/runs/1",
        "/api/v1/runs/1/steps/1/log",
    ] {
        let (status, answer) = send(&w.app, page(uri, &w.admin)?).await?;
        assert_eq!(status, StatusCode::OK, "{uri}");
        answers.push(answer);
    }
    let delete = form("/api/v1/projects/1/secrets/TOKEN/delete", &w.admin, "")?;
    let (status, answer) = send(&w.app, delete).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");

    let encoded = BASE64_STANDARD.encode(value);
    for answer in &answers {
        assert!(
            !answer.contains(value) && !answer.contains(&encoded),
            "{answer}"
        );
    }
    let logged = String::from_utf8_lossy(&tracing.0.lock().unwrap()).into_owned();
    assert!(!logged.contains(value) && !logged.contains(&encoded));
    let mut found = Vec::new();
    holding(&w.dir, value.as_bytes(), &mut found)?;
    assert!(found.is_empty(), "{found:?}");
    Ok(())
}

#[tokio::test]
async fn a_value_moved_to_another_row_does_not_open() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(1, VALUE, &[]).await?;
    w.token(2, "another-value-of-project-2", &[]).await?;
    sqlx::query(
        "UPDATE project_secrets SET value =
           (SELECT value FROM project_secrets WHERE project_id = 2) WHERE project_id = 1",
    )
    .execute(&w.app.db)
    .await?;
    let job = w.claim().await?;
    assert!(job.steps[0].secrets.is_empty());
    assert_eq!(
        job.steps[0].refused,
        "secret TOKEN cannot be read with this server's master key: set it again"
    );
    Ok(())
}

/// What `TOKEN` of project 2 does for a run: given, or why not.
async fn asked(app: &App, run: For<'_>) -> anyhow::Result<String> {
    let resolved = resolve(
        app,
        &Access::system(),
        &run,
        &["TOKEN".to_owned()],
        &mut Taken::new(),
    )
    .await?;
    assert_eq!(resolved.given.is_empty(), !resolved.refused.is_empty());
    Ok(resolved.refused)
}

fn run<'a>(kind: &'a str, ref_name: &'a str) -> For<'a> {
    For {
        project_id: 2,
        kind,
        ref_name,
        fork: false,
        gate: "",
    }
}

#[tokio::test]
async fn the_rules_decide_who_gets_a_secret() -> anyhow::Result<()> {
    let w = world().await?;
    let refs = [
        ("manual", ""),
        ("branch", "main"),
        ("branch", "release/1/2"),
        ("branch", "v1"),
        ("tag", "v1.0"),
        ("tag", "main"),
        ("pr", "3"),
    ];
    type Table = (&'static [(&'static str, &'static str)], &'static [usize]);
    let tables: [Table; 3] = [
        (&[], &[0, 1, 2, 3, 4, 5, 6]),
        (&[("branch", "main")], &[1]),
        (&[("branch", "release/*"), ("tag", "v*")], &[2, 4]),
    ];
    for (only, given) in tables {
        w.token(2, VALUE, only).await?;
        for (i, (kind, ref_name)) in refs.iter().enumerate() {
            let refused = asked(&w.app, run(kind, ref_name)).await?;
            assert_eq!(
                refused.is_empty(),
                given.contains(&i),
                "{only:?} {kind} {ref_name}: {refused}"
            );
        }
    }
    assert_eq!(
        asked(&w.app, run("manual", "")).await?,
        "secret TOKEN is only for branch release/*, tag v*"
    );
    Ok(())
}

#[tokio::test]
async fn a_fork_or_gate_run_gets_nothing() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(2, VALUE, &[]).await?;
    let fork = || For {
        fork: true,
        ..run("pr", "3")
    };
    assert_eq!(
        asked(&w.app, fork()).await?,
        "secret TOKEN: a fork's pull request gets none"
    );
    let gate = For {
        gate: "release",
        ..run("branch", "main")
    };
    assert_eq!(
        asked(&w.app, gate).await?,
        "secret TOKEN: a gate run gets none"
    );
    // A fork is told the same of a name that is not set.
    let names = ["NOT_THERE".to_owned()];
    let resolved = resolve(
        &w.app,
        &Access::system(),
        &fork(),
        &names,
        &mut Taken::new(),
    )
    .await?;
    assert_eq!(
        resolved.refused,
        "secret NOT_THERE: a fork's pull request gets none"
    );
    Ok(())
}

#[tokio::test]
async fn a_run_with_a_limited_secret_has_no_cache() -> anyhow::Result<()> {
    let w = world().await?;
    for (only, cache) in [
        (&[][..], vec!["target"]),
        (&[("branch", "main")][..], vec![]),
    ] {
        w.token(2, VALUE, only).await?;
        w.push("branch", "main", STEPS).await?;
        let claimed = queue::claim(&w.app, 1).await?.expect("a run");
        assert_eq!(claimed.job.steps[0].secrets.len(), 1);
        assert_eq!(claimed.job.cache, cache, "{only:?}");
    }
    Ok(())
}

/// The runner keeps a cache for each of these: a branch never reads what another ref wrote.
#[tokio::test]
async fn each_ref_has_a_cache_of_its_own() -> anyhow::Result<()> {
    let w = world().await?;
    let mut scopes = vec![w.claim().await?.cache_scope];
    for (kind, ref_name) in [
        ("branch", "main"),
        ("branch", "v1"),
        ("tag", "v1"),
        ("pr", "1"),
    ] {
        w.push(kind, ref_name, STEPS).await?;
        scopes.push(
            queue::claim(&w.app, 1)
                .await?
                .expect("a run")
                .job
                .cache_scope,
        );
    }
    assert_eq!(
        scopes,
        ["manual ", "branch main", "branch v1", "tag v1", "pr 1"]
    );
    Ok(())
}

#[tokio::test]
async fn a_missing_secret_fails_its_step_with_the_reason() -> anyhow::Result<()> {
    let w = world().await?;
    let job = w.claim().await?;
    let reasons: Vec<&str> = job.steps.iter().map(|s| s.refused.as_str()).collect();
    assert_eq!(reasons, ["secret TOKEN is not set", ""]);
    assert!(job.steps.iter().all(|s| s.secrets.is_empty()));
    Ok(())
}

#[tokio::test]
async fn the_event_names_what_was_sent() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(1, VALUE, &[]).await?;
    let job = w.claim().await?;
    // Only the step that lists it has it.
    assert_eq!(job.steps[0].secrets[0].name, "TOKEN");
    assert!(job.steps[1].secrets.is_empty());
    let (_, events) = send(&w.app, page("/api/v1/events", &w.admin)?).await?;
    let sentence = "r was given TOKEN for run #1 of url";
    assert!(events.contains(sentence), "{events}");
    Ok(())
}

#[tokio::test]
async fn a_run_is_given_no_more_than_128_kib_of_secrets() -> anyhow::Result<()> {
    let w = world().await?;
    // Nine values of 16 KiB: eight are the most a run is given.
    let value = |i: usize| format!("{i:02}").repeat(8 * 1024);
    for i in 0..9 {
        let body = json!({"name": format!("S{i}"), "value": value(i), "only": []});
        assert_eq!(w.set(1, body).await?.0, StatusCode::NO_CONTENT);
    }
    let steps = ["S0, S1, S2, S3", "S4, S5, S6, S7", "S0", "S0, S8"].map(|secrets| {
        format!("{{name: '{secrets}', image: alpine, run: a, secrets: [{secrets}]}}")
    });
    sqlx::query("UPDATE project_url_sources SET pipeline = ? WHERE project_id = 1")
        .bind(format!("steps: [{}]", steps.join(", ")))
        .execute(&w.app.db)
        .await?;
    let job = w.claim().await?;
    // One listed again counts once. The step that would cross the limit is given nothing.
    let given: Vec<usize> = job.steps.iter().map(|s| s.secrets.len()).collect();
    assert_eq!(given, [4, 4, 1, 0]);
    assert_eq!(
        job.steps[3].refused,
        "secret S8 takes this run past 128 KiB of secrets, the most one run is given"
    );
    // After a restart the server works out the same: what was not given is not hidden.
    w.app.maskers.forget(job.run_id);
    let line = format!("{} {}", value(7), value(8));
    w.post_log(job.run_id, 0, line.as_bytes()).await?;
    assert_eq!(
        w.stored(job.run_id)?,
        format!("{} {}", stars(&value(7)), value(8))
    );
    Ok(())
}

#[tokio::test]
async fn an_older_runner_is_refused() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(1, VALUE, &[]).await?;
    queue::create(&w.app, 1).await?;
    let (status, body) = w.runner("claim", VERSION - 1, Body::empty()).await?;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED, "{body}");
    assert!(!body.contains(VALUE));
    Ok(())
}

#[tokio::test]
async fn the_server_masks_what_a_runner_did_not_and_offsets_hold() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(1, VALUE, &[]).await?;
    let job = w.claim().await?;
    let encoded = BASE64_STANDARD.encode(VALUE);
    let line = format!("plain {VALUE} encoded {encoded} end\n");
    let next = w.post_log(job.run_id, 0, line.as_bytes()).await?;
    assert_eq!(next, line.len() as u64);
    let masked = format!("plain {} encoded {} end\n", stars(VALUE), stars(&encoded));
    assert_eq!(w.stored(job.run_id)?, masked);
    // Sent again, and then more from where the answer said: nothing twice, nothing lost.
    assert_eq!(w.post_log(job.run_id, 0, line.as_bytes()).await?, next);
    w.post_log(job.run_id, next, b"more\n").await?;
    assert_eq!(w.stored(job.run_id)?, format!("{masked}more\n"));
    // A value that the cap cuts in two leaves no part of itself.
    let at = next + 5;
    let fill = vec![b'.'; usize::try_from(LOG_CAP - at)? - 10];
    let stored = logs::append(&w.app, job.run_id, 1, at, &fill, &Default::default()).await?;
    w.post_log(job.run_id, stored, VALUE.as_bytes()).await?;
    let log = w.stored(job.run_id)?;
    assert!(log.ends_with(&format!("{}\n[log truncated]\n", "*".repeat(10))));
    Ok(())
}

#[tokio::test]
async fn a_secret_split_over_two_posts_is_masked() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(1, VALUE, &[]).await?;
    let job = w.claim().await?;
    let (first, second) = VALUE.split_at(9);
    let next = w
        .post_log(job.run_id, 0, format!("a {first}").as_bytes())
        .await?;
    w.post_log(job.run_id, next, format!("{second} b").as_bytes())
        .await?;
    assert_eq!(w.stored(job.run_id)?, format!("a {} b", stars(VALUE)));
    Ok(())
}

#[tokio::test]
async fn masking_survives_a_restart() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(1, VALUE, &[]).await?;
    let job = w.claim().await?;
    // What a new process knows of the run: nothing that was in memory.
    w.app.maskers.forget(job.run_id);
    w.post_log(job.run_id, 0, VALUE.as_bytes()).await?;
    assert_eq!(w.stored(job.run_id)?, stars(VALUE));
    w.app.maskers.forget(job.run_id);
    let finish = json!({"state": "failure", "error": format!("bad token {VALUE}.")});
    let uri = format!("runs/{}/finish", job.run_id);
    let (status, body) = w.runner(&uri, VERSION, finish.to_string()).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let error: String = sqlx::query_scalar("SELECT error FROM runs WHERE id = ?")
        .bind(job.run_id)
        .fetch_one(&w.app.db)
        .await?;
    assert_eq!(error, "bad token ***.");
    Ok(())
}

#[tokio::test]
async fn a_late_log_post_leaves_no_masker_behind() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(1, VALUE, &[]).await?;
    let job = w.claim().await?;
    assert_eq!(w.app.maskers.kept(), 1);
    queue::finish(&w.app, job.run_id, State::Success, "").await?;
    // As for a post that passed the runner's check just before the run ended.
    masker(&w.app, &Access::runner(1), job.run_id).await?;
    assert_eq!(w.app.maskers.kept(), 0);
    Ok(())
}

/// The shipper, the MCP tool, the download and the AI prompt all read the one stored file, so
/// what is asked here is that the file, and what its two readers return, hold no value.
#[tokio::test]
async fn shipped_lines_mcp_and_the_ai_prompt_hold_no_secret() -> anyhow::Result<()> {
    let w = world().await?;
    w.token(1, VALUE, &[]).await?;
    let job = w.claim().await?;
    w.post_log(job.run_id, 0, format!("TOKEN={VALUE}\n").as_bytes())
        .await?;
    let masked = format!("TOKEN={}\n", stars(VALUE));
    // What the shipper follows.
    assert_eq!(w.stored(job.run_id)?, masked);
    // What the run page and the AI prompt read.
    let read = logs::read_newest(&w.app, job.run_id, 1, 0, logs::STEP_VIEW).await?;
    assert_eq!(read.text, masked);
    // What the download and MCP read.
    let uri = format!("/api/v1/runs/{}/steps/1/log", job.run_id);
    assert_eq!(send(&w.app, page(&uri, &w.admin)?).await?.1, masked);
    Ok(())
}
