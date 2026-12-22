//! Creating and editing projects: who may, what is refused, and what a run is made from.

use super::tests::{form, page, test_app};
use super::*;
use crate::pipeline::{self, Pipeline};
use anyhow::Context;
use serde_json::{Value, json};
use tower::ServiceExt;

const OLD: &str = "steps:\n  - name: old-step\n    image: alpine\n    run: echo SECRET-MARKER\n";
const NEW: &str = "steps:\n  - name: one\n    image: alpine\n    run: echo SECRET-MARKER-2\n  - name: two\n    image: busybox\n    run: 'true'\n";

async fn call(app: &App, request: Request) -> anyhow::Result<(StatusCode, Value)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok((code, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

async fn post(
    app: &App,
    cookie: &str,
    path: &str,
    body: Value,
) -> anyhow::Result<(StatusCode, Value)> {
    call(app, form(path, cookie, body.to_string())?).await
}

async fn user(app: &App, name: &str, admin: bool, role: &str) -> anyhow::Result<String> {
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
    if !role.is_empty() {
        sqlx::query("INSERT INTO members (user_id, project_id, role) VALUES (?, 1, ?)")
            .bind(id)
            .bind(role)
            .execute(&app.db)
            .await?;
    }
    Ok(format!("millgate_session={token}"))
}

async fn text(app: &App, sql: &'static str) -> anyhow::Result<String> {
    Ok(sqlx::query_scalar(sql).fetch_one(&app.db).await?)
}

/// An admin, and project 1 made through the API.
async fn project() -> anyhow::Result<(App, PathBuf, String)> {
    let (app, dir) = test_app().await?;
    let admin = user(&app, "boss", true, "").await?;
    let new =
        json!({"name": "p", "repo_url": "https://example.com/r", "labels": "a", "pipeline": OLD});
    let (code, answer) = post(&app, &admin, "/api/v1/projects", new).await?;
    anyhow::ensure!(
        code == StatusCode::OK && answer["id"] == 1,
        "{code} {answer}"
    );
    Ok((app, dir, admin))
}

#[tokio::test]
async fn a_maintainer_changes_what_runs_and_nothing_else() -> anyhow::Result<()> {
    let (app, dir, _) = project().await?;
    let maintainer = user(&app, "m", false, "maintainer").await?;
    let operator = user(&app, "o", false, "operator").await?;
    let save = "/api/v1/projects/1/pipeline";
    let base = auth::hash_token(OLD);
    let body = json!({"source": NEW, "base": base});

    let (code, _) = post(&app, &operator, save, body.clone()).await?;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let smuggled = json!({"source": NEW, "base": base, "labels": "other"});
    let (code, _) = post(&app, &maintainer, save, smuggled).await?;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    let settings = json!({"labels": "other"});
    let (code, _) = post(&app, &maintainer, "/api/v1/projects/1/settings", settings).await?;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert_eq!(
        text(&app, "SELECT labels || pipeline FROM projects").await?,
        format!("a{OLD}")
    );

    let (code, answer) = post(&app, &maintainer, save, body.clone()).await?;
    assert_eq!(code, StatusCode::OK, "{answer}");
    assert_eq!(answer["sha256"], auth::hash_token(NEW));
    // The same edit again started from a text that is gone.
    let (code, _) = post(&app, &maintainer, save, body).await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let (_, shown) = call(&app, page("/api/v1/projects/1", &maintainer)?).await?;
    assert_eq!(shown["pipeline"], NEW);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_bad_pipeline_is_neither_stored_nor_recorded() -> anyhow::Result<()> {
    let (app, dir, admin) = project().await?;
    let save = "/api/v1/projects/1/pipeline";
    let bad = "steps:\n  - name: a\n    image: alpine\n    run: x\nwhen: always\n";
    let (code, answer) = post(
        &app,
        &admin,
        save,
        json!({"source": bad, "base": auth::hash_token(OLD)}),
    )
    .await?;
    assert_eq!(
        (code, &answer["line"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!(5)),
        "{answer}"
    );
    let new = json!({"name": "q", "repo_url": "https://example.com/r", "pipeline": bad});
    let (code, _) = post(&app, &admin, "/api/v1/projects", new).await?;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    let huge = "#".repeat(70 * 1024);
    let (code, _) = post(&app, &admin, save, json!({"source": huge, "base": ""})).await?;
    assert_eq!(code, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        text(&app, "SELECT group_concat(pipeline) FROM projects").await?,
        OLD
    );
    assert_eq!(
        text(&app, "SELECT group_concat(action) FROM audit").await?,
        "project_added"
    );

    // Validate is the parser and nothing else.
    for source in [OLD, NEW, bad] {
        for uri in [
            "/api/v1/pipeline/validate",
            "/api/v1/projects/1/pipeline/validate",
        ] {
            let (code, answer) = post(&app, &admin, uri, json!({"source": source})).await?;
            assert_eq!(code, StatusCode::OK);
            match pipeline::parse(source.as_bytes(), app.max_step_timeout) {
                Ok(p) => assert_eq!(
                    answer["steps"].as_array().context("steps")?.len(),
                    p.steps.len()
                ),
                Err(e) => assert_eq!(
                    answer["problem"],
                    json!({"line": e.line, "message": e.message})
                ),
            }
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_run_keeps_the_pipeline_it_was_started_with() -> anyhow::Result<()> {
    let (app, dir, admin) = project().await?;
    let run = "/api/v1/projects/1/runs";
    post(&app, &admin, run, json!({})).await?;
    let body = json!({"source": NEW, "base": auth::hash_token(OLD)});
    post(&app, &admin, "/api/v1/projects/1/pipeline", body).await?;
    post(&app, &admin, run, json!({})).await?;
    let jobs: Vec<String> = sqlx::query_scalar("SELECT job FROM runs ORDER BY id")
        .fetch_all(&app.db)
        .await?;
    let steps = |job: &String| -> anyhow::Result<Vec<String>> {
        Ok(serde_json::from_str::<Pipeline>(job)?
            .steps
            .into_iter()
            .map(|s| s.name)
            .collect())
    };
    assert_eq!(steps(&jobs[0])?, ["old-step"]);
    assert_eq!(steps(&jobs[1])?, ["one", "two"]);

    // Text that no longer passes makes a failed run, which says why, not an error page.
    sqlx::query("UPDATE projects SET pipeline = 'steps: []'")
        .execute(&app.db)
        .await?;
    let (code, _) = post(&app, &admin, run, json!({})).await?;
    assert_eq!(code, StatusCode::OK);
    let last = text(
        &app,
        "SELECT state || ' ' || error FROM runs ORDER BY id DESC LIMIT 1",
    )
    .await?;
    assert!(
        last.starts_with("failure pipeline line 1: steps:"),
        "{last}"
    );

    // The audit log names versions, never scripts.
    let log = text(
        &app,
        "SELECT group_concat(action || ' ' || detail, '; ') FROM audit",
    )
    .await?;
    assert!(
        log.contains(&auth::hash_token(OLD)) && log.contains(&auth::hash_token(NEW)),
        "{log}"
    );
    assert!(!log.contains("SECRET-MARKER"), "{log}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn settings_are_recorded_and_github_keeps_its_own() -> anyhow::Result<()> {
    let (app, dir, admin) = project().await?;
    let settings = "/api/v1/projects/1/settings";
    let (code, _) = post(&app, &admin, settings, json!({"name": "q", "labels": "a"})).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let log = text(
        &app,
        "SELECT group_concat(detail, '; ') FROM audit WHERE action = 'project_changed'",
    )
    .await?;
    assert_eq!(log, "name: p -> q");
    let (code, _) = post(&app, &admin, settings, json!({"repo_url": "file:///etc"})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    sqlx::query("UPDATE projects SET github_repo_id = 7, pipeline = ''")
        .execute(&app.db)
        .await?;
    let (code, _) = post(&app, &admin, settings, json!({"name": "r"})).await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let body = json!({"source": NEW, "base": auth::hash_token("")});
    let (code, _) = post(&app, &admin, "/api/v1/projects/1/pipeline", body).await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let (code, _) = post(&app, &admin, settings, json!({"labels": "gpu"})).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        text(&app, "SELECT name || labels || pipeline FROM projects").await?,
        "qgpu"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The migration that turns two script columns into one text may refuse a script, never change it.
#[tokio::test]
async fn old_steps_survive_the_migration_unchanged() -> anyhow::Result<()> {
    let scripts = [
        "echo \"quoted\" 'single' \\ back\\nslash".to_owned(),
        "a\n\tb\n  c\n".to_owned(),
        "  leading and trailing  ".to_owned(),
        "bell \u{7} escape \u{1b} unit \u{1f}".to_owned(),
        "delete \u{7f} next \u{85} separator \u{2028} nbsp \u{a0} bom \u{feff}".to_owned(),
        "uni € 😀 # not a comment: {x} [y] &a *b !t".to_owned(),
        "x".repeat(16 * 1024),
    ];
    let db = SqlitePool::connect("sqlite::memory:").await?;
    for sql in [
        include_str!("../../migrations/0001_init.sql"),
        include_str!("../../migrations/0002_github.sql"),
        include_str!("../../migrations/0003_access.sql"),
        include_str!("../../migrations/0004_runner_projects.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&db).await?;
    }
    for script in &scripts {
        sqlx::query("INSERT INTO projects (name, repo_url, image, step1, step2, labels) VALUES ('p', 'u', 'alpine', ?, 'true', '')")
            .bind(script)
            .execute(&db)
            .await?;
    }
    sqlx::raw_sql(include_str!("../../migrations/0005_pipeline.sql"))
        .execute(&db)
        .await?;
    let made: Vec<(String, String)> = sqlx::query_as(
        "SELECT p.pipeline, l.step1 FROM projects p JOIN projects_legacy_steps l USING (id) ORDER BY p.id",
    )
    .fetch_all(&db)
    .await?;
    assert_eq!(made.len(), scripts.len());
    let mut refused = 0;
    for ((source, kept), script) in made.iter().zip(&scripts) {
        assert_eq!(kept, script);
        match pipeline::parse(source.as_bytes(), 3600) {
            Ok(p) => assert_eq!((&p.steps[0].run, p.steps[1].run.as_str()), (script, "true")),
            Err(error) => {
                eprintln!("refused {script:?}: {error}");
                refused += 1;
            }
        }
    }
    // Only the control characters a YAML file cannot hold raw.
    assert!(refused <= 1, "{refused}");
    Ok(())
}

#[test]
fn the_starter_and_crlf_files_parse() {
    let starter = include_str!("../../web/src/starter.yml");
    let crlf = starter.replace('\n', "\r\n");
    let parsed = |s: &str| pipeline::parse(s.as_bytes(), 3600).unwrap();
    assert_eq!(parsed(starter), parsed(&crlf));
    assert!(!parsed(&crlf).steps[0].run.contains('\r'));
    // What "Add step" appends.
    let more = starter.to_owned() + &starter[starter.find("  - ").unwrap()..];
    assert_eq!(parsed(&more).steps.len(), 2);
}
