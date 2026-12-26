//! Tests of the audit log and the event log. The helpers are here; the tests are by topic.

mod access;
mod chain;
mod events;
mod guard;
mod mutations;
mod paging;
mod preview;
mod registry;
mod secrets;
mod shown;

use crate::server::tests::{form, page, test_app};
use crate::server::{App, auth, now, router};
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use tower::ServiceExt;

use super::chain::{Stored, StoredChange};

/// Answers a request: its status, its body as JSON if it is, and as text.
pub async fn call(
    app: &App,
    request: Request<Body>,
) -> anyhow::Result<(StatusCode, Value, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let kind = response.headers().get("content-type");
    if kind.is_some_and(|k| k == "text/event-stream") {
        return Ok((code, Value::Null, String::new()));
    }
    let body = axum::body::to_bytes(response.into_body(), 64 << 20).await?;
    let text = String::from_utf8_lossy(&body).into_owned();
    Ok((
        code,
        serde_json::from_str(&text).unwrap_or(Value::Null),
        text,
    ))
}

pub fn get(uri: &str, cookie: &str) -> Request<Body> {
    page(uri, cookie).expect("request")
}

pub fn post(uri: &str, cookie: &str, body: &Value) -> Request<Body> {
    form(uri, cookie, body.to_string()).expect("request")
}

/// The same request, from this address.
pub fn from(address: &str, mut request: Request<Body>) -> Request<Body> {
    let addr: SocketAddr = format!("{address}:5555").parse().expect("address");
    request.extensions_mut().insert(ConnectInfo(addr));
    request
}

/// A user with a session, made directly: no password is hashed.
pub async fn user(app: &App, name: &str, admin: bool) -> anyhow::Result<(i64, String)> {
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

pub async fn session(app: &App, user: i64) -> anyhow::Result<String> {
    let token = auth::random_token("fgs")?;
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(auth::hash_token(&token))
        .bind(user)
        .bind(now() + 3600)
        .execute(&app.db)
        .await?;
    Ok(format!("flowgrid_session={token}"))
}

pub const PIPELINE: &str = "steps:\n  - name: build\n    image: alpine\n    run: make\n";

pub async fn project(app: &App, name: &str) -> anyhow::Result<i64> {
    Ok(
        crate::server::fixtures::project(&app.db, name, "https://example.com/r", "linux", PIPELINE)
            .await?,
    )
}

pub async fn member(app: &App, user: i64, project: i64, role: &str) -> anyhow::Result<()> {
    sqlx::query("INSERT INTO members (user_id, project_id, role) VALUES (?, ?, ?)")
        .bind(user)
        .bind(project)
        .bind(role)
        .execute(&app.db)
        .await?;
    Ok(())
}

pub async fn runner(app: &App, name: &str) -> anyhow::Result<i64> {
    let id =
        crate::server::fixtures::runner(&app.db, name, "linux", 1, &auth::hash_token(name)).await?;
    sqlx::query("UPDATE runners SET last_seen_at = ? WHERE id = ?")
        .bind(now())
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok(id)
}

pub async fn count(app: &App, sql: &str) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&app.db)
        .await?)
}

pub async fn text(app: &App, sql: &str) -> anyhow::Result<String> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&app.db)
        .await?)
}

/// The newest entry of an action.
pub async fn last(app: &App, action: &str) -> anyhow::Result<Stored> {
    sqlx::query_as("SELECT * FROM audit_entries WHERE action = ? ORDER BY id DESC LIMIT 1")
        .bind(action)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no entry {action}"))
}

pub async fn entries_of(app: &App, action: &str) -> anyhow::Result<Vec<Stored>> {
    Ok(
        sqlx::query_as("SELECT * FROM audit_entries WHERE action = ? ORDER BY id")
            .bind(action)
            .fetch_all(&app.db)
            .await?,
    )
}

/// `(field, before, after)` of an entry, in order.
pub async fn changes(
    app: &App,
    entry: i64,
) -> anyhow::Result<Vec<(String, Option<String>, Option<String>)>> {
    let rows: Vec<StoredChange> = crate::server::db::audit::read::changes_of(
        &app.store,
        &crate::server::db::Access::system(),
        entry,
    )
    .await?;
    Ok(rows
        .into_iter()
        .map(|c| (c.field, c.before_value, c.after_value))
        .collect())
}

/// Stops the clock of this test a few seconds into a window of ten minutes, so that what it
/// counts in windows does not depend on the second it runs in. Returns that time.
pub fn pin() -> i64 {
    let real = now();
    let at = real - real % 600 + 5;
    crate::server::pin_clock(Some(at));
    at
}

pub fn some(s: &str) -> Option<String> {
    Some(s.to_owned())
}

/// Removes what a test made. A test that fails leaves it, to be looked at.
pub fn done(dir: PathBuf) -> anyhow::Result<()> {
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
