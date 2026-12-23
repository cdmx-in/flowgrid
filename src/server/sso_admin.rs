//! What an admin does about single sign-on: providers, their check, and who is linked to
//! whom. Every route here is `Need::Admin` in the route table. The secret of a provider goes
//! in sealed and never comes out.

use super::api::{Id, bad};
use super::audit::types::TargetKind;
use super::auth::{self, Caller};
use super::db;
use super::sso::{self, secret_purpose};
use super::{App, Fail, audit, now};
use crate::oidc::{self, Why};
use axum::Extension;
use axum::extract::{Json, Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

const MAX_PROVIDERS: i64 = 20;

#[derive(Serialize)]
pub struct View {
    id: i64,
    name: String,
    kind: String,
    issuer: String,
    client_id: String,
    /// Whether one is stored. Its value is never sent.
    has_secret: bool,
    scopes: String,
    domains: String,
    /// Separated by ", ". Empty: no rule.
    allowed_groups: String,
    admin_groups: String,
    create_users: bool,
    link_by_email: bool,
    enabled: bool,
    redirect_uri: Option<String>,
    identities: i64,
}

#[derive(Serialize)]
pub struct Listing {
    /// Why nobody can sign in with SSO yet, if so.
    unavailable: Option<&'static str>,
    /// What the next provider's redirect address will be, so that it can be registered at the
    /// provider before the provider is added here.
    next_redirect_uri: Option<String>,
    post_logout_uri: Option<String>,
    providers: Vec<View>,
}

pub async fn list(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
) -> Result<Json<Listing>, Fail> {
    let found = db::sso::admin_list(&app.store, &db::Access::of(&by)).await?;
    let providers = found
        .providers
        .into_iter()
        .map(|r| View {
            redirect_uri: sso::redirect_uri(&app, r.id),
            id: r.id,
            name: r.name,
            kind: r.kind,
            issuer: r.issuer_url,
            client_id: r.client_id,
            has_secret: r.has_secret,
            scopes: r.scopes,
            domains: r.domains,
            allowed_groups: r.allowed_groups,
            admin_groups: r.admin_groups,
            create_users: r.create_users,
            link_by_email: r.link_by_email,
            enabled: r.enabled,
            identities: r.identities,
        })
        .collect();
    // A new row takes the number after the largest.
    Ok(Json(Listing {
        next_redirect_uri: sso::redirect_uri(&app, found.next_id),
        unavailable: sso::unavailable(&app),
        post_logout_uri: sso::post_logout_uri(&app),
        providers,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    name: String,
    kind: String,
    issuer: String,
    client_id: String,
    /// Absent or empty keeps the stored one.
    client_secret: Option<String>,
    scopes: String,
    domains: String,
    /// Group names, separated by commas or new lines. Never left out: a change that forgot a
    /// list would open the door it shut.
    allowed_groups: String,
    admin_groups: String,
    create_users: bool,
    link_by_email: bool,
    enabled: bool,
}

struct Clean {
    name: String,
    issuer: String,
    scopes: String,
    domains: String,
    allowed_groups: Vec<String>,
    admin_groups: Vec<String>,
}

fn plain(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// Group names, one a line or separated by commas, so that a name may have spaces: trimmed, and
/// once each.
fn groups(typed: &str) -> Result<Vec<String>, Fail> {
    let mut names: Vec<String> = Vec::new();
    for name in typed
        .split([',', '\n'])
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        if names.iter().any(|n| n == name) {
            continue;
        }
        if names.len() == 20 || name.chars().count() > 128 || !plain(name) {
            return Err(bad(
                "Groups: up to 20 names of at most 128 characters, separated by commas or lines.",
            ));
        }
        names.push(name.to_owned());
    }
    Ok(names)
}

fn clean(form: &Form) -> Result<Clean, Fail> {
    let name = form.name.trim();
    if name.is_empty() || name.chars().count() > 40 || !plain(name) {
        return Err(bad("Name: 1 to 40 characters."));
    }
    if !["google", "authbridge", "generic"].contains(&form.kind.as_str()) {
        return Err(bad("Kind: google, authbridge or generic."));
    }
    let issuer = form.issuer.trim();
    if issuer.len() > 256 || oidc::check_issuer(issuer).is_err() {
        return Err(bad(
            "Issuer: an https address, with no query, name or password. Plain http only for localhost.",
        ));
    }
    let id = form.client_id.trim();
    if id.is_empty() || id.len() > 256 || id.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(bad("Client ID: 1 to 256 characters, no spaces."));
    }
    if form
        .client_secret
        .as_ref()
        .is_some_and(|s| s.len() > 512 || !plain(s))
    {
        return Err(bad("Client secret: at most 512 characters."));
    }
    // Once each, in the order typed: the tables keep one row per word.
    let mut scopes: Vec<&str> = Vec::new();
    for scope in form.scopes.split_whitespace() {
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    let scope_ok = |s: &&str| {
        s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".:_-/".contains(&b))
    };
    if !scopes.contains(&"openid") || scopes.len() > 12 || !scopes.iter().all(scope_ok) {
        return Err(bad("Scopes: separated by spaces, and openid among them."));
    }
    let mut domains: Vec<String> = Vec::new();
    for domain in form
        .domains
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|d| !d.is_empty())
        .map(str::to_ascii_lowercase)
    {
        if !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    let domain_ok = |d: &String| {
        d.len() <= 253
            && d.contains('.')
            && d.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-.".contains(&b))
    };
    if domains.len() > 20 || !domains.iter().all(domain_ok) {
        return Err(bad(
            "Domains: up to 20 names such as example.com, separated by spaces.",
        ));
    }
    let allowed_groups = groups(&form.allowed_groups)?;
    let admin_groups = groups(&form.admin_groups)?;
    if form.kind == "google" && !(allowed_groups.is_empty() && admin_groups.is_empty()) {
        return Err(bad("Groups: Google sends none. Leave both lists empty."));
    }
    Ok(Clean {
        name: name.to_owned(),
        issuer: issuer.to_owned(),
        scopes: scopes.join(" "),
        domains: domains.join(" "),
        allowed_groups,
        admin_groups,
    })
}

fn taken() -> Fail {
    Fail::Status(StatusCode::CONFLICT, "that name is taken")
}

/// The provider as the repository stores it, from the typed form once cleaned.
fn stored<'a>(form: &'a Form, c: &'a Clean, client_id: &'a str) -> db::sso::Form<'a> {
    db::sso::Form {
        name: &c.name,
        kind: &form.kind,
        issuer_url: &c.issuer,
        client_id,
        create_users: form.create_users,
        link_by_email: form.link_by_email,
        enabled: form.enabled,
        scopes: &c.scopes,
        domains: &c.domains,
        allowed_groups: &c.allowed_groups,
        admin_groups: &c.admin_groups,
    }
}

pub async fn add(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Json(form): Json<Form>,
) -> Result<Json<Id>, Fail> {
    let c = clean(&form)?;
    let access = db::Access::of(&by);
    let tx = app.store.begin().await?;
    // "Passwords off" was chosen on the strength of a provider that somebody signed in through.
    // With none left, a new one has proved nothing yet, so the choice goes back to on.
    if db::sso::buttons(&tx).await?.is_empty() && !db::sso::password_login(&tx).await? {
        store_password_login(&tx, &by, &access, true).await?;
    }
    let stored = stored(&form, &c, form.client_id.trim());
    let id = match db::sso::add(&tx, &access, &stored, MAX_PROVIDERS, now()).await? {
        db::sso::Added::Full => {
            return Err(Fail::Status(
                StatusCode::CONFLICT,
                "that is enough providers",
            ));
        }
        db::sso::Added::Taken => return Err(taken()),
        db::sso::Added::Made(id) => id,
    };
    if let Some(secret) = form.client_secret.as_deref().filter(|s| !s.is_empty()) {
        let sealed = app.key.seal(&secret_purpose(id), secret.as_bytes())?;
        db::sso::set_secret(&tx, &access, id, &sealed).await?;
    }
    let detail = format!("{} ({})", c.name, form.kind);
    audit::record(
        &tx,
        audit::by(&by),
        "sso_provider_created",
        audit::Target::default(),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Id { id }))
}

pub async fn change(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Form>,
) -> Result<StatusCode, Fail> {
    let c = clean(&form)?;
    let access = db::Access::of(&by);
    let tx = app.store.begin().await?;
    let old = db::sso::provider(&tx, id)
        .await?
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    let client_id = form.client_id.trim();
    // The stored secret never goes to another issuer on its own: whoever may edit a provider could
    // point it at an issuer of their own, and its token endpoint would be sent the secret.
    let typed = form.client_secret.as_deref().is_some_and(|s| !s.is_empty());
    if old.issuer_url != c.issuer && old.client_secret.is_some() && !typed {
        return Err(bad(
            "Client secret: type it again when the issuer changes. The stored one is never sent to another issuer.",
        ));
    }
    if !db::sso::update(&tx, &access, id, &stored(&form, &c, client_id)).await? {
        return Err(taken());
    }
    let mut changed: Vec<&str> = Vec::new();
    let mut note = |same: bool, what| {
        if !same {
            changed.push(what);
        }
    };
    note(old.name == c.name, "name");
    note(old.kind == form.kind, "kind");
    note(old.issuer_url == c.issuer, "issuer");
    note(old.client_id == client_id, "client id");
    note(old.scopes == c.scopes, "scopes");
    note(old.domains == c.domains, "domains");
    note(
        old.allowed_groups == c.allowed_groups.join(", "),
        "allowed groups",
    );
    note(
        old.admin_groups == c.admin_groups.join(", "),
        "admin groups",
    );
    note(old.create_users == form.create_users, "create users");
    note(old.link_by_email == form.link_by_email, "link by email");
    note(old.enabled == form.enabled, "enabled");
    if let Some(secret) = form.client_secret.as_deref().filter(|s| !s.is_empty()) {
        let sealed = app.key.seal(&secret_purpose(id), secret.as_bytes())?;
        db::sso::set_secret(&tx, &access, id, &sealed).await?;
        changed.push("client secret");
    }
    // Switching a provider off, or pointing it at another issuer, is how an admin deals with a
    // provider that cannot be trusted any more. What it signed in does not outlive that.
    let mut detail = format!("{}: {}", c.name, changed.join(", "));
    if (old.enabled && !form.enabled) || old.issuer_url != c.issuer {
        let ended = db::sessions::end_for_provider(&tx, &access, id).await?;
        detail.push_str(&format!("; {ended} session(s) ended"));
    }
    audit::record(
        &tx,
        audit::by(&by),
        "sso_provider_updated",
        audit::Target::default(),
        &detail,
    )
    .await?;
    tx.commit().await?;
    app.sso.forget(id);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    let access = db::Access::of(&by);
    let tx = app.store.begin().await?;
    // What it signed in ends with it.
    let gone = db::sso::delete(&tx, &access, id)
        .await?
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    let detail = format!(
        "{}, {} linked sign-in(s) removed, {} session(s) ended",
        gone.name, gone.identities_removed, gone.sessions_ended
    );
    audit::record(
        &tx,
        audit::by(&by),
        "sso_provider_deleted",
        audit::Target::default(),
        &detail,
    )
    .await?;
    tx.commit().await?;
    app.sso.forget(id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct Check {
    ok: bool,
    message: String,
}

/// Asks the provider for its discovery document and keys, now, and says what came of it. The
/// answer is our own wording: nothing the provider sent is passed on.
pub async fn check(State(app): State<App>, Path(id): Path<i64>) -> Result<Json<Check>, Fail> {
    let p = sso::load(&app, id)
        .await?
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    let found = async {
        let d = sso::discovery(&app, &p, true).await?;
        let keys = oidc::fetch_jwks(&app.sso.http, &d).await?;
        Ok::<_, Why>((
            keys.len(),
            d.end_session_endpoint.is_some(),
            d.basic || d.post,
        ))
    }
    .await;
    Ok(Json(match found {
        Ok((keys, logout, auth)) => {
            let mut message =
                format!("Reached the provider, issuer matches. {keys} signing key(s) found.");
            if !logout {
                message.push_str(
                    " It has no sign-out address, so Log out ends the Flowgrid session only.",
                );
            }
            if p.secret.is_some() && !auth {
                message.push_str(" It offers no client authentication we support.");
            }
            Check { ok: true, message }
        }
        Err(why) => Check {
            ok: false,
            message: why.to_string(),
        },
    }))
}

#[derive(Serialize)]
pub struct Linked {
    id: i64,
    user_id: i64,
    user_email: String,
    provider_id: i64,
    provider: String,
    email: String,
    created_at: i64,
    last_login_at: i64,
}

#[derive(Serialize)]
pub struct Person {
    id: i64,
    email: String,
    /// Whether a password can sign this user in.
    password: bool,
}

#[derive(Serialize)]
pub struct Identities {
    identities: Vec<Linked>,
    users: Vec<Person>,
    providers: i64,
}

pub async fn identities(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
) -> Result<Json<Identities>, Fail> {
    let found = db::sso::overview(&app.store, &db::Access::of(&by)).await?;
    Ok(Json(Identities {
        identities: found
            .identities
            .into_iter()
            .map(|l| Linked {
                id: l.id,
                user_id: l.user_id,
                user_email: l.user_email,
                provider_id: l.provider_id,
                provider: l.provider,
                email: l.email,
                created_at: l.created_at,
                last_login_at: l.last_login_at,
            })
            .collect(),
        users: found
            .people
            .into_iter()
            .map(|p| Person {
                id: p.id,
                email: p.email,
                password: p.password,
            })
            .collect(),
        providers: found.providers,
    }))
}

pub async fn unlink(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    let access = db::Access::of(&by);
    let tx = app.store.begin().await?;
    // What it signed in ends with it.
    let row = db::sso::unlink(&tx, &access, id)
        .await?
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    audit::record(
        &tx,
        audit::by(&by),
        "sso_identity_unlinked",
        audit::user(row.user_id),
        &row.name,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct SignIn {
    /// The admin's choice, as stored. `sso::password_login` says what is offered.
    password_login: bool,
    /// The server was started with `--force-password-login`.
    forced_on: bool,
    sso_available: bool,
    /// This session was made by single sign-on, so its owner has another way back in.
    can_turn_off: bool,
}

pub async fn signin(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
) -> Result<Json<SignIn>, Fail> {
    Ok(Json(SignIn {
        password_login: db::sso::password_login(&app.store).await?,
        forced_on: app.force_password_login,
        sso_available: !sso::buttons(&app).await?.is_empty(),
        can_turn_off: by.sso_provider.is_some(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInForm {
    password_login: bool,
}

pub async fn set_signin(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Json(form): Json<SignInForm>,
) -> Result<StatusCode, Fail> {
    // Only somebody who got in without a password may take passwords away: that shows that
    // single sign-on works, for them at least.
    if !form.password_login && by.sso_provider.is_none() {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "Sign in through single sign-on first, then turn password sign-in off.",
        ));
    }
    let access = db::Access::of(&by);
    let tx = app.store.begin().await?;
    auth::still_admin(&tx, &by).await?;
    store_password_login(&tx, &by, &access, form.password_login).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stores the choice and records what it was and what it is.
async fn store_password_login(
    tx: &db::Tx,
    by: &Caller,
    access: &db::Access,
    on: bool,
) -> Result<(), Fail> {
    let old = db::sso::password_login(tx).await?;
    db::sso::set_password_login(tx, access, on).await?;
    // Not named after the password: the log would take the value for a secret and drop it.
    let mut changes = audit::Changes::default();
    changes.bool("local_signin", Some(old), Some(on));
    let entry = audit::Entry::new("settings.signin_changed", audit::Actor::user(by))
        .target(audit::Subject::new(TargetKind::Setting, None, "Sign-in"))
        .changes(changes);
    audit::change(tx, entry).await?;
    Ok(())
}
