//! Passwords, tokens, sessions, and the one place that decides who may call what.

use super::db::{self, Access};
use super::sessions_list::{self, Client};
use super::tokens::{self, TokenUse, Via};
use super::{App, Fail, now};
use crate::protocol;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use aws_lc_rs::rand;
use axum::RequestExt;
use axum::extract::{MatchedPath, RawPathParams, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;

pub const SESSION_SECS: i64 = 12 * 60 * 60;
const COOKIE: &str = "flowgrid_session";

/// The `password_hash` of an account that signs in through SSO. It is not an Argon2 hash, so
/// no password verifies against it.
pub const NO_PASSWORD: &str = "!";

/// Whether this stored hash is one a password can be checked against.
pub fn has_password(hash: &str) -> bool {
    hash.starts_with("$argon2")
}

/// A random token with a prefix that secret scanners can recognise.
pub fn random_token(prefix: &str) -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes).map_err(|_| anyhow::anyhow!("no randomness"))?;
    Ok(format!("{prefix}_{}", crate::hash::hex(&bytes)))
}

/// Tokens are random and long, so one SHA-256 is enough. Only the hash is stored.
pub fn hash_token(token: &str) -> String {
    crate::hash::sha256_hex(token.as_bytes())
}

pub async fn has_users(store: &db::Db) -> anyhow::Result<bool> {
    Ok(db::users::exists(store).await?)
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

/// Returns the `Set-Cookie` value of a new session, or `None` for a wrong address or password.
pub async fn login(
    app: &App,
    email: &str,
    password: String,
    client: &Client,
) -> Result<Option<(i64, String)>, Fail> {
    // A disabled user is as unknown as an address nobody has: same work, same answer.
    let user = db::users::login_by_email(&app.store, email).await?;
    // An unknown user costs the same one verification as a wrong password. So does an account
    // with no password: that it exists is not for a stranger to learn.
    let decoy = app
        .decoy_hash
        .get_or_try_init(|| hash_password(app, "no such user".into()))
        .await?;
    let (id, hash) = match user {
        Some(u) if has_password(&u.password_hash) => (Some(u.id), u.password_hash),
        _ => (None, decoy.clone()),
    };
    let checked = hash.clone();
    let right = verify(app, password, hash).await?;
    match id {
        Some(id) if right => Ok(new_session(app, id, &checked, client)
            .await?
            .map(|c| (id, c))),
        _ => Ok(None),
    }
}

#[cfg(test)]
thread_local! {
    /// For tests: the hashes `verify` was asked to check, in order, on this thread.
    pub static VERIFIED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub async fn verify(app: &App, password: String, hash: String) -> Result<bool, Fail> {
    #[cfg(test)]
    VERIFIED.with(|v| v.borrow_mut().push(hash.clone()));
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
    client: &Client,
) -> Result<Option<String>, Fail> {
    new_session_with(app, user_id, password_hash, client, None).await
}

/// What the sealed ID token of a session is bound to, so that a blob cannot be moved to
/// another session's row.
pub fn id_token_purpose(session_hash: &str) -> String {
    format!("sso:id_token:{session_hash}")
}

/// The same, for a session made by SSO: the provider, and the ID token that its logout asks
/// for, kept sealed.
pub async fn new_session_with(
    app: &App,
    user_id: i64,
    password_hash: &str,
    client: &Client,
    sso: Option<(i64, &str)>,
) -> Result<Option<String>, Fail> {
    let token = random_token("fgs")?;
    let hash = hash_token(&token);
    let time = now();
    let expires = time + SESSION_SECS;
    let provider = sso.map(|(provider, _)| provider);
    let id_token = match sso {
        Some((_, plain)) => Some(app.key.seal(&id_token_purpose(&hash), plain.as_bytes())?),
        None => None,
    };
    let new = db::sessions::NewSession {
        token_hash: &hash,
        user_id,
        password_hash,
        now: time,
        expires_at: expires,
        user_agent: &client.user_agent,
        address: &client.address,
        sso_provider: provider,
        id_token: id_token.as_deref(),
    };
    let made = db::sessions::create(&app.store, &new).await?;
    Ok(made.then(|| cookie(&token, SESSION_SECS)))
}

/// The value of the request's cookie `name`.
pub fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, value)| value)
}

/// The session token of the request's cookie.
fn session_token(headers: &HeaderMap) -> Option<&str> {
    cookie_value(headers, COOKIE)
}

/// Ends the session the request came with, so that logging in again leaves none behind.
pub async fn end_session(app: &App, headers: &HeaderMap) -> Result<(), db::Error> {
    if let Some(token) = session_token(headers) {
        db::sessions::end(&app.store, &hash_token(token)).await?;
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
    /// The metrics token, or an admin's session. 404 while there is no token.
    Metrics,
    /// An API token and nothing else: a session is not looked at.
    Mcp,
}

/// A signed-in, enabled user. Looked up on every request, so nothing about it goes stale.
#[derive(Clone, Serialize)]
pub struct Caller {
    pub id: i64,
    pub email: String,
    pub admin: bool,
    /// Whether a password can sign this account in. SSO accounts have none.
    pub password: bool,
    /// The single sign-on provider this session was made through, if any.
    pub sso_provider: Option<String>,
    #[serde(skip)]
    pub session_hash: String,
    /// How this request proved who it is: the one place to ask.
    #[serde(skip)]
    pub via: Via,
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

/// `touch`: the request is the user's own, so the session counts as used just now.
async fn session_user(
    app: &App,
    session_hash: String,
    touch: bool,
) -> Result<Option<Caller>, db::Error> {
    let time = now();
    let row = db::sessions::by_token(&app.store, &session_hash, time).await?;
    if let Some(u) = &row
        && touch
    {
        sessions_list::touch(app, &session_hash, u.last_seen_at, time).await;
    }
    Ok(row.map(|u| Caller {
        id: u.id,
        email: u.email,
        admin: u.admin,
        password: u.password,
        sso_provider: u.sso_provider,
        session_hash,
        via: Via::Session,
    }))
}

/// Who sent the request, if it carries a live session.
pub async fn caller(app: &App, headers: &HeaderMap) -> Result<Option<Caller>, db::Error> {
    match session_token(headers) {
        Some(token) => session_user(app, hash_token(token), true).await,
        None => Ok(None),
    }
}

/// Asked again inside the transaction of an admin's change: the flag the gate saw may be gone by
/// now. A change that is refused here is not done, and so not written to the audit log.
pub async fn still_admin(tx: &db::Tx, by: &Caller) -> Result<(), Fail> {
    if db::users::session_is_admin(tx, &by.session_hash).await? {
        Ok(())
    } else {
        Err(Fail::Status(StatusCode::UNAUTHORIZED, "log in first"))
    }
}

/// A project that does not exist and one the caller is no member of answer the same.
fn check(role: Option<Role>, min: Role) -> Result<Role, Fail> {
    let Some(role) = role else {
        return Err(Fail::Status(StatusCode::NOT_FOUND, "not found"));
    };
    if role < min {
        return Err(refused());
    }
    Ok(role)
}

pub fn refused() -> Fail {
    Fail::Status(StatusCode::FORBIDDEN, "you do not have permission for this")
}

pub(super) async fn project_access(
    app: &App,
    user: &Caller,
    id: i64,
    min: Role,
) -> Result<ProjectAccess, Fail> {
    // A token sees the project as far as its scope and project list go, and a project outside
    // its list as one that does not exist: the repository knows that, the gate only compares.
    let role = db::projects::role(&app.store, &Access::of(user), id).await?;
    let role = check(role, min)?;
    Ok(ProjectAccess {
        project_id: id,
        role,
    })
}

pub(super) async fn run_access(
    app: &App,
    user: &Caller,
    id: i64,
    min: Role,
) -> Result<RunAccess, Fail> {
    let role = db::projects::run_role(&app.store, &Access::of(user), id).await?;
    let role = check(role, min)?;
    Ok(RunAccess { run_id: id, role })
}

/// Whether the session may still read this run. The log stream asks again as it goes.
pub async fn still_reads(app: &App, session_hash: &str, run_id: i64) -> bool {
    // An open stream is not the user at work: it does not count as use.
    let Ok(Some(user)) = session_user(app, session_hash.to_owned(), false).await else {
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
    let Some(id) = db::sessions::runner_seen(&app.store, &hash, version, time).await? else {
        return Err(unknown);
    };
    check_version(version)?;
    Ok(Runner { id })
}

/// The `{id}` of the path. Anything but a number names nothing.
async fn path_id(request: &mut Request) -> Option<i64> {
    request
        .extract_parts::<RawPathParams>()
        .await
        .ok()
        .and_then(|p| p.iter().find(|(k, _)| *k == "id")?.1.parse().ok())
}

/// Lets the request through, with what was proven about it in its extensions, or answers.
/// Handlers take those values; one that asks for a proof its route does not give is a 500.
async fn admit(app: &App, need: Need, usage: TokenUse, request: &mut Request) -> Result<(), Fail> {
    // A token of ours in the request. What the log may say of it is kept with the request.
    let bearer = tokens::bearer(request.headers()).map(|t| tokens::Secret::new(t.to_owned()));
    let address = request
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map_or_else(|| "unknown".to_owned(), |c| c.0.ip().to_string());
    if let Some(token) = &bearer {
        let seen = tokens::presented(token, address.clone());
        request.extensions_mut().insert(seen);
    }
    // The metrics endpoint has a bearer of its own (an operator-set secret, not one of our API tokens).
    if need == Need::Metrics {
        return super::metrics::admit(app, request.headers()).await;
    }
    if need == Need::Public {
        // The origin check is lifted for a request with a token, because it holds no ambient
        // credential. A public route that changes something looks at no token, so a token there is
        // a request that is neither kind: refused, and the two are never mixed up.
        let safe = matches!(*request.method(), Method::GET | Method::HEAD);
        if bearer.is_some() && !safe {
            return Err(Fail::Coded(
                StatusCode::FORBIDDEN,
                "token_not_allowed",
                "An API token cannot be used for this request.",
            ));
        }
        return Ok(());
    }
    if need == Need::Runner {
        let runner = runner(app, request.headers()).await?;
        request.extensions_mut().insert(runner);
        return Ok(());
    }
    if need == Need::Mcp && bearer.is_none() {
        return Err(Fail::Status(
            StatusCode::UNAUTHORIZED,
            "an API token is needed here",
        ));
    }
    // A request with an API token is judged by the token alone. Its session cookie, if it has
    // one, is not looked at, and a bad token is not a reason to try the cookie.
    let user = if let Some(token) = &bearer {
        let (user, rate) = tokens::authenticate(app, token, &address, usage).await?;
        request.extensions_mut().insert(rate);
        user
    } else {
        caller(app, request.headers())
            .await?
            .ok_or(Fail::Status(StatusCode::UNAUTHORIZED, "log in first"))?
    };
    // Before the checks below, so that a refusal can say who was refused: by session or by token.
    request.extensions_mut().insert(user.clone());
    // The `{id}` of the path. Anything but a number names nothing.
    let id = match need {
        Need::Project(_) | Need::Run(_) => path_id(request)
            .await
            .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?,
        _ => 0,
    };
    match need {
        // Admin work is for a person with a session. A token never does it, even an admin's and
        // whatever the route table declares: it is a second lock, not the only one.
        Need::Admin if matches!(user.via, Via::Token(_)) => {
            return Err(Fail::Coded(
                StatusCode::FORBIDDEN,
                "token_not_allowed",
                "An API token cannot be used for this request.",
            ));
        }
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
    Ok(())
}

pub async fn authorize(
    State((app, need, usage)): State<(App, Need, TokenUse)>,
    mut request: Request,
    next: Next,
) -> Response {
    // The body arrives at the client's pace. Take it all first, so that the check below is
    // about now and not about when the headers came. `guard` gave it a deadline, so a client
    // that sends it a byte at a time is let go: this runs before anybody is known.
    if !matches!(need, Need::Public | Need::Runner) {
        let (parts, body) = request.into_parts();
        let bytes = match axum::body::to_bytes(body, 64 * 1024).await {
            Ok(bytes) => bytes,
            Err(e) if super::edge::timed_out(&e) => {
                return Fail::Status(
                    StatusCode::REQUEST_TIMEOUT,
                    "the request body took too long",
                )
                .into_response();
            }
            Err(_) => {
                return Fail::Status(StatusCode::PAYLOAD_TOO_LARGE, "body too large")
                    .into_response();
            }
        };
        request = Request::from_parts(parts, bytes.into());
    }
    match admit(&app, need, usage, &mut request).await {
        Ok(()) => {
            let rate = request.extensions().get::<tokens::Rate>().copied();
            let mut response = next.run(request).await;
            if let Some(rate) = rate {
                rate.apply(response.headers_mut());
            }
            response
        }
        Err(fail) => {
            match &fail {
                Fail::Status(code, _) if *code != StatusCode::UNAUTHORIZED => {
                    tracing::info!(code = code.as_u16(), ?need, "request refused");
                    if matches!(*code, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) {
                        // The route as declared, never the path as typed: no id or name of a
                        // stranger's choosing reaches the log.
                        let route = request
                            .extensions()
                            .get::<MatchedPath>()
                            .map_or_else(|| "?".to_owned(), |m| m.as_str().to_owned());
                        let id = path_id(&mut request).await;
                        // Who the request proved to be, by session or by API token. A request that
                        // proved nobody (a bad token, no session) is a 401 and never gets here.
                        let user = request.extensions().get::<Caller>().cloned();
                        let method = request.method().clone();
                        super::audit::events::denied(&app, need, &method, &route, user, id, *code)
                            .await;
                    }
                }
                // A token that is refused, other than as a bad token: the log says which.
                Fail::Coded(..) | Fail::Limited(_) => tokens::note_refusal(&app, &fail, &request),
                _ => {}
            }
            fail.into_response()
        }
    }
}

/// Failed logins per account and per address, and failed single sign-on callbacks per address.
/// A password success is forgiven.
// ponytail: in memory, so a restart clears it, and behind a proxy every client shares its address.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<String, (u32, i64)>>);

const WINDOW_SECS: i64 = 600;
const PER_ACCOUNT: u32 = 10;
const PER_ADDRESS: u32 = 50;
const MAX_KEYS: usize = 10_000;

/// The address as one customer: an IPv6 address stands for its whole /64.
pub fn address_group(address: &str) -> String {
    match address.parse::<std::net::Ipv6Addr>() {
        Ok(ip) if ip.to_ipv4_mapped().is_none() => {
            let s = ip.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        _ => address.to_owned(),
    }
}

fn address_key(address: &str) -> (String, u32) {
    (format!("p:{}", address_group(address)), PER_ADDRESS)
}

fn keys(account: &str, address: &str) -> [(String, u32); 2] {
    let account: String = account.to_lowercase().chars().take(254).collect();
    [(format!("a:{account}"), PER_ACCOUNT), address_key(address)]
}

impl Limiter {
    /// Counts an attempt, before any password is checked so that parallel requests cannot
    /// slip past. `Err` carries the seconds to wait.
    pub fn attempt(&self, account: &str, address: &str, now: i64) -> Result<(), i64> {
        self.count(&keys(account, address), now)
    }

    /// Counts one failure against an address alone: a single sign-in has no account name. It
    /// is the same count as the one for passwords, so the two share the address's budget.
    pub fn strike_address(&self, address: &str, now: i64) -> Result<(), i64> {
        self.count(&[address_key(address)], now)
    }

    /// Whether the address is held now, without counting anything. For what must not cost
    /// the address a try, such as a callback that may turn out well.
    pub fn check_address(&self, address: &str, now: i64) -> Result<(), i64> {
        let Ok(map) = self.0.lock() else {
            return Err(WINDOW_SECS);
        };
        let (key, limit) = address_key(address);
        match map.get(&key) {
            Some((count, start)) if now - start < WINDOW_SECS && *count >= limit => {
                Err(start + WINDOW_SECS - now)
            }
            _ => Ok(()),
        }
    }

    fn count(&self, keys: &[(String, u32)], now: i64) -> Result<(), i64> {
        let Ok(mut map) = self.0.lock() else {
            return Err(WINDOW_SECS);
        };
        if map.len() >= MAX_KEYS {
            map.retain(|_, (_, start)| now - *start < WINDOW_SECS);
        }
        for (key, limit) in keys {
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
                && !map.contains_key(key)
                && let Some(least) = map.iter().min_by_key(|(_, v)| **v).map(|(k, _)| k.clone())
            {
                map.remove(&least);
            }
            let entry = map.entry(key.clone()).or_insert((0, now));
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
