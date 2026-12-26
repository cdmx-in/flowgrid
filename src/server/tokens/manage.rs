//! The handlers about tokens: making, listing and revoking them, the admin's view of everyone's,
//! the admin's setting for tokens without an end, and `me`. They take a session. A token is
//! refused here twice: by its declaration, and by `own_only`.

use super::{
    DEFAULT_DAYS, Limited, MAX_ACTIVE, MAX_DAYS, PREFIX, REGEX, Scope, Secret, Via, generate,
    looks_like_token,
};
use crate::server::api::avatar_url;
use crate::server::auth;
use crate::server::auth::Caller;
use crate::server::db::tokens::{Inserted, New, Row};
use crate::server::db::{self, Access};
use crate::server::geoip::GeoIp;
use crate::server::{App, Fail, audit, now, page};
use axum::Extension;
use axum::extract::{ConnectInfo, Json, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::SocketAddr;

const DAY: i64 = 24 * 60 * 60;
/// What a dead token stays listed for, and what the end of a never-ending one is given.
const MONTH: i64 = 30 * DAY;
const PRESETS: [i64; 4] = [7, 30, 90, 365];
/// An account without a password makes a token only within this long of signing in.
const FRESH_SECS: i64 = 10 * 60;

/// Whether the session began at most `FRESH_SECS` ago.
fn recent(session_created_at: i64, now: i64) -> bool {
    now - session_created_at <= FRESH_SECS
}

fn own_only(user: &Caller) -> Result<(), Fail> {
    match user.via {
        Via::Session => Ok(()),
        Via::Token(_) => Err(Fail::Coded(
            StatusCode::FORBIDDEN,
            "token_not_allowed",
            "An API token cannot be used for this request.",
        )),
    }
}

fn missing() -> Fail {
    Fail::Status(StatusCode::NOT_FOUND, "not found")
}

#[derive(Serialize, Deserialize)]
pub struct ProjectRef {
    id: i64,
    name: String,
}

/// A token as the lists show it. Never the secret, which is not kept.
#[derive(Serialize)]
pub struct View {
    id: i64,
    user_id: i64,
    owner: String,
    public_id: String,
    /// What the UI shows, and what appears in audit rows: `fgt_` and the public id.
    prefix: String,
    name: String,
    scope: &'static str,
    all_projects: bool,
    projects: Vec<ProjectRef>,
    created_at: i64,
    last_used_at: Option<i64>,
    last_used_address: Option<String>,
    /// Where `last_used_address` is, looked up now.
    last_used_location: Option<String>,
    expires_at: Option<i64>,
    revoked_at: Option<i64>,
    status: &'static str,
}

fn status(revoked_at: Option<i64>, expires_at: Option<i64>, now: i64) -> &'static str {
    if revoked_at.is_some() {
        "revoked"
    } else if expires_at.is_some_and(|e| e <= now) {
        "expired"
    } else {
        "active"
    }
}

fn view(row: Row, now: i64, geoip: &GeoIp) -> View {
    View {
        last_used_location: row
            .last_used_address
            .as_deref()
            .and_then(|a| geoip.location(a)),
        status: status(row.revoked_at, row.expires_at, now),
        prefix: format!("{PREFIX}{}", row.public_id),
        scope: Scope::parse(&row.scope).map_or("read", Scope::name),
        projects: serde_json::from_str(&row.projects).unwrap_or_default(),
        id: row.id,
        user_id: row.user_id,
        owner: row.owner,
        public_id: row.public_id,
        name: row.name,
        all_projects: row.all_projects,
        created_at: row.created_at,
        last_used_at: row.last_used_at,
        last_used_address: row.last_used_address,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
    }
}

#[derive(Serialize)]
struct Limits {
    max_active: i64,
    max_days: i64,
    default_days: i64,
    presets: [i64; 4],
    allow_no_expiry: bool,
    /// What a secret scanner should look for.
    token_regex: &'static str,
}

#[derive(Serialize)]
pub struct Listing {
    tokens: Vec<View>,
    active: i64,
    limits: Limits,
    /// What a new token may be limited to.
    projects: Vec<ProjectRef>,
    /// The address the instance is reached at, for the examples. Absent: use the page's own.
    base_url: Option<String>,
    /// What making a token asks of this user: their `password`, or, for an account without
    /// one, a `recent_sign_in`.
    proof: &'static str,
    /// Whether the session is recent enough for `recent_sign_in`.
    recent: bool,
}

/// The caller's tokens: those that work, then the newest that do not.
pub async fn list(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Listing>, Fail> {
    own_only(&user)?;
    let time = now();
    let access = Access::of(&user);
    let store = &app.store;
    let mut rows = db::tokens::list(
        store,
        &access,
        Some(user.id),
        Some("active"),
        i64::MAX,
        100,
        time,
    )
    .await?;
    let active = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    rows.extend(
        db::tokens::list(
            store,
            &access,
            Some(user.id),
            Some("dead"),
            i64::MAX,
            30,
            time,
        )
        .await?,
    );
    let allow_no_expiry = db::tokens::allow_no_expiry(store).await?;
    let proof = db::tokens::proof(store, &access, &user.session_hash, time)
        .await?
        .ok_or(Fail::Status(StatusCode::UNAUTHORIZED, "log in first"))?;
    // The projects the user can reach: what the project list shows them.
    let projects = db::projects::list(store, &access)
        .await?
        .into_iter()
        .map(|p| ProjectRef {
            id: p.id,
            name: p.name,
        })
        .collect();
    Ok(Json(Listing {
        tokens: rows
            .into_iter()
            .map(|r| view(r, time, &app.geoip))
            .collect(),
        active,
        limits: Limits {
            max_active: MAX_ACTIVE,
            max_days: MAX_DAYS,
            default_days: DEFAULT_DAYS,
            presets: PRESETS,
            allow_no_expiry,
            token_regex: REGEX,
        },
        projects,
        base_url: app.external_url.clone(),
        proof: if auth::has_password(&proof.password_hash) {
            "password"
        } else {
            "recent_sign_in"
        },
        recent: recent(proof.session_created_at, time),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    name: String,
    scope: String,
    /// 1 to 365. Exactly one of this and `no_expiry`.
    expires_in_days: Option<i64>,
    #[serde(default)]
    no_expiry: bool,
    /// Absent or null: every project the user can reach. Else a non-empty list of them.
    projects: Option<Vec<i64>>,
    /// The user's password, for an account that has one. An account without one is asked for a
    /// sign-in from the last ten minutes instead.
    current_password: Option<String>,
}

#[derive(Serialize)]
pub struct Created {
    /// The only time it is shown.
    token: Secret,
    #[serde(flatten)]
    view: View,
}

fn refuse(code: &'static str, message: &'static str) -> Fail {
    Fail::Coded(StatusCode::BAD_REQUEST, code, message)
}

pub async fn create(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(form): Json<Create>,
) -> Result<Json<Created>, Fail> {
    own_only(&user)?;
    let name = form.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(refuse("invalid_name", "name: 1 to 64 characters, one line"));
    }
    // A token pasted into the name field would be kept, shown and audited in the clear.
    if looks_like_token(&name) {
        return Err(refuse(
            "invalid_name",
            "name: that looks like a token. Give it a name instead",
        ));
    }
    let scope =
        Scope::parse(&form.scope).ok_or_else(|| refuse("invalid_scope", "scope: read or write"))?;
    let days = match (form.expires_in_days, form.no_expiry) {
        (Some(_), true) => {
            return Err(refuse(
                "invalid_expiry",
                "expires_in_days or no_expiry, not both",
            ));
        }
        (None, false) => {
            return Err(refuse(
                "expiry_required",
                "expires_in_days: 1 to 365, or no_expiry",
            ));
        }
        (Some(d), false) if !(1..=MAX_DAYS).contains(&d) => {
            return Err(refuse("invalid_expiry", "expires_in_days: 1 to 365"));
        }
        (days, _) => days,
    };
    let wanted = form.projects;
    if let Some(list) = &wanted
        && (list.is_empty() || list.len() != list.iter().collect::<HashSet<_>>().len())
    {
        return Err(refuse(
            "invalid_projects",
            "projects: each one once, and not empty",
        ));
    }

    // A token outlives the session that makes it, and a password change unless it is ended with
    // one, so a stolen session must not be enough: the password is asked for, or for an account
    // without one a sign-in from the last minutes.
    let address = crate::server::api::address(peer);
    let access = Access::of(&user);
    let proof = db::tokens::proof(&app.store, &access, &user.session_hash, now())
        .await?
        .ok_or(Fail::Status(StatusCode::UNAUTHORIZED, "log in first"))?;
    if auth::has_password(&proof.password_hash) {
        let Some(given) = form.current_password else {
            return Err(Fail::Coded(
                StatusCode::BAD_REQUEST,
                "password_required",
                "Enter your password to make a token.",
            ));
        };
        if let Err(wait) = app.limiter.attempt(&user.email, &address, now()) {
            return Err(Fail::Limited(Limited {
                wait,
                rate: None,
                message: "Too many attempts. Try again later.",
            }));
        }
        let right =
            given.len() <= 256 && auth::verify(&app, given, proof.password_hash.clone()).await?;
        if !right {
            return Err(Fail::Coded(
                StatusCode::FORBIDDEN,
                "wrong_password",
                "Wrong password.",
            ));
        }
        app.limiter.forgive(&user.email, &address);
    } else if !recent(proof.session_created_at, now()) {
        return Err(Fail::Coded(
            StatusCode::FORBIDDEN,
            "recent_sign_in_required",
            "This account has no password, so making a token needs a sign-in from the last 10 minutes. Sign in again, then try once more.",
        ));
    }

    let time = now();
    let tx = app.store.begin().await?;
    // Hashing took a while: the session and the password are still the ones that were checked.
    let still = db::tokens::proof(&tx, &access, &user.session_hash, time).await?;
    match still {
        None => return Err(Fail::Status(StatusCode::UNAUTHORIZED, "log in first")),
        Some(p) if p.password_hash != proof.password_hash => {
            return Err(Fail::Status(
                StatusCode::CONFLICT,
                "your account changed meanwhile",
            ));
        }
        Some(_) => {}
    }
    db::tokens::prune(&tx, &access, time - MONTH).await?;
    if days.is_none() && !db::tokens::allow_no_expiry(&tx).await? {
        return Err(Fail::Coded(
            StatusCode::FORBIDDEN,
            "no_expiry_disabled",
            "An admin has not allowed tokens without an expiry.",
        ));
    }
    // Only what the user can reach now. The same answer for a project that is not theirs and
    // one that does not exist.
    let reachable = db::projects::list(&tx, &access).await?;
    let chosen: Vec<ProjectRef> = match &wanted {
        None => Vec::new(),
        Some(list) => list
            .iter()
            .map(|id| reachable.iter().find(|r| r.id == *id))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                refuse(
                    "invalid_projects",
                    "projects: each one a project you can reach",
                )
            })?
            .into_iter()
            .map(|p| ProjectRef {
                id: p.id,
                name: p.name.clone(),
            })
            .collect(),
    };
    let chosen_ids: Vec<i64> = chosen.iter().map(|p| p.id).collect();
    let expires_at = days.map(|d| time + d * DAY);
    // 48 bits of public id: a clash is rare, costs one more draw, and three are enough to give up.
    let mut drawn = None;
    for _ in 0..3 {
        let made = generate()?;
        let new = New {
            name: &name,
            public_id: &made.public_id,
            secret_hash: &made.secret_hash,
            scope: scope.name(),
            all_projects: wanted.is_none(),
            expires_at,
            now: time,
            max_active: MAX_ACTIVE,
        };
        match db::tokens::insert(&tx, &access, &new, &chosen_ids).await? {
            Inserted::Made(id) => {
                drawn = Some((made, id));
                break;
            }
            Inserted::Full => {
                return Err(Fail::Coded(
                    StatusCode::CONFLICT,
                    "too_many_tokens",
                    "You have 20 tokens that work. Revoke one first.",
                ));
            }
            Inserted::Taken => {}
        }
    }
    let Some((made, id)) = drawn else {
        return Err(Fail::Internal(anyhow::anyhow!(
            "no free public id for an api token after three draws"
        )));
    };
    let ends = days.map_or_else(
        || "never expires".to_owned(),
        |d| format!("expires in {d} days"),
    );
    let reach = if chosen.is_empty() {
        "all projects".to_owned()
    } else {
        chosen
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let detail = format!(
        "api token \"{name}\" ({PREFIX}{}), {} scope, {ends}, {reach}, from {address}",
        made.public_id,
        scope.name()
    );
    audit::record(
        &tx,
        audit::by(&user),
        "token_created",
        audit::user(user.id),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Created {
        token: made.token,
        view: View {
            id,
            user_id: user.id,
            owner: user.email,
            prefix: format!("{PREFIX}{}", made.public_id),
            public_id: made.public_id,
            name,
            scope: scope.name(),
            all_projects: wanted.is_none(),
            projects: chosen,
            created_at: time,
            last_used_at: None,
            last_used_address: None,
            last_used_location: None,
            expires_at,
            revoked_at: None,
            status: "active",
        },
    }))
}

/// Ends one token. `owner`: only if it is that user's, else it is as if it did not exist.
async fn end(app: &App, by: &Caller, id: i64, owner: Option<i64>) -> Result<StatusCode, Fail> {
    let access = Access::of(by);
    let tx = app.store.begin().await?;
    let token = db::tokens::brief(&tx, &access, id)
        .await?
        .filter(|t| owner.is_none_or(|o| o == t.user_id))
        .ok_or_else(missing)?;
    if token.revoked_at.is_none() {
        db::tokens::revoke(&tx, &access, id, now()).await?;
        let by_admin = if owner.is_none() { ", by an admin" } else { "" };
        let detail = format!(
            "api token \"{}\" ({PREFIX}{}){by_admin}",
            token.name, token.public_id
        );
        let target = audit::user(token.user_id);
        audit::record(&tx, audit::by(by), "token_revoked", target, &detail).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn revoke(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    own_only(&user)?;
    end(&app, &user, id, Some(user.id)).await
}

pub async fn admin_revoke(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    own_only(&user)?;
    end(&app, &user, id, None).await
}

#[derive(Serialize)]
pub struct Revoked {
    revoked: u64,
}

pub async fn revoke_all(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Revoked>, Fail> {
    own_only(&user)?;
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let revoked = db::tokens::revoke_all(&tx, &access, user.id, now()).await?;
    if revoked > 0 {
        let detail = format!("{revoked} api token(s)");
        let target = audit::user(user.id);
        audit::record(&tx, audit::by(&user), "tokens_revoked_all", target, &detail).await?;
    }
    tx.commit().await?;
    Ok(Json(Revoked { revoked }))
}

#[derive(Deserialize)]
pub struct Filter {
    user: Option<i64>,
    state: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct After {
    before: i64,
}

#[derive(Serialize)]
pub struct AdminListing {
    tokens: Vec<View>,
    allow_no_expiry: bool,
    /// Pass as `cursor` for the next page. Also in the `x-next-cursor` header. Null at the end.
    next_cursor: Option<String>,
}

/// Everyone's tokens, newest first, a page at a time.
pub async fn admin_list(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Query(filter): Query<Filter>,
    Query(params): Query<page::Params>,
) -> Result<(HeaderMap, Json<AdminListing>), Fail> {
    own_only(&user)?;
    if filter
        .state
        .as_deref()
        .is_some_and(|s| !["active", "expired", "revoked"].contains(&s))
    {
        return Err(refuse("invalid_state", "state: active, expired or revoked"));
    }
    let limit = params.limit(Some(50))?.unwrap_or(50);
    let before = params.cursor::<After>()?.map_or(i64::MAX, |c| c.before);
    let time = now();
    let n = i64::try_from(limit).unwrap_or(50);
    let access = Access::of(&user);
    let mut rows = db::tokens::list(
        &app.store,
        &access,
        filter.user,
        filter.state.as_deref(),
        before,
        n + 1,
        time,
    )
    .await?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let headers = match rows.last() {
        Some(last) if more => page::next("/api/v1/admin/tokens", limit, &After { before: last.id }),
        _ => HeaderMap::new(),
    };
    let next_cursor = headers
        .get("x-next-cursor")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    Ok((
        headers,
        Json(AdminListing {
            tokens: rows
                .into_iter()
                .map(|r| view(r, time, &app.geoip))
                .collect(),
            allow_no_expiry: db::tokens::allow_no_expiry(&app.store).await?,
            next_cursor,
        }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    allow_no_expiry: bool,
}

#[derive(Serialize)]
pub struct SettingsChanged {
    allow_no_expiry: bool,
    /// Tokens that had no end and were given one, 30 days away.
    ended: u64,
}

/// Whether tokens without an expiry may be made. Turning it off gives the ones that exist an
/// end 30 days away, and says so in the audit log.
pub async fn set_settings(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Settings>,
) -> Result<Json<SettingsChanged>, Fail> {
    own_only(&user)?;
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let was = db::tokens::allow_no_expiry(&tx).await?;
    let mut ended = 0;
    if was != form.allow_no_expiry {
        db::tokens::set_allow_no_expiry(&tx, &access, form.allow_no_expiry).await?;
        let (action, detail) = if form.allow_no_expiry {
            ("api_no_expiry_enabled", String::new())
        } else {
            ended = db::tokens::end_never_expiring(&tx, &access, now() + MONTH).await?;
            (
                "api_no_expiry_disabled",
                format!("{ended} token(s) now expire in 30 days"),
            )
        };
        audit::record(
            &tx,
            audit::by(&user),
            action,
            audit::Target::default(),
            &detail,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Json(SettingsChanged {
        allow_no_expiry: form.allow_no_expiry,
        ended,
    }))
}

#[derive(Serialize)]
struct Identity {
    id: i64,
    email: String,
    name: String,
    avatar: Option<String>,
    admin: bool,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Credential {
    Session,
    ApiToken {
        public_id: String,
        name: String,
        scope: &'static str,
        /// The most any request with this token acts as, whatever the user is.
        max_role: &'static str,
        expires_at: Option<i64>,
        /// `null`: every project the user can reach.
        projects: Option<Vec<ProjectRef>>,
    },
}

#[derive(Serialize)]
pub struct Me {
    user: Identity,
    credential: Credential,
}

/// Who the caller is, and how it proved it.
pub async fn me(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Me>, Fail> {
    let credential = match &user.via {
        Via::Session => Credential::Session,
        Via::Token(t) => Credential::ApiToken {
            public_id: t.public_id.clone(),
            name: t.name.clone(),
            scope: t.scope.name(),
            max_role: if t.scope == Scope::Read {
                "viewer"
            } else {
                "operator"
            },
            expires_at: t.expires_at,
            projects: if t.projects.is_some() {
                Some(
                    db::tokens::projects_of(&app.store, &Access::of(&user), t.id)
                        .await?
                        .into_iter()
                        .map(|(id, name)| ProjectRef { id, name })
                        .collect(),
                )
            } else {
                None
            },
        },
    };
    let shown = db::users::profile(&app.store, &Access::of(&user)).await?;
    Ok(Json(Me {
        user: Identity {
            id: user.id,
            email: user.email,
            name: shown.name,
            avatar: avatar_url(user.id, shown.avatar),
            admin: user.admin,
        },
        credential,
    }))
}
