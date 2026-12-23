//! The Jenkins migration wizard end to end, over HTTP, against the fake Jenkins: connect, scan,
//! preview, import, import again. And everything that must never happen: the token anywhere,
//! a project outside the rules, a second way of making projects.

use super::tests::{form, page, test_app};
use super::*;
use crate::pipeline;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

use crate::jenkins::fake_jenkins as fake;

use fake::Fake;

const TOKEN: &str = "tok-SRV-SENTINEL-91c2f0-never-print";

struct T {
    app: App,
    dir: PathBuf,
    cookie: String,
    /// Every response body, to look for what must not be in any.
    seen: Mutex<String>,
}

async fn session(app: &App, name: &str, admin: bool) -> anyhow::Result<String> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO users (username, password_hash, is_admin) VALUES (?, '', ?) RETURNING id",
    )
    .bind(name)
    .bind(admin)
    .fetch_one(&app.db)
    .await?;
    let token = auth::random_token("mgs")?;
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(auth::hash_token(&token))
        .bind(id)
        .bind(now() + 3600)
        .execute(&app.db)
        .await?;
    Ok(format!("millgate_session={token}"))
}

impl T {
    async fn new() -> anyhow::Result<T> {
        let (app, dir) = test_app().await?;
        let cookie = session(&app, "boss", true).await?;
        Ok(T {
            app,
            dir,
            cookie,
            seen: Mutex::default(),
        })
    }

    async fn send(&self, cookie: &str, request: Request) -> anyhow::Result<(StatusCode, String)> {
        let _ = cookie;
        let response = router(self.app.clone()).oneshot(request).await?;
        let code = response.status();
        let body = axum::body::to_bytes(response.into_body(), 32 << 20).await?;
        let text = String::from_utf8_lossy(&body).into_owned();
        self.seen
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned"))?
            .push_str(&text);
        Ok((code, text))
    }

    async fn post_as(
        &self,
        cookie: &str,
        path: &str,
        body: Value,
    ) -> anyhow::Result<(StatusCode, Value)> {
        let (code, text) = self
            .send(cookie, form(path, cookie, body.to_string())?)
            .await?;
        Ok((
            code,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        ))
    }

    async fn post(&self, path: &str, body: Value) -> anyhow::Result<(StatusCode, Value)> {
        self.post_as(&self.cookie.clone(), path, body).await
    }

    async fn get(&self, path: &str) -> anyhow::Result<(StatusCode, Value)> {
        let (code, text) = self.send(&self.cookie, page(path, &self.cookie)?).await?;
        Ok((
            code,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        ))
    }

    async fn text(&self, path: &str) -> anyhow::Result<(StatusCode, String)> {
        self.send(&self.cookie, page(path, &self.cookie)?).await
    }

    fn connection(fake: &Fake, store: bool) -> Value {
        json!({"name": "main", "url": fake.url, "user": fake::USER, "token": TOKEN, "store_token": store,
               "ca_pem": "", "allow_plain_http": true})
    }

    async fn connect(&self, fake: &Fake, store: bool) -> anyhow::Result<i64> {
        let (code, answer) = self
            .post("/api/v1/jenkins/connections", Self::connection(fake, store))
            .await?;
        anyhow::ensure!(code == StatusCode::OK, "{code} {answer}");
        Ok(answer["id"].as_i64().unwrap_or(0))
    }

    /// A connection to another fake, for a test that needs several.
    async fn connect_other(&self, fake: &Fake) -> anyhow::Result<i64> {
        self.connect(fake, true).await
    }

    /// Starts a scan and waits for it.
    async fn scan(&self, id: i64, token: Option<&str>) -> anyhow::Result<Value> {
        let body = token.map_or(json!({}), |t| json!({ "token": t }));
        let (code, answer) = self
            .post(&format!("/api/v1/jenkins/connections/{id}/scan"), body)
            .await?;
        anyhow::ensure!(code == StatusCode::ACCEPTED, "{code} {answer}");
        for _ in 0..400 {
            let (_, state) = self
                .get(&format!("/api/v1/jenkins/connections/{id}/scan"))
                .await?;
            if state["state"] != "running" {
                return Ok(state);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::bail!("the scan did not end")
    }

    async fn count(&self, sql: &'static str) -> anyhow::Result<i64> {
        Ok(sqlx::query_scalar(sql).fetch_one(&self.app.db).await?)
    }

    fn done(self) {
        let _ = std::fs::remove_dir_all(self.dir);
    }
}

async fn seeded() -> anyhow::Result<(T, Fake)> {
    let fake = fake::start_with(fake::USER, TOKEN).await?;
    fake.with_golden_samples();
    Ok((T::new().await?, fake))
}

/// Every log line of this test process, from the first call on: the one shared subscriber.
fn captured_logs() -> Arc<Mutex<Vec<u8>>> {
    super::tests::captured_logs().0
}

fn jobs_named<'a>(jobs: &'a Value, name: &str) -> &'a Value {
    jobs["jobs"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|j| j["path"].as_str().is_some_and(|p| p.ends_with(name)))
        })
        .unwrap_or(&Value::Null)
}

#[tokio::test]
async fn connect_scan_preview_import_and_import_again() -> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    // The stored token is sealed, and the list says only that there is one.
    let (_, list) = t.get("/api/v1/jenkins/connections").await?;
    assert_eq!(list[0]["has_token"], true);
    assert_eq!(list[0]["allow_plain_http"], true);
    assert!(list[0].get("token").is_none() && list[0].get("token_sealed").is_none());

    let (code, tested) = t
        .post("/api/v1/jenkins/test", json!({"connection_id": id, "url": fake.url, "user": fake::USER, "token": "", "ca_pem": "", "allow_plain_http": true}))
        .await?;
    assert_eq!(code, StatusCode::OK, "{tested}");
    assert_eq!(tested["version"], "2.452.3");
    assert_eq!(tested["user"], fake::USER);
    assert!(
        tested["permissions"]
            .as_array()
            .is_some_and(|p| p.len() == 3 && p.iter().all(|x| x["ok"] == true))
    );

    let state = t.scan(id, None).await?;
    assert_eq!(state["state"], "done", "{state}");
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let total = all["jobs"].as_array().map_or(0, Vec::len);
    assert!(total >= 40, "{total}");
    assert_eq!(all["summary"]["jobs"], total);
    assert!(all["summary"]["kinds"]["folder"].as_i64().unwrap_or(0) >= 2);
    assert_eq!(all["summary"]["version"], "2.452.3");
    assert!(
        all["summary"]["jobs_with_credentials"]
            .as_i64()
            .unwrap_or(0)
            >= 3
    );
    // An inline pipeline that never names its repository cannot be `ready`: its project would
    // have no source. One that does, and only runs shell, can be.
    let basic = jobs_named(&all, "declarative_ready");
    assert_eq!(basic["class"], "partial");
    assert_eq!(basic["status"], "draft_ready");
    assert_eq!(jobs_named(&all, "declarative_clean")["class"], "ready");
    let finding = &jobs_named(&all, "freestyle_full")["findings"][0];
    assert!(
        finding["explain"].as_str().is_some_and(|e| !e.is_empty())
            && finding["suggestion"]
                .as_str()
                .is_some_and(|e| !e.is_empty())
    );

    // One job: its draft, edited and saved, then validated by the real parser.
    let job_id = basic["id"].as_i64().unwrap_or(0);
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job_id}")).await?;
    let draft = detail["draft"].as_str().unwrap_or("").to_owned();
    assert!(draft.contains("npm ci") && detail["facts"].as_array().is_some_and(|f| !f.is_empty()));
    let (code, bad) = t
        .post(
            &format!("/api/v1/jenkins/jobs/{job_id}/draft"),
            json!({"source": "steps: []"}),
        )
        .await?;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    let edited = draft.replace("npm ci", "npm ci --ignore-scripts");
    let (code, saved) = t
        .post(
            &format!("/api/v1/jenkins/jobs/{job_id}/draft"),
            json!({"source": edited}),
        )
        .await?;
    assert_eq!(code, StatusCode::OK, "{saved}");
    assert_eq!(saved["sha256"], auth::hash_token(&edited));

    // Preview, then the same plan applied.
    let pick: Vec<i64> = [
        "declarative_ready",
        "freestyle_basic",
        "freestyle_windows_batch",
        "declarative_nested_stages",
        "freestyle_ssh_repository",
    ]
    .iter()
    .map(|n| jobs_named(&all, n)["id"].as_i64().unwrap_or(0))
    .collect();
    let import = format!("/api/v1/jenkins/connections/{id}/import");
    let (code, preview) = t
        .post(&import, json!({"jobs": pick, "dry_run": true}))
        .await?;
    assert_eq!(code, StatusCode::OK, "{preview}");
    assert_eq!(
        t.count("SELECT COUNT(*) FROM projects").await?,
        0,
        "a preview changed something"
    );
    let actions: Vec<(&str, &str)> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["path"].as_str().unwrap().rsplit('/').next().unwrap(),
                i["action"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(actions.contains(&("declarative_ready", "create")));
    assert!(actions.contains(&("freestyle_windows_batch", "no_draft")));
    assert_eq!(preview["will_create"], 4);
    let ssh = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| {
            i["path"]
                .as_str()
                .unwrap()
                .ends_with("freestyle_ssh_repository")
        })
        .unwrap();
    assert_eq!(ssh["repo_url"], "");
    assert!(
        ssh["flags"]
            .as_array()
            .unwrap()
            .contains(&json!("no_source"))
    );
    let plan = preview["plan"].as_str().unwrap().to_owned();

    // A stale plan is refused, and nothing is made.
    let (code, _) = t
        .post(
            &import,
            json!({"jobs": pick, "dry_run": false, "plan": "0000"}),
        )
        .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let (code, _) = t
        .post(&import, json!({"jobs": pick, "dry_run": false}))
        .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(t.count("SELECT COUNT(*) FROM projects").await?, 0);

    let (code, done) = t
        .post(
            &import,
            json!({"jobs": pick, "dry_run": false, "plan": plan}),
        )
        .await?;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert_eq!(done["created"], 4);
    // Exactly what the preview said.
    let strip = |v: &Value| -> Vec<Value> {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                json!([
                    i["job_id"],
                    i["action"],
                    i["project_name"],
                    i["repo_url"],
                    i["labels"],
                    i["steps"],
                    i["flags"]
                ])
            })
            .collect()
    };
    assert_eq!(strip(&preview), strip(&done));
    assert_eq!(t.count("SELECT COUNT(*) FROM projects").await?, 4);
    assert_eq!(
        t.count("SELECT COUNT(*) FROM audit_entries WHERE action = 'project.created'")
            .await?,
        4
    );
    assert_eq!(t.count("SELECT COUNT(*) FROM audit_entries WHERE action = 'jenkins.imported' AND note LIKE '4 projects%'").await?, 1);
    // The edited draft is what was imported.
    let pipeline: String =
        sqlx::query_scalar("SELECT u.pipeline FROM projects p JOIN project_url_sources u ON u.project_id = p.id WHERE p.name LIKE '%declarative_ready'")
            .fetch_one(&t.app.db)
            .await?;
    assert_eq!(pipeline, edited);
    assert!(pipeline::parse(pipeline.as_bytes(), 3600).is_ok());
    // A project without a source cannot be started, and says why.
    let source_less: i64 =
        sqlx::query_scalar("SELECT project_id FROM project_repo_urls WHERE repo_url = '' LIMIT 1")
            .fetch_one(&t.app.db)
            .await?;
    let (code, why) = t
        .post(&format!("/api/v1/projects/{source_less}/runs"), json!({}))
        .await?;
    // It fails at once, where it is seen, and never reaches a runner.
    assert_eq!(code, StatusCode::OK, "{why}");
    let run = why["id"].as_i64().unwrap_or(0);
    let (state, error): (String, String) =
        sqlx::query_as("SELECT state, error FROM runs WHERE id = ?")
            .bind(run)
            .fetch_one(&t.app.db)
            .await?;
    assert_eq!(state, "failure");
    assert!(error.contains("no repository address"), "{error}");

    // Again: nothing changes, and it says so.
    let (_, preview2) = t
        .post(&import, json!({"jobs": pick, "dry_run": true}))
        .await?;
    assert_eq!(preview2["will_create"], 0);
    let (code, again) = t
        .post(
            &import,
            json!({"jobs": pick, "dry_run": false, "plan": preview2["plan"]}),
        )
        .await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(again["created"], 0);
    assert!(
        again["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["action"] == "already_imported")
            .count()
            == 4
    );
    assert_eq!(t.count("SELECT COUNT(*) FROM projects").await?, 4);
    assert_eq!(
        t.count("SELECT COUNT(*) FROM audit_entries WHERE action = 'project.created'")
            .await?,
        4
    );

    // The status of the jobs, and the reports.
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    assert_eq!(jobs_named(&all, "declarative_ready")["status"], "imported");
    assert_eq!(all["summary"]["statuses"]["imported"], 4);
    let (code, md) = t
        .text(&format!(
            "/api/v1/jenkins/connections/{id}/report?format=markdown"
        ))
        .await?;
    assert_eq!(code, StatusCode::OK);
    assert!(md.starts_with("# Jenkins migration report"));
    let (_, csv) = t
        .text(&format!(
            "/api/v1/jenkins/connections/{id}/report?format=csv"
        ))
        .await?;
    assert!(
        csv.lines().next().unwrap().starts_with("job,type,result")
            && csv.contains("declarative_ready")
    );
    assert_eq!(
        t.get(&format!(
            "/api/v1/jenkins/connections/{id}/report?format=pdf"
        ))
        .await?
        .0,
        StatusCode::BAD_REQUEST
    );

    // A re-scan keeps the edit while the job is unchanged, and the import status.
    let state = t.scan(id, None).await?;
    assert_eq!(state["state"], "done");
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    assert_eq!(jobs_named(&all, "declarative_ready")["status"], "imported");
    assert_eq!(jobs_named(&all, "declarative_ready")["draft_edited"], true);

    // Nothing but GET reached Jenkins.
    assert!(fake.methods().iter().all(|m| m == "GET"));
    t.done();
    Ok(())
}

/// The same address and user twice is refused when a connection is made, and it is the same
/// refusal, a 409, when an edit would make it: not an internal error.
#[tokio::test]
async fn editing_a_connection_into_one_that_exists_is_a_conflict() -> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    t.connect(&fake, true).await?;
    let (code, made) = t
        .post("/api/v1/jenkins/connections", json!({"name": "second", "url": fake.url, "user": "other-user", "token": TOKEN, "store_token": false, "ca_pem": "", "allow_plain_http": true}))
        .await?;
    assert_eq!(code, StatusCode::OK, "{made}");
    let second = made["id"].as_i64().unwrap_or(0);
    let (code, answer) = t
        .post("/api/v1/jenkins/connections", json!({"id": second, "name": "second", "url": fake.url, "user": fake::USER, "token": TOKEN, "store_token": false, "ca_pem": "", "allow_plain_http": true}))
        .await?;
    assert_eq!(code, StatusCode::CONFLICT, "{answer}");
    let user: String = sqlx::query_scalar("SELECT username FROM jenkins_connections WHERE id = ?")
        .bind(second)
        .fetch_one(&t.app.db)
        .await?;
    assert_eq!(user, "other-user");
    t.done();
    Ok(())
}

#[tokio::test]
async fn the_token_is_in_no_response_no_audit_row_no_log_line_and_not_in_the_database_file()
-> anyhow::Result<()> {
    let logs = captured_logs();
    let (t, fake) = seeded().await?;
    // Stored, and session-only.
    let stored = t.connect(&fake, true).await?;
    let (code, _) = t
        .post("/api/v1/jenkins/connections", json!({"name": "second", "url": fake.url, "user": "other-user", "token": TOKEN, "store_token": false, "ca_pem": "", "allow_plain_http": true}))
        .await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        t.count("SELECT COUNT(*) FROM jenkins_connections WHERE token_sealed IS NULL")
            .await?,
        1
    );
    // A session-only connection asks for the token when it is used.
    let session_only: i64 =
        sqlx::query_scalar("SELECT id FROM jenkins_connections WHERE username = 'other-user'")
            .fetch_one(&t.app.db)
            .await?;
    let (code, answer) = t
        .post(
            &format!("/api/v1/jenkins/connections/{session_only}/scan"),
            json!({}),
        )
        .await?;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{answer}");
    // Tests, scans, a refused token, an update.
    t.post("/api/v1/jenkins/test", json!({"url": fake.url, "user": fake::USER, "token": TOKEN, "ca_pem": "", "allow_plain_http": true})).await?;
    t.post("/api/v1/jenkins/test", json!({"url": fake.url, "user": fake::USER, "token": "wrong-token-xyz-123456", "ca_pem": "", "allow_plain_http": true})).await?;
    let state = t.scan(stored, None).await?;
    assert_eq!(state["state"], "done");
    let state = t.scan(stored, Some("wrong-token-xyz-123456")).await?;
    assert_eq!(state["state"], "failed");
    assert!(
        state["error"].as_str().unwrap().contains("refused"),
        "{state}"
    );
    let (code, _) = t
        .post("/api/v1/jenkins/connections", json!({"id": stored, "name": "renamed", "url": fake.url, "user": fake::USER, "token": "", "store_token": true, "ca_pem": "", "allow_plain_http": true}))
        .await?;
    assert_eq!(code, StatusCode::OK);
    t.get("/api/v1/jenkins/connections").await?;
    t.get(&format!("/api/v1/jenkins/connections/{stored}/jobs"))
        .await?;
    t.text(&format!(
        "/api/v1/jenkins/connections/{stored}/report?format=markdown"
    ))
    .await?;

    let seen = t.seen.lock().unwrap().clone();
    assert!(
        !seen.contains(TOKEN) && !seen.contains("wrong-token-xyz"),
        "a response holds a token"
    );
    let audit: String = sqlx::query_scalar(
        "SELECT group_concat(actor_name || action || note, char(10)) FROM audit_entries",
    )
    .fetch_one(&t.app.db)
    .await?;
    assert!(
        !audit.contains(TOKEN) && !audit.contains("wrong-token-xyz"),
        "{audit}"
    );
    assert!(
        audit.contains("jenkins.connection_added") && audit.contains("plain http acknowledged")
    );
    let log = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
    assert!(
        !log.contains(TOKEN) && !log.contains("wrong-token-xyz"),
        "a log line holds a token"
    );
    assert!(
        log.contains("jenkins.connection_added"),
        "the log was not captured: {} bytes: {:.300}",
        log.len(),
        log
    );
    // Not in the database file, nor its journal.
    sqlx::query("PRAGMA wal_checkpoint(FULL)")
        .execute(&t.app.db)
        .await?;
    for name in ["millgate.db", "millgate.db-wal", "millgate.db-shm"] {
        if let Ok(bytes) = std::fs::read(t.dir.join(name)) {
            assert!(
                !bytes.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()),
                "{name} holds the token in the clear"
            );
        }
    }
    // The sealed token opens only for its own connection, address and user.
    let sealed: Vec<u8> =
        sqlx::query_scalar("SELECT token_sealed FROM jenkins_connections WHERE id = ?")
            .bind(stored)
            .fetch_one(&t.app.db)
            .await?;
    assert!(
        t.app
            .key
            .open(
                &format!("jenkins-token:{stored}:{}:{}", fake.url, fake::USER),
                &sealed
            )
            .is_ok()
    );
    assert!(
        t.app
            .key
            .open(
                &format!("jenkins-token:{}:{}:{}", stored + 1, fake.url, fake::USER),
                &sealed
            )
            .is_err()
    );
    assert!(
        t.app
            .key
            .open(
                &format!(
                    "jenkins-token:{stored}:https://elsewhere.example:{}",
                    fake::USER
                ),
                &sealed
            )
            .is_err()
    );
    t.done();
    Ok(())
}

#[tokio::test]
async fn plain_http_needs_the_acknowledgement_and_is_audited() -> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let mut body = T::connection(&fake, true);
    body["allow_plain_http"] = json!(false);
    let (code, answer) = t.post("/api/v1/jenkins/connections", body).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{answer}");
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("https")
    );
    // Ticking it for an https address means nothing, and is refused.
    let (code, _) = t.post("/api/v1/jenkins/connections", json!({"name": "x", "url": "https://jenkins.example", "user": "u", "token": "t", "store_token": true, "ca_pem": "", "allow_plain_http": true})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        t.count("SELECT COUNT(*) FROM jenkins_connections").await?,
        0
    );
    assert!(
        fake.methods().is_empty(),
        "something was requested before the acknowledgement"
    );
    let id = t.connect(&fake, true).await?;
    assert_eq!(t.count("SELECT COUNT(*) FROM jenkins_connections WHERE allow_plain_http = 1 AND plain_http_acknowledged_at IS NOT NULL AND plain_http_acknowledged_by_user_id IS NOT NULL").await?, 1);
    assert_eq!(t.count("SELECT COUNT(*) FROM audit_entries WHERE action = 'jenkins.connection_added' AND note LIKE '%plain http acknowledged%'").await?, 1);
    // Neither the address nor the acknowledgement can be changed afterwards.
    let (code, _) = t.post("/api/v1/jenkins/connections", json!({"id": id, "name": "x", "url": "http://127.0.0.1:1", "user": fake::USER, "token": "", "store_token": true, "ca_pem": "", "allow_plain_http": true})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    // The same Jenkins and user twice.
    let (code, _) = t
        .post("/api/v1/jenkins/connections", T::connection(&fake, true))
        .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    // A certificate that is not one.
    let mut junk = T::connection(&fake, true);
    junk["user"] = json!("someone-else");
    junk["ca_pem"] = json!("not a certificate");
    assert_eq!(
        t.post("/api/v1/jenkins/connections", junk).await?.0,
        StatusCode::BAD_REQUEST
    );
    // Removing it takes its jobs with it and leaves projects alone.
    t.scan(id, None).await?;
    assert!(t.count("SELECT COUNT(*) FROM jenkins_jobs").await? > 40);
    let (code, _) = t
        .post(
            &format!("/api/v1/jenkins/connections/{id}/remove"),
            json!({}),
        )
        .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(t.count("SELECT COUNT(*) FROM jenkins_jobs").await?, 0);
    assert_eq!(
        t.count("SELECT COUNT(*) FROM jenkins_job_findings").await?,
        0
    );
    t.done();
    Ok(())
}

#[tokio::test]
async fn a_scan_that_runs_cannot_be_started_twice_and_one_that_fails_says_so() -> anyhow::Result<()>
{
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    fake.fault("whoAmI", fake::Fault::Delay(Duration::from_millis(800)));
    let (code, _) = t
        .post(&format!("/api/v1/jenkins/connections/{id}/scan"), json!({}))
        .await?;
    assert_eq!(code, StatusCode::ACCEPTED);
    let (code, _) = t
        .post(&format!("/api/v1/jenkins/connections/{id}/scan"), json!({}))
        .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    for _ in 0..100 {
        let (_, state) = t
            .get(&format!("/api/v1/jenkins/connections/{id}/scan"))
            .await?;
        if state["state"] != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // A failing Jenkins: failed, with a reason, and nothing half-saved.
    let fake2 = fake::start_with(fake::USER, TOKEN).await?;
    fake2.add("a", "<project/>");
    fake2.fault("api/json", fake::Fault::Status(500));
    let other = T::new().await?;
    let id2 = other.connect(&fake2, true).await?;
    let state = other.scan(id2, None).await?;
    assert_eq!(state["state"], "failed");
    assert!(
        state["error"]
            .as_str()
            .unwrap()
            .contains("did not answer as expected")
    );
    assert_eq!(other.count("SELECT COUNT(*) FROM jenkins_jobs").await?, 0);
    other.done();
    t.done();
    Ok(())
}

#[tokio::test]
async fn hostile_job_names_never_make_a_project_outside_the_rules() -> anyhow::Result<()> {
    let fake = fake::start_with(fake::USER, TOKEN).await?;
    let sample = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/jenkins_golden/declarative_ready.xml"),
    )?;
    let long = "very-long-job-name-".repeat(12);
    let names = [
        "emoji \u{1f600} job",
        "<img src=x onerror=alert(1)>",
        "a; DROP TABLE projects; --",
        long.as_str(),
        "  padded  ",
        "Existing",
        "existing",
    ];
    for name in names {
        fake.add(name, &sample);
    }
    let t = T::new().await?;
    fixtures::project(
        &t.app.db,
        "Existing",
        "https://example.com/r",
        "",
        "steps: [{name: a, image: alpine, run: a}]",
    )
    .await?;
    let id = t.connect(&fake, true).await?;
    assert_eq!(t.scan(id, None).await?["state"], "done");
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let ids: Vec<i64> = all["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["id"].as_i64().unwrap())
        .collect();
    let import = format!("/api/v1/jenkins/connections/{id}/import");
    let (_, preview) = t
        .post(&import, json!({"jobs": ids, "dry_run": true}))
        .await?;
    let (code, done) = t
        .post(
            &import,
            json!({"jobs": ids, "dry_run": false, "plan": preview["plan"]}),
        )
        .await?;
    assert_eq!(code, StatusCode::OK, "{done}");
    // Two jobs differ from the existing project by case only: both are `name_taken`.
    let taken = done["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["action"] == "name_taken")
        .count();
    assert_eq!(taken, 2, "{done}");
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT p.name, u.pipeline FROM projects p JOIN project_url_sources u ON u.project_id = p.id WHERE p.id > 1")
            .fetch_all(&t.app.db)
            .await?;
    assert_eq!(rows.len(), 5);
    for (name, pipeline) in rows {
        assert!(
            !name.trim().is_empty() && name.len() <= 64 && !name.chars().any(char::is_control),
            "{name:?}"
        );
        assert!(pipeline::parse(pipeline.as_bytes(), 3600).is_ok());
    }
    assert_eq!(t.count("SELECT COUNT(*) FROM projects").await?, 6);
    // A job id of another connection, or none, is refused.
    let (code, _) = t
        .post(&import, json!({"jobs": [999_999], "dry_run": true}))
        .await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _) = t
        .post(&import, json!({"jobs": [], "dry_run": true}))
        .await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    t.done();
    Ok(())
}

#[tokio::test]
async fn an_edit_survives_a_scan_until_the_job_changes_in_jenkins() -> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    t.scan(id, None).await?;
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let job = jobs_named(&all, "freestyle_basic")["id"].as_i64().unwrap();
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    let edited = detail["draft"]
        .as_str()
        .unwrap()
        .replace("replace-with-your-build-image", "alpine:3");
    t.post(
        &format!("/api/v1/jenkins/jobs/{job}/draft"),
        json!({"source": edited}),
    )
    .await?;
    t.scan(id, None).await?;
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    assert_eq!(detail["draft"], edited);
    assert_eq!(detail["draft_edited"], true);
    assert_eq!(
        detail["placeholder_image"], true,
        "the flag describes the analysis, the text is the admin's"
    );
    // The job changes in Jenkins: the new analysis replaces the edit.
    let path = fake
        .data
        .lock()
        .unwrap()
        .tree
        .keys()
        .find(|p| p.ends_with("freestyle_basic"))
        .cloned()
        .unwrap();
    let config = fake.data.lock().unwrap().tree[&path]
        .config
        .replace("make test", "make verify");
    fake.add(&path, &config);
    t.scan(id, None).await?;
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    assert!(detail["draft"].as_str().unwrap().contains("make verify"));
    assert_eq!(detail["draft_edited"], false);
    // A job that disappeared from Jenkins goes, unless a project came from it.
    fake.data.lock().unwrap().tree.remove(&path);
    t.scan(id, None).await?;
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    assert!(jobs_named(&all, "freestyle_basic").is_null());
    t.done();
    Ok(())
}

#[tokio::test]
async fn only_admins_reach_any_of_it() -> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    t.scan(id, None).await?;
    let member = session(&t.app, "member", false).await?;
    for (get, path) in [
        (true, "/api/v1/jenkins/connections".to_owned()),
        (true, format!("/api/v1/jenkins/connections/{id}/jobs")),
        (true, format!("/api/v1/jenkins/connections/{id}/report")),
        (true, "/api/v1/jenkins/jobs/1".to_owned()),
        (false, "/api/v1/jenkins/test".to_owned()),
        (false, format!("/api/v1/jenkins/connections/{id}/import")),
        (false, format!("/api/v1/jenkins/connections/{id}/remove")),
    ] {
        let (code, body) = if get {
            t.send(&member, page(&path, &member)?).await?
        } else {
            t.send(&member, form(&path, &member, "{}")?).await?
        };
        assert_eq!(code, StatusCode::FORBIDDEN, "{path}: {body}");
    }
    t.done();
    Ok(())
}

fn snake(name: &str) -> bool {
    !name.is_empty()
        && name.split('_').all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
        && name.starts_with(|c: char| c.is_ascii_lowercase())
}

#[tokio::test]
async fn the_tables_follow_the_data_layer_rules() -> anyhow::Result<()> {
    let t = T::new().await?;
    let tables: Vec<(String, String)> = sqlx::query_as("SELECT name, sql FROM sqlite_master WHERE type = 'table' AND name LIKE 'jenkins\\_%' ESCAPE '\\'").fetch_all(&t.app.db).await?;
    assert!(tables.len() >= 10);
    for (name, sql) in &tables {
        assert!(
            snake(name) && name.ends_with('s')
                || name.ends_with("_labels")
                || name.ends_with("_notes"),
            "{name}"
        );
        assert!(sql.contains("STRICT"), "{name} is not STRICT");
        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
            .bind(name)
            .fetch_all(&t.app.db)
            .await?;
        assert!(columns.iter().all(|c| snake(c)), "{name}: {columns:?}");
        // Times are `_at`, flags are checked, keys are `<singular>_id`.
        for c in &columns {
            assert!(
                !c.ends_with("_time") && !c.ends_with("_date") && !c.ends_with("_ts"),
                "{name}.{c}"
            );
        }
        // Every foreign key column starts an index.
        let keys: Vec<String> =
            sqlx::query_scalar("SELECT \"from\" FROM pragma_foreign_key_list(?)")
                .bind(name)
                .fetch_all(&t.app.db)
                .await?;
        for key in keys {
            let indexed: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pragma_index_list(?1) il, pragma_index_info(il.name) ii WHERE ii.seqno = 0 AND ii.name = ?2",
            )
            .bind(name)
            .bind(&key)
            .fetch_one(&t.app.db)
            .await?;
            assert!(indexed > 0, "{name}.{key} has no index");
        }
    }
    let objects: Vec<String> = sqlx::query_scalar("SELECT name FROM sqlite_master WHERE name LIKE 'jenkins\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'").fetch_all(&t.app.db).await?;
    assert!(objects.iter().all(|n| snake(n)), "{objects:?}");
    // Enums are checked: a value outside them is refused by the database.
    let bad = sqlx::query("INSERT INTO jenkins_connections (name, base_url, username, created_at, updated_at, allow_plain_http) VALUES ('a', 'b', 'c', 0, 0, 7)").execute(&t.app.db).await;
    assert!(bad.is_err());
    t.done();
    Ok(())
}

#[tokio::test]
async fn a_job_with_a_secret_is_imported_only_when_agreed_and_without_the_secret()
-> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    t.scan(id, None).await?;
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let secret = jobs_named(&all, "freestyle_secrets_in_script")["id"]
        .as_i64()
        .unwrap();
    let clean = jobs_named(&all, "freestyle_basic")["id"].as_i64().unwrap();
    assert_eq!(
        jobs_named(&all, "freestyle_secrets_in_script")["class"],
        "partial"
    );
    let import = format!("/api/v1/jenkins/connections/{id}/import");
    let pick = json!([secret, clean]);

    // Without the agreement: the secret job waits, the clean one is made.
    let (_, preview) = t
        .post(&import, json!({"jobs": pick, "dry_run": true}))
        .await?;
    let action = |v: &Value, job: i64| {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["job_id"] == job)
            .unwrap()["action"]
            .clone()
    };
    assert_eq!(action(&preview, secret), "needs_acknowledgement");
    assert_eq!(action(&preview, clean), "create");
    assert_eq!(preview["will_create"], 1);
    let (code, done) = t
        .post(
            &import,
            json!({"jobs": pick, "dry_run": false, "plan": preview["plan"]}),
        )
        .await?;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert_eq!(done["created"], 1);
    assert_eq!(t.count("SELECT COUNT(*) FROM projects").await?, 1);

    // With it: a different plan, and a plan made without it no longer fits.
    let agreed = json!({"jobs": pick, "dry_run": true, "acknowledge_secrets": [secret]});
    let (_, preview2) = t.post(&import, agreed).await?;
    assert_eq!(action(&preview2, secret), "create");
    let flags = &preview2["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["job_id"] == secret)
        .unwrap()["flags"];
    assert!(
        flags
            .as_array()
            .unwrap()
            .contains(&json!("secret_redacted"))
            && flags
                .as_array()
                .unwrap()
                .contains(&json!("possible_secret"))
    );
    assert_ne!(preview["plan"], preview2["plan"]);
    let (code, _) = t.post(&import, json!({"jobs": pick, "dry_run": false, "plan": preview["plan"], "acknowledge_secrets": [secret]})).await?;
    assert_eq!(code, StatusCode::CONFLICT);
    // An agreement for a job that is not in the request changes nothing.
    let (_, other) = t
        .post(
            &import,
            json!({"jobs": [clean], "dry_run": true, "acknowledge_secrets": [secret]}),
        )
        .await?;
    assert_eq!(other["items"].as_array().unwrap().len(), 1);
    let (code, done) = t.post(&import, json!({"jobs": pick, "dry_run": false, "plan": preview2["plan"], "acknowledge_secrets": [secret]})).await?;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert_eq!(done["created"], 1);

    // The stored pipeline has no secret text, and a project viewer reads it that way.
    let (project, pipeline): (i64, String) = sqlx::query_as(
        "SELECT p.id, u.pipeline FROM projects p JOIN project_url_sources u ON u.project_id = p.id WHERE p.name LIKE '%freestyle_secrets_in_script'",
    )
    .fetch_one(&t.app.db)
    .await?;
    for gone in [
        "AKIAIOSFODNN7EXAMPLE",
        "correct-horse-battery-staple",
        "S3cretPassw0rd",
    ] {
        assert!(!pipeline.contains(gone), "{gone} is in the stored pipeline");
    }
    assert!(pipeline.contains("__REDACTED_SECRET__"));
    assert!(pipeline::parse(pipeline.as_bytes(), 3600).is_ok());
    let viewer = session(&t.app, "viewer", false).await?;
    sqlx::query("INSERT INTO members (user_id, project_id, role) VALUES ((SELECT id FROM users WHERE username = 'viewer'), ?, 'viewer')").bind(project).execute(&t.app.db).await?;
    let (code, shown) = t
        .send(
            &viewer,
            page(&format!("/api/v1/projects/{project}"), &viewer)?,
        )
        .await?;
    assert_eq!(code, StatusCode::OK);
    assert!(
        !shown.contains("AKIAIOSFODNN7EXAMPLE")
            && !shown.contains("S3cretPassw0rd")
            && shown.contains("__REDACTED_SECRET__")
    );
    // The audit row says how many were taken out, and has no secret in it.
    let audit: String = sqlx::query_scalar(
        "SELECT group_concat(note, char(10)) FROM audit_entries WHERE action = 'jenkins.imported'",
    )
    .fetch_one(&t.app.db)
    .await?;
    assert!(audit.contains("1 with secret text taken out"), "{audit}");
    assert!(!audit.contains("AKIA"));
    t.done();
    Ok(())
}

#[tokio::test]
async fn an_unreadable_job_keeps_what_was_stored_and_a_skipped_folder_deletes_nothing()
-> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    t.scan(id, None).await?;
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let before = all["jobs"].as_array().unwrap().len();
    let job = jobs_named(&all, "freestyle_basic")["id"].as_i64().unwrap();
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    let edited = detail["draft"]
        .as_str()
        .unwrap()
        .replace("replace-with-your-build-image", "alpine:3");
    t.post(
        &format!("/api/v1/jenkins/jobs/{job}/draft"),
        json!({"source": edited}),
    )
    .await?;

    // Jenkins fails on that job's configuration, and refuses to list one folder.
    fake.fault("freestyle_basic/config.xml", fake::Fault::Status(500));
    fake.fault("/job/team-a/api/json", fake::Fault::Status(403));
    let state = t.scan(id, None).await?;
    assert_eq!(state["state"], "done", "{state}");
    let (_, after) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let kept = jobs_named(&after, "freestyle_basic");
    assert_eq!(kept["draft_edited"], true, "the edit was lost: {kept}");
    assert_ne!(kept["class"], "manual");
    assert_eq!(kept["has_draft"], true);
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    assert_eq!(detail["draft"], edited);
    // The folder's jobs are still there: they were not listed, which is not the same as gone.
    assert_eq!(after["jobs"].as_array().unwrap().len(), before);
    // A job never seen before that cannot be read is listed as such.
    fake.add("brand-new-job", "<project/>");
    fake.fault("brand-new-job/config.xml", fake::Fault::Status(500));
    t.scan(id, None).await?;
    let (_, after) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let new = jobs_named(&after, "brand-new-job");
    assert_eq!(new["class"], "manual");
    assert_eq!(new["findings"][0]["code"], "config_unreadable");
    t.done();
    Ok(())
}

#[tokio::test]
async fn a_scan_can_be_cancelled_and_removing_the_connection_stops_it() -> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    // Nothing to cancel.
    let (code, _) = t
        .post(
            &format!("/api/v1/jenkins/connections/{id}/scan/cancel"),
            json!({}),
        )
        .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    fake.fault("whoAmI", fake::Fault::Delay(Duration::from_millis(1500)));
    let (code, _) = t
        .post(&format!("/api/v1/jenkins/connections/{id}/scan"), json!({}))
        .await?;
    assert_eq!(code, StatusCode::ACCEPTED);
    let (code, _) = t
        .post(&format!("/api/v1/jenkins/connections/{id}/scan"), json!({}))
        .await?;
    assert_eq!(
        code,
        StatusCode::CONFLICT,
        "a second scan started while the first task is alive"
    );
    let (code, _) = t
        .post(
            &format!("/api/v1/jenkins/connections/{id}/scan/cancel"),
            json!({}),
        )
        .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let started = std::time::Instant::now();
    let state = loop {
        let (_, state) = t
            .get(&format!("/api/v1/jenkins/connections/{id}/scan"))
            .await?;
        if state["state"] != "running" {
            break state;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the scan did not stop"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(state["state"], "failed");
    assert_eq!(state["error"], "cancelled by an admin");
    assert_eq!(
        t.count("SELECT COUNT(*) FROM jenkins_jobs").await?,
        0,
        "a cancelled scan saved something"
    );
    assert_eq!(
        t.count("SELECT COUNT(*) FROM audit_entries WHERE action = 'jenkins.scan_cancelled'")
            .await?,
        1
    );
    // The room is free again once the task has ended.
    for _ in 0..100 {
        if t.app.jenkins_scans.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(t.app.jenkins_scans.lock().unwrap().is_empty());
    fake.data.lock().unwrap().faults.clear();
    assert_eq!(t.scan(id, None).await?["state"], "done");

    // Removing the connection while a scan runs stops it, and it saves nothing.
    fake.fault("whoAmI", fake::Fault::Delay(Duration::from_millis(1500)));
    let (code, _) = t
        .post(&format!("/api/v1/jenkins/connections/{id}/scan"), json!({}))
        .await?;
    assert_eq!(code, StatusCode::ACCEPTED);
    let (code, _) = t
        .post(
            &format!("/api/v1/jenkins/connections/{id}/remove"),
            json!({}),
        )
        .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    for _ in 0..200 {
        if t.app.jenkins_scans.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        t.app.jenkins_scans.lock().unwrap().is_empty(),
        "the scan task is still alive"
    );
    assert_eq!(t.count("SELECT COUNT(*) FROM jenkins_jobs").await?, 0);
    assert_eq!(
        t.count("SELECT COUNT(*) FROM jenkins_connections").await?,
        0
    );
    t.done();
    Ok(())
}

#[tokio::test]
async fn testing_a_connection_is_audited_keeps_plain_http_to_saved_connections_and_fails_in_few_ways()
-> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let unsaved = json!({"url": fake.url, "user": fake::USER, "token": TOKEN, "ca_pem": "", "allow_plain_http": true});
    // Claiming the acknowledgement in the request is worth nothing.
    let (code, answer) = t.post("/api/v1/jenkins/test", unsaved.clone()).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{answer}");
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("plain http")
    );
    assert!(
        fake.methods().is_empty(),
        "something was requested over plain http"
    );
    let id = t.connect(&fake, true).await?;
    let saved = json!({"connection_id": id, "url": fake.url, "user": fake::USER, "token": "", "ca_pem": "", "allow_plain_http": false});
    let (code, answer) = t.post("/api/v1/jenkins/test", saved.clone()).await?;
    assert_eq!(code, StatusCode::OK, "{answer}");
    // Not for another address, even with the token typed in.
    let mut other = saved.clone();
    other["url"] = json!("http://127.0.0.1:1");
    other["token"] = json!(TOKEN);
    let (code, _) = t.post("/api/v1/jenkins/test", other).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    // One audit row for each test that went out: the address and the plain http flag, no token.
    let tests: Vec<String> = sqlx::query_scalar(
        "SELECT note FROM audit_entries WHERE action = 'jenkins.connection_tested'",
    )
    .fetch_all(&t.app.db)
    .await?;
    assert_eq!(tests.len(), 1, "{tests:?}");
    assert!(
        tests[0].contains("127.0.0.1:")
            && tests[0].contains("plain http yes")
            && !tests[0].contains(TOKEN)
    );

    // However it fails, an admin learns one of a few things.
    let wrong = json!({"connection_id": id, "url": fake.url, "user": fake::USER, "token": "wrong-token-123456", "ca_pem": "", "allow_plain_http": false});
    let (code, answer) = t.post("/api/v1/jenkins/test", wrong).await?;
    assert_eq!(code, StatusCode::BAD_GATEWAY);
    assert_eq!(
        answer["error"]["message"],
        "Jenkins refused the user name or token"
    );
    for fault in [
        fake::Fault::Status(500),
        fake::Fault::Body(b"not json".to_vec()),
        fake::Fault::Redirect("http://127.0.0.1:1/".into()),
        fake::Fault::Huge(6 << 20),
    ] {
        let (_, one) = seeded().await?;
        one.fault("whoAmI", fault);
        let id = t.connect_other(&one).await?;
        let (_, answer) = t.post("/api/v1/jenkins/test", json!({"connection_id": id, "url": one.url, "user": fake::USER, "token": "", "ca_pem": "", "allow_plain_http": false})).await?;
        assert_eq!(
            answer["error"]["message"], "Jenkins did not answer as expected",
            "{answer}"
        );
    }
    // Nothing listening, and a TLS server that is not trusted, read the same.
    let (code, closed) = t.post("/api/v1/jenkins/test", json!({"url": "https://127.0.0.1:1", "user": "u", "token": "t", "ca_pem": "", "allow_plain_http": false})).await?;
    assert_eq!(code, StatusCode::BAD_GATEWAY);
    assert_eq!(
        closed["error"]["message"],
        "could not reach Jenkins: check the address, the port and the certificate"
    );
    let seen = t.seen.lock().unwrap().clone();
    assert!(!seen.contains(TOKEN) && !seen.contains("wrong-token-123456"));
    t.done();
    Ok(())
}

/// What the secret samples of `tests/jenkins_golden` hold, written the way they are. Built from
/// parts: the text of this file is scanned for secrets too.
fn sample_secrets() -> Vec<String> {
    vec![
        "AKIAIOSFODNN7EXAMPLE".into(),
        "correct-horse-battery-staple".into(),
        "S3cretPassw0rd".into(),
        ["ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat(),
        "abcdef0123456789abcdef".into(),
    ]
}

/// Everything the importer keeps about the jobs, as one text.
async fn stored_text(t: &T) -> anyhow::Result<String> {
    let mut all = String::new();
    for sql in [
        "SELECT coalesce(group_concat(draft, char(10)), '') FROM jenkins_jobs",
        "SELECT coalesce(group_concat(coalesce(preview, '') || ' ' || coalesce(detail, ''), char(10)), '') FROM jenkins_job_findings",
        "SELECT coalesce(group_concat(fact_value, char(10)), '') FROM jenkins_job_facts",
        "SELECT coalesce(group_concat(coalesce(actor_name, '') || action || coalesce(note, ''), char(10)), '') FROM audit_entries",
    ] {
        all.push_str(
            &sqlx::query_scalar::<_, String>(sql)
                .fetch_one(&t.app.db)
                .await?,
        );
        all.push('\n');
    }
    Ok(all)
}

#[tokio::test]
async fn a_secret_in_a_job_is_in_no_stored_row_no_answer_no_report_and_no_log() -> anyhow::Result<()>
{
    let logs = captured_logs();
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    t.scan(id, None).await?;
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    for name in ["freestyle_secrets_in_script", "declarative_secrets"] {
        let job = jobs_named(&all, name)["id"].as_i64().unwrap();
        let (code, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
        assert_eq!(code, StatusCode::OK);
        // The draft is there, with the placeholder where the secret was, and the findings say where.
        let draft = detail["draft"].as_str().unwrap();
        assert!(draft.contains("__REDACTED_SECRET__"), "{name}: {draft}");
        let secrets = detail["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["code"] == "possible_secret")
            .count();
        assert!(secrets >= 2, "{name}: {detail}");
    }
    for path in ["markdown", "csv"] {
        let (code, _) = t
            .text(&format!(
                "/api/v1/jenkins/connections/{id}/report?format={path}"
            ))
            .await?;
        assert_eq!(code, StatusCode::OK);
    }
    let kept = format!("{}{}", stored_text(&t).await?, t.seen.lock().unwrap());
    let logged = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
    for secret in sample_secrets() {
        assert!(!kept.contains(&secret), "{secret} is stored or was sent");
        assert!(!logged.contains(&secret), "{secret} is in a log line");
    }
    t.done();
    Ok(())
}

#[tokio::test]
async fn an_edited_draft_with_a_secret_in_it_is_refused_by_kind_and_line_and_never_stored()
-> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    t.scan(id, None).await?;
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let job = jobs_named(&all, "freestyle_basic")["id"].as_i64().unwrap();
    let path = format!("/api/v1/jenkins/jobs/{job}/draft");
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    let draft = detail["draft"]
        .as_str()
        .unwrap()
        .replace("replace-with-your-build-image", "alpine:3");
    let before = draft.clone();
    // Saved as it is: fine.
    let (code, saved) = t.post(&path, json!({"source": draft})).await?;
    assert_eq!(code, StatusCode::OK, "{saved}");
    // With a secret typed in: refused, and the answer names the kind and the line, not the text.
    let secret = "correct-horse-battery-staple";
    let bad = draft.replacen(
        "      make test\n",
        &format!("      make test\n      export DB_PASSWORD='{secret}'\n"),
        1,
    );
    let line = bad.lines().position(|l| l.contains(secret)).unwrap() + 1;
    let drafts_audited = "SELECT COUNT(*) FROM audit_entries WHERE action LIKE '%draft%'";
    let audited = t.count(drafts_audited).await?;
    assert!(audited >= 1);
    let (code, answer) = t.post(&path, json!({"source": bad})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["code"], "possible_secret");
    assert_eq!(
        t.count(drafts_audited).await?,
        audited,
        "a refusal is not a change"
    );
    let message = answer["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("line {line}")) && message.contains("hardcoded credential"),
        "{message}"
    );
    assert!(!answer.to_string().contains(secret));
    // Nothing of it was stored or audited, and what was stored before is still there.
    let (_, after) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    assert_eq!(after["draft"].as_str().unwrap(), before);
    assert!(!stored_text(&t).await?.contains(secret));
    // A secret of another kind, in a line of its own, is named by its kind too.
    let token = ["ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    let bad = draft.replacen(
        "      make test\n",
        &format!("      make test {token}\n"),
        1,
    );
    let (code, answer) = t.post(&path, json!({"source": bad})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("github token")
    );
    assert!(!answer.to_string().contains(&token));
    // Two at once are listed together.
    let both = draft.replacen(
        "      make test\n",
        &format!("      make test {token}\n      export DB_PASSWORD='{secret}'\n"),
        1,
    );
    let (_, answer) = t.post(&path, json!({"source": both})).await?;
    let message = answer["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("secrets") && message.contains("github token"),
        "{message}"
    );
    assert!(!message.contains(secret) && !message.contains(&token));
    // The placeholder is not a secret: a draft the importer made from a job that had them
    // can be edited and saved.
    let other = jobs_named(&all, "freestyle_secrets_in_script")["id"]
        .as_i64()
        .unwrap();
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{other}")).await?;
    let edited = detail["draft"]
        .as_str()
        .unwrap()
        .replace("replace-with-your-build-image", "alpine:3");
    let (code, saved) = t
        .post(
            &format!("/api/v1/jenkins/jobs/{other}/draft"),
            json!({"source": edited}),
        )
        .await?;
    assert_eq!(code, StatusCode::OK, "{saved}");
    t.done();
    Ok(())
}

#[tokio::test]
async fn a_draft_stored_by_an_earlier_version_is_shown_and_imported_without_its_secret()
-> anyhow::Result<()> {
    let (t, fake) = seeded().await?;
    let id = t.connect(&fake, true).await?;
    t.scan(id, None).await?;
    let (_, all) = t
        .get(&format!("/api/v1/jenkins/connections/{id}/jobs"))
        .await?;
    let job = jobs_named(&all, "freestyle_basic")["id"].as_i64().unwrap();
    // A row as it was before drafts were made without secrets: the text typed in, no finding.
    let secret = "correct-horse-battery-staple";
    let (_, detail) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    let old = detail["draft"].as_str().unwrap().replace(
        "      make test\n",
        &format!("      make test\n      export DB_PASSWORD='{secret}'\n"),
    );
    sqlx::query("UPDATE jenkins_jobs SET draft = ? WHERE id = ?")
        .bind(&old)
        .bind(job)
        .execute(&t.app.db)
        .await?;
    let (_, shown) = t.get(&format!("/api/v1/jenkins/jobs/{job}")).await?;
    assert!(!shown.to_string().contains(secret), "{shown}");
    assert!(
        shown["draft"]
            .as_str()
            .unwrap()
            .contains("__REDACTED_SECRET__")
    );
    // Importing it is not a way round: it waits for the agreement, as a job with a finding does.
    let import = format!("/api/v1/jenkins/connections/{id}/import");
    let (_, preview) = t
        .post(&import, json!({"jobs": [job], "dry_run": true}))
        .await?;
    assert_eq!(preview["items"][0]["action"], "needs_acknowledgement");
    t.done();
    Ok(())
}
