//! Passwords, tokens, sessions, and the one place that decides who may call what.

use super::{App, Fail, now};
use crate::protocol;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use aws_lc_rs::{digest, rand};
use axum::RequestExt;
use axum::extract::{RawPathParams, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Mutex;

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
pub async fn login(
    app: &App,
    username: &str,
    password: String,
) -> Result<Option<(i64, String)>, Fail> {
    // A disabled user is as unknown as a name nobody has: same work, same answer.
    let user = sqlx::query!(
        r#"SELECT id AS "id!", password_hash FROM users WHERE username = ? AND disabled = 0"#,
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
    let checked = hash.clone();
    let right = verify(app, password, hash).await?;
    match id {
        Some(id) if right => Ok(new_session(app, id, &checked).await?.map(|c| (id, c))),
        _ => Ok(None),
    }
}

pub async fn verify(app: &App, password: String, hash: String) -> Result<bool, Fail> {
    hashing(app, move || {
        Argon2::default()
            .verify_password(password.as_bytes(), hash.as_str())
            .is_ok()
    })
    .await
}

/// `None` if the user was disabled or got another password since `password_hash` was read.
pub async fn new_session(
    app: &App,
    user_id: i64,
    password_hash: &str,
) -> Result<Option<String>, Fail> {
    let token = random_token("mgs")?;
    let hash = hash_token(&token);
    let time = now();
    let expires = time + SESSION_SECS;
    sqlx::query!("DELETE FROM sessions WHERE expires_at < ?", time)
        .execute(&app.db)
        .await?;
    let made = sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at)
         SELECT ?, id, ? FROM users WHERE id = ? AND password_hash = ? AND disabled = 0",
    )
    .bind(hash)
    .bind(expires)
    .bind(user_id)
    .bind(password_hash)
    .execute(&app.db)
    .await?;
    Ok((made.rows_affected() == 1).then(|| cookie(&token, SESSION_SECS)))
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

/// What a user may do in one project. `Admin` is the instance-wide flag and passes all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Operator,
    Maintainer,
    Admin,
}

impl Role {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "viewer" => Some(Role::Viewer),
            "operator" => Some(Role::Operator),
            "maintainer" => Some(Role::Maintainer),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }
}

/// What a route asks of its caller. Every route in `routes()` names one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Public,
    /// A runner credential. A user's session is no use here.
    Runner,
    /// Any signed-in user.
    User,
    Admin,
    /// At least this role in the project `{id}`.
    Project(Role),
    /// At least this role in the project of the run `{id}`.
    Run(Role),
}

/// A signed-in, enabled user. Looked up on every request, so nothing about it goes stale.
#[derive(Clone, Serialize)]
pub struct Caller {
    pub id: i64,
    pub username: String,
    pub admin: bool,
    #[serde(skip)]
    pub session_hash: String,
}

/// Proof that the caller may act on this project.
#[derive(Clone, Copy)]
pub struct ProjectAccess {
    pub project_id: i64,
    pub role: Role,
}

/// Proof that the caller may act on this run.
#[derive(Clone, Copy)]
pub struct RunAccess {
    pub run_id: i64,
    pub role: Role,
}

/// An authenticated, unrevoked runner that speaks a supported protocol version.
#[derive(Clone, Copy)]
pub struct Runner {
    pub id: i64,
}

async fn session_user(app: &App, session_hash: String) -> Result<Option<Caller>, sqlx::Error> {
    let time = now();
    let row = sqlx::query!(
        r#"SELECT u.id AS "id!", u.username, u.is_admin AS "admin!: bool"
           FROM sessions s JOIN users u ON u.id = s.user_id
           WHERE s.token_hash = ? AND s.expires_at >= ? AND u.disabled = 0"#,
        session_hash,
        time
    )
    .fetch_optional(&app.db)
    .await?;
    Ok(row.map(|u| Caller {
        id: u.id,
        username: u.username,
        admin: u.admin,
        session_hash,
    }))
}

/// Who sent the request, if it carries a live session.
pub async fn caller(app: &App, headers: &HeaderMap) -> Result<Option<Caller>, sqlx::Error> {
    match session_token(headers) {
        Some(token) => session_user(app, hash_token(token)).await,
        None => Ok(None),
    }
}

/// A project that does not exist and one the caller is no member of answer the same.
fn check(role: Option<String>, min: Role) -> Result<Role, Fail> {
    let Some(role) = role.as_deref().and_then(Role::parse) else {
        return Err(Fail::Status(StatusCode::NOT_FOUND, "not found"));
    };
    if role < min {
        return Err(refused());
    }
    Ok(role)
}

fn refused() -> Fail {
    Fail::Status(StatusCode::FORBIDDEN, "you do not have permission for this")
}

async fn project_access(
    app: &App,
    user: &Caller,
    id: i64,
    min: Role,
) -> Result<ProjectAccess, Fail> {
    let row = sqlx::query!(
        r#"SELECT CASE WHEN ?1 THEN 'admin'
                  ELSE (SELECT role FROM members WHERE project_id = p.id AND user_id = ?2)
                  END AS "role?: String"
           FROM projects p WHERE p.id = ?3"#,
        user.admin,
        user.id,
        id
    )
    .fetch_optional(&app.db)
    .await?;
    let role = check(row.and_then(|r| r.role), min)?;
    Ok(ProjectAccess {
        project_id: id,
        role,
    })
}

async fn run_access(app: &App, user: &Caller, id: i64, min: Role) -> Result<RunAccess, Fail> {
    let row = sqlx::query!(
        r#"SELECT CASE WHEN ?1 THEN 'admin'
                  ELSE (SELECT role FROM members m
                        WHERE m.project_id = r.project_id AND m.user_id = ?2)
                  END AS "role?: String"
           FROM runs r WHERE r.id = ?3"#,
        user.admin,
        user.id,
        id
    )
    .fetch_optional(&app.db)
    .await?;
    let role = check(row.and_then(|r| r.role), min)?;
    Ok(RunAccess { run_id: id, role })
}

/// Whether the session may still read this run. The log stream asks again as it goes.
pub async fn still_reads(app: &App, session_hash: &str, run_id: i64) -> bool {
    let Ok(Some(user)) = session_user(app, session_hash.to_owned()).await else {
        return false;
    };
    run_access(app, &user, run_id, Role::Viewer).await.is_ok()
}

async fn runner(app: &App, headers: &HeaderMap) -> Result<Runner, Fail> {
    let unknown = Fail::Status(StatusCode::UNAUTHORIZED, "unknown or revoked runner");
    let Some(credential) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return Err(unknown);
    };
    let hash = hash_token(credential);
    let version = version(headers);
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
        return Err(unknown);
    };
    check_version(version)?;
    Ok(Runner { id: row.id })
}

/// Lets the request through, with what was proven about it in its extensions, or answers.
/// Handlers take those values; one that asks for a proof its route does not give is a 500.
async fn admit(app: &App, need: Need, request: &mut Request) -> Result<(), Fail> {
    if need == Need::Public {
        return Ok(());
    }
    if need == Need::Runner {
        let runner = runner(app, request.headers()).await?;
        request.extensions_mut().insert(runner);
        return Ok(());
    }
    let Some(user) = caller(app, request.headers()).await? else {
        return Err(Fail::Status(StatusCode::UNAUTHORIZED, "log in first"));
    };
    // The `{id}` of the path. Anything but a number names nothing.
    let id = match need {
        Need::Project(_) | Need::Run(_) => request
            .extract_parts::<RawPathParams>()
            .await
            .ok()
            .and_then(|p| p.iter().find(|(k, _)| *k == "id")?.1.parse().ok())
            .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?,
        _ => 0,
    };
    match need {
        Need::Admin if !user.admin => return Err(refused()),
        Need::Project(min) => {
            let access = project_access(app, &user, id, min).await?;
            request.extensions_mut().insert(access);
        }
        Need::Run(min) => {
            let access = run_access(app, &user, id, min).await?;
            request.extensions_mut().insert(access);
        }
        _ => {}
    }
    request.extensions_mut().insert(user);
    Ok(())
}

pub async fn authorize(
    State((app, need)): State<(App, Need)>,
    mut request: Request,
    next: Next,
) -> Response {
    // The body arrives at the client's pace. Take it all first, so that the check below is
    // about now and not about when the headers came.
    if !matches!(need, Need::Public | Need::Runner) {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, 64 * 1024).await else {
            return Fail::Status(StatusCode::PAYLOAD_TOO_LARGE, "body too large").into_response();
        };
        request = Request::from_parts(parts, bytes.into());
    }
    match admit(&app, need, &mut request).await {
        Ok(()) => next.run(request).await,
        Err(fail) => {
            if let Fail::Status(code, _) = fail
                && code != StatusCode::UNAUTHORIZED
            {
                tracing::info!(code = code.as_u16(), ?need, "request refused");
            }
            fail.into_response()
        }
    }
}

/// Failed logins per account and per address. A success is forgiven.
// ponytail: in memory, so a restart clears it, and behind a proxy every client shares its address.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<String, (u32, i64)>>);

const WINDOW_SECS: i64 = 600;
const PER_ACCOUNT: u32 = 10;
const PER_ADDRESS: u32 = 50;
const MAX_KEYS: usize = 10_000;

fn keys(account: &str, address: &str) -> [(String, u32); 2] {
    let account: String = account.to_lowercase().chars().take(64).collect();
    // One IPv6 customer holds a whole /64.
    let address = match address.parse::<std::net::Ipv6Addr>() {
        Ok(ip) if ip.to_ipv4_mapped().is_none() => {
            let s = ip.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        _ => address.to_owned(),
    };
    [
        (format!("a:{account}"), PER_ACCOUNT),
        (format!("p:{address}"), PER_ADDRESS),
    ]
}

impl Limiter {
    /// Counts an attempt, before any password is checked so that parallel requests cannot
    /// slip past. `Err` carries the seconds to wait.
    pub fn attempt(&self, account: &str, address: &str, now: i64) -> Result<(), i64> {
        let Ok(mut map) = self.0.lock() else {
            return Err(WINDOW_SECS);
        };
        if map.len() >= MAX_KEYS {
            map.retain(|_, (_, start)| now - *start < WINDOW_SECS);
        }
        let keys = keys(account, address);
        for (key, limit) in &keys {
            if let Some((count, start)) = map.get(key)
                && now - start < WINDOW_SECS
                && count >= limit
            {
                return Err(start + WINDOW_SECS - now);
            }
        }
        for (key, _) in keys {
            // Full: forget the least tried, so that sprayed names go first and a
            // guessed account stays counted.
            if map.len() >= MAX_KEYS
                && !map.contains_key(&key)
                && let Some(least) = map.iter().min_by_key(|(_, v)| **v).map(|(k, _)| k.clone())
            {
                map.remove(&least);
            }
            let entry = map.entry(key).or_insert((0, now));
            if now - entry.1 >= WINDOW_SECS {
                *entry = (0, now);
            }
            entry.0 += 1;
        }
        Ok(())
    }

    pub fn forgive(&self, account: &str, address: &str) {
        let [(account, _), (address, _)] = keys(account, address);
        if let Ok(mut map) = self.0.lock() {
            map.remove(&account);
            if let Some(entry) = map.get_mut(&address) {
                entry.0 = entry.0.saturating_sub(1);
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_logins_are_counted_per_account_and_address() {
        let limiter = Limiter::default();
        for _ in 0..PER_ACCOUNT {
            assert_eq!(limiter.attempt("Bob", "1", 100), Ok(()));
        }
        assert_eq!(limiter.attempt("bob", "2", 160), Err(540));
        assert_eq!(limiter.attempt("alice", "1", 160), Ok(()));
        assert_eq!(limiter.attempt("bob", "2", 700), Ok(()));
        limiter.forgive("bob", "2");
        for name in 0..PER_ADDRESS {
            assert_eq!(limiter.attempt(&name.to_string(), "3", 700), Ok(()));
        }
        assert!(limiter.attempt("carol", "3", 700).is_err());
    }
}
