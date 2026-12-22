//! Who may see and do what.

use super::tests::{form, page, test_app};
use super::*;
use anyhow::Context;
use auth::{Need, Role};
use axum::body::Body;
use tower::ServiceExt;

async fn call(app: &App, request: Request) -> anyhow::Result<(StatusCode, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    // A stream that was let through does not end by itself.
    let kind = response.headers().get("content-type");
    if kind.is_some_and(|k| k == "text/event-stream") {
        return Ok((code, String::new()));
    }
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok((code, String::from_utf8_lossy(&body).into_owned()))
}

/// A user with a session, made directly: no password is hashed.
async fn user(app: &App, name: &str, admin: bool) -> anyhow::Result<(i64, String)> {
    sqlx::query(
        "INSERT OR IGNORE INTO users (username, password_hash, is_admin) VALUES (?, '', ?)",
    )
    .bind(name)
    .bind(admin)
    .execute(&app.db)
    .await?;
    let id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE username = ?")
        .bind(name)
        .fetch_one(&app.db)
        .await?;
    Ok((id, session(app, id).await?))
}

async fn session(app: &App, user: i64) -> anyhow::Result<String> {
    let token = auth::random_token("mgs")?;
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(auth::hash_token(&token))
        .bind(user)
        .bind(now() + 3600)
        .execute(&app.db)
        .await?;
    Ok(format!("millgate_session={token}"))
}

async fn member(app: &App, user: i64, project: i64, role: &str) -> anyhow::Result<()> {
    sqlx::query("INSERT INTO members (user_id, project_id, role) VALUES (?, ?, ?)")
        .bind(user)
        .bind(project)
        .bind(role)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// Two projects, and a queued run of the first.
async fn two_projects() -> anyhow::Result<(App, PathBuf)> {
    let (app, dir) = test_app().await?;
    for name in ["mine", "secret"] {
        sqlx::query(
            "INSERT INTO projects (name, repo_url, labels, pipeline)
             VALUES (?, 'https://example.com/r', '', 'steps: [{name: a, image: alpine, run: a}, {name: b, image: alpine, run: b}]')",
        )
        .bind(name)
        .execute(&app.db)
        .await?;
    }
    queue::create(&app, 1).await?.context("no run")?;
    Ok((app, dir))
}

async fn count(app: &App, sql: &'static str) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(&app.db).await?)
}

#[tokio::test]
async fn the_role_matrix_holds_for_every_route() -> anyhow::Result<()> {
    use Need::{Admin, Public, Runner, User};
    use Role::{Maintainer, Operator, Viewer};
    // Written out again on purpose: a new or changed route fails here until someone decides.
    let expected: &[(&str, &str, Need)] = &[
        ("GET", "/", Public),
        ("GET", "/login", Public),
        ("GET", "/setup", Public),
        ("GET", "/projects/new", Public),
        ("GET", "/projects/{id}", Public),
        ("GET", "/projects/{id}/edit", Public),
        ("GET", "/runs/{id}", Public),
        ("GET", "/runners", Public),
        ("GET", "/settings", Public),
        ("GET", "/settings/users", Public),
        ("GET", "/settings/audit", Public),
        ("GET", "/github", Public),
        ("GET", "/assets/{file}", Public),
        ("GET", "/github/created", Admin),
        ("GET", "/api/v1/session", Public),
        ("POST", "/api/v1/login", Public),
        ("POST", "/api/v1/logout", User),
        ("POST", "/api/v1/setup", Public),
        ("POST", "/api/v1/password", User),
        ("GET", "/api/v1/users", Admin),
        ("POST", "/api/v1/users", Admin),
        ("POST", "/api/v1/users/{id}", Admin),
        ("POST", "/api/v1/users/{id}/access", Admin),
        ("GET", "/api/v1/audit", Admin),
        ("GET", "/api/v1/projects", User),
        ("POST", "/api/v1/projects", Admin),
        ("POST", "/api/v1/projects/{id}/settings", Admin),
        ("POST", "/api/v1/pipeline/validate", Admin),
        (
            "POST",
            "/api/v1/projects/{id}/pipeline",
            Need::Project(Maintainer),
        ),
        (
            "POST",
            "/api/v1/projects/{id}/pipeline/validate",
            Need::Project(Maintainer),
        ),
        ("GET", "/api/v1/projects/{id}", Need::Project(Viewer)),
        (
            "POST",
            "/api/v1/projects/{id}/runs",
            Need::Project(Operator),
        ),
        ("GET", "/api/v1/runs/{id}", Need::Run(Viewer)),
        ("GET", "/api/v1/runs/{id}/events", Need::Run(Viewer)),
        ("POST", "/api/v1/runs/{id}/cancel", Need::Run(Operator)),
        ("GET", "/api/v1/runners", Admin),
        ("POST", "/api/v1/runners/token", Admin),
        ("POST", "/api/v1/runners/{id}/pause", Admin),
        ("POST", "/api/v1/runners/{id}/resume", Admin),
        ("POST", "/api/v1/runners/{id}/revoke", Admin),
        ("POST", "/api/v1/runners/{id}/projects", Admin),
        ("GET", "/api/v1/github", Admin),
        ("POST", "/api/v1/github/connect", Admin),
        ("POST", "/api/v1/github/projects", Admin),
        ("POST", "/api/v1/runner/register", Public),
        ("POST", "/api/v1/runner/claim", Runner),
        ("POST", "/api/v1/runner/heartbeat", Runner),
        ("POST", "/api/v1/runner/runs/{id}/steps/{idx}/log", Runner),
        ("POST", "/api/v1/runner/runs/{id}/steps/{idx}", Runner),
        ("POST", "/api/v1/runner/runs/{id}/finish", Runner),
    ];
    let actual: Vec<_> = routes()
        .iter()
        .map(|(m, path, need, _)| (m.to_string(), *path, *need))
        .collect();
    let written: Vec<_> = expected
        .iter()
        .map(|(m, path, need)| ((*m).to_owned(), *path, *need))
        .collect();
    assert_eq!(actual, written);

    let (app, dir) = two_projects().await?;
    let (admin, _) = user(&app, "admin", true).await?;
    let mut people = vec![("outsider", user(&app, "outsider", false).await?.0, None)];
    for (name, role) in [
        ("viewer", Role::Viewer),
        ("operator", Role::Operator),
        ("maintainer", Role::Maintainer),
    ] {
        let id = user(&app, name, false).await?.0;
        member(&app, id, 1, name).await?;
        people.push((name, id, Some(role)));
    }
    people.push(("admin", admin, Some(Role::Admin)));
    let disabled = user(&app, "disabled", true).await?.0;
    sqlx::query("UPDATE users SET disabled = 1 WHERE id = ?")
        .bind(disabled)
        .execute(&app.db)
        .await?;
    sqlx::query(
        "INSERT INTO runners (name, labels, capacity, credential_hash, protocol)
         VALUES ('r', '', 1, ?, 1)",
    )
    .bind(auth::hash_token("mgr_test"))
    .execute(&app.db)
    .await?;

    for &(method, path, need) in expected {
        if need == Public {
            continue;
        }
        let uri = path.replace("{id}", "1").replace("{idx}", "1")
            + "?offset=0&signature=x&offsets=0&code=x&state=x";
        let request = |cookie: &str, bearer: &str| {
            Request::builder()
                .method(method)
                .uri(&uri)
                .header("origin", "https://ci.example")
                .header("cookie", cookie)
                .header("authorization", bearer)
                .header("content-type", "application/json")
                .body(Body::from("{}"))
        };
        let gate = format!("{method} {path}");
        // No session at all, a disabled user's, and a runner credential.
        let off = session(&app, disabled).await?;
        for (cookie, bearer) in [("", ""), (off.as_str(), "")] {
            let (code, _) = call(&app, request(cookie, bearer)?).await?;
            assert_eq!(code, StatusCode::UNAUTHORIZED, "{gate}");
        }
        if need != Runner {
            let (code, _) = call(&app, request("", "Bearer mgr_test")?).await?;
            assert_eq!(code, StatusCode::UNAUTHORIZED, "{gate} with a runner");
        }
        for &(who, id, role) in &people {
            let cookie = session(&app, id).await?;
            let (code, body) = call(&app, request(&cookie, "")?).await?;
            let refusal = match need {
                Runner => Some(StatusCode::UNAUTHORIZED),
                Admin if role != Some(Role::Admin) => Some(StatusCode::FORBIDDEN),
                Need::Project(min) | Need::Run(min) => match role {
                    None => Some(StatusCode::NOT_FOUND),
                    Some(r) if r < min => Some(StatusCode::FORBIDDEN),
                    Some(_) => None,
                },
                _ => None,
            };
            match refusal {
                Some(expected) => assert_eq!(code, expected, "{gate} as {who}"),
                None => {
                    assert_ne!(code, StatusCode::UNAUTHORIZED, "{gate} as {who}");
                    assert!(
                        !body.contains("do not have permission"),
                        "{gate} as {who}: {body}"
                    );
                    if matches!(need, Need::Project(_) | Need::Run(_)) {
                        assert_ne!(code, StatusCode::NOT_FOUND, "{gate} as {who}");
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_non_member_learns_nothing_about_another_project() -> anyhow::Result<()> {
    let (app, dir) = two_projects().await?;
    let (id, cookie) = user(&app, "other", false).await?;
    member(&app, id, 2, "maintainer").await?;
    for (get, path) in [
        (true, "projects/1"),
        (true, "runs/1"),
        (true, "runs/1/events?signature=x&offsets=0"),
        (false, "projects/1/runs"),
        (false, "runs/1/cancel"),
    ] {
        let theirs = format!("/api/v1/{path}");
        let none = theirs.replace("/1", "/999");
        let ask = async |uri: &str| {
            let request = if get {
                page(uri, &cookie)?
            } else {
                form(uri, &cookie, "{}")?
            };
            call(&app, request).await
        };
        let answer = ask(&theirs).await?;
        assert_eq!(answer.0, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(answer, ask(&none).await?, "{path}");
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 1);
    assert_eq!(
        count(&app, "SELECT SUM(cancel_requested) FROM runs").await?,
        0
    );
    let (_, list) = call(&app, page("/api/v1/projects", &cookie)?).await?;
    assert!(list.contains("secret") && !list.contains("mine"), "{list}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The log stream of run 1, as it ends: `true` if within five seconds.
async fn stream_ends(app: &App, cookie: &str, change: Request) -> anyhow::Result<bool> {
    let uri = "/api/v1/runs/1/events?signature=queued0.queued.queued.queued&offsets=0,0,0";
    let response = router(app.clone()).oneshot(page(uri, cookie)?).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let (code, body) = call(app, change).await?;
    assert_eq!(code, StatusCode::NO_CONTENT, "{body}");
    let read = axum::body::to_bytes(response.into_body(), 1 << 20);
    Ok(tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .is_ok())
}

#[tokio::test]
async fn access_ends_at_once() -> anyhow::Result<()> {
    let (app, dir) = two_projects().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (id, cookie) = user(&app, "bob", false).await?;
    member(&app, id, 1, "operator").await?;
    let access = format!("/api/v1/users/{id}/access");
    let change = format!("/api/v1/users/{id}");

    // Lowered to viewer: the next action is refused.
    let lower = r#"{"project_id":1,"role":"viewer"}"#;
    let (code, _) = call(&app, form(&access, &admin, lower)?).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (code, _) = call(&app, form("/api/v1/runs/1/cancel", &cookie, "")?).await?;
    assert_eq!(code, StatusCode::FORBIDDEN);

    let remove = form(&access, &admin, r#"{"project_id":1}"#)?;
    assert!(stream_ends(&app, &cookie, remove).await?);
    member(&app, id, 1, "viewer").await?;
    let disable = form(&change, &admin, r#"{"disabled":true}"#)?;
    assert!(stream_ends(&app, &cookie, disable).await?);
    let (code, _) = call(&app, page("/api/v1/projects", &cookie)?).await?;
    assert_eq!(code, StatusCode::UNAUTHORIZED);

    // A password reset ends the sessions too.
    let enable = r#"{"disabled":false,"admin":true,"password":"a new long password"}"#;
    call(&app, form(&change, &admin, enable)?).await?;
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM sessions WHERE user_id = 2").await?,
        0
    );
    let cookie = session(&app, id).await?;
    call(&app, form(&change, &admin, r#"{"admin":false}"#)?).await?;
    *app.manifest_state.lock().unwrap() = Some(("s".into(), now() + 60));
    for uri in ["/api/v1/users", "/github/created?code=c&state=s"] {
        let (code, _) = call(&app, page(uri, &cookie)?).await?;
        assert_eq!(code, StatusCode::FORBIDDEN, "{uri}");
    }
    assert!(app.manifest_state.lock().unwrap().is_some());

    // The last admin stays one.
    for body in [r#"{"admin":false}"#, r#"{"disabled":true}"#] {
        let (code, _) = call(&app, form("/api/v1/users/1", &admin, body)?).await?;
        assert_eq!(code, StatusCode::CONFLICT, "{body}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn logins_are_limited_and_changes_audited() -> anyhow::Result<()> {
    let (app, dir) = two_projects().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let new = r#"{"username":"carol","password":"carol's long password"}"#;
    let (code, body) = call(&app, form("/api/v1/users", &admin, new)?).await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (code, _) = call(&app, form("/api/v1/users", &admin, new)?).await?;
    assert_eq!(code, StatusCode::CONFLICT);

    let login = |name: &str, password: &str| {
        let body = serde_json::json!({"username": name, "password": password}).to_string();
        form("/api/v1/login", "", body)
    };
    let wrong = call(&app, login("carol", "guess")?).await?;
    assert_eq!(wrong.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, login("hunter2-oops", "guess")?).await?, wrong);
    // Disabled: the same answer as a wrong password, even with the right one.
    call(
        &app,
        form("/api/v1/users/2", &admin, r#"{"disabled":true}"#)?,
    )
    .await?;
    let right = "carol's long password";
    assert_eq!(call(&app, login("carol", right)?).await?, wrong);
    call(
        &app,
        form("/api/v1/users/2", &admin, r#"{"disabled":false}"#)?,
    )
    .await?;
    for _ in 0..8 {
        assert_eq!(call(&app, login("carol", "guess")?).await?, wrong);
    }
    let response = router(app.clone()).oneshot(login("carol", right)?).await?;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key("retry-after"));

    let actions: Vec<String> = sqlx::query_scalar("SELECT DISTINCT action FROM audit ORDER BY 1")
        .fetch_all(&app.db)
        .await?;
    assert_eq!(
        actions,
        [
            "login_failed",
            "user_created",
            "user_disabled",
            "user_enabled"
        ]
    );
    let (_, log) = call(&app, page("/api/v1/audit", &admin)?).await?;
    assert!(log.contains("carol") && log.contains("\"admin\""), "{log}");
    for secret in ["hunter2-oops", "long password", "argon2"] {
        assert!(!log.contains(secret), "{secret} in {log}");
    }
    for sql in ["DELETE FROM audit", "UPDATE audit SET actor = 'x'"] {
        assert!(sqlx::query(sql).execute(&app.db).await.is_err(), "{sql}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_dedicated_runner_takes_only_its_projects() -> anyhow::Result<()> {
    let (app, dir) = two_projects().await?;
    sqlx::query(
        "INSERT INTO runners (name, labels, capacity, credential_hash, protocol, restricted,
           last_seen) VALUES ('r', '', 1, 'h', 1, 1, ?)",
    )
    .bind(now())
    .execute(&app.db)
    .await?;
    assert!(queue::claim(&app, 1).await?.is_none());
    assert_eq!(
        queue::waiting_reason(&app, 1, "").await?,
        "no runner serves this project"
    );
    let (_, admin) = user(&app, "admin", true).await?;
    let scope = "/api/v1/runners/1/projects";
    let other = r#"{"restricted":true,"projects":[2]}"#;
    call(&app, form(scope, &admin, other)?).await?;
    assert!(queue::claim(&app, 1).await?.is_none());
    let unknown = r#"{"restricted":true,"projects":[9]}"#;
    let (code, _) = call(&app, form(scope, &admin, unknown)?).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let mine = r#"{"restricted":true,"projects":[1]}"#;
    call(&app, form(scope, &admin, mine)?).await?;
    assert!(queue::claim(&app, 1).await?.is_some());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn an_existing_admin_stays_admin() -> anyhow::Result<()> {
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    let mut old = sqlx::migrate!();
    old.migrations = old
        .migrations
        .iter()
        .filter(|m| m.version <= 2)
        .cloned()
        .collect();
    old.run(&db).await?;
    sqlx::query("INSERT INTO users (username, password_hash) VALUES ('Root', '')")
        .execute(&db)
        .await?;
    sqlx::migrate!().run(&db).await?;
    let admin: bool = sqlx::query_scalar("SELECT is_admin FROM users")
        .fetch_one(&db)
        .await?;
    assert!(admin);
    Ok(())
}
