//! Passwords, tokens, sessions and the extractors that handlers name to require them.

use super::{App, Fail, now};
use crate::protocol;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use aws_lc_rs::{digest, rand};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use sqlx::SqlitePool;

const SESSION_SECS: i64 = 12 * 60 * 60;
const COOKIE: &str = "millgate_session";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A random token with a prefix that secret scanners can recognise.
pub fn random_token(prefix: &str) -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes).map_err(|_| anyhow::anyhow!("no randomness"))?;
    Ok(format!("{prefix}_{}", hex(&bytes)))
}

/// Tokens are random and long, so one SHA-256 is enough. Only the hash is stored.
pub fn hash_token(token: &str) -> String {
    hex(digest::digest(&digest::SHA256, token.as_bytes()).as_ref())
}

pub async fn has_users(db: &SqlitePool) -> anyhow::Result<bool> {
    let row = sqlx::query!(r#"SELECT EXISTS(SELECT 1 FROM users) AS "yes!: bool""#)
        .fetch_one(db)
        .await?;
    Ok(row.yes)
}

/// Argon2 on a blocking thread. The permit travels with the work: a client that goes away
/// drops this future, but not the computation, which must keep counting against the limit.
async fn hashing<T: Send + 'static>(
    app: &App,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Fail> {
    let permit = app.hashing.clone().acquire_owned().await?;
    Ok(tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await?)
}

pub async fn hash_password(app: &App, password: String) -> Result<String, Fail> {
    let hash = hashing(app, move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
    })
    .await?
    .map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    Ok(hash)
}

/// Returns the `Set-Cookie` value of a new session, or `None` for a wrong name or password.
pub async fn login(app: &App, username: &str, password: String) -> Result<Option<String>, Fail> {
    let user = sqlx::query!(
        r#"SELECT id AS "id!", password_hash FROM users WHERE username = ?"#,
        username
    )
    .fetch_optional(&app.db)
    .await?;
    // An unknown user costs the same one verification as a wrong password.
    let decoy = app
        .decoy_hash
        .get_or_try_init(|| hash_password(app, "no such user".into()))
        .await?;
    let (id, hash) = match user {
        Some(u) => (Some(u.id), u.password_hash),
        None => (None, decoy.clone()),
    };
    let right = hashing(app, move || {
        Argon2::default()
            .verify_password(password.as_bytes(), hash.as_str())
            .is_ok()
    })
    .await?;
    match id {
        Some(id) if right => Ok(Some(new_session(app, id).await?)),
        _ => Ok(None),
    }
}

async fn new_session(app: &App, user_id: i64) -> Result<String, Fail> {
    let token = random_token("mgs")?;
    let hash = hash_token(&token);
    let time = now();
    let expires = time + SESSION_SECS;
    sqlx::query!("DELETE FROM sessions WHERE expires_at < ?", time)
        .execute(&app.db)
        .await?;
    sqlx::query!(
        "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)",
        hash,
        user_id,
        expires
    )
    .execute(&app.db)
    .await?;
    Ok(cookie(&token, SESSION_SECS))
}

/// The session token of the request's cookie.
fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value)
}

pub async fn session_valid(app: &App, session_hash: &str) -> Result<bool, sqlx::Error> {
    let time = now();
    let found = sqlx::query!(
        r#"SELECT user_id AS "user_id!" FROM sessions WHERE token_hash = ? AND expires_at >= ?"#,
        session_hash,
        time
    )
    .fetch_optional(&app.db)
    .await?;
    Ok(found.is_some())
}

/// Ends the session the request came with, so that logging in again leaves none behind.
pub async fn end_session(app: &App, headers: &HeaderMap) -> Result<(), sqlx::Error> {
    if let Some(token) = session_token(headers) {
        let hash = hash_token(token);
        sqlx::query!("DELETE FROM sessions WHERE token_hash = ?", hash)
            .execute(&app.db)
            .await?;
    }
    Ok(())
}

pub fn cookie(value: &str, max_age: i64) -> String {
    format!("{COOKIE}={value}; Path=/; Max-Age={max_age}; HttpOnly; Secure; SameSite=Lax")
}

/// A logged-in admin, the only role until Phase 3. A UI handler without this is public.
pub struct Admin {
    pub session_hash: String,
}

/// Sends a browser without a session to the login page, with the status a client expects.
pub struct LoginRequired;

impl IntoResponse for LoginRequired {
    fn into_response(self) -> Response {
        let page = r#"<!doctype html><meta http-equiv="refresh" content="0;url=/login"><a href="/login">Log in</a>"#;
        (StatusCode::UNAUTHORIZED, Html(page)).into_response()
    }
}

impl FromRequestParts<App> for Admin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Response> {
        let Some(token) = session_token(&parts.headers) else {
            return Err(LoginRequired.into_response());
        };
        let session_hash = hash_token(token);
        let valid = session_valid(app, &session_hash)
            .await
            .map_err(|e| Fail::from(e).into_response())?;
        if valid {
            Ok(Admin { session_hash })
        } else {
            Err(LoginRequired.into_response())
        }
    }
}

/// An authenticated, unrevoked runner that speaks a supported protocol version.
pub struct Runner {
    pub id: i64,
}

impl FromRequestParts<App> for Runner {
    type Rejection = Fail;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Fail> {
        let refused = Fail::Status(StatusCode::UNAUTHORIZED, "unknown or revoked runner");
        let Some(credential) = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        else {
            return Err(refused);
        };
        let hash = hash_token(credential);
        let version = version(&parts.headers);
        let time = now();
        // The version is recorded even when refused, so the UI can show "outdated".
        let row = sqlx::query!(
            r#"UPDATE runners SET last_seen = ?, protocol = ?
               WHERE credential_hash = ? AND revoked = 0 RETURNING id AS "id!""#,
            time,
            version,
            hash
        )
        .fetch_optional(&app.db)
        .await?;
        let Some(row) = row else {
            return Err(refused);
        };
        check_version(version)?;
        Ok(Runner { id: row.id })
    }
}

pub fn version(headers: &axum::http::HeaderMap) -> u32 {
    headers
        .get(protocol::VERSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

pub fn check_version(version: u32) -> Result<(), Fail> {
    if protocol::supported(version) {
        Ok(())
    } else {
        Err(Fail::Status(
            StatusCode::UPGRADE_REQUIRED,
            "unsupported runner protocol version: upgrade the server first, then the runner",
        ))
    }
}
