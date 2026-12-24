//! Sign in through an OpenID Connect provider: the two routes a browser takes (start and
//! callback), the state that ties them together, and who the person is here afterwards.
//! The protocol is in `crate::oidc`; the admin's side is in `sso_admin.rs`.
//!
//! `start` and `callback` are public by design: the person has no session yet. What makes the
//! callback safe is that it needs a `state` we made, used once, from the browser we made it
//! for, and a code only our client secret and PKCE verifier can redeem.

use super::api;
use super::auth;
use super::db;
use super::db::audit::names;
use super::sessions_list::Client;
use super::{App, Fail, audit, now};
use crate::oidc::{self, Alg, Discovery, Expect, Identity, Jwk, Kind, Pick, Secret, Why};
use audit::events;
use axum::Extension;
use axum::extract::{ConnectInfo, Path, Query, State as Axum};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

const COOKIE: &str = "flowgrid_sso";
const FLOW_SECS: i64 = 600;
const MAX_FLOWS: usize = 2000;
/// Flows one address may have going at once. Past that its own oldest goes first.
const MAX_FLOWS_PER_ADDRESS: usize = 10;
/// Browser secrets in the cookie: a few tabs signing in at once.
const MAX_BINDINGS: usize = 3;
/// Failed sign-ins per address and window that get a row of their own in the audit log.
const AUDITED_FAILURES: u32 = 5;
/// How long a failed discovery is not asked for again.
const DISCOVERY_PAUSE: i64 = 15;
const DISCOVERY_SECS: i64 = 600;
const JWKS_SECS: i64 = 3600;
/// Seconds before the provider's keys may be fetched again because a token named one we lack.
const JWKS_GAP: i64 = 30;

/// A sign-in that has started and not come back.
struct Flow {
    provider: i64,
    nonce: String,
    verifier: String,
    /// Hash of the secret in the browser's cookie.
    binding: String,
    next: String,
    expires: i64,
    /// Who started it, as `auth::address_group` has it.
    address: String,
}

/// What is remembered of a provider between requests.
struct Cache {
    issuer: String,
    discovery: Option<(Arc<Discovery>, i64)>,
    /// The last discovery that failed, so that a provider that is down is not asked for
    /// every start.
    discovery_failed: Option<(Why, i64)>,
    keys: Option<(Arc<Vec<Jwk>>, i64)>,
}

/// Failed sign-ins of one address in one window, for the audit log.
struct Noise {
    start: i64,
    listed: u32,
    skipped: u32,
}

/// What the audit log gets for a failed sign-in.
#[derive(Clone, Copy)]
enum Slot {
    Row,
    /// A row, after one that says how many of the window before were left out.
    Summary(u32),
    Skip,
}

pub struct State {
    pub http: oidc::Http,
    // ponytail: in memory, so a restart ends sign-ins in progress. Flows are capped at
    // MAX_FLOWS and the oldest goes first. A table would survive restarts, nobody needs that.
    flows: Mutex<HashMap<String, Flow>>,
    caches: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<Cache>>>>,
    // ponytail: five audit rows an address and ten minutes. Past that only the server log
    // has them. A thousand addresses can still write five thousand rows.
    noise: Mutex<HashMap<String, Noise>>,
    audited: AtomicU32,
    jwks_gap: AtomicI64,
}

impl State {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            http: oidc::Http::new()?,
            flows: Mutex::default(),
            caches: Mutex::default(),
            noise: Mutex::default(),
            audited: AtomicU32::new(AUDITED_FAILURES),
            jwks_gap: AtomicI64::new(JWKS_GAP),
        })
    }

    fn begin(&self, state_hash: String, flow: Flow) {
        let Ok(mut flows) = self.flows.lock() else {
            return;
        };
        flows.retain(|_, f| f.expires > now());
        // One address cannot push the others out: it pays with its own oldest first.
        let mine: Vec<_> = flows
            .iter()
            .filter(|(_, f)| f.address == flow.address)
            .map(|(k, f)| (f.expires, k.clone()))
            .collect();
        if mine.len() >= MAX_FLOWS_PER_ADDRESS
            && let Some((_, oldest)) = mine.into_iter().min()
        {
            flows.remove(&oldest);
        }
        if flows.len() >= MAX_FLOWS
            && let Some(oldest) = flows
                .iter()
                .min_by_key(|(_, f)| f.expires)
                .map(|(k, _)| k.clone())
        {
            flows.remove(&oldest);
        }
        flows.insert(state_hash, flow);
    }

    /// A flow can be taken once.
    fn take(&self, state_hash: &str) -> Option<Flow> {
        self.flows.lock().ok()?.remove(state_hash)
    }

    fn cache(&self, provider: i64) -> Arc<tokio::sync::Mutex<Cache>> {
        let Ok(mut caches) = self.caches.lock() else {
            return Arc::new(tokio::sync::Mutex::new(Cache::new("")));
        };
        caches
            .entry(provider)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(Cache::new(""))))
            .clone()
    }

    /// After a provider is edited or deleted.
    pub fn forget(&self, provider: i64) {
        if let Ok(mut caches) = self.caches.lock() {
            caches.remove(&provider);
        }
    }

    /// Whether a failed sign-in of this address gets its own audit row.
    fn audit_slot(&self, address: &str, now: i64) -> Slot {
        let Ok(mut noise) = self.noise.lock() else {
            return Slot::Skip;
        };
        if noise.len() >= 10_000 {
            noise.retain(|_, n| now - n.start < FLOW_SECS);
        }
        let entry = noise.entry(address.to_owned()).or_insert(Noise {
            start: now,
            listed: 0,
            skipped: 0,
        });
        if now - entry.start >= FLOW_SECS {
            let left_out = entry.skipped;
            *entry = Noise {
                start: now,
                listed: 1,
                skipped: 0,
            };
            return if left_out > 0 {
                Slot::Summary(left_out)
            } else {
                Slot::Row
            };
        }
        if entry.listed < self.audited.load(Ordering::Relaxed) {
            entry.listed += 1;
            Slot::Row
        } else {
            entry.skipped += 1;
            Slot::Skip
        }
    }

    /// For tests: how many failures of one address get a row.
    #[cfg(test)]
    pub fn set_audited(&self, rows: u32) {
        self.audited.store(rows, Ordering::Relaxed);
    }

    /// For tests: the failures counted for the audit log began this long ago.
    #[cfg(test)]
    pub fn age_noise(&self, secs: i64) {
        if let Ok(mut noise) = self.noise.lock() {
            noise.values_mut().for_each(|n| n.start -= secs);
        }
    }

    #[cfg(test)]
    pub fn flows_of(&self, address: &str) -> usize {
        let group = auth::address_group(address);
        self.flows
            .lock()
            .map_or(0, |f| f.values().filter(|f| f.address == group).count())
    }

    #[cfg(test)]
    pub fn expire_flows(&self) {
        if let Ok(mut flows) = self.flows.lock() {
            flows.values_mut().for_each(|f| f.expires = 0);
        }
    }

    /// For tests: the keys were fetched this many seconds earlier than they were.
    #[cfg(test)]
    pub fn age_keys(&self, provider: i64, secs: i64) {
        if let Ok(mut cache) = self.cache(provider).try_lock()
            && let Some((_, at)) = &mut cache.keys
        {
            *at -= secs;
        }
    }
}

impl Cache {
    fn new(issuer: &str) -> Self {
        Cache {
            issuer: issuer.to_owned(),
            discovery: None,
            discovery_failed: None,
            keys: None,
        }
    }
}

// --- Providers ---------------------------------------------------------------------------

pub struct Provider {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub issuer: String,
    pub client_id: String,
    pub secret: Option<Secret>,
    pub scopes: String,
    pub domains: Vec<String>,
    /// Empty: no rule. See [`group_rules`].
    pub allowed_groups: Vec<String>,
    pub admin_groups: Vec<String>,
    pub create_users: bool,
    pub link_by_email: bool,
    pub enabled: bool,
}

/// The names of a list the repository joined with ", ". No name has a comma in it.
fn names(joined: &str) -> Vec<String> {
    joined
        .split(", ")
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn secret_purpose(id: i64) -> String {
    format!("sso:{id}:client_secret")
}

pub async fn load(app: &App, id: i64) -> anyhow::Result<Option<Provider>> {
    let Some(row) = db::sso::provider(&app.store, id).await? else {
        return Ok(None);
    };
    let secret = match row.client_secret {
        Some(sealed) => Some(Secret::new(String::from_utf8(
            app.key.open(&secret_purpose(id), &sealed)?,
        )?)),
        None => None,
    };
    Ok(Some(Provider {
        id: row.id,
        name: row.name,
        kind: row.kind,
        issuer: row.issuer_url,
        client_id: row.client_id,
        secret,
        scopes: row.scopes,
        domains: row.domains.split_whitespace().map(str::to_owned).collect(),
        allowed_groups: names(&row.allowed_groups),
        admin_groups: names(&row.admin_groups),
        create_users: row.create_users,
        link_by_email: row.link_by_email,
        enabled: row.enabled,
    }))
}

/// Why single sign-on cannot work now, for the admin. The address the provider sends people
/// back to is built from the external URL alone, and must be one the provider will accept.
pub fn unavailable(app: &super::Inner) -> Option<&'static str> {
    let Some(external) = &app.external_url else {
        return Some(
            "Start the server with --external-url (FLOWGRID_EXTERNAL_URL), the address people \
             open. Without it Flowgrid cannot tell the provider where to send them back.",
        );
    };
    if external.starts_with("https://") {
        return None;
    }
    let local = reqwest::Url::parse(external)
        .is_ok_and(|u| u.scheme() == "http" && crate::net::is_loopback(&u));
    (!local).then_some(
        "The external URL must be https. Plain http is accepted only for localhost, in development.",
    )
}

pub fn redirect_uri(app: &super::Inner, id: i64) -> Option<String> {
    Some(format!(
        "{}/api/auth/oidc/{id}/callback",
        app.external_url.as_ref()?
    ))
}

pub fn post_logout_uri(app: &super::Inner) -> Option<String> {
    Some(format!("{}/login", app.external_url.as_ref()?))
}

#[derive(Serialize)]
pub struct Button {
    id: i64,
    name: String,
    kind: String,
}

/// The enabled providers, for the sign-in page. None if SSO cannot work.
pub async fn buttons(app: &App) -> Result<Vec<Button>, db::Error> {
    if unavailable(app).is_some() {
        return Ok(Vec::new());
    }
    let rows = db::sso::buttons(&app.store).await?;
    Ok(rows
        .into_iter()
        .map(|r| Button {
            id: r.id,
            name: r.name,
            kind: r.kind,
        })
        .collect())
}

/// Whether password sign-in is offered: the one place that decides. The server's option forces it
/// on (the way back in), an admin's choice leaves it on, and it comes back by itself while no
/// provider can be used, so that nobody is left with no way to sign in.
pub async fn password_login(app: &App) -> Result<bool, db::Error> {
    Ok(app.force_password_login
        || db::sso::password_login(&app.store).await?
        || buttons(app).await?.is_empty())
}

pub async fn discovery(app: &App, p: &Provider, fresh: bool) -> Result<Arc<Discovery>, Why> {
    let cell = app.sso.cache(p.id);
    let mut cache = cell.lock().await;
    if cache.issuer != p.issuer {
        *cache = Cache::new(&p.issuer);
    }
    if !fresh
        && let Some((found, at)) = &cache.discovery
        && now() - at < DISCOVERY_SECS
    {
        return Ok(found.clone());
    }
    if !fresh
        && let Some((why, at)) = &cache.discovery_failed
        && now() - at < DISCOVERY_PAUSE
    {
        return Err(why.clone());
    }
    match oidc::discover(&app.sso.http, &p.issuer).await {
        Ok(found) => {
            let found = Arc::new(found);
            cache.discovery = Some((found.clone(), now()));
            cache.discovery_failed = None;
            Ok(found)
        }
        Err(why) => {
            cache.discovery_failed = Some((why.clone(), now()));
            Err(why)
        }
    }
}

/// The key a token names. When we hold none by that name the provider may have rotated, so
/// the set is fetched again, at most once in `JWKS_GAP` seconds: a token that names nothing
/// real cannot make us fetch over and over.
async fn signing_key(
    app: &App,
    p: &Provider,
    d: &Discovery,
    kid: Option<&str>,
    alg: Alg,
) -> Result<Jwk, Why> {
    let cell = app.sso.cache(p.id);
    let mut cache = cell.lock().await;
    let gap = app.sso.jwks_gap.load(Ordering::Relaxed);
    for round in 0..2 {
        let held = cache.keys.as_ref().filter(|(_, at)| now() - at < JWKS_SECS);
        if let Some((keys, at)) = held {
            match oidc::pick(keys, kid, alg) {
                Pick::Key(key) => return Ok(key.clone()),
                Pick::Mismatch => {
                    return Err(Why::new("no signing key of the type this token claims"));
                }
                Pick::Unknown if round == 1 => break,
                Pick::Unknown if now() - at < gap => {
                    return Err(Why::new(
                        "the token names an unknown key, and the key set was fetched a moment ago",
                    ));
                }
                Pick::Unknown => {}
            }
        }
        cache.keys = Some((Arc::new(oidc::fetch_jwks(&app.sso.http, d).await?), now()));
    }
    Err(Why::new(
        "the token names a key the provider does not publish",
    ))
}

// --- The two routes ----------------------------------------------------------------------

/// A relative path on this origin, or `/`. Anything with a scheme, host, backslash, space or
/// control character (which browsers strip or fold into a `//`) is not one.
pub fn safe_next(next: &str) -> String {
    let fine = next.starts_with('/')
        && !next.starts_with("//")
        && next.len() <= 256
        && !next
            .chars()
            .any(|c| c.is_control() || c == '\\' || c == ' ');
    if fine {
        next.to_owned()
    } else {
        "/".to_owned()
    }
}

fn cookie(value: &str, max_age: i64) -> String {
    format!(
        "{COOKIE}={value}; Path=/api/auth/oidc; Max-Age={max_age}; HttpOnly; Secure; SameSite=Lax"
    )
}

fn see_other(location: &str, cookies: Vec<String>) -> Response {
    let cookies = cookies.into_iter().map(|c| (header::SET_COOKIE, c));
    (
        StatusCode::SEE_OTHER,
        AppendHeaders(cookies),
        [(header::LOCATION, location.to_owned())],
    )
        .into_response()
}

/// Why a sign-in was refused. The person sees none of it, only a reference and, at most, the
/// kind of refusal it was.
pub struct Refused {
    why: Why,
    provider: Option<String>,
    /// From a verified token, so that the admin knows who tried.
    who: Option<String>,
}

impl From<Why> for Refused {
    fn from(why: Why) -> Self {
        Refused {
            why,
            provider: None,
            who: None,
        }
    }
}

fn of(provider: &Provider) -> impl Fn(Why) -> Refused + use<> {
    let name = provider.name.clone();
    move |why| Refused {
        why,
        provider: Some(name.clone()),
        who: None,
    }
}

fn internal(error: impl std::fmt::Display) -> Refused {
    tracing::error!(error = %error, "sign-in failed inside the server");
    Refused::from(Why::new("an internal error"))
}

/// One audit row for a failed sign-in, in a transaction of its own.
async fn record_failed(app: &App, text: &str) -> anyhow::Result<()> {
    let tx = app.store.begin().await?;
    audit::record(
        &tx,
        None,
        "sso_login_failed",
        audit::Target::default(),
        text,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The one answer to every failure: back to the sign-in page with a reference, and the kind of
/// refusal if it has one (`why`). What went wrong is in the server log under that reference. The audit log has it too, for the first
/// few failures of an address in a window, and a count of the rest.
async fn refuse(app: &App, refused: Refused, id: Option<i64>, address: &str) -> Response {
    let reference = oidc::random(6).unwrap_or_else(|_| "00000000".to_owned());
    let who = refused.who.map(|w| format!(" for {w}")).unwrap_or_default();
    // Only a provider that exists gets a row, so that guessing ids fills nothing.
    let known = match (refused.provider, id) {
        (Some(name), _) => Some(name),
        (None, Some(id)) => db::sso::provider_name(&app.store, id).await.ok().flatten(),
        (None, None) => None,
    };
    let line: String = format!(
        "{}: {}{who} (ref {reference})",
        known.as_deref().unwrap_or("?"),
        refused.why
    )
    .chars()
    .filter(|c| !c.is_control())
    .take(300)
    .collect();
    let slot = if known.is_some() {
        app.sso.audit_slot(&auth::address_group(address), now())
    } else {
        Slot::Skip
    };
    match (&known, slot) {
        (Some(_), Slot::Row | Slot::Summary(_)) => {
            if let Slot::Summary(n) = slot {
                let note = format!(
                    "{n} more failed sign-in(s) from one address were not listed. The server log has each"
                );
                if let Err(error) = record_failed(app, &note).await {
                    tracing::error!(%error, "cannot record failed sign-ins");
                }
            }
            if let Err(error) = record_failed(app, &line).await {
                tracing::error!(%error, "cannot record a failed sign-in");
            }
        }
        _ => tracing::warn!(detail = line, address, "sign-in refused"),
    }
    // A fixed word, never anything of the reason.
    let why = match refused.why.1 {
        Some(Kind::Access) => "&why=access",
        Some(Kind::Email) => "&why=email",
        Some(Kind::Retry) => "&why=retry",
        None => "",
    };
    // No cookie here: a page that makes our callback fail must not wipe the one of a
    // sign-in somebody has under way.
    see_other(&format!("/login?sso_error={reference}{why}"), Vec::new())
}

#[derive(Deserialize)]
pub struct StartQuery {
    next: Option<String>,
}

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

/// The browser secrets in the cookie, newest last. A cookie holds a few, so that two tabs can
/// sign in at the same time.
fn bindings(headers: &HeaderMap) -> Vec<&str> {
    auth::cookie_value(headers, COOKIE)
        .unwrap_or_default()
        .split('.')
        .filter(|t| t.len() == 47 && t.starts_with("fgb_"))
        .take(MAX_BINDINGS)
        .collect()
}

fn binding_cookie(tokens: &[&str]) -> String {
    if tokens.is_empty() {
        cookie("", 0)
    } else {
        cookie(&tokens.join("."), FLOW_SECS)
    }
}

/// Sends the browser to the provider. Anyone can ask, and nothing here costs the address a
/// try at a password: what a start makes is a flow that is capped, and short lived.
pub async fn start(
    Axum(app): Axum<App>,
    Path(id): Path<i64>,
    Query(query): Query<StartQuery>,
    headers: HeaderMap,
    peer: Peer,
) -> Result<Response, Fail> {
    // A page of another site has no business starting our sign-in, least of all a hundred
    // times from an image tag. A navigation by the person, from their own bookmark or by
    // typing, says `none`; a header that is not there is an old browser.
    let site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    if site == Some("cross-site") {
        return Err(Fail::Status(
            StatusCode::FORBIDDEN,
            "cross-site request refused",
        ));
    }
    let address = auth::address_group(&api::address(peer));
    let next = safe_next(query.next.as_deref().unwrap_or("/"));
    match begin(&app, id, &next, &address).await {
        Ok((location, binding)) => {
            // The secrets of the sign-ins still going, and this one.
            let mut tokens = bindings(&headers);
            let drop = tokens.len().saturating_sub(MAX_BINDINGS - 1);
            tokens.drain(..drop);
            tokens.push(&binding);
            Ok(see_other(&location, vec![binding_cookie(&tokens)]))
        }
        Err(refused) => Ok(refuse(&app, refused, Some(id), &address).await),
    }
}

async fn begin(app: &App, id: i64, next: &str, address: &str) -> Result<(String, String), Refused> {
    if let Some(why) = unavailable(app) {
        return Err(Why::new(why).into());
    }
    let p = load(app, id)
        .await
        .map_err(internal)?
        .ok_or_else(|| Why::new("no such provider"))?;
    let refuse = of(&p);
    if !p.enabled {
        return Err(refuse(Why::new("the provider is disabled")));
    }
    let discovery = discovery(app, &p, false).await.map_err(&refuse)?;
    let redirect = redirect_uri(app, id).ok_or_else(|| refuse(Why::new("no external URL")))?;
    let (state, nonce) = (
        oidc::random(32).map_err(internal)?,
        oidc::random(32).map_err(internal)?,
    );
    let binding = format!("fgb_{}", oidc::random(32).map_err(internal)?);
    let pkce = oidc::pkce().map_err(internal)?;
    let location = oidc::authorize_url(
        &discovery,
        &p.client_id,
        &redirect,
        &p.scopes,
        &state,
        &nonce,
        &pkce.challenge,
    );
    app.sso.begin(
        auth::hash_token(&state),
        Flow {
            provider: id,
            nonce,
            verifier: pkce.verifier,
            binding: auth::hash_token(&binding),
            next: next.to_owned(),
            expires: now() + FLOW_SECS,
            address: address.to_owned(),
        },
    );
    Ok((location, binding))
}

/// What the provider sends the browser back with. A name sent twice is refused.
struct Back {
    state: String,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

fn read_query(pairs: Vec<(String, String)>) -> Result<Back, Why> {
    let one = |name: &str, cap: usize| -> Result<Option<String>, Why> {
        let mut found = pairs.iter().filter(|(k, _)| k == name);
        let value = found.next().map(|(_, v)| v.clone());
        if found.next().is_some() || value.as_ref().is_some_and(|v| v.len() > cap) {
            return Err(Why::new(format!(
                "the {name} parameter is repeated or too long"
            )));
        }
        Ok(value)
    };
    Ok(Back {
        state: one("state", 128)?.unwrap_or_default(),
        code: one("code", 4096)?,
        error: one("error", 64)?,
        iss: one("iss", 512)?,
    })
}

struct Done {
    cookie: String,
    /// The browser secrets of the other sign-ins still going.
    binding_cookie: String,
    next: String,
    user: i64,
    email: String,
    provider: String,
}

/// Where the provider sends the browser back. Whatever happens, the answer is a redirect.
/// Only a failure counts against the address: a person who signs in is no attacker, however
/// often they do it.
pub async fn callback(
    Axum(app): Axum<App>,
    Path(id): Path<i64>,
    Query(pairs): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    peer: Peer,
) -> Result<Response, Fail> {
    let address = api::address(peer);
    if app.limiter.check_address(&address, now()).is_err() {
        tracing::warn!(address, "too many failed sign-ins");
        let why = Why::of(Kind::Retry, "too many attempts");
        return Ok(refuse(&app, why.into(), None, &address).await);
    }
    let outcome = match read_query(pairs) {
        Ok(back) => finish(&app, id, back, &headers, &address).await,
        Err(why) => Err(why.into()),
    };
    match outcome {
        Ok(done) => {
            auth::end_session(&app, &headers).await?;
            let is_admin = names::user_is_admin(&app.store, done.user).await?;
            let tx = app.store.begin().await?;
            let target = audit::user(done.user);
            let actor = Some((done.user, done.email.as_str()));
            audit::record(&tx, actor, "sso_login", target, &done.provider).await?;
            let who = audit::Actor::signed_in(done.user, &done.email, is_admin);
            events::signed_in(&tx, who, &address).await?;
            tx.commit().await?;
            Ok(see_other(
                &done.next,
                vec![done.cookie, done.binding_cookie],
            ))
        }
        Err(refused) => {
            // Over the limit already is not a second strike.
            let _ = app.limiter.strike_address(&address, now());
            Ok(refuse(&app, refused, Some(id), &address).await)
        }
    }
}

async fn finish(
    app: &App,
    id: i64,
    back: Back,
    headers: &HeaderMap,
    address: &str,
) -> Result<Done, Refused> {
    // The flow goes first, so that it is spent whatever else is wrong with the request.
    let flow = app
        .sso
        .take(&auth::hash_token(&back.state))
        .ok_or_else(|| Why::of(Kind::Retry, "the state is unknown, expired or already used"))?;
    if flow.provider != id {
        return Err(Why::of(Kind::Retry, "the state belongs to another provider").into());
    }
    if flow.expires < now() {
        return Err(Why::of(Kind::Retry, "the state has expired").into());
    }
    let tokens = bindings(headers);
    let mine = tokens.iter().position(|t| {
        aws_lc_rs::constant_time::verify_slices_are_equal(
            auth::hash_token(t).as_bytes(),
            flow.binding.as_bytes(),
        )
        .is_ok()
    });
    let Some(mine) = mine else {
        return Err(Why::of(Kind::Retry, "the sign-in was not started in this browser").into());
    };
    let others: Vec<&str> = tokens
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != mine)
        .map(|(_, t)| *t)
        .collect();
    if let Some(why) = unavailable(app) {
        return Err(Why::new(why).into());
    }
    let p = load(app, id)
        .await
        .map_err(internal)?
        .ok_or_else(|| Why::new("no such provider"))?;
    let refuse = of(&p);
    if !p.enabled {
        return Err(refuse(Why::new("the provider is disabled")));
    }
    if let Some(error) = back.error {
        // A code from the standard, never free text.
        let known = error.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        let error = if known {
            error
        } else {
            "unrecognised".to_owned()
        };
        // The person, or the provider for them, said no. Any other code is a fault.
        let kind = (error == "access_denied").then_some(Kind::Access);
        let text = format!("the provider answered with the error {error}");
        return Err(refuse(Why(text, kind)));
    }
    let d = discovery(app, &p, false).await.map_err(&refuse)?;
    match &back.iss {
        Some(iss) if iss != &p.issuer => {
            return Err(refuse(Why::new("the response names another issuer")));
        }
        None if d.iss_in_response => {
            return Err(refuse(Why::new(
                "the response has no iss, which the provider promises",
            )));
        }
        _ => {}
    }
    let code = back
        .code
        .filter(|c| !c.is_empty())
        .ok_or_else(|| refuse(Why::new("the response has no code")))?;
    let redirect = redirect_uri(app, id).ok_or_else(|| refuse(Why::new("no external URL")))?;
    let tokens = oidc::exchange(
        &app.sso.http,
        &d,
        &p.client_id,
        p.secret.as_ref(),
        &code,
        &redirect,
        &flow.verifier,
    )
    .await
    .map_err(&refuse)?;
    let jwt = oidc::token::parse(&tokens.id_token)
        .map_err(|e| refuse(Why::new(format!("the ID token: {e}"))))?;
    let alg = Alg::parse(&jwt.header.alg)
        .ok_or_else(|| refuse(Why::new("the ID token uses an algorithm we do not accept")))?;
    let key = signing_key(app, &p, &d, jwt.header.kid.as_deref(), alg)
        .await
        .map_err(&refuse)?;
    if !oidc::verify_signature(&key, alg, jwt.signed.as_bytes(), &jwt.signature) {
        return Err(refuse(Why::new("the ID token's signature does not verify")));
    }
    let who = oidc::check_claims(
        &jwt.claims,
        &Expect {
            issuer: &p.issuer,
            client_id: &p.client_id,
            nonce: &flow.nonce,
            access_token: tokens.access_token.as_deref(),
            now: now(),
        },
    )
    .map_err(&refuse)?;
    let named = |why: Why| Refused {
        who: who.email.clone(),
        ..refuse(why)
    };
    allowed(&p, &who).map_err(named)?;
    let groups = groups(app, &p, &d, &who, tokens.access_token.as_deref())
        .await
        .map_err(named)?;
    let admin = match group_rules(&p, &groups) {
        Ok(admin) => admin,
        Err(why) => {
            demote(app, &p, &who).await.map_err(named)?;
            return Err(named(why));
        }
    };
    let user = resolve(app, &p, &who, admin).await.map_err(named)?;
    let cookie = auth::new_session_with(
        app,
        user.id,
        &user.password_hash,
        &Client::new(headers, address.to_owned()),
        Some((p.id, &tokens.id_token)),
    )
    .await
    .map_err(|_| internal("the session could not be made"))?
    .ok_or_else(|| named(Why::of(Kind::Retry, "the user changed while signing in")))?;
    update_profile(app, &p, &d, &who, tokens.access_token.as_deref(), user.id).await;
    Ok(Done {
        cookie,
        binding_cookie: binding_cookie(&others),
        next: flow.next,
        user: user.id,
        email: user.email,
        provider: p.name,
    })
}

/// The provider's domain list, if the admin set one.
fn allowed(p: &Provider, who: &Identity) -> Result<(), Why> {
    if p.domains.is_empty() {
        return Ok(());
    }
    let Some(email) = &who.email else {
        return Err(Why::of(
            Kind::Email,
            "no verified email, and the provider allows only some domains",
        ));
    };
    // ASCII only. Unicode folding turns the Kelvin sign into a `k`, and so one domain into
    // another. A name outside ASCII has to be listed, and matched, in its punycode form.
    let domain = email.rsplit_once('@').map(|(_, d)| d).unwrap_or_default();
    if !domain.is_ascii() || !p.domains.contains(&domain.to_ascii_lowercase()) {
        return Err(Why::of(
            Kind::Access,
            "the email domain is not on the allowed list",
        ));
    }
    // A Google account can carry any address. Only a Workspace account says which domain
    // hosts it, and that has to be one of ours.
    if p.kind == "google"
        && !who
            .hd
            .as_ref()
            .is_some_and(|hd| hd.is_ascii() && p.domains.contains(&hd.to_ascii_lowercase()))
    {
        return Err(Why::of(
            Kind::Access,
            "the hosted domain (hd) is missing or not on the allowed list",
        ));
    }
    Ok(())
}

/// The person's groups, if the provider has a rule that asks for them: the ID token's, or, when it
/// has no such claim, the userinfo endpoint's. A provider that offers no userinfo gives no group.
/// One that cannot be asked ends the sign-in: that is not the same as being in no group, which
/// would take the admin role from somebody for an outage.
async fn groups(
    app: &App,
    p: &Provider,
    d: &Discovery,
    who: &Identity,
    access_token: Option<&str>,
) -> Result<Vec<String>, Why> {
    if p.allowed_groups.is_empty() && p.admin_groups.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(groups) = &who.groups {
        return Ok(groups.clone());
    }
    let (Some(url), Some(token)) = (&d.userinfo_endpoint, access_token) else {
        return Ok(Vec::new());
    };
    let info = oidc::userinfo(&app.sso.http, url, token, &who.sub).await?;
    Ok(info.groups.unwrap_or_default())
}

/// What the provider's group rules say of a person in `groups`: refused, or whether they are an
/// admin (`None`: no group makes one). Names are compared exactly. An admin group also lets in.
fn group_rules(p: &Provider, groups: &[String]) -> Result<Option<bool>, Why> {
    let member = |of: &[String]| groups.iter().any(|g| of.contains(g));
    let admin = (!p.admin_groups.is_empty()).then(|| member(&p.admin_groups));
    if !p.allowed_groups.is_empty() && admin != Some(true) && !member(&p.allowed_groups) {
        return Err(Why::of(Kind::Access, "not in a group that may sign in"));
    }
    Ok(admin)
}

struct Found {
    id: i64,
    email: String,
    password_hash: String,
}

/// Somebody the group rules refuse is in no admin group either: the role goes at this sign-in,
/// although the sign-in itself is refused.
async fn demote(app: &App, p: &Provider, who: &Identity) -> Result<(), Why> {
    if p.admin_groups.is_empty() {
        return Ok(());
    }
    let tx = app.store.begin().await.map_err(db_error)?;
    let known = db::sso::identity(&tx, p.id, &p.issuer, &who.sub)
        .await
        .map_err(db_error)?;
    if let Some(known) = known {
        let user = Found {
            id: known.user_id,
            email: known.user_email,
            password_hash: known.password_hash,
        };
        follow_admin_group(&tx, p, &user, Some(false))
            .await
            .map_err(db_error)?;
    }
    tx.commit().await.map_err(db_error)
}

fn db_error(e: impl std::fmt::Display) -> Why {
    tracing::error!(error = %e, "sign-in: database");
    Why::new("an internal error")
}

/// Who the subject is here. The subject, never the email, is the key. A new user has no
/// password and belongs to no project, and is an admin only if `admin` (see [`group_rules`]) says
/// so.
async fn resolve(
    app: &App,
    p: &Provider,
    who: &Identity,
    admin: Option<bool>,
) -> Result<Found, Why> {
    let time = now();
    let email = who.email.clone().unwrap_or_default();
    let tx = app.store.begin().await.map_err(db_error)?;
    let known = db::sso::identity(&tx, p.id, &p.issuer, &who.sub)
        .await
        .map_err(db_error)?;
    if let Some(known) = known {
        if known.disabled {
            return Err(Why::of(Kind::Access, "the user is disabled"));
        }
        db::sso::touch_identity(&tx, known.id, &email, time)
            .await
            .map_err(db_error)?;
        let found = Found {
            id: known.user_id,
            email: known.user_email,
            password_hash: known.password_hash,
        };
        follow_admin_group(&tx, p, &found, admin)
            .await
            .map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        return Ok(found);
    }

    // Linking by email trusts what the provider says, so it is held to the least it can be: an
    // admin only for a person the provider has in an admin group, and never a user who has a
    // sign-in anywhere already, because an address can change hands and one that a provider made
    // up for somebody proves nothing. The address it matches is the account's: the one an admin
    // gave it, or the verified one of the provider whose first sign-in made it (which writes it
    // here, and nowhere else does SSO).
    let address = api::email_address(&email);
    let candidate = match &address {
        Some(a) => db::users::link_candidate(&tx, a).await.map_err(db_error)?,
        None => None,
    };
    if p.link_by_email && admin != Some(true) && candidate.as_ref().is_some_and(|c| c.admin) {
        return Err(Why::of(
            Kind::Access,
            "the address belongs to an admin, who is linked by email only from an admin group",
        ));
    }
    let taken = candidate.is_some();
    let link = candidate.filter(|c| p.link_by_email && c.identities == 0);
    let (found, action, detail) = if let Some(user) = link {
        if user.disabled {
            return Err(Why::of(Kind::Access, "the user is disabled"));
        }
        let found = Found {
            id: user.id,
            email: user.email,
            password_hash: user.password_hash,
        };
        (found, "sso_identity_linked", format!("{} by email", p.name))
    } else if p.create_users {
        // `who.email` is set only when the provider says it is verified.
        let Some(address) = address else {
            return Err(Why::of(
                Kind::Email,
                "the provider sent no verified email address",
            ));
        };
        // Never a second account for an address, and never a way into the first.
        if taken {
            return Err(Why::of(
                Kind::Access,
                "an account with that address already exists",
            ));
        }
        let hash = auth::NO_PASSWORD;
        let made = db::users::create_sso(&tx, &address, hash)
            .await
            .map_err(db_error)?;
        audit::record(&tx, None, "sso_user_created", audit::user(made), &p.name)
            .await
            .map_err(db_error)?;
        let found = Found {
            id: made,
            email: address,
            password_hash: hash.to_owned(),
        };
        (
            found,
            "sso_identity_linked",
            format!("{} on first sign-in", p.name),
        )
    } else {
        return Err(Why::of(
            Kind::Access,
            "no matching user: this provider does not create users, or link them by email",
        ));
    };
    let new = db::sso::NewIdentity {
        user_id: found.id,
        provider: p.id,
        issuer_url: &p.issuer,
        sub: &who.sub,
        email: &email,
        now: time,
    };
    db::sso::link_identity(&tx, &new).await.map_err(db_error)?;
    audit::record(&tx, None, action, audit::user(found.id), &detail)
        .await
        .map_err(db_error)?;
    follow_admin_group(&tx, p, &found, admin)
        .await
        .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    Ok(found)
}

/// Gives or takes the admin role as the provider's admin groups say, for an account with no
/// password (the repository's rule), and logs it. Nothing to do without admin groups.
async fn follow_admin_group(
    tx: &db::Tx,
    p: &Provider,
    user: &Found,
    admin: Option<bool>,
) -> Result<(), db::Error> {
    let Some(admin) = admin else {
        return Ok(());
    };
    if !db::users::follow_admin_group(tx, user.id, admin).await? {
        return Ok(());
    }
    let mut changes = audit::Changes::default();
    changes.bool("admin", Some(!admin), Some(admin));
    let action = if admin {
        "user.admin_granted"
    } else {
        "user.admin_revoked"
    };
    let entry = audit::Entry::new(action, audit::Actor::system())
        .target(audit::Subject::user(user.id, &user.email))
        .note(&format!("by the admin groups of {}", p.name))
        .changes(changes);
    audit::change(tx, entry).await?;
    Ok(())
}

// --- Name and picture ----------------------------------------------------------------------

/// What the person is shown as, as the provider has it now: the ID token's name and picture, and
/// the userinfo endpoint's for what that lacks. A name sent and a picture fetched replace the
/// stored ones; otherwise those stay. Nothing here fails a sign-in: trouble is logged.
async fn update_profile(
    app: &App,
    p: &Provider,
    d: &Discovery,
    who: &Identity,
    access_token: Option<&str>,
    user: i64,
) {
    let usable = |name: Option<String>| name.map(|n| api::clean_name(&n)).filter(|n| !n.is_empty());
    let mut name = usable(who.name.clone());
    let mut picture = who.picture.clone().filter(|a| !a.is_empty());
    if (name.is_none() || picture.is_none())
        && let (Some(url), Some(token)) = (&d.userinfo_endpoint, access_token)
    {
        match oidc::userinfo(&app.sso.http, url, token, &who.sub).await {
            Ok(info) => {
                name = name.or_else(|| usable(info.name));
                picture = picture.or_else(|| info.picture.filter(|a| !a.is_empty()));
            }
            Err(why) => tracing::warn!(user, %why, "sign-in: no profile from userinfo"),
        }
    }
    let picture = match picture {
        Some(address) => oidc::picture::fetch(&app.sso.http, &p.issuer, &address)
            .await
            .inspect_err(|why| tracing::warn!(user, %why, "sign-in: no picture"))
            .ok(),
        None => None,
    };
    let hash = picture.as_ref().map(|f| crate::hash::sha256_hex(&f.bytes));
    let picture = picture
        .zip(hash.as_deref())
        .map(|(f, hash)| (f.mime, f.bytes, hash));
    if let Err(error) = db::users::set_profile(&app.store, user, name.as_deref(), picture).await {
        tracing::error!(user, %error, "sign-in: cannot store the name or picture");
    }
}

// --- Logout ------------------------------------------------------------------------------

/// Ends the session. If it came from a provider that has a logout of its own, the address to
/// send the browser to, so that the provider's session ends too.
pub async fn end(app: &App, session_hash: &str) -> Result<Option<String>, Fail> {
    let row = db::sessions::take(&app.store, session_hash).await?;
    let Some((provider, hint)) = row.and_then(|r| Some((r.sso_provider_id?, r.id_token))) else {
        return Ok(None);
    };
    // The session is gone. A provider that does not answer only costs its own logout.
    let url = async {
        let p = load(app, provider).await.ok()??;
        let d = discovery(app, &p, false).await.ok()?;
        let hint = hint
            .and_then(|sealed| {
                app.key
                    .open(&auth::id_token_purpose(session_hash), &sealed)
                    .ok()
            })
            .and_then(|plain| String::from_utf8(plain).ok());
        Some(oidc::end_session_url(
            d.end_session_endpoint.as_ref()?,
            hint.as_deref(),
            &p.client_id,
            &post_logout_uri(app)?,
            &oidc::random(16).ok()?,
        ))
    }
    .await;
    Ok(url)
}
