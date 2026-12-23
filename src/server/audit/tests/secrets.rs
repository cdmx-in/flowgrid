//! A secret is recorded as having changed, and nowhere as what it was.

use super::*;
use crate::server::tests::log_in;

/// Everything the tests of this binary log, once and for all: the one subscriber that every test of the
/// binary shares (a second would lose the first's lines).
fn log() -> crate::server::tests::Logs {
    crate::server::tests::captured_logs()
}

#[tokio::test]
async fn no_secret_is_in_the_file_the_answers_the_exports_the_search_or_the_log()
-> anyhow::Result<()> {
    let sink = log();
    let (app, dir) = test_app().await?;
    let admin = log_in(&app, "").await?;
    let session_token = admin.split('=').nth(1).unwrap_or_default().to_owned();
    let secrets = [
        "SENTINEL-new-user-password-0001",
        "SENTINEL-reset-password-0002",
        "SENTINEL-own-new-password-0003",
        "SENTINEL-wrong-current-0004",
        "SENTINEL-typed-at-login-0005",
        "SENTINEL-typed-by-a-stranger-0006",
    ];
    let (code, ..) = call(
        &app,
        post(
            "/api/v1/users",
            &admin,
            &json!({"email": "raj@example.com", "password": secrets[0]}),
        ),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);
    let (code, ..) = call(
        &app,
        post("/api/v1/users/2", &admin, &json!({"password": secrets[1]})),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (code, ..) = call(
        &app,
        post(
            "/api/v1/password",
            &admin,
            &json!({"current": secrets[3], "new": secrets[2]}),
        ),
    )
    .await?;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let (code, ..) = call(
        &app,
        post(
            "/api/v1/password",
            &admin,
            &json!({"current": "correct horse battery", "new": secrets[2]}),
        ),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    for (name, password) in [
        ("raj@example.com", secrets[4]),
        ("sentinel-name-of-a-stranger-0007", secrets[5]),
    ] {
        let (code, ..) = call(
            &app,
            from(
                "203.0.113.9",
                post(
                    "/api/v1/login",
                    "",
                    &json!({"email": name, "password": password}),
                ),
            ),
        )
        .await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
    }
    let again = post(
        "/api/v1/login",
        "",
        &json!({"email": "admin@example.com", "password": secrets[2]}),
    );
    let cookie = {
        let response = router(app.clone()).oneshot(again).await?;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        response.headers()["set-cookie"]
            .to_str()?
            .split(';')
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let (_, made, _) = call(&app, post("/api/v1/runners/token", &cookie, &json!({}))).await?;
    let token = made["token"].as_str().unwrap_or_default().to_owned();
    assert!(token.starts_with("fgreg_"));
    // Credentials pasted into a pipeline, in the forms people paste them. The log keeps the hash
    // of each version and a diff with these hidden, and nothing else of the text.
    let pasted = [
        "SENTINEL-pipeline-token-0008",
        "SENTINEL-bearer-0009",
        "ghp_SENTINELpastedintoapipeline0010",
        "SENTINELbase64LIKErunOfCharacters0123456789ABCDEF",
    ];
    let pipeline = |step: &str| {
        format!(
            "steps:\n  - name: build\n    image: alpine\n    run: |\n      {step}\n      export API_TOKEN={}\n      curl -H \"Authorization: Bearer {}\" https://h\n      echo {}\n      echo {}\n",
            pasted[0], pasted[1], pasted[2], pasted[3]
        )
    };
    let (code, made_project, _) = call(&app, post("/api/v1/projects", &cookie, &json!({"name": "api", "repo_url": "https://example.com/r", "pipeline": pipeline("make")}))).await?;
    assert_eq!(code, StatusCode::OK);
    let at = format!("/api/v1/projects/{}/pipeline", made_project["id"]);
    let body =
        json!({"source": pipeline("make test"), "base": auth::hash_token(&pipeline("make"))});
    assert_eq!(
        call(&app, post(&at, &cookie, &body)).await?.0,
        StatusCode::OK
    );
    let diff = text(&app, "SELECT after_value FROM audit_changes c JOIN audit_entries e ON e.id = c.audit_entry_id WHERE e.action = 'project.pipeline_changed' AND c.field = 'pipeline'").await?;
    assert!(
        diff.contains("-      make\n+      make test\n"),
        "what changed is there: {diff}"
    );
    assert!(diff.contains("[redacted]"), "{diff}");
    let hashes = text(&app, "SELECT before_value || '|' || after_value FROM audit_changes c JOIN audit_entries e ON e.id = c.audit_entry_id WHERE e.action = 'project.pipeline_changed' AND c.field = 'pipeline_sha256'").await?;
    assert_eq!(
        hashes,
        format!(
            "{}|{}",
            auth::hash_token(&pipeline("make")),
            auth::hash_token(&pipeline("make test"))
        )
    );
    // No change of any kind holds a text of more than the log's own words: a long text is never a value.
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_changes WHERE value_type = 'long_text'"
        )
        .await?,
        0
    );
    let mut hidden: Vec<String> = secrets.iter().map(|s| (*s).to_owned()).collect();
    hidden.extend(pasted.iter().map(|s| (*s).to_owned()));
    hidden.extend([
        "sentinel-name-of-a-stranger-0007".to_owned(),
        token,
        session_token,
        cookie.split('=').nth(1).unwrap_or_default().to_owned(),
    ]);

    // What the log holds for a secret: that it changed.
    assert!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_changes WHERE is_secret = 1"
        )
        .await?
            >= 3
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM audit_changes WHERE is_secret = 1 AND (before_value IS NOT NULL OR after_value IS NOT NULL)").await?, 0);
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_changes WHERE field = 'password' AND is_secret = 0"
        )
        .await?,
        0
    );
    assert!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'auth.password_change_failed'"
        )
        .await?
            == 1
    );
    // The refusal of the database itself: a secret with a value cannot be stored.
    let put = sqlx::query("INSERT INTO audit_changes (audit_entry_id, position, field, value_type, after_value, is_secret) VALUES (1, 99, 'password', 'secret', 'x', 1)").execute(&app.db).await;
    assert!(put.is_err());

    // Everything a reader can get.
    let mut seen = String::new();
    let mut cursor = String::new();
    loop {
        let (_, page, body) = call(
            &app,
            get(&format!("/api/v1/audit?limit=5&cursor={cursor}"), &cookie),
        )
        .await?;
        seen.push_str(&body);
        for e in page["entries"].as_array().expect("entries") {
            let (_, _, detail) =
                call(&app, get(&format!("/api/v1/audit/{}", e["id"]), &cookie)).await?;
            seen.push_str(&detail);
        }
        match page["next"].as_str() {
            Some(next) => cursor = next.to_owned(),
            None => break,
        }
    }
    for uri in [
        "/api/v1/events?limit=100",
        "/api/v1/audit/integrity",
        "/api/v1/settings/logs",
        "/api/v1/users",
        "/api/v1/runners",
    ] {
        seen.push_str(&call(&app, get(uri, &cookie)).await?.2);
    }
    for format in ["csv", "json"] {
        seen.push_str(
            &call(
                &app,
                post("/api/v1/audit/export", &cookie, &json!({"format": format})),
            )
            .await?
            .2,
        );
    }
    for s in &hidden {
        assert!(!seen.contains(s.as_str()), "{s} in an answer");
        let (_, found, _) = call(&app, get(&format!("/api/v1/audit?q={s}"), &cookie)).await?;
        assert_eq!(
            found["entries"].as_array().map(Vec::len),
            Some(0),
            "{s} is found by search"
        );
        let (_, found, _) = call(&app, get(&format!("/api/v1/events?q={s}"), &cookie)).await?;
        assert_eq!(
            found["entries"].as_array().map(Vec::len),
            Some(0),
            "{s} is found by search"
        );
    }
    assert!(seen.contains("\"is_secret\":true"));

    // The project itself holds its pipeline, as it must: take that away and make the file anew,
    // and what is left of the sentinels would be what the logs kept.
    sqlx::raw_sql("UPDATE project_url_sources SET pipeline = ''; DELETE FROM runs;")
        .execute(&app.db)
        .await?;
    sqlx::raw_sql("VACUUM").execute(&app.db).await?;
    // The file, as it lies on the disk, with its journal.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&app.db)
        .await?;
    let mut bytes = std::fs::read(dir.join("flowgrid.db"))?;
    if let Ok(wal) = std::fs::read(dir.join("flowgrid.db-wal")) {
        bytes.extend(wal);
    }
    for s in &hidden {
        assert!(
            !bytes.windows(s.len()).any(|w| w == s.as_bytes()),
            "{s} in the database file"
        );
    }
    // The log of the server.
    let log =
        String::from_utf8_lossy(&sink.0.lock().map(|l| l.clone()).unwrap_or_default()).into_owned();
    assert!(
        log.contains("\"audit\":\"user.created\""),
        "the audit lines are there: {log}"
    );
    for s in &hidden {
        assert!(!log.contains(s.as_str()), "{s} in the log");
    }
    done(dir)
}
