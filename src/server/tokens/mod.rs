//! Personal API tokens: a user's own credential for scripts and other systems.
//!
//! A token is `mgt_<public_id>_<secret>`. It reaches the same handlers as a session, through
//! the same gate, and can never do more than its user can: the gate takes the smaller of the
//! user's role now, the token's scope, and the token's project list. Which routes a token may
//! use at all is declared in `declared.rs`, and the default is none.
//!
//! How a request authenticated is one value, [`Via`], on the [`Caller`]. Nothing else asks.

mod declared;
mod manage;
pub mod openapi;
mod rate;
#[cfg(test)]
mod tests;

pub use declared::{TokenUse, declared};
pub use manage::{admin_list, admin_revoke, create, list, me, revoke, revoke_all, set_settings};
pub use rate::Rate;

use super::auth::{self, Caller, Role};
use super::db::{self, Access};
use super::{App, Fail, audit, now};
use aws_lc_rs::{constant_time, rand};
use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::time::Instant;

/// What a secret scanner looks for. `mgt_`, 12 hex characters of public id, `_`, 64 of secret.
pub const PREFIX: &str = "mgt_";
pub const REGEX: &str = r"mgt_[0-9a-f]{12}_[0-9a-f]{64}";
const ID_LEN: usize = 12;
const SECRET_LEN: usize = 64;

pub const MAX_ACTIVE: i64 = 20;
pub const MAX_DAYS: i64 = 365;
pub const DEFAULT_DAYS: i64 = 90;

/// An all-zero hash, compared against when the public id is unknown, so that an unknown id
/// costs the same hash and comparison as a wrong secret.
const DECOY: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    Read,
    Write,
}

impl Scope {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }

    /// The highest role a token of this scope ever acts with, whoever its user is.
    pub fn cap(self) -> Role {
        match self {
            Self::Read => Role::Viewer,
            Self::Write => Role::Operator,
        }
    }
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Viewer => "viewer",
        Role::Operator => "operator",
        Role::Maintainer => "maintainer",
        Role::Admin => "admin",
    }
}

/// What the gate knows about the token of a request.
#[derive(Clone, Debug)]
pub struct Info {
    pub id: i64,
    pub name: String,
    pub public_id: String,
    pub scope: Scope,
    pub expires_at: Option<i64>,
    /// `None`: every project its user can reach.
    pub projects: Option<Vec<i64>>,
}

impl Info {
    /// The role as far as this token goes.
    pub fn clamp(&self, role: &str) -> Option<&'static str> {
        Role::parse(role).map(|r| role_name(r.min(self.scope.cap())))
    }
}

/// How the caller of a request proved who it is.
#[derive(Clone, Debug)]
pub enum Via {
    Session,
    Token(Info),
}

impl Via {
    pub fn token(&self) -> Option<&Info> {
        match self {
            Via::Token(info) => Some(info),
            Via::Session => None,
        }
    }
}

/// A token as text. It prints as `[redacted]` and is written out only by the one place that must:
/// the response that makes it. Nothing else in the repository holds a secret as a plain `String`
/// of its own type, so this is for tokens only.
// ponytail: not wiped from memory on drop. Add `zeroize` if a core dump becomes part of the threat model.
pub struct Secret(String);

impl Secret {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

impl serde::Serialize for Secret {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// What the log may say of a request that carries a token: the public id and the address. Never
/// the secret.
#[derive(Clone)]
pub struct Presented {
    pub public_id: Option<String>,
    pub address: String,
}

pub fn presented(token: &Secret, address: String) -> Presented {
    Presented {
        public_id: split(token.expose()).map(|(id, _)| id.to_owned()),
        address,
    }
}

/// Everything in memory: the limits.
pub struct State {
    start: Instant,
    buckets: rate::Buckets,
    guard: rate::Guard,
    expired: rate::ExpiredUses,
    log: rate::LogLimit,
}

impl State {
    pub fn new(per_minute: u32) -> Self {
        Self {
            start: Instant::now(),
            buckets: rate::Buckets::new(per_minute),
            guard: rate::Guard::default(),
            expired: rate::ExpiredUses::default(),
            log: rate::LogLimit::default(),
        }
    }
}

#[cfg(test)]
impl State {
    pub fn relax(&self) {
        self.buckets.relax();
        self.guard.relax();
    }

    /// As if the server had just started.
    pub fn forget(&self) {
        self.guard.forget();
    }

    pub fn set_rate(&self, per_minute: u32) {
        self.buckets.set_rate(per_minute);
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new(rate::DEFAULT_PER_MINUTE)
    }
}

/// A 429, for too many requests or too many failures.
pub struct Limited {
    wait: i64,
    rate: Option<Rate>,
    message: &'static str,
}

impl IntoResponse for Limited {
    fn into_response(self) -> Response {
        let mut response =
            super::error_response(StatusCode::TOO_MANY_REQUESTS, "rate_limited", self.message);
        if let Ok(wait) = self.wait.to_string().parse() {
            response.headers_mut().insert(header::RETRY_AFTER, wait);
        }
        if let Some(rate) = self.rate {
            rate.apply(response.headers_mut());
        }
        response
    }
}

/// The one answer to every kind of bad token. Unknown, malformed, wrong secret, expired,
/// revoked and a disabled owner are not told apart.
fn invalid() -> Fail {
    Fail::Coded(
        StatusCode::UNAUTHORIZED,
        "invalid_token",
        "The API token is missing, malformed, unknown, expired or revoked.",
    )
}

/// The token a request presents, if it presents one: `Authorization: Bearer mgt_…`. Only this
/// header, never a query string, a body or a cookie. A bearer credential of another kind (a
/// proxy's own, or a runner's) is not ours and is left alone, so that a proxy which adds its
/// own `Authorization` header does not break the UI. If the request does present ours, the
/// session cookie is never looked at.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut ours = headers
        .get_all(header::AUTHORIZATION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| {
            let (scheme, credentials) = v.split_once(' ')?;
            scheme
                .eq_ignore_ascii_case("bearer")
                .then_some(credentials.trim())
        })
        .filter(|c| c.starts_with(PREFIX));
    let first = ours.next()?;
    // Two of ours is no request to guess about: it fails like any bad token.
    Some(if ours.next().is_some() { "" } else { first })
}

/// `(public id, secret)` of a well-formed token.
fn split(token: &str) -> Option<(&str, &str)> {
    let (id, secret) = token.strip_prefix(PREFIX)?.split_once('_')?;
    let hex =
        |s: &str, len| s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (hex(id, ID_LEN) && hex(secret, SECRET_LEN)).then_some((id, secret))
}

/// A new token, its public id, and the hash to store. The secret is 256 bits from the same
/// source as the runner credentials.
pub struct Made {
    pub token: Secret,
    pub public_id: String,
    pub secret_hash: String,
}

pub fn generate() -> anyhow::Result<Made> {
    let mut id = [0u8; ID_LEN / 2];
    let mut secret = [0u8; SECRET_LEN / 2];
    rand::fill(&mut id).map_err(|_| anyhow::anyhow!("no randomness"))?;
    rand::fill(&mut secret).map_err(|_| anyhow::anyhow!("no randomness"))?;
    let (id, secret) = (crate::hash::hex(&id), crate::hash::hex(&secret));
    Ok(Made {
        token: Secret::new(format!("{PREFIX}{id}_{secret}")),
        // A SHA-256 is right for a secret that is random and 256 bits long: there is nothing to
        // guess, so nothing to slow down, and a slow hash would only make every request dear.
        secret_hash: auth::hash_token(&secret),
        public_id: id,
    })
}

/// Whether this text, as typed into a name field, is a token.
pub fn looks_like_token(text: &str) -> bool {
    text.match_indices(PREFIX).any(|(at, _)| {
        text.get(at..at + PREFIX.len() + ID_LEN + 1 + SECRET_LEN)
            .is_some_and(|t| split(t).is_some())
    })
}

/// The caller of a request that carries a token, and what is left of its rate limit. `Err`
/// is the answer: 401 for every kind of bad token, 403 if the token may not do this, 429.
pub async fn authenticate(
    app: &App,
    presented: &Secret,
    address: &str,
    usage: TokenUse,
) -> Result<(Caller, Rate), Fail> {
    let time = now();
    let shape = split(presented.expose());
    let public_id = shape.map(|(id, _)| id);
    let given = auth::hash_token(shape.map_or("", |(_, secret)| secret));
    match app.tokens.guard.check(address, public_id, &given, time) {
        rate::Check::Go => {}
        // The same answer as any bad token, and no lookup: the id has had a flood of wrong secrets.
        rate::Check::Locked => return Err(invalid()),
        rate::Check::Limited(wait) => {
            return Err(Fail::Limited(Limited {
                wait,
                rate: None,
                message: "Too many unknown tokens from this address. Try again later.",
            }));
        }
    }

    // The same work whatever is wrong: one lookup, one hash, one comparison.
    let found = db::tokens::find(&app.store, public_id.unwrap_or("")).await?;
    let stored = found.as_ref().map_or(DECOY, |f| f.secret_hash.as_str());
    let same = constant_time::verify_slices_are_equal(given.as_bytes(), stored.as_bytes()).is_ok();
    let right = shape.is_some() && same;
    // What counts against whom. An id that does not exist counts against the address. A wrong
    // secret for one that does counts against that id. The right secret counts for nothing,
    // whatever has become of the token.
    match (&found, public_id) {
        (Some(f), Some(id)) if right => app.tokens.guard.known(id, &f.secret_hash, time),
        (Some(f), Some(id)) => app.tokens.guard.guessed(id, &f.secret_hash, time),
        _ => app.tokens.guard.sprayed(address, time),
    }
    let live = found.as_ref().filter(|f| {
        right && f.revoked_at.is_none() && !f.disabled && f.expires_at.is_none_or(|e| e > time)
    });
    let Some(token) = live else {
        if let Some(f) = &found
            && right
            && f.revoked_at.is_none()
            && !f.disabled
        {
            expired_use(app, f, address, time).await;
        }
        return Err(invalid());
    };

    let at = app.tokens.start.elapsed().as_secs_f64();
    let rate = app.tokens.buckets.take(token.id, at).map_err(|wait| {
        Fail::Limited(Limited {
            wait: i64::from(wait),
            rate: Some(Rate {
                limit: app.tokens.buckets.per_minute(),
                remaining: 0,
                reset: wait,
            }),
            message: "This token is sending too many requests. Slow down.",
        })
    })?;

    let scope = Scope::parse(&token.scope).ok_or_else(|| {
        Fail::Internal(anyhow::anyhow!(
            "token {} has scope {}",
            token.id,
            token.scope
        ))
    })?;
    if usage == TokenUse::None {
        return Err(Fail::Coded(
            StatusCode::FORBIDDEN,
            "token_not_allowed",
            "An API token cannot be used for this request.",
        ));
    }
    if usage == TokenUse::Write && scope == Scope::Read {
        return Err(Fail::Coded(
            StatusCode::FORBIDDEN,
            "insufficient_scope",
            "This API token has read scope. The request needs write scope.",
        ));
    }

    if token.last_used_at.is_none_or(|t| time - t >= 60)
        && let Err(error) = db::tokens::touch(&app.store, token.id, time, address).await
    {
        tracing::warn!(
            error = format!("{error:#}"),
            "cannot record the use of a token"
        );
    }
    let projects = if token.all_projects {
        None
    } else {
        Some(db::tokens::allowlist(&app.store, token.id).await?)
    };
    let caller = Caller {
        id: token.user_id,
        username: token.username.clone(),
        admin: token.admin,
        // A request with a token is not a page of the UI: it is told nothing of how its user signs in.
        password: false,
        email: None,
        sso_provider: None,
        session_hash: String::new(),
        via: Via::Token(Info {
            id: token.id,
            name: token.name.clone(),
            public_id: token.public_id.clone(),
            scope,
            expires_at: token.expires_at,
            projects,
        }),
    };
    Ok((caller, rate))
}

/// The right secret of an expired token: its owner has a script that needs a new token. One
/// audit row for the first use and at most one an hour, with how many came between.
async fn expired_use(app: &App, token: &db::tokens::Found, address: &str, time: i64) {
    if token.expires_at.is_none_or(|e| e > time) {
        return;
    }
    let Some(count) = app.tokens.expired.count(token.id, time) else {
        return;
    };
    let detail = format!(
        "api token \"{}\" ({PREFIX}{}) expired, used from {address}: {count} attempt(s) since the last record",
        token.name, token.public_id
    );
    let Ok(tx) = app.store.begin().await else {
        return;
    };
    let by = Some((token.user_id, token.username.as_str()));
    let recorded = audit::record(
        &tx,
        by,
        "token_expired_use",
        audit::user(token.user_id),
        &detail,
    )
    .await;
    // A failed record leaves nothing behind: the transaction ends with it, uncommitted.
    let done = match recorded {
        Ok(_) => tx.commit().await.map_err(anyhow::Error::from),
        Err(error) => Err(anyhow::Error::from(error)),
    };
    if let Err(error) = done {
        tracing::warn!(
            error = format!("{error:#}"),
            "cannot record an expired token"
        );
    }
}

/// A refusal of a token that is not a plain 401: it goes to the log, with the public id, the route
/// and the address, and never the secret. A flood leaves a few lines and a count.
pub fn note_refusal(app: &App, fail: &Fail, request: &Request) {
    let (code, status) = match fail {
        Fail::Coded(status, code, _) if *code != "invalid_token" => (*code, status.as_u16()),
        Fail::Limited(_) => ("rate_limited", 429),
        _ => return,
    };
    let Some(skipped) = app.tokens.log.permit(now()) else {
        return;
    };
    let seen = request.extensions().get::<Presented>();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| request.uri().path(), MatchedPath::as_str);
    tracing::info!(
        refusal = code,
        status,
        public_id = seen.and_then(|p| p.public_id.as_deref()).unwrap_or("-"),
        method = %request.method(),
        route,
        address = seen.map_or("-", |p| p.address.as_str()),
        skipped,
        "api token refused"
    );
}

/// Ends every token of a user because their password changed. `by` is who did it. Audited with
/// the count, when there was something to end. How many.
pub async fn revoke_for_password_change(
    tx: &db::Tx,
    access: &Access,
    by: Option<(i64, &str)>,
    user_id: i64,
) -> Result<u64, Fail> {
    let revoked = db::tokens::revoke_all(tx, access, user_id, now()).await?;
    if revoked > 0 {
        let detail = format!("{revoked} api token(s), with a password change");
        audit::record(tx, by, "tokens_revoked_all", audit::user(user_id), &detail).await?;
    }
    Ok(revoked)
}
