//! Your own sessions: where you are signed in, and ending them. The SQL on what a session
//! records about itself is here. A session is named by its random `public_id`; the token and
//! its hash never leave the server.

use super::auth::{self, Caller};
use super::db::{self, Access};
use super::{App, Fail, audit, now};
use axum::Extension;
use axum::extract::{Json, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

/// A session's last-seen time is written at most this often.
pub const TOUCH_SECS: i64 = 60;
/// Longest user agent kept, in bytes. Browsers send about 120.
const MAX_AGENT: usize = 200;
const MAX_LISTED: i64 = 50;
const ID_LEN: usize = 32;

/// What a new session records of the client that made it.
#[derive(Default)]
pub struct Client {
    pub user_agent: String,
    pub address: String,
}

impl Client {
    pub fn new(headers: &HeaderMap, address: String) -> Self {
        let raw = headers
            .get(header::USER_AGENT)
            .map_or(&[][..], |v| v.as_bytes());
        Client {
            user_agent: clip_agent(raw),
            address,
        }
    }
}

/// Text from a client, kept short and free of control characters. Cut at a character, never
/// inside one. The UI shows it as text only, and parses it for a browser name from a fixed list.
pub fn clip_agent(raw: &[u8]) -> String {
    let mut out = String::new();
    for c in String::from_utf8_lossy(raw)
        .chars()
        .filter(|c| !c.is_control())
    {
        if out.len() + c.len_utf8() > MAX_AGENT {
            break;
        }
        out.push(c);
    }
    out
}

/// Called with every request of the session. It writes only when the stored time is a minute
/// old, and the guard in the statement keeps simultaneous requests to one write.
pub async fn touch(app: &App, session_hash: &str, last_seen_at: i64, time: i64) {
    if time - last_seen_at < TOUCH_SECS {
        return;
    }
    let done = db::sessions::touch(&app.store, session_hash, time, TOUCH_SECS).await;
    if let Err(error) = done {
        tracing::warn!(error = %error, "could not record the time a session was last used");
    }
}

#[derive(Serialize)]
pub struct SessionRow {
    /// The session's public id, for ending it. Not the token, and not derived from it.
    id: String,
    current: bool,
    user_agent: String,
    address: String,
    created_at: i64,
    last_seen_at: i64,
    expires_at: i64,
}

/// Your sessions that have not ended, this one first.
pub async fn list(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Vec<SessionRow>>, Fail> {
    let time = now();
    let rows = db::sessions::list_own(
        &app.store,
        &Access::of(&user),
        &user.session_hash,
        time,
        MAX_LISTED,
    )
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| SessionRow {
                id: r.id,
                current: r.current,
                user_agent: r.user_agent,
                address: r.address,
                created_at: r.created_at,
                last_seen_at: r.last_seen_at,
                expires_at: r.expires_at,
            })
            .collect(),
    ))
}

#[derive(Serialize)]
pub struct SignIn {
    provider: String,
    /// The verified address the provider gave at the last sign-in, if it gave one.
    email: String,
    last_login_at: i64,
}

/// The single sign-on providers linked to the caller, for the account page. Only their own.
pub async fn sign_ins(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Vec<SignIn>>, Fail> {
    let rows = db::sso::own_sign_ins(&app.store, &Access::of(&user)).await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| SignIn {
                provider: r.provider,
                email: r.email,
                last_login_at: r.last_login_at,
            })
            .collect(),
    ))
}

/// Ends one of your sessions. An id that is not yours answers as one that does not exist.
/// Ending this one is logging out.
pub async fn revoke(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<String>,
) -> Result<Response, Fail> {
    let unknown = || Fail::Status(StatusCode::NOT_FOUND, "not found");
    let lower_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if id.len() != ID_LEN || !id.bytes().all(lower_hex) {
        return Err(unknown());
    }
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let current = db::sessions::revoke_own(&tx, &access, &id, &user.session_hash)
        .await?
        .ok_or_else(unknown)?;
    let detail = format!(
        "{} {}",
        if current { "this session" } else { "session" },
        &id[..8]
    );
    let target = audit::user(user.id);
    audit::record(&tx, audit::by(&user), "session_revoked", target, &detail).await?;
    tx.commit().await?;
    if current {
        let cookie = auth::cookie("", 0);
        return Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Serialize)]
pub struct Revoked {
    revoked: u64,
}

/// Ends every session of yours but this one.
pub async fn revoke_others(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Revoked>, Fail> {
    let tx = app.store.begin().await?;
    let revoked = db::sessions::revoke_others(&tx, &Access::of(&user), &user.session_hash).await?;
    if revoked > 0 {
        let target = audit::user(user.id);
        let detail = format!("{revoked} sessions");
        audit::record(
            &tx,
            audit::by(&user),
            "sessions_revoked_others",
            target,
            &detail,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Json(Revoked { revoked }))
}
