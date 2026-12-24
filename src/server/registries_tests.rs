//! Registry logins, from the form to the claim: what is refused, which run and which image is
//! given one, and where a password is not to be found.

use super::access_tests::user;
use super::db::Access;
use super::queue::{self, NewRun, Plan};
use super::registries::held;
use super::step_secrets::For;
use super::tests::{captured_logs, form, page, test_app};
use super::{App, auth, fixtures, router};
use crate::protocol::{Job, VERSION};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::prelude::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use tower::ServiceExt;

const PASSWORD: &str = "not-a-real-token-5678";
const RUNNER: &str = "fgr_test_runner";
const DIGEST: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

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

/// An admin, project 1 (by URL) whose steps run these images, project 2 (of GitHub) and a runner.
async fn world(images: &[&str]) -> anyhow::Result<World> {
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    fixtures::project(&app.db, "url", "https://example.com/r", "", &steps(images)).await?;
    fixtures::github_project(&app.db, "o/r", 7, 8).await?;
    fixtures::runner(&app.db, "r", "", 20, &auth::hash_token(RUNNER)).await?;
    Ok(World { app, dir, admin })
}

fn steps(images: &[&str]) -> String {
    let steps: Vec<String> = images
        .iter()
        .enumerate()
        .map(|(i, image)| format!("{{name: s{i}, image: '{image}', run: a}}"))
        .collect();
    format!("steps: [{}]", steps.join(", "))
}

async fn send(app: &App, request: Request<Body>) -> anyhow::Result<(StatusCode, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 32 << 20).await?;
    Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
}

impl World {
    async fn post(&self, uri: &str, body: Value) -> anyhow::Result<(StatusCode, String)> {
        send(&self.app, form(uri, &self.admin, body.to_string())?).await
    }

    async fn get(&self, uri: &str) -> anyhow::Result<String> {
        let (status, body) = send(&self.app, page(uri, &self.admin)?).await?;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        Ok(body)
    }

    async fn add(&self, registry: &str, username: &str, password: &str) -> anyhow::Result<i64> {
        let body = json!({"registry": registry, "username": username, "password": password});
        let (status, answer) = self.post("/api/v1/registries", body).await?;
        assert_eq!(status, StatusCode::OK, "{answer}");
        Ok(serde_json::from_str::<Value>(&answer)?["id"]
            .as_i64()
            .unwrap_or_default())
    }

    async fn grant(
        &self,
        login: i64,
        project: i64,
        pull: &str,
    ) -> anyhow::Result<(StatusCode, String)> {
        let uri = format!("/api/v1/registries/{login}/grants");
        self.post(&uri, json!({"project_id": project, "pull": pull}))
            .await
    }

    /// A login of `registry` that project 1 may pull `pull` with.
    async fn login(&self, registry: &str, pull: &str) -> anyhow::Result<i64> {
        let id = self.add(registry, "bot", PASSWORD).await?;
        let (status, answer) = self.grant(id, 1, pull).await?;
        assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
        Ok(id)
    }

    async fn runner(
        &self,
        uri: &str,
        body: impl Into<Body>,
    ) -> anyhow::Result<(StatusCode, String)> {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/runner/{uri}"))
            .header("flowgrid-protocol", VERSION.to_string())
            .header("authorization", format!("Bearer {RUNNER}"))
            .header("content-type", "application/json")
            .body(body.into())?;
        send(&self.app, request).await
    }

    /// Queues a run of project 1 and takes it as the runner does.
    async fn claim(&self) -> anyhow::Result<Job> {
        queue::create(&self.app, 1).await?;
        let (status, body) = self.runner("claim", Body::empty()).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        Ok(serde_json::from_str(&body)?)
    }
}

/// What each step of a job signs in to, and the image it pulls.
fn signed(job: &Job) -> Vec<(&str, &str)> {
    job.steps
        .iter()
        .map(|s| {
            let registry = s.login.as_ref().map_or("", |l| l.registry.as_str());
            (s.image.as_str(), registry)
        })
        .collect()
}

#[tokio::test]
async fn what_is_not_a_login_is_refused() -> anyhow::Result<()> {
    let w = world(&["alpine"]).await?;
    let add = |registry: &str, username: &str, password: &str| {
        let body = json!({"registry": registry, "username": username, "password": password});
        let w = &w;
        async move { w.post("/api/v1/registries", body).await }
    };
    for registry in [
        "",
        "ghcr",
        "GHCR.IO",
        "https://ghcr.io",
        "ghcr.io/acme",
        "ghcr.io:x",
        "a b.io",
        "-a.io",
    ] {
        let (status, _) = add(registry, "bot", PASSWORD).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{registry:?}");
    }
    for (username, password) in [
        ("", PASSWORD),
        ("a:b", PASSWORD),
        ("bot ", PASSWORD),
        ("bot", "1234567"),
        ("bot", " 12345678"),
        ("bot", "1234\n5678"),
    ] {
        let (status, _) = add("ghcr.io", username, password).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{username:?}");
    }
    // ghcr.io takes a classic token only, and the refusal says so.
    for token in ["github_pat_0000000000", "ghs_00000000000000"] {
        let (status, answer) = add("ghcr.io", "bot", token).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{token}");
        assert!(answer.contains("classic personal access token"), "{answer}");
        // Elsewhere it is only a password.
        let other = format!("{token}-host.example.com");
        let (status, _) = add(&other.replace('_', "-"), "bot", token).await?;
        assert_eq!(status, StatusCode::OK, "{token}");
    }
    // Docker Hub's other names are the one it is matched by.
    for alias in ["index.docker.io", "registry-1.docker.io"] {
        w.add(alias, alias, PASSWORD).await?;
    }
    let listed = w.get("/api/v1/registries").await?;
    assert!(
        !listed.contains("index.docker.io\",\"username\""),
        "{listed}"
    );
    let (status, _) = add("docker.io", "index.docker.io", PASSWORD).await?;
    assert_eq!(status, StatusCode::CONFLICT);

    let id = w.add("ghcr.io", "bot", PASSWORD).await?;
    for pull in ["", "Acme/*", "acme/app:1", "acme/ app"] {
        let (status, _) = w.grant(id, 1, pull).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{pull:?}");
    }
    let (status, _) = w.grant(id, 99, "acme/*").await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = w.grant(99, 1, "acme/*").await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    Ok(())
}

#[tokio::test]
async fn a_project_has_one_login_for_a_registry_until_it_is_revoked() -> anyhow::Result<()> {
    let w = world(&["ghcr.io/acme/app"]).await?;
    let first = w.login("ghcr.io", "other/*").await?;
    let second = w.add("ghcr.io", "second", PASSWORD).await?;
    // The same login's pattern is changed in place.
    assert_eq!(w.grant(first, 1, "acme/*").await?.0, StatusCode::NO_CONTENT);
    assert_eq!(w.grant(second, 1, "acme/*").await?.0, StatusCode::CONFLICT);
    let held = w.get("/api/v1/projects/1/registries").await?;
    assert_eq!(
        serde_json::from_str::<Value>(&held)?,
        json!([{"registry": "ghcr.io", "username": "bot", "pull": "acme/*"}])
    );
    let revoke = format!("/api/v1/registries/{first}/grants/1/delete");
    assert_eq!(w.post(&revoke, json!({})).await?.0, StatusCode::NO_CONTENT);
    assert_eq!(w.post(&revoke, json!({})).await?.0, StatusCode::NOT_FOUND);
    assert_eq!(
        w.grant(second, 1, "acme/*").await?.0,
        StatusCode::NO_CONTENT
    );
    let delete = format!("/api/v1/registries/{second}/delete");
    assert_eq!(w.post(&delete, json!({})).await?.0, StatusCode::NO_CONTENT);
    assert_eq!(w.get("/api/v1/projects/1/registries").await?, "[]");
    Ok(())
}

#[tokio::test]
async fn a_lookalike_registry_gets_no_login() -> anyhow::Result<()> {
    let pinned = format!("ghcr.io/acme/app@{DIGEST}");
    let w = world(&[
        "ghcr.io/acme/app:1",
        &pinned,
        "ghcr.io.example.com/acme/app",
        "GHCR.IO/acme/app",
        "ghcr.io:443/acme/app",
        "ghcr.io/other/app",
        "node:24",
        "index.docker.io/acme/tool",
        "registry-1.docker.io/acme/tool",
        "acme/tool",
    ])
    .await?;
    w.login("ghcr.io", "acme/*").await?;
    let hub = w.add("docker.io", "bot", PASSWORD).await?;
    assert_eq!(w.grant(hub, 1, "acme/*").await?.0, StatusCode::NO_CONTENT);
    let job = w.claim().await?;
    assert_eq!(
        signed(&job),
        [
            // With a login the name is written out in full, as the login was chosen by it.
            ("ghcr.io/acme/app:1", "ghcr.io"),
            (pinned.as_str(), "ghcr.io"),
            ("ghcr.io.example.com/acme/app", ""),
            ("GHCR.IO/acme/app", ""),
            ("ghcr.io:443/acme/app", ""),
            ("ghcr.io/other/app", ""),
            ("node:24", ""),
            ("docker.io/acme/tool", "docker.io"),
            ("registry-1.docker.io/acme/tool", ""),
            ("docker.io/acme/tool", "docker.io"),
        ]
    );
    assert_eq!(job.steps[0].login.as_ref().unwrap().password, PASSWORD);
    Ok(())
}

#[tokio::test]
async fn a_fork_or_gate_run_gets_no_login() -> anyhow::Result<()> {
    let w = world(&["alpine"]).await?;
    let id = w.add("ghcr.io", "bot", PASSWORD).await?;
    assert_eq!(w.grant(id, 2, "*").await?.0, StatusCode::NO_CONTENT);
    let pipeline = crate::pipeline::parse(steps(&["ghcr.io/acme/app"]).as_bytes(), 3600)
        .map_err(|e| anyhow::anyhow!("line {}: {}", e.line, e.message))?;
    for (fork, given) in [(true, ""), (false, "ghcr.io")] {
        let run = NewRun {
            project_id: 2,
            kind: "pr",
            ref_name: "3".to_owned(),
            sha: auth::random_token("sha")?,
            fork,
            ..NewRun::default()
        };
        let tx = w.app.store.begin().await?;
        queue::insert(&tx, &run, &Plan::Run(pipeline_again(&pipeline)?)).await?;
        tx.commit().await?;
        let job = queue::claim(&w.app, 1).await?.expect("a run").job;
        assert_eq!(signed(&job)[0].1, given, "fork: {fork}");
    }
    let asking = |gate| For {
        project_id: 2,
        kind: "branch",
        ref_name: "main",
        fork: false,
        gate,
    };
    assert!(
        held(&w.app, &Access::system(), &asking("release"))
            .await?
            .is_empty()
    );
    assert_eq!(held(&w.app, &Access::system(), &asking("")).await?.len(), 1);
    Ok(())
}

fn pipeline_again(p: &crate::pipeline::Pipeline) -> anyhow::Result<crate::pipeline::Pipeline> {
    Ok(serde_json::from_str(&serde_json::to_string(p)?)?)
}

#[tokio::test]
async fn a_password_moved_to_another_login_does_not_open() -> anyhow::Result<()> {
    let w = world(&["ghcr.io/acme/app", "alpine"]).await?;
    w.login("ghcr.io", "*").await?;
    w.add("registry.example.com", "bot", "another-token-value")
        .await?;
    sqlx::query(
        "UPDATE registry_logins SET password =
           (SELECT password FROM registry_logins WHERE registry = 'registry.example.com')
         WHERE registry = 'ghcr.io'",
    )
    .execute(&w.app.db)
    .await?;
    let job = w.claim().await?;
    assert_eq!(signed(&job), [("ghcr.io/acme/app", ""), ("alpine", "")]);
    assert_eq!(
        job.steps[0].refused,
        "the login for ghcr.io cannot be read with this server's master key: set it again"
    );
    assert_eq!(job.steps[1].refused, "");
    Ok(())
}

#[tokio::test]
async fn a_login_is_in_no_answer_log_audit_entry_or_database_file() -> anyhow::Result<()> {
    let tracing = captured_logs();
    let w = world(&["ghcr.io/acme/app"]).await?;
    let id = w.add("ghcr.io", "bot", "the-first-token-9999").await?;
    let replace = json!({"username": "bot", "password": PASSWORD});
    let (status, answer) = w.post(&format!("/api/v1/registries/{id}"), replace).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
    assert_eq!(w.grant(id, 1, "acme/*").await?.0, StatusCode::NO_CONTENT);
    let job = w.claim().await?;
    assert_eq!(job.steps[0].login.as_ref().unwrap().password, PASSWORD);

    // The server masks what a runner sends, also in the form a login takes on the wire.
    let basic = BASE64_STANDARD.encode(format!("bot:{PASSWORD}"));
    let uri = format!("runs/{}/steps/1/log?offset=0", job.run_id);
    let line = format!("{PASSWORD} Basic {basic}\n");
    assert_eq!(w.runner(&uri, line).await?.0, StatusCode::OK);
    let finish = json!({"state": "failure", "error": format!("denied for {PASSWORD}")});
    let uri = format!("runs/{}/finish", job.run_id);
    assert_eq!(w.runner(&uri, finish.to_string()).await?.0, StatusCode::OK);

    let mut answers = Vec::new();
    for uri in [
        "/api/v1/registries",
        "/api/v1/projects/1/registries",
        "/api/v1/audit",
        "/api/v1/events",
        "/api/v1/runs/1",
        "/api/v1/runs/1/steps/1/log",
    ] {
        answers.push(w.get(uri).await?);
    }
    assert!(
        answers[3].contains("r was given ghcr.io as bot"),
        "{}",
        answers[3]
    );
    let delete = format!("/api/v1/registries/{id}/delete");
    assert_eq!(w.post(&delete, json!({})).await?.0, StatusCode::NO_CONTENT);
    answers.push(w.get("/api/v1/audit").await?);

    let encoded = BASE64_STANDARD.encode(PASSWORD);
    let logged = String::from_utf8_lossy(&tracing.0.lock().unwrap()).into_owned();
    answers.push(logged);
    for path in walk(&w.dir)? {
        answers.push(String::from_utf8_lossy(&std::fs::read(path)?).into_owned());
    }
    for answer in &answers {
        for secret in [
            PASSWORD,
            encoded.as_str(),
            basic.as_str(),
            "the-first-token-9999",
        ] {
            assert!(!answer.contains(secret), "{secret} in {answer}");
        }
    }
    Ok(())
}

fn walk(dir: &std::path::Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(walk(&path)?);
        } else {
            found.push(path);
        }
    }
    Ok(found)
}
