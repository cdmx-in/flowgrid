//! Creating and editing projects: who may, what is refused, and what a run is made from.

use super::fixtures;
use super::tests::{form, page, test_app};
use super::*;
use crate::pipeline::{self, Pipeline};
use anyhow::Context;
use axum::response::IntoResponse;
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
        "INSERT INTO users (email, password_hash, is_admin) VALUES (?, '', ?) RETURNING id",
    )
    .bind(name)
    .bind(admin)
    .fetch_one(&app.db)
    .await?;
    let token = auth::random_token("fgs")?;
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
    Ok(format!("flowgrid_session={token}"))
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
        text(
            &app,
            "SELECT (SELECT group_concat(label) FROM project_labels)
                    || (SELECT pipeline FROM project_url_sources)",
        )
        .await?,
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
        text(
            &app,
            "SELECT group_concat(pipeline) FROM project_url_sources"
        )
        .await?,
        OLD
    );
    assert_eq!(
        text(&app, "SELECT group_concat(action) FROM audit_entries").await?,
        "project.created"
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
                Err(e) => {
                    assert_eq!(answer["problem"]["line"], e.line);
                    assert_eq!(answer["problem"]["message"], e.message);
                }
            }
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// What is said about `when` is about how the project's runs start: by hand for one added by
/// URL, by pushes and pull requests for one on a forge.
#[tokio::test]
async fn validating_for_a_forge_project_warns_as_for_a_forge() -> anyhow::Result<()> {
    let (app, dir, admin) = project().await?;
    let forge = fixtures::github_project(&app.db, "o/r", 1, 9).await?;
    let source = "steps:\n  - {name: a, image: alpine, run: a, when: {trigger: push}}\n";
    for (uri, warned) in [
        ("/api/v1/pipeline/validate".to_owned(), true),
        ("/api/v1/projects/1/pipeline/validate".to_owned(), true),
        (format!("/api/v1/projects/{forge}/pipeline/validate"), false),
    ] {
        let (code, answer) = post(&app, &admin, &uri, json!({"source": source})).await?;
        assert_eq!(code, StatusCode::OK, "{uri}");
        let warnings = answer["warnings"].to_string();
        assert_eq!(
            warnings.contains("when_never_by_hand"),
            warned,
            "{uri}: {warnings}"
        );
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
    sqlx::query("UPDATE project_url_sources SET pipeline = 'steps: []'")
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

    // A run says which version it ran, by hash. The pipeline change keeps the hash of each side
    // and what changed, line by line, with what looks like a secret hidden: never the text.
    let log = text(
        &app,
        "SELECT group_concat(action || ' ' || note, '; ') FROM audit_entries",
    )
    .await?;
    assert!(
        log.contains(&auth::hash_token(OLD)) && log.contains(&auth::hash_token(NEW)),
        "{log}"
    );
    let sides = text(
        &app,
        "SELECT before_value || '|' || after_value FROM audit_changes c
           JOIN audit_entries e ON e.id = c.audit_entry_id
         WHERE e.action = 'project.pipeline_changed' AND c.field = 'pipeline_sha256'",
    )
    .await?;
    assert_eq!(
        sides,
        format!("{}|{}", auth::hash_token(OLD), auth::hash_token(NEW))
    );
    let diff = text(
        &app,
        "SELECT after_value FROM audit_changes c
           JOIN audit_entries e ON e.id = c.audit_entry_id
         WHERE e.action = 'project.pipeline_changed' AND c.field = 'pipeline'",
    )
    .await?;
    assert!(
        diff.contains("-  - name: old-step") && diff.contains("+  - name: one"),
        "{diff}"
    );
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
        "SELECT group_concat(c.field || ': ' || c.before_value || ' -> ' || c.after_value, '; ')
         FROM audit_changes c JOIN audit_entries e ON e.id = c.audit_entry_id
         WHERE e.action = 'project.updated'",
    )
    .await?;
    assert_eq!(log, "name: p -> q");
    let (code, _) = post(&app, &admin, settings, json!({"repo_url": "file:///etc"})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // A project that follows GitHub: its name, address and steps come from the forge. Its
    // labels are the admin's.
    let github = fixtures::github_project(&app.db, "o/r", 7, 1).await?;
    let settings = format!("/api/v1/projects/{github}/settings");
    let (code, _) = post(&app, &admin, &settings, json!({"name": "r"})).await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let (code, _) = post(
        &app,
        &admin,
        &settings,
        json!({"repo_url": "https://example.com/x"}),
    )
    .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let body = json!({"source": NEW, "base": auth::hash_token("")});
    let save = format!("/api/v1/projects/{github}/pipeline");
    let (code, _) = post(&app, &admin, &save, body).await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let (code, _) = post(&app, &admin, &settings, json!({"labels": "gpu"})).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        text(
            &app,
            "SELECT group_concat(name || ':' || (SELECT group_concat(label) FROM project_labels
                                               WHERE project_id = p.id), ' ') FROM projects p",
        )
        .await?,
        "q:a o/r:gpu"
    );
    // Bitbucket is the same, and the API still says which forge a project is on.
    let bitbucket = fixtures::bitbucket_project(&app.db, "acme/r", "{u}").await?;
    let (code, _) = post(
        &app,
        &admin,
        &format!("/api/v1/projects/{bitbucket}/settings"),
        json!({"name": "x"}),
    )
    .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let (_, shown) = call(
        &app,
        page(&format!("/api/v1/projects/{bitbucket}"), &admin)?,
    )
    .await?;
    assert_eq!(
        (shown["forge"].as_str(), shown["repo_url"].as_str()),
        (Some("bitbucket"), Some("https://bitbucket.org/acme/r"))
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The labels of the API are one sorted text, and the database holds one row for each.
#[tokio::test]
async fn labels_round_trip_sorted_and_without_repeats() -> anyhow::Result<()> {
    let (app, dir, admin) = project().await?;
    let settings = "/api/v1/projects/1/settings";
    let (code, _) = post(
        &app,
        &admin,
        settings,
        json!({"labels": "linux, gpu,linux,arm64"}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, shown) = call(&app, page("/api/v1/projects/1", &admin)?).await?;
    assert_eq!(shown["labels"], "arm64,gpu,linux");
    assert_eq!(
        text(
            &app,
            "SELECT count(*) || '' FROM project_labels WHERE project_id = 1"
        )
        .await?,
        "3"
    );
    // The audit log shows the change of the text, not of the rows.
    let log = text(
        &app,
        "SELECT group_concat(c.before_value || ' -> ' || c.after_value, '; ')
         FROM audit_changes c JOIN audit_entries e ON e.id = c.audit_entry_id
         WHERE e.action = 'project.updated' AND c.field = 'labels'",
    )
    .await?;
    // The log keeps a list one item to a line.
    assert_eq!(log, "a -> arm64\ngpu\nlinux");
    // Every refused text leaves the labels alone.
    for bad in ["UPPER", "semi;colon", &"x".repeat(33)] {
        let (code, _) = post(&app, &admin, settings, json!({"labels": bad})).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{bad}");
    }
    let too_many = (0..17)
        .map(|n| format!("l{n}"))
        .collect::<Vec<_>>()
        .join(",");
    let (code, _) = post(&app, &admin, settings, json!({"labels": too_many})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (_, shown) = call(&app, page("/api/v1/projects/1", &admin)?).await?;
    assert_eq!(shown["labels"], "arm64,gpu,linux");
    // An empty text clears them: any runner will do.
    let (code, _) = post(&app, &admin, settings, json!({"labels": ""})).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, shown) = call(&app, page("/api/v1/projects/1", &admin)?).await?;
    assert_eq!(shown["labels"], "");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The database, not the code, says that a project is made as a forge project.
#[tokio::test]
async fn a_url_project_cannot_become_a_forge_project() -> anyhow::Result<()> {
    let (app, dir, _) = project().await?;
    for kind in ["github", "bitbucket"] {
        let refused = sqlx::query("UPDATE projects SET source_kind = ? WHERE id = 1")
            .bind(kind)
            .execute(&app.db)
            .await;
        assert!(refused.is_err(), "{kind}");
    }
    // A source row of the other kind does not fit either.
    let wrong = sqlx::query(
        "INSERT INTO project_github_sources (project_id, github_repo_id, github_installation_id, full_name)
         VALUES (1, 7, 1, 'o/r')",
    )
    .execute(&app.db)
    .await;
    assert!(wrong.is_err());
    assert_eq!(text(&app, "SELECT source_kind FROM projects").await?, "url");
    std::fs::remove_dir_all(dir)?;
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

/// The request that was let in by the gate, and whose right is gone when the handler's
/// transaction runs. The repository refuses the change; the audit log must not say it happened.
async fn caller_of(app: &App, cookie: &str) -> anyhow::Result<auth::Caller> {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("cookie", cookie.parse()?);
    auth::caller(app, &headers)
        .await?
        .context("the session is not live")
}

async fn entries(app: &App) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar("SELECT COUNT(*) FROM audit_entries")
        .fetch_one(&app.db)
        .await?)
}

#[tokio::test]
async fn a_pipeline_save_refused_by_the_repository_leaves_no_entry() -> anyhow::Result<()> {
    use axum::extract::{Json, State};
    let (app, dir, _) = project().await?;
    let cookie = user(&app, "m", false, "maintainer").await?;
    let who = caller_of(&app, &cookie).await?;
    // Past the gate as a maintainer; demoted before the transaction.
    sqlx::query("UPDATE members SET role = 'viewer' WHERE user_id = ?")
        .bind(who.id)
        .execute(&app.db)
        .await?;
    let before = entries(&app).await?;
    let answered = projects::save(
        State(app.clone()),
        axum::Extension(who),
        axum::Extension(auth::ProjectAccess {
            project_id: 1,
            role: Role::Maintainer,
        }),
        Json(serde_json::from_value(
            json!({"source": NEW, "base": auth::hash_token(OLD)}),
        )?),
    )
    .await;
    let code = match answered {
        Ok(response) => response.status(),
        Err(fail) => fail.into_response().status(),
    };
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert_eq!(
        entries(&app).await?,
        before,
        "an entry for a change that was refused"
    );
    assert_eq!(
        text(&app, "SELECT pipeline FROM project_url_sources").await?,
        OLD
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn an_admin_change_by_someone_who_is_no_longer_admin_leaves_no_entry() -> anyhow::Result<()> {
    use axum::extract::{Json, Path, State};
    let (app, dir, _) = project().await?;
    let cookie = user(&app, "ex-admin", true, "").await?;
    let who = caller_of(&app, &cookie).await?;
    assert!(who.admin);
    sqlx::query("UPDATE users SET is_admin = 0 WHERE id = ?")
        .bind(who.id)
        .execute(&app.db)
        .await?;
    let runner = fixtures::runner(&app.db, "r", "", 1, "h").await?;
    let before = entries(&app).await?;
    let code = |answered: Result<StatusCode, Fail>| match answered {
        Ok(code) => code,
        Err(fail) => fail.into_response().status(),
    };
    let settings = projects::settings(
        State(app.clone()),
        axum::Extension(who.clone()),
        Path(1),
        Json(serde_json::from_value(json!({"name": "renamed"}))?),
    )
    .await;
    let pause = api::pause(
        State(app.clone()),
        axum::Extension(who.clone()),
        Path(runner),
    )
    .await;
    let revoke = api::revoke(State(app.clone()), axum::Extension(who), Path(runner)).await;
    for answered in [settings, pause, revoke] {
        assert_eq!(code(answered), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(entries(&app).await?, before);
    assert_eq!(text(&app, "SELECT name FROM projects").await?, "p");
    assert_eq!(
        text(&app, "SELECT paused || revoked FROM runners").await?,
        "00"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
