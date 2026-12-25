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
pub(super) async fn user(app: &App, name: &str, admin: bool) -> anyhow::Result<(i64, String)> {
    sqlx::query("INSERT OR IGNORE INTO users (email, password_hash, is_admin) VALUES (?, '', ?)")
        .bind(name)
        .bind(admin)
        .execute(&app.db)
        .await?;
    let id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
        .bind(name)
        .fetch_one(&app.db)
        .await?;
    Ok((id, session(app, id).await?))
}

pub(super) async fn session(app: &App, user: i64) -> anyhow::Result<String> {
    let token = auth::random_token("fgs")?;
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(auth::hash_token(&token))
        .bind(user)
        .bind(now() + 3600)
        .execute(&app.db)
        .await?;
    Ok(format!("flowgrid_session={token}"))
}

pub(super) async fn member(app: &App, user: i64, project: i64, role: &str) -> anyhow::Result<()> {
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
        let steps = "steps: [{name: a, image: alpine, run: a}, {name: b, image: alpine, run: b}]";
        fixtures::project(&app.db, name, "https://example.com/r", "", steps).await?;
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
    let core: &[(&str, &str, Need)] = &[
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
        ("GET", "/health", Public),
        ("GET", "/projects/{id}/activity", Public),
        ("GET", "/projects/{id}/activity/{event}", Public),
        ("GET", "/github", Public),
        ("GET", "/github/handoff", Public),
        ("GET", "/projects", Public),
        ("GET", "/jobs", Public),
        ("GET", "/account", Public),
        ("GET", "/account/{*page}", Public),
        ("GET", "/help", Public),
        ("GET", "/help/{*page}", Public),
        ("GET", "/mgmt", Public),
        ("GET", "/mgmt/integrations/github", Public),
        ("GET", "/mgmt/{*page}", Public),
        ("GET", "/assets/{file}", Public),
        ("GET", "/install/manifest.json", Public),
        ("GET", "/install/SHA256SUMS", Public),
        ("GET", "/install/packages/{file}", Public),
        ("GET", "/install/runner.sh", Public),
        ("GET", "/healthz", Public),
        ("GET", "/readyz", Public),
        ("GET", "/metrics", Need::Metrics),
        ("GET", "/github/created", Admin),
        ("GET", "/api/v1/session", Public),
        ("POST", "/api/v1/login", Public),
        ("POST", "/api/v1/logout", User),
        ("POST", "/api/v1/setup", Public),
        // Single sign-on: the browser takes these two before it has a session.
        ("GET", "/api/auth/oidc/{id}/start", Public),
        ("GET", "/api/auth/oidc/{id}/callback", Public),
        ("GET", "/api/v1/sso/providers", Admin),
        ("POST", "/api/v1/sso/providers", Admin),
        ("POST", "/api/v1/sso/providers/{id}", Admin),
        ("POST", "/api/v1/sso/providers/{id}/delete", Admin),
        ("POST", "/api/v1/sso/providers/{id}/check", Admin),
        ("GET", "/api/v1/sso/identities", Admin),
        ("POST", "/api/v1/sso/identities/{id}/unlink", Admin),
        ("GET", "/api/v1/settings/signin", Admin),
        ("POST", "/api/v1/settings/signin", Admin),
        ("POST", "/api/v1/password", User),
        ("GET", "/api/v1/home", User),
        ("GET", "/api/v1/account/sessions", User),
        ("GET", "/api/v1/account/sign-ins", User),
        ("POST", "/api/v1/account/sessions/revoke_others", User),
        ("POST", "/api/v1/account/sessions/{id}/revoke", User),
        ("GET", "/api/v1/users", Admin),
        ("POST", "/api/v1/users", Admin),
        ("POST", "/api/v1/users/{id}", Admin),
        ("POST", "/api/v1/users/{id}/access", Admin),
        ("GET", "/api/v1/users/{id}/avatar", User),
        ("GET", "/api/v1/users/{id}/sessions", Admin),
        ("POST", "/api/v1/users/{id}/sessions/revoke_all", Admin),
        (
            "POST",
            "/api/v1/users/{id}/sessions/{session}/revoke",
            Admin,
        ),
        ("GET", "/api/v1/audit", Admin),
        ("GET", "/api/v1/audit/integrity", Admin),
        ("GET", "/api/v1/audit/facets", Admin),
        ("POST", "/api/v1/audit/verify", Admin),
        ("POST", "/api/v1/audit/export", Admin),
        ("GET", "/api/v1/audit/{id}", Admin),
        ("GET", "/api/v1/events", Admin),
        ("GET", "/api/v1/events/{id}", Admin),
        ("GET", "/api/v1/projects/{id}/events", Need::Project(Viewer)),
        (
            "GET",
            "/api/v1/projects/{id}/events/{event}",
            Need::Project(Viewer),
        ),
        ("GET", "/api/v1/settings/logs", Admin),
        ("POST", "/api/v1/settings/logs", Admin),
        ("GET", "/api/v1/me", User),
        ("GET", "/api/v1/openapi.json", Public),
        ("GET", "/api/v1/tokens", User),
        ("POST", "/api/v1/tokens", User),
        ("POST", "/api/v1/tokens/{id}/revoke", User),
        ("POST", "/api/v1/tokens/revoke-all", User),
        ("GET", "/api/v1/admin/tokens", Admin),
        ("POST", "/api/v1/admin/tokens/{id}/revoke", Admin),
        ("POST", "/api/v1/admin/api-settings", Admin),
        ("GET", "/api/v1/health/stats", Admin),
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
        (
            "GET",
            "/api/v1/projects/{id}/secrets",
            Need::Project(Maintainer),
        ),
        (
            "POST",
            "/api/v1/projects/{id}/secrets",
            Need::Project(Maintainer),
        ),
        (
            "POST",
            "/api/v1/projects/{id}/secrets/{name}/delete",
            Need::Project(Maintainer),
        ),
        ("GET", "/api/v1/registries", Admin),
        ("POST", "/api/v1/registries", Admin),
        ("POST", "/api/v1/registries/{id}", Admin),
        ("POST", "/api/v1/registries/{id}/delete", Admin),
        ("POST", "/api/v1/registries/{id}/grants", Admin),
        (
            "POST",
            "/api/v1/registries/{id}/grants/{project}/delete",
            Admin,
        ),
        (
            "GET",
            "/api/v1/projects/{id}/registries",
            Need::Project(Maintainer),
        ),
        ("GET", "/api/v1/projects/{id}", Need::Project(Viewer)),
        ("GET", "/api/v1/projects/{id}/runs", Need::Project(Viewer)),
        (
            "POST",
            "/api/v1/projects/{id}/runs",
            Need::Project(Operator),
        ),
        ("GET", "/api/v1/runs", User),
        ("GET", "/api/v1/runs/{id}", Need::Run(Viewer)),
        ("GET", "/api/v1/runs/{id}/events", Need::Run(Viewer)),
        (
            "GET",
            "/api/v1/runs/{id}/steps/{idx}/log",
            Need::Run(Viewer),
        ),
        ("POST", "/api/v1/runs/{id}/cancel", Need::Run(Operator)),
        ("POST", "/api/v1/runs/{id}/rerun", Need::Run(Operator)),
        ("GET", "/api/v1/runs/{id}/findings", Need::Run(Viewer)),
        (
            "GET",
            "/api/v1/projects/{id}/findings",
            Need::Project(Viewer),
        ),
        (
            "POST",
            "/api/v1/projects/{id}/findings/{finding}/exception",
            Need::Project(Maintainer),
        ),
        (
            "POST",
            "/api/v1/projects/{id}/findings/{finding}/exception/remove",
            Need::Project(Maintainer),
        ),
        (
            "POST",
            "/api/v1/projects/{id}/findings/{finding}/rating",
            Need::Project(Maintainer),
        ),
        ("GET", "/api/v1/runs/{id}/timing", Need::Run(Viewer)),
        (
            "GET",
            "/api/v1/runs/{id}/steps/{idx}/artifact",
            Need::Run(Viewer),
        ),
        (
            "POST",
            "/api/v1/runs/{id}/steps/{idx}/artifact/delete",
            Need::Run(Maintainer),
        ),
        ("GET", "/api/v1/ai/settings", Admin),
        ("POST", "/api/v1/ai/settings", Admin),
        ("POST", "/api/v1/ai/test", Admin),
        ("POST", "/mcp", Need::Mcp),
        ("POST", "/api/v1/runs/{id}/explain", Need::Run(Operator)),
        ("GET", "/api/v1/runners", Admin),
        ("POST", "/api/v1/runners/token", Admin),
        ("POST", "/api/v1/runners/{id}/pause", Admin),
        ("POST", "/api/v1/runners/{id}/resume", Admin),
        ("POST", "/api/v1/runners/{id}/revoke", Admin),
        ("POST", "/api/v1/runners/{id}/projects", Admin),
        ("GET", "/api/v1/jenkins/connections", Admin),
        ("POST", "/api/v1/jenkins/connections", Admin),
        ("POST", "/api/v1/jenkins/test", Admin),
        ("POST", "/api/v1/jenkins/connections/{id}/remove", Admin),
        (
            "POST",
            "/api/v1/jenkins/connections/{id}/scan/cancel",
            Admin,
        ),
        ("POST", "/api/v1/jenkins/connections/{id}/scan", Admin),
        ("GET", "/api/v1/jenkins/connections/{id}/scan", Admin),
        ("GET", "/api/v1/jenkins/connections/{id}/jobs", Admin),
        ("POST", "/api/v1/jenkins/connections/{id}/import", Admin),
        ("GET", "/api/v1/jenkins/connections/{id}/report", Admin),
        ("GET", "/api/v1/jenkins/jobs/{id}", Admin),
        ("POST", "/api/v1/jenkins/jobs/{id}/draft", Admin),
        ("GET", "/api/v1/github", Admin),
        ("POST", "/api/v1/github/connect", Admin),
        ("POST", "/api/v1/github/projects", Admin),
        ("GET", "/api/v1/channels", Admin),
        ("POST", "/api/v1/channels", Admin),
        ("POST", "/api/v1/channels/{id}", Admin),
        ("POST", "/api/v1/channels/{id}/delete", Admin),
        ("POST", "/api/v1/channels/{id}/test", Admin),
        (
            "GET",
            "/api/v1/projects/{id}/notifications",
            Need::Project(Maintainer),
        ),
        (
            "POST",
            "/api/v1/projects/{id}/notifications",
            Need::Project(Maintainer),
        ),
        ("GET", "/api/v1/bitbucket", Admin),
        ("POST", "/api/v1/bitbucket/connect", Admin),
        ("POST", "/api/v1/bitbucket/projects", Admin),
        ("POST", "/api/v1/bitbucket/clone-token", Admin),
        ("POST", "/api/v1/bitbucket/clone-fallback", Admin),
        ("POST", "/api/v1/projects/{id}/connect", Admin),
        ("POST", "/api/v1/projects/{id}/disconnect", Admin),
        // Anyone may call it. What it does needs a signature the forge makes (hook_tests).
        ("POST", "/api/v1/hooks/{key}", Public),
        ("POST", "/api/v1/runner/register", Public),
        ("POST", "/api/v1/runner/claim", Runner),
        ("POST", "/api/v1/runner/heartbeat", Runner),
        ("POST", "/api/v1/runner/runs/{id}/steps/{idx}/log", Runner),
        (
            "POST",
            "/api/v1/runner/runs/{id}/steps/{idx}/report",
            Runner,
        ),
        ("POST", "/api/v1/runner/runs/{id}/steps/{idx}", Runner),
        (
            "POST",
            "/api/v1/runner/runs/{id}/steps/{idx}/artifact",
            Runner,
        ),
        ("POST", "/api/v1/runner/runs/{id}/finish", Runner),
    ];
    // Log shipping lists its own routes next to its tests.
    let own: Vec<(&str, &str, Need)> = core
        .iter()
        .chain(super::shipper::tests_setup::ROUTES)
        .copied()
        .collect();
    let expected = &own[..];
    let actual: Vec<_> = routes()
        .iter()
        .map(|(m, path, need, _)| (m.to_string(), *path, *need))
        .collect();
    let written: Vec<_> = expected
        .iter()
        .map(|(m, path, need)| ((*m).to_owned(), *path, *need))
        .collect();
    assert_eq!(actual, written);

    let (mut app, dir) = two_projects().await?;
    // With the metrics token set, `/metrics` is a route like the others. Off, it is a 404.
    Arc::get_mut(&mut app).context("shared")?.metrics =
        metrics::Metrics::new(Some(&"m".repeat(32)))?;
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
    fixtures::runner(&app.db, "r", "", 1, &auth::hash_token("fgr_test")).await?;
    // A finding for the exception routes to find.
    sqlx::query(
        "INSERT INTO findings (id, project_id, fingerprint, tool, rule_name, severity, path, title,
                               first_seen_at, last_seen_at)
         VALUES (1, 1, ?, 'semgrep', 'rule', 'high', 'a.py', 'title', 1, 1)",
    )
    .bind("f".repeat(64))
    .execute(&app.db)
    .await?;
    // Something to download for step 1 of run 1.
    sqlx::query(
        "INSERT INTO artifacts (id, run_id, step_index, name, sha256, size, created_at) \
         VALUES (1, 1, 1, 'a', ?, 1, 0)",
    )
    .bind("0".repeat(64))
    .execute(&app.db)
    .await?;
    std::fs::create_dir_all(dir.join("artifacts"))?;
    std::fs::write(dir.join("artifacts/1.tar.gz"), "x")?;

    for &(method, path, need) in expected {
        if need == Public {
            continue;
        }
        let uri = path
            .replace("{id}", "1")
            .replace("{idx}", "1")
            .replace("{event}", "1")
            .replace("{finding}", "1")
            .replace("{name}", "NPM_TOKEN")
            .replace("{project}", "1")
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
            let (code, _) = call(&app, request("", "Bearer fgr_test")?).await?;
            assert_eq!(code, StatusCode::UNAUTHORIZED, "{gate} with a runner");
        }
        for &(who, id, role) in &people {
            let cookie = session(&app, id).await?;
            // A secret to delete: whoever was let in before has removed it.
            if path.contains("{name}") {
                sqlx::query(
                    "INSERT OR IGNORE INTO project_secrets (project_id, name, value, updated_at)
                     VALUES (1, 'NPM_TOKEN', x'00', 0)",
                )
                .execute(&app.db)
                .await?;
            }
            let (code, body) = call(&app, request(&cookie, "")?).await?;
            let refusal = match need {
                Runner | Need::Mcp => Some(StatusCode::UNAUTHORIZED),
                Admin | Need::Metrics if role != Some(Role::Admin) => Some(StatusCode::FORBIDDEN),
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
async fn another_case_is_the_same_account_and_the_same_login_limit() -> anyhow::Result<()> {
    let (app, dir) = two_projects().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let new = r#"{"email":" Carol@Example.COM ","password":"carol's long password"}"#;
    let (code, body) = call(&app, form("/api/v1/users", &admin, new)?).await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    // Stored in lower case, and taken whatever case is asked for.
    let again = r#"{"email":"CAROL@example.com","password":"carol's long password"}"#;
    let (code, body) = call(&app, form("/api/v1/users", &admin, again)?).await?;
    assert_eq!(code, StatusCode::CONFLICT);
    assert!(body.contains("that address is taken"), "{body}");
    let login = |name: &str, password: &str| {
        let body = serde_json::json!({"email": name, "password": password}).to_string();
        form("/api/v1/login", "", body)
    };
    let right = "carol's long password";
    let (code, _) = call(&app, login("cArOl@eXaMpLe.CoM ", right)?).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    // Ten guesses spread over ways of writing it use up the one budget.
    for n in 0..10 {
        let typed = [
            "carol@example.com",
            "CAROL@EXAMPLE.COM",
            " Carol@example.com ",
        ][n % 3];
        let (code, _) = call(&app, login(typed, "guess")?).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED, "{n}");
    }
    let (code, _) = call(&app, login("caroL@example.com", right)?).await?;
    assert_eq!(code, StatusCode::TOO_MANY_REQUESTS);
    drop(dir);
    Ok(())
}

#[tokio::test]
async fn logins_are_limited_and_changes_audited() -> anyhow::Result<()> {
    let (app, dir) = two_projects().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let new = r#"{"email":"carol@example.com","password":"carol's long password"}"#;
    let (code, body) = call(&app, form("/api/v1/users", &admin, new)?).await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (code, _) = call(&app, form("/api/v1/users", &admin, new)?).await?;
    assert_eq!(code, StatusCode::CONFLICT);

    let login = |name: &str, password: &str| {
        let body = serde_json::json!({"email": name, "password": password}).to_string();
        form("/api/v1/login", "", body)
    };
    let wrong = call(&app, login("carol@example.com", "guess")?).await?;
    assert_eq!(wrong.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, login("hunter2-oops", "guess")?).await?, wrong);
    // Disabled: the same answer as a wrong password, even with the right one.
    call(
        &app,
        form("/api/v1/users/2", &admin, r#"{"disabled":true}"#)?,
    )
    .await?;
    let right = "carol's long password";
    assert_eq!(call(&app, login("carol@example.com", right)?).await?, wrong);
    call(
        &app,
        form("/api/v1/users/2", &admin, r#"{"disabled":false}"#)?,
    )
    .await?;
    for _ in 0..8 {
        assert_eq!(
            call(&app, login("carol@example.com", "guess")?).await?,
            wrong
        );
    }
    let response = router(app.clone())
        .oneshot(login("carol@example.com", right)?)
        .await?;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key("retry-after"));

    let actions: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT action FROM audit_entries ORDER BY 1")
            .fetch_all(&app.db)
            .await?;
    assert_eq!(
        actions,
        [
            "auth.lockout",
            "auth.login_failed",
            "user.created",
            "user.disabled",
            "user.enabled"
        ]
    );
    let (_, log) = call(&app, page("/api/v1/audit", &admin)?).await?;
    assert!(log.contains("carol") && log.contains("\"admin\""), "{log}");
    for secret in ["hunter2-oops", "long password", "argon2"] {
        assert!(!log.contains(secret), "{secret} in {log}");
    }
    for sql in [
        "DELETE FROM audit_entries",
        "UPDATE audit_entries SET actor_name = 'x'",
        "DELETE FROM audit_changes",
        "UPDATE audit_changes SET field = 'x'",
    ] {
        assert!(sqlx::query(sql).execute(&app.db).await.is_err(), "{sql}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_dedicated_runner_takes_only_its_projects() -> anyhow::Result<()> {
    let (app, dir) = two_projects().await?;
    let runner = fixtures::runner(&app.db, "r", "", 1, "h").await?;
    sqlx::query("UPDATE runners SET restricted = 1, last_seen_at = ? WHERE id = ?")
        .bind(now())
        .bind(runner)
        .execute(&app.db)
        .await?;
    assert!(queue::claim(&app, 1).await?.is_none());
    assert_eq!(
        queue::waiting_reason(&app, 1, "build", "").await?,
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
async fn every_page_of_both_portals_gets_the_app_and_the_headers() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    // No session: the page holds no data, and the API behind it is the gate.
    for (uri, github) in [
        ("/", false),
        ("/projects", false),
        ("/projects/1", false),
        ("/jobs", false),
        ("/account", false),
        ("/account/tokens", false),
        ("/help/api", false),
        ("/mgmt", false),
        ("/mgmt/users", false),
        ("/mgmt/integrations", false),
        ("/mgmt/integrations/sso", false),
        // Deep links: encoded characters, a query, a trailing slash, a return target.
        ("/projects/caf%C3%A9", false),
        ("/runs/1%2F2", false),
        ("/mgmt/users/r%C3%A9mi", false),
        ("/mgmt/audit?actor=r%C3%A9mi&page=2", false),
        ("/mgmt/integrations/", false),
        ("/login?next=%2Fprojects%2F1%3Ftab%3Druns", false),
        ("/help/api/", false),
        // The one page whose form posts to GitHub, the hand-off, has the one policy that allows it. The GitHub page itself does not.
        ("/mgmt/integrations/github", false),
        ("/github", false),
        ("/github/handoff", true),
    ] {
        let response = router(app.clone()).oneshot(page(uri, "")?).await?;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let headers = response.headers();
        let kind = headers["content-type"].to_str()?;
        assert!(kind.starts_with("text/html"), "{uri}: {kind}");
        let policy = headers["content-security-policy"].to_str()?;
        assert_eq!(
            policy.contains("https://github.com"),
            github,
            "{uri}: {policy}"
        );
        assert!(!policy.contains("unsafe"), "{uri}: {policy}");
        assert_eq!(headers["x-content-type-options"], "nosniff", "{uri}");
    }
    // The API still refuses a caller who is not signed in, whatever the page says.
    let (status, _) = call(&app, page("/api/v1/users", "")?).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
