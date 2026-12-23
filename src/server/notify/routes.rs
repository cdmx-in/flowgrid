//! The routes of notifications. Channels are an admin's: where a message may go is a decision
//! about the whole server. Which of them a project uses, and for which finishes, is the
//! project's maintainer's. The route table says so, and one gate enforces it.
//!
//! What a channel is told to send to is write-only. No answer here holds the Chat address or
//! the SMTP password, and no audit entry does.

use super::{
    Config, MAX_CHANNELS, MAX_RECIPIENTS, Outcome, Rule, Secret, Tls, UNOPENABLE, chat, mail,
    open_secret, secret_purpose, whatsapp,
};
use crate::server::api::{Id, bad};
use crate::server::auth::{Caller, ProjectAccess};
use crate::server::db::notify::Subscribed;
use crate::server::db::{self, Access};
use crate::server::{App, Fail, audit};
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

impl Config {
    pub fn kind(&self) -> &'static str {
        match self {
            Config::Chat { .. } => "chat",
            Config::Email { .. } => "email",
            Config::Whatsapp { .. } => "whatsapp",
        }
    }
}

#[derive(Serialize)]
pub struct View {
    id: i64,
    name: String,
    enabled: bool,
    #[serde(flatten)]
    config: Config,
    /// Messages waiting, messages given up on, and the last reason, so that a broken channel
    /// shows itself.
    pending: i64,
    failed: i64,
    last_error: String,
    projects: i64,
    /// Whether a maintainer of any project may connect it, and if not, of which.
    all_projects: bool,
    allowed: Vec<i64>,
    /// Messages not queued because too many already waited. Starts again at 0 when the
    /// channel is changed.
    dropped: i64,
}

pub async fn list(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
) -> Result<Json<Vec<View>>, Fail> {
    let access = Access::of(&by);
    let channels = db::notify::channels(&app.store, &access).await?;
    let allowed = db::notify::grants(&app.store, &access, None).await?;
    let used = db::notify::subscribed(&app.store, &access).await?;
    let mut views = Vec::new();
    for c in channels {
        views.push(View {
            id: c.id,
            name: c.name,
            enabled: c.enabled,
            config: db::notify::load_config(&app.store, &access, c.id)
                .await?
                .ok_or_else(missing)?,
            pending: c.pending,
            failed: c.failed,
            last_error: c.last_error,
            projects: i64::try_from(used.iter().filter(|u| u.channel_id == c.id).count())
                .unwrap_or(i64::MAX),
            all_projects: c.all_projects,
            allowed: allowed
                .iter()
                .filter(|a| a.channel_id == c.id)
                .map(|a| a.project_id)
                .collect(),
            dropped: c.dropped,
        });
    }
    Ok(Json(views))
}

/// One form for adding and for changing: a change names only what changes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    name: Option<String>,
    /// `chat`, `email` or `whatsapp`. A channel keeps its kind.
    kind: Option<String>,
    enabled: Option<bool>,
    /// Chat: the incoming-webhook address.
    webhook_url: Option<Secret>,
    host: Option<String>,
    port: Option<u16>,
    tls: Option<Tls>,
    username: Option<String>,
    password: Option<Secret>,
    from: Option<String>,
    reply_to: Option<String>,
    /// Email: addresses. WhatsApp: phone numbers in international form.
    to: Option<Vec<String>>,
    /// WhatsApp: the sending number's ID in Meta's Cloud API, the approved template and its
    /// language, and the access token (write-only, like a password).
    phone_number_id: Option<String>,
    template: Option<String>,
    language: Option<String>,
    access_token: Option<Secret>,
    /// A private certificate authority to trust for this mail server, PEM.
    ca_pem: Option<String>,
    /// `true`: a maintainer of any project may connect this channel. Default: no.
    all_projects: Option<bool>,
    /// The projects whose maintainers may, when it is not open to all.
    projects: Option<Vec<i64>>,
}

fn check_name(name: &str) -> Result<String, Fail> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(bad("name: 1 to 64 characters, one line"));
    }
    Ok(name.to_owned())
}

fn line(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

/// The channel as the form leaves it, and the new secret if the form brings one. `old` is the
/// channel being changed.
fn build(form: &Form, old: Option<&Config>) -> Result<(Config, Option<Secret>), Fail> {
    let kind = match (old, form.kind.as_deref()) {
        (Some(old), Some(k)) if old.kind() != k => {
            return Err(bad("kind: a channel keeps the kind it was made with"));
        }
        (Some(old), _) => old.kind(),
        (None, Some(k @ ("chat" | "email" | "whatsapp"))) => k,
        (None, _) => return Err(bad("kind: chat, email or whatsapp")),
    };
    let whatsapp_field = form.phone_number_id.is_some()
        || form.template.is_some()
        || form.language.is_some()
        || form.access_token.is_some();
    if kind == "whatsapp" {
        return build_whatsapp(form, old);
    }
    if whatsapp_field {
        return Err(bad(
            "phone_number_id, template, language and access_token are for a WhatsApp channel",
        ));
    }
    if kind == "chat" {
        let email_field = form.host.is_some()
            || form.port.is_some()
            || form.tls.is_some()
            || form.username.is_some()
            || form.password.is_some()
            || form.from.is_some()
            || form.reply_to.is_some()
            || form.ca_pem.is_some()
            || form.to.is_some();
        if email_field {
            return Err(bad(
                "a Google Chat channel has only a name and a webhook address",
            ));
        }
        let Some(address) = &form.webhook_url else {
            return old.map_or_else(
                || {
                    Err(bad(
                        "webhook_url: the address Google Chat gave for the space",
                    ))
                },
                |old| Ok((old.clone(), None)),
            );
        };
        let url = chat::parse_webhook(address.expose()).ok_or(bad(
            "webhook_url: an https://chat.googleapis.com/v1/spaces/.../messages address with key and token",
        ))?;
        let config = Config::Chat {
            hint: chat::hint(&url),
        };
        return Ok((config, Some(Secret::new(url.to_string()))));
    }
    if form.webhook_url.is_some() {
        return Err(bad("an email channel has no webhook address"));
    }
    let (o_host, o_port, o_tls, o_user, o_from, o_reply, o_to, o_ca) = match old {
        Some(Config::Email {
            host,
            port,
            tls,
            username,
            from,
            reply_to,
            to,
            ca_pem,
        }) => (
            Some(host.clone()),
            Some(*port),
            Some(*tls),
            Some(username.clone()),
            Some(from.clone()),
            reply_to.clone(),
            Some(to.clone()),
            ca_pem.clone(),
        ),
        _ => (
            None,
            None,
            None,
            None,
            None,
            String::new(),
            None,
            String::new(),
        ),
    };
    let host = form
        .host
        .clone()
        .or(o_host)
        .ok_or(bad("host: the mail server"))?;
    let tls = form.tls.or(o_tls).unwrap_or(Tls::Starttls);
    let port = form.port.or(o_port).unwrap_or(match tls {
        Tls::Implicit => 465,
        Tls::Starttls => 587,
        Tls::None => 25,
    });
    let username = form
        .username
        .clone()
        .or(o_user)
        .ok_or(bad("username: the mail account"))?;
    let from = form
        .from
        .clone()
        .or(o_from)
        .ok_or(bad("from: the sender address"))?;
    let reply_to = form.reply_to.clone().unwrap_or(o_reply);
    let ca_pem = form.ca_pem.clone().unwrap_or(o_ca);
    if !mail::ca_ok(&ca_pem) {
        return Err(bad(
            "ca_pem: empty, or one to five PEM certificates (no private key), at most 16 KB",
        ));
    }
    let mut to = form
        .to
        .clone()
        .or(o_to)
        .ok_or(bad("to: at least one recipient"))?;
    // Once each, whatever the case.
    let mut seen = Vec::new();
    to.retain(|a| {
        let key = a.to_ascii_lowercase();
        !seen.contains(&key) && {
            seen.push(key);
            true
        }
    });
    if !mail::host_ok(&host) || port == 0 {
        return Err(bad(
            "host: a name or an address of a mail server, and a port",
        ));
    }
    if tls == Tls::None && !mail::is_loopback(&host) {
        return Err(bad(
            "encryption: without TLS only a relay on this server is allowed",
        ));
    }
    if !line(&username, 256) {
        return Err(bad("username: 1 to 256 characters, one line"));
    }
    if mail::address(&from).is_none()
        || (!reply_to.is_empty() && mail::address(&reply_to).is_none())
    {
        return Err(bad(
            "from and reply_to: plain addresses such as ci@example.com",
        ));
    }
    if to.is_empty() || to.len() > MAX_RECIPIENTS || to.iter().any(|a| mail::address(a).is_none()) {
        return Err(bad("to: 1 to 10 plain addresses such as dev@example.com"));
    }
    let config = Config::Email {
        host,
        port,
        tls,
        username,
        from,
        reply_to,
        to,
        ca_pem,
    };
    // Where the password goes is part of what it is sealed for. Pointing the channel somewhere
    // else needs the password typed again: the stored one never goes to a new place on an
    // admin's say-so, or a stolen admin session's.
    let moved = old.is_some_and(|o| super::target(o) != super::target(&config));
    let secret = match &form.password {
        Some(p) if line(p.expose(), 256) => Some(p.clone()),
        Some(_) => return Err(bad("password: 1 to 256 characters, one line")),
        None if old.is_some() && moved => {
            return Err(bad(
                "password: enter the password again when the server, port, encryption, username or certificate changes",
            ));
        }
        None if old.is_some() => None,
        None => return Err(bad("password: the password of the mail account")),
    };
    Ok((config, secret))
}

/// A WhatsApp channel: the sending number, the template and its language, the recipients, and the
/// access token. Meta's host is fixed, so the form names no address. No answer repeats a value it
/// was given: a number or a token must not travel back in an error.
fn build_whatsapp(form: &Form, old: Option<&Config>) -> Result<(Config, Option<Secret>), Fail> {
    if form.webhook_url.is_some()
        || form.host.is_some()
        || form.port.is_some()
        || form.tls.is_some()
        || form.username.is_some()
        || form.password.is_some()
        || form.from.is_some()
        || form.reply_to.is_some()
        || form.ca_pem.is_some()
    {
        return Err(bad(
            "a WhatsApp channel has a name, a phone number ID, an access token, a template, a language and recipients",
        ));
    }
    let (o_id, o_template, o_language, o_to) = match old {
        Some(Config::Whatsapp {
            phone_number_id,
            template,
            language,
            to,
        }) => (
            Some(phone_number_id.clone()),
            Some(template.clone()),
            Some(language.clone()),
            Some(to.clone()),
        ),
        _ => (None, None, None, None),
    };
    let phone_number_id = form
        .phone_number_id
        .clone()
        .or(o_id)
        .ok_or(bad("phone_number_id: the ID of the sending phone number"))?;
    let template = form
        .template
        .clone()
        .or(o_template)
        .ok_or(bad("template: the name of the approved template"))?;
    let language = form
        .language
        .clone()
        .or(o_language)
        .unwrap_or_else(|| whatsapp::DEFAULT_LANGUAGE.to_owned());
    let mut to = form
        .to
        .clone()
        .or(o_to)
        .ok_or(bad("to: at least one phone number"))?;
    // Once each, in the order typed.
    let mut seen = Vec::new();
    to.retain(|n| {
        let fresh = !seen.contains(n);
        if fresh {
            seen.push(n.clone());
        }
        fresh
    });
    if !whatsapp::phone_number_id_ok(&phone_number_id) {
        return Err(bad("phone_number_id: 5 to 24 digits, as Meta shows it"));
    }
    if !whatsapp::template_ok(&template) {
        return Err(bad(
            "template: lower case letters, digits and underscores, as registered with Meta",
        ));
    }
    if !whatsapp::language_ok(&language) {
        return Err(bad("language: a Meta language code such as en_US or pt_BR"));
    }
    if to.is_empty()
        || to.len() > whatsapp::MAX_RECIPIENTS
        || !to.iter().all(|n| whatsapp::phone_ok(n))
    {
        return Err(bad(
            "to: 1 to 20 phone numbers in international form, such as +919876543210",
        ));
    }
    let config = Config::Whatsapp {
        phone_number_id,
        template,
        language,
        to,
    };
    // The token is sealed for the sending number it is used with, like a password for its server.
    let moved = old.is_some_and(|o| super::target(o) != super::target(&config));
    let secret = match &form.access_token {
        Some(t) if whatsapp::token_ok(t.expose()) => Some(t.clone()),
        Some(_) => {
            return Err(bad(
                "access_token: up to 1024 characters, no spaces or line breaks",
            ));
        }
        None if old.is_some() && moved => {
            return Err(bad(
                "access_token: enter the access token again when the phone number ID changes",
            ));
        }
        None if old.is_some() => None,
        None => {
            return Err(bad(
                "access_token: the token of the WhatsApp Business account",
            ));
        }
    };
    Ok((config, secret))
}

/// Sorted and without repeats.
fn sorted(mut ids: Vec<i64>) -> Vec<i64> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Every id is a project the caller sees.
async fn check_projects(c: &impl db::Conn, access: &Access, ids: &[i64]) -> Result<(), Fail> {
    for id in ids {
        if db::projects::get(c, access, *id).await?.is_none() {
            return Err(bad("projects: every ID must be a project"));
        }
    }
    Ok(())
}

fn conflict() -> Fail {
    Fail::Status(StatusCode::CONFLICT, "another channel has that name")
}

fn missing() -> Fail {
    Fail::Status(StatusCode::NOT_FOUND, "not found")
}

pub async fn add(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Json(form): Json<Form>,
) -> Result<Json<Id>, Fail> {
    let name = check_name(
        form.name
            .as_deref()
            .ok_or(bad("name: 1 to 64 characters"))?,
    )?;
    let (config, secret) = build(&form, None)?;
    let secret = secret.ok_or(bad("the address or password is missing"))?;
    let enabled = form.enabled.unwrap_or(true);
    let all_projects = form.all_projects.unwrap_or(false);
    let allowed = sorted(form.projects.clone().unwrap_or_default());
    let access = Access::of(&by);
    let tx = app.store.begin().await?;
    check_projects(&tx, &access, &allowed).await?;
    if db::notify::channel_count(&tx, &access).await? >= MAX_CHANNELS {
        return Err(Fail::Status(StatusCode::CONFLICT, "too many channels"));
    }
    // The secret is sealed with the ID of its row, so that it cannot be moved to another. The
    // row is made first, as an empty chat channel, for its ID: `store_config` writes the real
    // settings in the same transaction.
    let id = db::notify::insert_channel(&tx, &access, &name, enabled, all_projects)
        .await?
        .ok_or_else(conflict)?;
    db::notify::store_config(&tx, &access, id, &config).await?;
    let sealed = app
        .key
        .seal(&secret_purpose(id, &config), secret.expose().as_bytes())?;
    db::notify::set_secret(&tx, &access, id, sealed).await?;
    db::notify::set_grants(&tx, &access, id, &allowed).await?;
    let detail = format!("{}: {name}", config.kind());
    let target = audit::Target::default();
    audit::record(&tx, audit::by(&by), "channel_added", target, &detail).await?;
    tx.commit().await?;
    Ok(Json(Id { id }))
}

pub async fn change(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Form>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&by);
    let tx = app.store.begin().await?;
    let old = db::notify::channel(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    let old_allowed: Vec<i64> = db::notify::grants(&tx, &access, Some(id))
        .await?
        .into_iter()
        .map(|g| g.project_id)
        .collect();
    let old_config = db::notify::load_config(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    let (config, secret) = build(&form, Some(&old_config))?;
    let name = match &form.name {
        Some(n) => check_name(n)?,
        None => old.name.clone(),
    };
    let enabled = form.enabled.unwrap_or(old.enabled);
    if db::notify::name_taken(&tx, &access, &name, id).await? {
        return Err(conflict());
    }
    // What changed, by name: never the values.
    let mut changed = Vec::new();
    if name != old.name {
        changed.push("name");
    }
    if enabled != old.enabled {
        changed.push(if enabled { "enabled" } else { "disabled" });
    }
    if config != old_config {
        changed.push("settings");
    }
    let all_projects = form.all_projects.unwrap_or(old.all_projects);
    let allowed = form.projects.clone().map_or(old_allowed.clone(), sorted);
    check_projects(&tx, &access, &allowed).await?;
    if all_projects != old.all_projects || allowed != old_allowed {
        changed.push("availability");
    }
    if secret.is_some() {
        changed.push(match config.kind() {
            "chat" => "webhook address",
            "whatsapp" => "access token",
            _ => "password",
        });
    }
    if changed.is_empty() {
        return Ok(StatusCode::NO_CONTENT);
    }
    db::notify::update_channel(&tx, &access, id, &name, enabled, all_projects).await?;
    db::notify::store_config(&tx, &access, id, &config).await?;
    db::notify::set_grants(&tx, &access, id, &allowed).await?;
    // A project that may no longer use the channel stops using it: its commit text does not
    // keep going to people the admin has not chosen for it.
    let removed = if all_projects {
        0
    } else {
        db::notify::drop_ungranted(&tx, &access, id).await?
    };
    if removed > 0 {
        changed.push("project choices removed");
    }
    if let Some(secret) = secret {
        // Sealed for the settings it now has.
        let sealed = app
            .key
            .seal(&secret_purpose(id, &config), secret.expose().as_bytes())?;
        db::notify::set_secret(&tx, &access, id, sealed).await?;
    }
    let detail = format!("{name}: {}", changed.join(", "));
    let target = audit::Target::default();
    audit::record(&tx, audit::by(&by), "channel_changed", target, &detail).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Its subscriptions and what waits to be sent go with it.
pub async fn remove(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    let access = Access::of(&by);
    let tx = app.store.begin().await?;
    let old = db::notify::delete_channel(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    let detail = format!("{}: {}", old.kind, old.name);
    let target = audit::Target::default();
    audit::record(&tx, audit::by(&by), "channel_deleted", target, &detail).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestForm {
    /// Which state the sample shows: `success` (the default), `failure`, `cancelled`,
    /// `timed_out` or `lost`.
    outcome: Option<String>,
}

#[derive(Serialize)]
pub struct Tested {
    ok: bool,
    /// Something to know about a message that was sent.
    note: String,
    /// Why not: a fixed phrase and a status code, never what the other side answered.
    error: String,
}

/// Sends a sample now, outside the outbox, and says how it went.
pub async fn test(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
    form: Option<Json<TestForm>>,
) -> Result<Json<Tested>, Fail> {
    let outcome = match form.and_then(|f| f.0.outcome) {
        None => Outcome::Success,
        Some(o) => Outcome::parse(&o).ok_or(bad(
            "outcome: success, failure, cancelled, timed_out or lost",
        ))?,
    };
    let access = Access::of(&by);
    let row = db::notify::channel(&app.store, &access, id)
        .await?
        .ok_or_else(missing)?;
    let config = db::notify::load_config(&app.store, &access, id)
        .await?
        .ok_or_else(missing)?;
    let result = match open_secret(&app, id, &config, &row.secret) {
        Some(secret) => super::send_test(&app, &config, &secret, id, outcome).await,
        None => Err(super::Failure::refused(UNOPENABLE)),
    };
    let sample = super::Event::sample(outcome);
    let linkless = super::link(&app, &sample).is_none();
    let whatsapp_to = match &config {
        Config::Whatsapp { to, .. } => Some(to.len()),
        _ => None,
    };
    let detail = format!(
        "{}: {}",
        row.name,
        if result.is_ok() { "sent" } else { "failed" }
    );
    let target = audit::Target::default();
    audit::record(
        &app.store,
        audit::by(&by),
        "channel_tested",
        target,
        &detail,
    )
    .await?;
    Ok(Json(match result {
        Ok(()) => Tested {
            ok: true,
            note: match (whatsapp_to, linkless) {
                (Some(n), _) => format!(
                    "Meta accepted it for {n} recipient{}. Whether it reached the phone is not known here.{}",
                    if n == 1 { "" } else { "s" },
                    if linkless {
                        " The link in it says that FLOWGRID_EXTERNAL_URL is not set."
                    } else {
                        ""
                    }
                ),
                (None, true) => "Sent without a link: FLOWGRID_EXTERNAL_URL is not set, so the Open run button is left out.".into(),
                (None, false) => String::new(),
            },
            error: String::new(),
        },
        Err(failure) => Tested {
            ok: false,
            note: String::new(),
            error: failure.why,
        },
    }))
}

#[derive(Serialize)]
pub struct Choice {
    id: i64,
    name: String,
    kind: String,
    enabled: bool,
    /// `all`, `failures`, `recovery`, or none.
    rule: Option<String>,
}

/// The channels this project may use, and what it uses of them: all of them for an admin, and
/// for a maintainer those that are open to every project or to this one. Names and kinds only:
/// nothing about where they send.
pub async fn project_get(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Extension(access): Extension<ProjectAccess>,
) -> Result<Json<Vec<Choice>>, Fail> {
    let rows =
        db::notify::project_channels(&app.store, &Access::of(&by), access.project_id).await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| Choice {
                id: r.id,
                name: r.name,
                kind: r.kind,
                enabled: r.enabled,
                rule: r.rule,
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscribe {
    channel_id: i64,
    /// Absent or null stops the project using the channel.
    rule: Option<String>,
}

pub async fn project_set(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Extension(access): Extension<ProjectAccess>,
    Json(form): Json<Subscribe>,
) -> Result<StatusCode, Fail> {
    let rule = match &form.rule {
        Some(r) => Some(Rule::parse(r).ok_or(bad("rule: all, failures or recovery"))?),
        None => None,
    };
    let project = access.project_id;
    let tx = app.store.begin().await?;
    // A channel this project may not use answers like one that does not exist.
    let done =
        db::notify::set_subscription(&tx, &Access::of(&by), project, form.channel_id, rule).await?;
    let (action, detail) = match done {
        Subscribed::NoChannel => return Err(missing()),
        Subscribed::Unchanged => return Ok(StatusCode::NO_CONTENT),
        Subscribed::Set(name, rule) => ("notifications_set", format!("{name}: {}", rule.as_str())),
        Subscribed::Removed(name) => ("notifications_removed", name),
    };
    audit::record(
        &tx,
        audit::by(&by),
        action,
        audit::project(project),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
