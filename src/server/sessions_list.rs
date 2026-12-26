//! Sessions: where a person is signed in, and ending it. A user does this with their own, an
//! admin with anyone's (the route table says which). A session is named by its random
//! `public_id`; the token and its hash never leave the server.

use super::audit::{self, Actor, Entry, Subject};
use super::auth::{self, Caller, still_admin};
use super::db::{self, Access};
use super::{App, Fail, now};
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
    /// Where `address` is, looked up now.
    location: Option<String>,
    /// The single sign-on provider it was made through. `null`: a password.
    provider: Option<String>,
    created_at: i64,
    last_seen_at: i64,
    expires_at: i64,
}

impl SessionRow {
    fn new(app: &App, r: db::sessions::Listed) -> Self {
        SessionRow {
            location: app.geoip.location(&r.address),
            id: r.id,
            current: r.current,
            user_agent: r.user_agent,
            address: r.address,
            provider: r.provider,
            created_at: r.created_at,
            last_seen_at: r.last_seen_at,
            expires_at: r.expires_at,
        }
    }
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
        rows.into_iter().map(|r| SessionRow::new(&app, r)).collect(),
    ))
}

/// The sessions of one user that have not ended, for an admin. Their own is marked.
pub async fn list_of(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(user_id): Path<i64>,
) -> Result<Json<Vec<SessionRow>>, Fail> {
    let access = Access::of(&by);
    db::users::flags(&app.store, &access, user_id)
        .await?
        .ok_or_else(unknown)?;
    let rows = db::sessions::list_for_user(
        &app.store,
        &access,
        user_id,
        &by.session_hash,
        now(),
        MAX_LISTED,
    )
    .await?;
    Ok(Json(
        rows.into_iter().map(|r| SessionRow::new(&app, r)).collect(),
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

fn unknown() -> Fail {
    Fail::Status(StatusCode::NOT_FOUND, "not found")
}

/// The public id of a path, if it has the shape of one.
fn public_id(id: &str) -> Result<&str, Fail> {
    let lower_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if id.len() != ID_LEN || !id.bytes().all(lower_hex) {
        return Err(unknown());
    }
    Ok(id)
}

/// The answer of an ending that took the caller's own session with it: the cookie goes too.
fn signed_out(body: impl IntoResponse) -> Response {
    ([(header::SET_COOKIE, auth::cookie("", 0))], body).into_response()
}

/// Ends one of your sessions. An id that is not yours answers as one that does not exist.
/// Ending this one is logging out.
pub async fn revoke(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<String>,
) -> Result<Response, Fail> {
    let id = public_id(&id)?;
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let current = db::sessions::revoke_own(&tx, &access, id, &user.session_hash)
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
        return Ok(signed_out(StatusCode::NO_CONTENT));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// An admin ends one session of a user. The id is looked for among that user's only, so
/// another's session cannot be ended through this address. Their own current one is logout.
pub async fn revoke_of(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path((user_id, id)): Path<(i64, String)>,
) -> Result<Response, Fail> {
    let id = public_id(&id)?;
    let access = Access::of(&by);
    let tx = app.store.begin().await?;
    still_admin(&tx, &by).await?;
    let current = db::sessions::revoke_for_user(&tx, &access, user_id, id, &by.session_hash)
        .await?
        .ok_or_else(unknown)?;
    let name = db::audit::names::user_name(&tx, user_id)
        .await?
        .unwrap_or_default();
    let entry = Entry::new("session.revoked", Actor::user(&by))
        .target(Subject::user(user_id, &name))
        .note(&format!("session {}", &id[..8]));
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    if current {
        return Ok(signed_out(StatusCode::NO_CONTENT));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Serialize)]
pub struct Revoked {
    revoked: u64,
}

/// An admin ends every session of a user. When that is the admin, they are signed out too.
/// API tokens are not sessions and stay.
pub async fn revoke_all_of(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(user_id): Path<i64>,
) -> Result<Response, Fail> {
    let access = Access::of(&by);
    let tx = app.store.begin().await?;
    still_admin(&tx, &by).await?;
    db::users::flags(&tx, &access, user_id)
        .await?
        .ok_or_else(unknown)?;
    let revoked = db::sessions::end_for_user(&tx, &access, user_id).await?;
    if revoked > 0 {
        let name = db::audit::names::user_name(&tx, user_id)
            .await?
            .unwrap_or_default();
        let entry = Entry::new("session.all_revoked", Actor::user(&by))
            .target(Subject::user(user_id, &name))
            .note(&format!("{revoked} sessions"));
        audit::change(&tx, entry).await?;
    }
    tx.commit().await?;
    let body = Json(Revoked { revoked });
    if user_id == by.id {
        return Ok(signed_out(body));
    }
    Ok(body.into_response())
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
