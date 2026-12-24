//! Kept files from the runner's upload to the download, through the router.

use super::tests::{form, log_in, page, test_app};
use super::{App, artifacts, auth, fixtures, router};
use crate::protocol::VERSION;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use std::collections::HashSet;
use std::path::PathBuf;
use tower::ServiceExt;

const PIPELINE: &str = "steps:
  - name: build
    image: alpine
    run: make
    artifacts: [dist]
  - name: test
    image: alpine
    run: make test
";

struct Setup {
    app: App,
    dir: PathBuf,
    admin: String,
    runner: String,
}

/// A server with one project, a run of it that a runner holds, and both steps running.
async fn setup() -> anyhow::Result<Setup> {
    let (app, dir) = test_app().await?;
    let admin = log_in(&app, "").await?;
    fixtures::project_with_id(&app.db, 1, "app", "https://git.example/a.git", "", PIPELINE).await?;
    let runner = "fgr_holder".to_owned();
    fixtures::runner(&app.db, "holder", "", 4, &auth::hash_token(&runner)).await?;
    let response = router(app.clone())
        .oneshot(form("/api/v1/projects/1/runs", &admin, "")?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let s = Setup {
        app,
        dir,
        admin,
        runner,
    };
    assert_eq!(s.send("claim", "").await?.0, StatusCode::OK);
    for step in 0..=2 {
        let running = r#"{"state":"running","exit_code":null}"#;
        let path = format!("runs/1/steps/{step}");
        assert_eq!(s.send(&path, running).await?.0, StatusCode::OK);
    }
    Ok(s)
}

fn sha(data: &[u8]) -> String {
    crate::hash::sha256_hex(data)
}

/// A `.tar.gz` of one file of these bytes, under `name` as it is written.
fn packed(name: &str, content: &[u8]) -> anyhow::Result<Vec<u8>> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    let mut header = tar::Header::new_gnu();
    header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
    header.set_size(content.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append(&header, content)?;
    Ok(tar.into_inner()?.finish()?)
}

impl Setup {
    /// A request of the runner `credential`, saying which features it has.
    async fn call(
        &self,
        credential: &str,
        features: &str,
        path: &str,
        body: Body,
        length: Option<usize>,
    ) -> anyhow::Result<(StatusCode, String)> {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/runner/{path}"))
            .header("flowgrid-protocol", VERSION.to_string())
            .header("flowgrid-features", features)
            .header("authorization", format!("Bearer {credential}"))
            .header("content-type", "application/json");
        if let Some(length) = length {
            request = request.header(header::CONTENT_LENGTH, length);
        }
        let response = router(self.app.clone())
            .oneshot(request.body(body)?)
            .await?;
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
        Ok((status, String::from_utf8_lossy(&body).into_owned()))
    }

    async fn send(&self, path: &str, body: &str) -> anyhow::Result<(StatusCode, String)> {
        let body = Body::from(body.to_owned());
        self.call(&self.runner, "artifacts", path, body, None).await
    }

    async fn upload(&self, step: i64, data: &[u8], sha256: &str) -> anyhow::Result<StatusCode> {
        let path = format!("runs/1/steps/{step}/artifact?sha256={sha256}");
        let body = Body::from(data.to_vec());
        let length = Some(data.len());
        Ok(self
            .call(&self.runner, "artifacts", &path, body, length)
            .await?
            .0)
    }

    async fn get(&self, uri: &str) -> anyhow::Result<axum::response::Response> {
        Ok(router(self.app.clone())
            .oneshot(page(uri, &self.admin)?)
            .await?)
    }

    fn files(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.dir.join("artifacts")) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned()))
            .collect();
        names.sort();
        names
    }

    async fn count(&self, sql: &'static str) -> anyhow::Result<i64> {
        Ok(sqlx::query_scalar(sql).fetch_one(&self.app.db).await?)
    }
}

const DOWNLOAD: &str = "/api/v1/runs/1/steps/1/artifact";

#[tokio::test]
async fn a_step_s_archive_is_stored_downloaded_and_removed() -> anyhow::Result<()> {
    let s = setup().await?;
    let data = packed("dist/app", b"built")?;
    assert_eq!(s.upload(1, &data, &sha(&data)).await?, StatusCode::OK);
    // Sent again, as after a lost answer: the same is fine, other bytes are not.
    assert_eq!(s.upload(1, &data, &sha(&data)).await?, StatusCode::OK);
    let other = packed("dist/app", b"else")?;
    assert_eq!(
        s.upload(1, &other, &sha(&other)).await?,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(s.files(), ["1.tar.gz"]);

    let response = s.get(DOWNLOAD).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    assert_eq!(header("content-type"), "application/gzip");
    assert_eq!(header("content-length"), data.len().to_string());
    assert_eq!(
        header("content-disposition"),
        "attachment; filename=\"app-1-build.tar.gz\""
    );
    assert_eq!(
        header("content-security-policy"),
        "default-src 'none'; sandbox"
    );
    assert_eq!(header("x-content-type-options"), "nosniff");
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    assert_eq!(&body[..], &data[..]);

    // The run says what was asked for and what is there.
    let run = axum::body::to_bytes(s.get("/api/v1/runs/1").await?.into_body(), 1 << 20).await?;
    let run: serde_json::Value = serde_json::from_slice(&run)?;
    assert_eq!(run["steps"][1]["artifacts"], serde_json::json!(["dist"]));
    assert_eq!(run["steps"][1]["artifact"]["size"], data.len());
    assert_eq!(run["steps"][1]["artifact"]["sha256"], sha(&data));
    assert!(run["steps"][1]["artifact"]["expires_at"].is_i64());
    assert!(run["steps"][2]["artifact"].is_null());

    let delete = form(&format!("{DOWNLOAD}/delete"), &s.admin, "")?;
    let deleted = router(s.app.clone()).oneshot(delete).await?;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    assert_eq!(s.get(DOWNLOAD).await?.status(), StatusCode::NOT_FOUND);
    assert!(s.files().is_empty());
    assert_eq!(
        s.count(
            "SELECT COUNT(*) FROM audit_entries \
             WHERE action = 'artifact.deleted' AND note = 'build'"
        )
        .await?,
        1
    );
    std::fs::remove_dir_all(s.dir)?;
    Ok(())
}

#[tokio::test]
async fn an_upload_that_is_not_what_it_says_leaves_nothing() -> anyhow::Result<()> {
    let s = setup().await?;
    let data = vec![7u8; 100];
    let digest = sha(&data);
    // Another runner, which does not hold the run.
    fixtures::runner(&s.app.db, "other", "", 1, &auth::hash_token("fgr_other")).await?;
    let path = format!("runs/1/steps/1/artifact?sha256={digest}");
    let body = Body::from(data.clone());
    let other = s
        .call("fgr_other", "artifacts", &path, body, Some(100))
        .await?;
    assert_eq!(other.0, StatusCode::CONFLICT);
    // The checkout, a step that keeps nothing, and one that is not there.
    for step in [0, 2, 9] {
        assert_eq!(
            s.upload(step, &data, &digest).await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "step {step}"
        );
    }
    // No length, a length that is not the body's, a digest that is not one or not its own.
    let body = Body::from(data.clone());
    let unsized_ = s.call(&s.runner, "", &path, body, None).await?;
    assert_eq!(unsized_.0, StatusCode::BAD_REQUEST);
    for length in [99, 101] {
        let body = Body::from(data.clone());
        let wrong = s.call(&s.runner, "", &path, body, Some(length)).await?;
        assert_eq!(wrong.0, StatusCode::BAD_REQUEST, "length {length}");
    }
    for bad in [
        "",
        "../../etc/passwd",
        &sha(b"other"),
        &digest.to_uppercase(),
    ] {
        assert_eq!(
            s.upload(1, &data, bad).await?,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    assert_eq!(s.upload(1, b"", &sha(b"")).await?, StatusCode::BAD_REQUEST);
    // What a runner that did not look would send: not an archive, or one that leaves it.
    for bad in [
        data.clone(),
        packed("../out", b"x")?,
        packed("/etc/out", b"x")?,
    ] {
        assert_eq!(
            s.upload(1, &bad, &sha(&bad)).await?,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    // A step that has ended takes nothing more.
    let done = r#"{"state":"success","exit_code":0}"#;
    s.send("runs/1/steps/1", done).await?;
    let data = packed("dist/app", b"late")?;
    let digest = sha(&data);
    assert_eq!(
        s.upload(1, &data, &digest).await?,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(s.files().is_empty(), "{:?}", s.files());
    assert_eq!(s.count("SELECT COUNT(*) FROM artifacts").await?, 0);
    std::fs::remove_dir_all(s.dir)?;
    Ok(())
}

#[tokio::test]
async fn the_size_of_one_archive_and_of_all_of_them_is_limited() -> anyhow::Result<()> {
    let mut s = setup().await?;
    // One MiB an archive, two together.
    let app = std::sync::Arc::get_mut(&mut s.app);
    let Some(app) = app else {
        anyhow::bail!("the app is shared");
    };
    app.artifacts = artifacts::Store::new(1, 1, 30);
    let big = vec![0u8; (1 << 20) + 1];
    assert_eq!(
        s.upload(1, &big, &sha(&big)).await?,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    // A store of one MiB has no room for it, whatever one archive may be.
    let Some(app) = std::sync::Arc::get_mut(&mut s.app) else {
        anyhow::bail!("the app is shared");
    };
    app.artifacts = artifacts::Store::new(2, 1, 30);
    assert_eq!(
        s.upload(1, &big, &sha(&big)).await?,
        StatusCode::INSUFFICIENT_STORAGE
    );
    // Zeros pack to nearly nothing: it is what unpacks that counts.
    let bomb = packed("zeros", &vec![0; (2 << 20) + 1])?;
    assert_eq!(
        s.upload(1, &bomb, &sha(&bomb)).await?,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let data = packed("small", &[1; 1000])?;
    assert_eq!(s.upload(1, &data, &sha(&data)).await?, StatusCode::OK);
    assert_eq!(s.files(), ["1.tar.gz"]);
    std::fs::remove_dir_all(s.dir)?;
    Ok(())
}

#[tokio::test]
async fn only_who_reads_the_run_downloads_and_only_a_maintainer_removes() -> anyhow::Result<()> {
    let s = setup().await?;
    let data = packed("a", b"x")?;
    assert_eq!(s.upload(1, &data, &sha(&data)).await?, StatusCode::OK);
    let user = async |email: &str, role: &str| -> anyhow::Result<String> {
        let body =
            format!(r#"{{"email":"{email}","password":"correct horse battery","admin":false}}"#);
        let made = router(s.app.clone())
            .oneshot(form("/api/v1/users", &s.admin, body)?)
            .await?;
        assert!(made.status().is_success(), "{}", made.status());
        if !role.is_empty() {
            sqlx::query(
                "INSERT INTO members (user_id, project_id, role) \
                 SELECT id, 1, ? FROM users WHERE email = ?",
            )
            .bind(role)
            .bind(email)
            .execute(&s.app.db)
            .await?;
        }
        let login = format!(r#"{{"email":"{email}","password":"correct horse battery"}}"#);
        let response = router(s.app.clone())
            .oneshot(form("/api/v1/login", "", login)?)
            .await?;
        let cookie = response.headers().get(header::SET_COOKIE);
        let cookie = cookie.and_then(|v| v.to_str().ok()).unwrap_or_default();
        Ok(cookie.split(';').next().unwrap_or_default().to_owned())
    };
    let stranger = user("stranger@example.com", "").await?;
    let viewer = user("viewer@example.com", "viewer").await?;
    let operator = user("operator@example.com", "operator").await?;
    let maintainer = user("maintainer@example.com", "maintainer").await?;
    let delete = format!("{DOWNLOAD}/delete");
    let get = async |cookie: &str| -> anyhow::Result<StatusCode> {
        Ok(router(s.app.clone())
            .oneshot(page(DOWNLOAD, cookie)?)
            .await?
            .status())
    };
    let remove = async |cookie: &str| -> anyhow::Result<StatusCode> {
        Ok(router(s.app.clone())
            .oneshot(form(&delete, cookie, "")?)
            .await?
            .status())
    };
    assert_eq!(get("").await?, StatusCode::UNAUTHORIZED);
    // Not a member: the run is as missing as one that is not there.
    assert_eq!(get(&stranger).await?, StatusCode::NOT_FOUND);
    assert_eq!(remove(&stranger).await?, StatusCode::NOT_FOUND);
    assert_eq!(get(&viewer).await?, StatusCode::OK);
    assert_eq!(remove(&viewer).await?, StatusCode::FORBIDDEN);
    assert_eq!(remove(&operator).await?, StatusCode::FORBIDDEN);
    assert_eq!(s.files(), ["1.tar.gz"]);
    assert_eq!(remove(&maintainer).await?, StatusCode::NO_CONTENT);
    assert!(s.files().is_empty());
    std::fs::remove_dir_all(s.dir)?;
    Ok(())
}

#[tokio::test]
async fn old_archives_go_except_those_still_needed() -> anyhow::Result<()> {
    let s = setup().await?;
    let data = packed("a", b"x")?;
    assert_eq!(s.upload(1, &data, &sha(&data)).await?, StatusCode::OK);
    let folder = s.dir.join("artifacts");
    // A file of no row, and an upload under way.
    std::fs::write(folder.join("99.tar.gz"), "orphan")?;
    std::fs::write(folder.join(".up_now"), "in progress")?;
    std::fs::write(folder.join(".up_old"), "left behind")?;
    let old = std::fs::File::options()
        .write(true)
        .open(folder.join(".up_old"))?;
    old.set_modified(std::time::SystemTime::UNIX_EPOCH)?;

    artifacts::expire(&s.app, &HashSet::new()).await?;
    assert_eq!(s.files(), [".up_now", "1.tar.gz"], "a new one stays");

    sqlx::query("UPDATE artifacts SET created_at = created_at - 31 * 86400")
        .execute(&s.app.db)
        .await?;
    artifacts::expire(&s.app, &HashSet::from([1])).await?;
    assert_eq!(s.files(), [".up_now", "1.tar.gz"], "kept by its id");
    artifacts::expire(&s.app, &HashSet::new()).await?;
    assert_eq!(s.files(), [".up_now"]);
    assert_eq!(s.count("SELECT COUNT(*) FROM artifacts").await?, 0);
    assert_eq!(
        s.count("SELECT COUNT(*) FROM events WHERE action = 'system.artifacts_expired'")
            .await?,
        1
    );
    std::fs::remove_dir_all(s.dir)?;
    Ok(())
}

/// A runner from before this feature ignores the paths of a job: the run must say so.
#[tokio::test]
async fn a_run_on_an_old_runner_says_its_files_were_not_kept() -> anyhow::Result<()> {
    for (features, told) in [("", true), ("secrets, artifacts", false)] {
        let s = setup().await?;
        let finish = Body::from(r#"{"state":"success","error":""}"#);
        let done = s
            .call(&s.runner, features, "runs/1/finish", finish, None)
            .await?;
        assert_eq!(done.0, StatusCode::OK);
        let note: String = sqlx::query_scalar("SELECT error FROM runs WHERE id = 1")
            .fetch_one(&s.app.db)
            .await?;
        assert_eq!(note.contains("Upgrade the runner"), told, "{note:?}");
        std::fs::remove_dir_all(s.dir)?;
    }
    Ok(())
}
