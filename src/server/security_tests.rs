//! Attacks on access control. Each test asserts the safe behaviour.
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
        "INSERT INTO users (username,password_hash,is_admin) VALUES (?,?,?) RETURNING id",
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
    let c = auth::new_session(app, id, &h)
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
            r#"{{"username":"backdoor","password":"{PW}","admin":true}}"#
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
        "SELECT COUNT(*) FROM users WHERE username='backdoor' AND is_admin=1",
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
        form(
            "/api/v1/login",
            "",
            r#"{"username":"nobody","password":"x"}"#,
        )?,
    )
    .await?; // decoy
    let permits = app.hashing.clone().acquire_many_owned(4).await?;
    let login = tokio::spawn({
        let app = app.clone();
        let req = form(
            "/api/v1/login",
            "",
            format!(r#"{{"username":"bob","password":"{PW}"}}"#),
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
    sqlx::query("INSERT INTO projects (name,repo_url,labels,pipeline) VALUES ('p','https://h/r','','steps: [{name: a, image: alpine, run: a}, {name: b, image: alpine, run: b}]')")
        .execute(&app.db).await?;
    let mut fut = Box::pin(send(&app, form("/api/v1/projects/1/runs", &boss, "")?));
    loop {
        if futures_util::poll!(fut.as_mut()).is_ready() {
            panic!("finished before the drop")
        }
        let q = n(&app, "SELECT COUNT(*) FROM runs");
        tokio::pin!(q);
        // Keep the request moving while our query waits for the one connection.
        let count = tokio::select! { biased; c = &mut q => c?, _ = tokio::time::sleep(Duration::from_millis(20)) => {
        tokio::select! { c = &mut q => c?, _ = &mut fut => panic!("finished") } } };
        if count == 1 {
            break;
        }
    }
    drop(fut); // the client hung up
    tokio::time::sleep(Duration::from_millis(500)).await;
    let runs = n(&app, "SELECT COUNT(*) FROM runs").await?;
    let logged = n(
        &app,
        "SELECT COUNT(*) FROM audit WHERE action='run_started'",
    )
    .await?;
    assert_eq!(runs, logged);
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
            format!(r#"{{"username":"backdoor","password":"{PW}","admin":true}}"#),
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
        n(&app, "SELECT COUNT(*) FROM users WHERE username='backdoor'").await?,
        0
    );
    Ok(())
}
