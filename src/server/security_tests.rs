//! Attacks on access control. Each test asserts the safe behaviour.
use super::fixtures;
use super::tests::{form, page, test_app};
use super::*;
use axum::body::Body;
use tower::ServiceExt;

const PW: &str = "correct horse battery";

async fn mk(app: &App, name: &str, admin: bool) -> anyhow::Result<(i64, String)> {
    let hash = auth::hash_password(app, PW.into())
        .await
        .map_err(|_| anyhow::anyhow!("hash"))?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO users (email,password_hash,is_admin) VALUES (?,?,?) RETURNING id",
    )
    .bind(name)
    .bind(hash)
    .bind(admin)
    .fetch_one(&app.db)
    .await?;
    let h: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=?")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    let c = auth::new_session(app, id, &h, &Default::default())
        .await
        .map_err(|_| anyhow::anyhow!("session"))?
        .unwrap_or_default();
    Ok((id, c.split(';').next().unwrap_or_default().to_owned()))
}
async fn send(app: &App, r: Request) -> anyhow::Result<(StatusCode, Option<String>)> {
    let r = router(app.clone()).oneshot(r).await?;
    let c = r
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or_default().to_owned());
    Ok((r.status(), c))
}
async fn n(app: &App, q: &'static str) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(q).fetch_one(&app.db).await?)
}

#[tokio::test]
async fn disabled_admin_cannot_finish_a_held_request() -> anyhow::Result<()> {
    let (app, _d) = test_app().await?;
    let (_, boss) = mk(&app, "boss", true).await?;
    let (rogue_id, rogue) = mk(&app, "rogue", true).await?;
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let body = Body::from_stream(futures_util::stream::once(async move {
        rx.await.ok();
        Ok::<_, std::io::Error>(format!(
            r#"{{"email":"backdoor@example.com","password":"{PW}","admin":true}}"#
        ))
    }));
    let held = tokio::spawn({
        let app = app.clone();
        let req = form("/api/v1/users", &rogue, body)?;
        async move { send(&app, req).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let off = form(
        &format!("/api/v1/users/{rogue_id}"),
        &boss,
        r#"{"disabled":true,"admin":false}"#,
    )?;
    assert_eq!(send(&app, off).await?.0, StatusCode::NO_CONTENT);
    tx.send(()).ok();
    let code = held.await??.0;
    let made = n(
        &app,
        "SELECT COUNT(*) FROM users WHERE email = 'backdoor@example.com' AND is_admin=1",
    )
    .await?;
    assert_eq!((code, made), (StatusCode::UNAUTHORIZED, 0));
    Ok(())
}

/// Admin disable lands while the Argon2 check of a login is waiting/running.
#[tokio::test]
async fn login_in_flight_does_not_outlive_a_disable() -> anyhow::Result<()> {
    let (app, _d) = test_app().await?;
    let (_, boss) = mk(&app, "boss", true).await?;
    let (id, _) = mk(&app, "bob", false).await?;
    sqlx::query("DELETE FROM sessions WHERE user_id=?")
        .bind(id)
        .execute(&app.db)
        .await?;
    send(
        &app,
        form("/api/v1/login", "", r#"{"email":"nobody","password":"x"}"#)?,
    )
    .await?; // decoy
    let permits = app.hashing.clone().acquire_many_owned(4).await?;
    let login = tokio::spawn({
        let app = app.clone();
        let req = form(
            "/api/v1/login",
            "",
            format!(r#"{{"email":"bob","password":"{PW}"}}"#),
        )?;
        async move { send(&app, req).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let uri = format!("/api/v1/users/{id}");
    send(&app, form(&uri, &boss, r#"{"disabled":true}"#)?).await?;
    drop(permits);
    let (_, cookie) = login.await??;
    send(&app, form(&uri, &boss, r#"{"disabled":false}"#)?).await?;
    let code = match cookie {
        Some(c) => send(&app, page("/api/v1/projects", &c)?).await?.0,
        None => StatusCode::UNAUTHORIZED,
    };
    assert_eq!(
        code,
        StatusCode::UNAUTHORIZED,
        "session made before the disable still works"
    );
    Ok(())
}

#[tokio::test]
async fn own_password_change_in_flight_does_not_undo_an_admin_reset() -> anyhow::Result<()> {
    let (app, _d) = test_app().await?;
    let (id, stolen) = mk(&app, "bob", false).await?;
    let permits = app.hashing.clone().acquire_many_owned(4).await?;
    let change = tokio::spawn({
        let app = app.clone();
        let req = form(
            "/api/v1/password",
            &stolen,
            format!(r#"{{"current":"{PW}","new":"attacker password 1"}}"#),
        )?;
        async move { send(&app, req).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    // What users::change does for a reset.
    sqlx::query("UPDATE users SET password_hash='admin-reset' WHERE id=?")
        .bind(id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id=?")
        .bind(id)
        .execute(&app.db)
        .await?;
    drop(permits);
    let (code, cookie) = change.await??;
    let kept: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=?")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    assert_eq!(
        (kept.as_str(), cookie.is_some()),
        ("admin-reset", false),
        "answered {code}"
    );
    Ok(())
}

#[test]
fn a_full_table_does_not_lock_everyone_out() {
    let l = auth::Limiter::default();
    // 200 source addresses (one IPv6 /64 has 2^64), 50 made-up names each.
    for a in 0..200 {
        for u in 0..50 {
            let _ = l.attempt(&format!("x{a}-{u}"), &format!("2001:db8::{a:x}"), 100);
        }
    }
    assert_eq!(l.attempt("admin", "203.0.113.9", 101), Ok(()));
}

#[tokio::test]
async fn a_dropped_start_run_is_still_audited() -> anyhow::Result<()> {
    let (app, _d) = test_app().await?;
    let (_, boss) = mk(&app, "boss", true).await?;
    let pipeline = "steps: [{name: a, image: alpine, run: a}, {name: b, image: alpine, run: b}]";
    fixtures::project(&app.db, "p", "https://h/r", "", pipeline).await?;
    // The client hangs up after one poll, two, three and so on. Wherever it does, a run
    // that was made is in the log, and one that was not, is not: they are one transaction.
    for polls in [1, 2, 3, 5, 8, 13, 21] {
        let mut fut = Box::pin(send(&app, form("/api/v1/projects/1/runs", &boss, "")?));
        for _ in 0..polls {
            if futures_util::poll!(fut.as_mut()).is_ready() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
        drop(fut);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let runs = n(&app, "SELECT COUNT(*) FROM runs").await?;
        let logged = n(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'run.triggered'",
        )
        .await?;
        assert_eq!(runs, logged, "after {polls} polls");
    }
    Ok(())
}

/// The same, with the whole request sent: the handler is still hashing when the disable lands.
#[tokio::test]
async fn disabled_admin_loses_a_request_that_is_still_hashing() -> anyhow::Result<()> {
    let (app, _d) = test_app().await?;
    let (_, boss) = mk(&app, "boss", true).await?;
    let (rogue_id, rogue) = mk(&app, "rogue", true).await?;
    let permits = app.hashing.clone().acquire_many_owned(4).await?;
    let held = tokio::spawn({
        let app = app.clone();
        let req = form(
            "/api/v1/users",
            &rogue,
            format!(r#"{{"email":"backdoor@example.com","password":"{PW}","admin":true}}"#),
        )?;
        async move { send(&app, req).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let off = form(
        &format!("/api/v1/users/{rogue_id}"),
        &boss,
        r#"{"disabled":true,"admin":false}"#,
    )?;
    assert_eq!(send(&app, off).await?.0, StatusCode::NO_CONTENT);
    drop(permits);
    held.await??;
    assert_eq!(
        n(
            &app,
            "SELECT COUNT(*) FROM users WHERE email = 'backdoor@example.com'"
        )
        .await?,
        0
    );
    Ok(())
}

/// The webhook route is open to everyone, so only a signature may unlock it: not an admin's
/// session, not an origin of ours, and not a broken record.
#[tokio::test]
async fn a_session_is_no_substitute_for_a_signature() -> anyhow::Result<()> {
    let (app, _d) = test_app().await?;
    let (_, boss) = mk(&app, "boss", true).await?;
    let id = fixtures::github_project(&app.db, "o/r", 1, 9).await?;
    sqlx::query(
        "INSERT INTO project_hooks (project_id, hook_key, hook_secret, forge_hook_id)
         VALUES (?, 'fghook_k', X'00', '1')",
    )
    .bind(id)
    .execute(&app.db)
    .await?;
    let before = n(&app, "SELECT COUNT(*) FROM audit_entries").await?;
    for headers in [
        vec![],
        vec![("cookie", boss.as_str()), ("origin", "https://ci.example")],
        vec![
            ("cookie", boss.as_str()),
            ("x-hub-signature-256", "sha256=ab"),
        ],
        vec![(
            "x-hub-signature-256",
            "sha256=00000000000000000000000000000000000000000000000000000000000000ab",
        )],
    ] {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/v1/hooks/fghook_k");
        for (name, value) in headers {
            request = request.header(name, value);
        }
        // The record's secret cannot be opened: refused, not a server error.
        let (code, _) = send(&app, request.body(Body::from("{}"))?).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
    }
    let get = Request::builder()
        .uri("/api/v1/hooks/fghook_k")
        .body(Body::empty())?;
    assert_eq!(send(&app, get).await?.0, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        n(&app, "SELECT last_delivery_at FROM project_hooks").await?,
        0
    );
    assert_eq!(n(&app, "SELECT COUNT(*) FROM audit_entries").await?, before);
    Ok(())
}
