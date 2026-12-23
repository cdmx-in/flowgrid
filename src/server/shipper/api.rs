//! The routes of log shipping. All of them are the admin's: the route table says so, and the
//! one gate in `server::router` enforces it. Nothing in an answer holds a secret.

use super::client::Failure;
use super::config::{AuthKind, Form, Settings};
use super::{SECRET_PURPOSE, setup, state_of};
use crate::server::auth::{Caller, Need};
use crate::server::db::Access;
use crate::server::db::shipping::{self, SecretChange};
use crate::server::{App, Fail, Route, audit, now};
use axum::Extension;
use axum::extract::{Json, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

pub fn routes() -> Vec<Route> {
    let g = |path, router| (Method::GET, path, Need::Admin, router);
    let p = |path, router| (Method::POST, path, Need::Admin, router);
    vec![
        g("/api/v1/shipping", get(show)),
        p("/api/v1/shipping/settings", post(save)),
        p("/api/v1/shipping/switch", post(switch)),
        p("/api/v1/shipping/reset", post(reset)),
        p("/api/v1/shipping/test", post(test)),
        p("/api/v1/shipping/inspect", post(inspect)),
        p("/api/v1/shipping/template", post(template)),
        p("/api/v1/shipping/retention", post(retention)),
        p("/api/v1/shipping/index", post(index)),
        p("/api/v1/shipping/test-event", post(test_event)),
        p(
            "/api/v1/shipping/test-event/remove",
            post(remove_test_event),
        ),
    ]
}

fn bad(message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "error": message.into() })),
    )
        .into_response()
}

async fn record(app: &App, user: &Caller, action: &str, detail: &str) -> Result<(), Fail> {
    audit::record(
        &app.store,
        audit::by(user),
        action,
        audit::Target::default(),
        detail,
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// What the page reads

#[derive(Serialize)]
pub struct SettingsView {
    enabled: bool,
    paused: bool,
    url: String,
    auth_kind: &'static str,
    username: String,
    secret_set: bool,
    /// The last two characters of an API key. Never any of a password.
    secret_hint: String,
    ca_pem: String,
    index_prefix: String,
    rotation: &'static str,
    instance: String,
    ship_step_logs: bool,
    ship_audit_events: bool,
    ship_run_events: bool,
    ship_existing: bool,
    batch_documents: usize,
    batch_bytes: usize,
    flush_seconds: u64,
    gzip: bool,
    index_shards: u32,
    index_replicas: u32,
    refresh_seconds: u32,
    retention_days: u32,
    keep_max_days: u32,
    dashboards_url: String,
}

#[derive(Serialize)]
pub struct StatusView {
    state: &'static str,
    last_success_at: Option<i64>,
    last_error: Option<Failure>,
    last_error_at: Option<i64>,
    documents_shipped: i64,
    documents_skipped: i64,
    retried: u64,
    skipped_since_start: u64,
    last_skip: Option<String>,
    /// Bytes of step logs not shipped yet, in the steps looked at.
    pending_log_bytes: u64,
    pending_steps: usize,
    /// Audit rows and run events not shipped yet.
    pending_events: i64,
    current_index: String,
    buffered_bytes: usize,
    buffered_peak: usize,
    cluster: Option<String>,
}

#[derive(Serialize)]
pub struct View {
    settings: SettingsView,
    status: StatusView,
    /// One document of each kind, as it would be sent.
    samples: serde_json::Value,
}

fn settings_view(s: &Settings) -> SettingsView {
    SettingsView {
        enabled: s.enabled,
        paused: s.paused,
        url: s.url.clone(),
        auth_kind: s.auth_kind.as_str(),
        username: s.username.clone(),
        secret_set: s.sealed_secret.is_some(),
        secret_hint: s.secret_hint.clone(),
        ca_pem: s.ca_pem.clone(),
        index_prefix: s.index_prefix.clone(),
        rotation: s.rotation.as_str(),
        instance: s.instance.clone(),
        ship_step_logs: s.kinds.step_logs,
        ship_audit_events: s.kinds.audit_events,
        ship_run_events: s.kinds.run_events,
        ship_existing: s.ship_existing,
        batch_documents: s.batch_documents,
        batch_bytes: s.batch_bytes,
        flush_seconds: s.flush_seconds,
        gzip: s.gzip,
        index_shards: s.shards,
        index_replicas: s.replicas,
        refresh_seconds: s.refresh_seconds,
        retention_days: s.retention_days,
        keep_max_days: setup::policy_age_days(s),
        dashboards_url: s.dashboards_url.clone(),
    }
}

/// How far behind the shipper is: the unshipped bytes of the first steps that have any, and
/// the rows of the two tables.
async fn lag(app: &App, access: &Access, s: &Settings) -> anyhow::Result<(u64, usize, i64)> {
    if !s.enabled {
        return Ok((0, 0, 0));
    }
    let (audit, events) = shipping::pending_rows(&app.store, access).await?;
    let (mut bytes, mut steps) = (0u64, 0usize);
    if s.kinds.step_logs {
        // The first 500 steps with work left: enough to say how far behind, cheap enough to ask.
        for c in shipping::backlog(&app.store, access, s.first_run_id, 500).await? {
            let path = app
                .data_dir
                .join(format!("logs/{}-{}.log", c.run_id, c.step_index));
            let len = tokio::fs::metadata(path).await.map_or(0, |m| m.len());
            let behind = len.saturating_sub(u64::try_from(c.offset).unwrap_or(0));
            if behind > 0 {
                bytes += behind;
                steps += 1;
            }
        }
    }
    let rows = i64::from(s.kinds.audit_events) * audit + i64::from(s.kinds.run_events) * events;
    Ok((bytes, steps, rows))
}

async fn view(app: &App, access: &Access) -> Result<Json<View>, Fail> {
    let s = shipping::load(&app.store, access).await?;
    let stats = app.shipping.stats();
    let (pending_log_bytes, pending_steps, pending_events) =
        app.shipping.lag_cached(lag(app, access, &s)).await?;
    Ok(Json(View {
        status: StatusView {
            state: state_of(&s),
            last_success_at: s.last_success_at,
            last_error: stats.last_error,
            last_error_at: stats.last_error_at,
            documents_shipped: s.documents_shipped,
            documents_skipped: s.documents_skipped,
            retried: stats.retried,
            skipped_since_start: stats.skipped_since_start,
            last_skip: stats.last_skip,
            pending_log_bytes,
            pending_steps,
            pending_events,
            current_index: setup::current_index(&s),
            buffered_bytes: stats.buffered_bytes,
            buffered_peak: stats.buffered_peak,
            cluster: stats.cluster,
        },
        samples: super::docs::samples(&s, now()),
        settings: settings_view(&s),
    }))
}

pub async fn show(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<View>, Fail> {
    view(&app, &Access::of(&user)).await
}

// ---------------------------------------------------------------------------------------
// Settings

/// Names of what changed, for the audit entry. Never a value.
fn changed(a: &Settings, b: &Settings, secret: &SecretChange) -> Vec<&'static str> {
    let mut names = Vec::new();
    let mut note = |differs: bool, name| {
        if differs {
            names.push(name);
        }
    };
    note(a.url != b.url, "address");
    note(a.auth_kind != b.auth_kind, "authentication");
    note(a.username != b.username, "user name");
    note(!matches!(secret, SecretChange::Keep), "password or key");
    note(a.ca_pem != b.ca_pem, "CA certificate");
    note(a.index_prefix != b.index_prefix, "index prefix");
    note(a.rotation != b.rotation, "index rotation");
    note(a.instance != b.instance, "instance name");
    note(a.kinds != b.kinds, "what is shipped");
    note(a.ship_existing != b.ship_existing, "ship existing");
    note(
        (a.batch_documents, a.batch_bytes, a.flush_seconds, a.gzip)
            != (b.batch_documents, b.batch_bytes, b.flush_seconds, b.gzip),
        "batching",
    );
    note(
        (a.shards, a.replicas, a.refresh_seconds) != (b.shards, b.replicas, b.refresh_seconds),
        "index settings",
    );
    note(a.retention_days != b.retention_days, "retention");
    note(a.dashboards_url != b.dashboards_url, "dashboards address");
    names
}

pub async fn save(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Form>,
) -> Result<Response, Fail> {
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let before = shipping::load(&tx, &access).await?;
    let (after, secret) = match form.apply(before.clone()) {
        Ok(done) => done,
        Err(message) => return Ok(bad(message)),
    };
    let secret = match secret {
        None => SecretChange::Keep,
        Some(text) if text.is_empty() => SecretChange::Clear,
        Some(text) => SecretChange::Set {
            sealed: app.key.seal(SECRET_PURPOSE, text.as_bytes())?,
            hint: if after.auth_kind == AuthKind::ApiKey {
                text.chars()
                    .rev()
                    .take(2)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect()
            } else {
                String::new()
            },
        },
    };
    let names = changed(&before, &after, &secret);
    shipping::save(&tx, &access, &after, secret, now()).await?;
    if !names.is_empty() {
        audit::record(
            &tx,
            audit::by(&user),
            "log_shipping_settings",
            audit::Target::default(),
            &names.join(", "),
        )
        .await?;
    }
    tx.commit().await?;
    app.shipping.wake.notify_one();
    Ok(view(&app, &access).await?.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Switch {
    enabled: Option<bool>,
    paused: Option<bool>,
}

pub async fn switch(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Switch>,
) -> Result<Response, Fail> {
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let s = shipping::load(&tx, &access).await?;
    let (enabled, paused) = (
        form.enabled.unwrap_or(s.enabled),
        form.paused.unwrap_or(s.paused),
    );
    if enabled && !s.enabled {
        if s.url.is_empty() {
            return Ok(bad("Set the cluster address first."));
        }
        if !s.kinds.any() {
            return Ok(bad("Choose what to ship first."));
        }
        shipping::seed(&tx, &access, s.ship_existing).await?;
    }
    shipping::set_switch(&tx, &access, enabled, paused, now()).await?;
    for (changed, what) in [
        (enabled != s.enabled, if enabled { "on" } else { "off" }),
        (
            paused != s.paused,
            if paused { "paused" } else { "resumed" },
        ),
    ] {
        if changed {
            audit::record(
                &tx,
                audit::by(&user),
                "log_shipping_switch",
                audit::Target::default(),
                what,
            )
            .await?;
        }
    }
    tx.commit().await?;
    app.shipping.wake.notify_one();
    Ok(view(&app, &access).await?.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirm {
    #[serde(default)]
    confirm: bool,
}

pub async fn reset(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Confirm>,
) -> Result<Response, Fail> {
    if !form.confirm {
        return Ok(bad(
            "Resetting the checkpoints ships everything again: confirm it.",
        ));
    }
    // First, before the connection is taken: a batch that commits from here on sees the new
    // generation and writes nothing. The commit asks again inside its own transaction.
    app.shipping.bump_generation();
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    shipping::reset(&tx, &access).await?;
    audit::record(
        &tx,
        audit::by(&user),
        "log_shipping_reset",
        audit::Target::default(),
        "",
    )
    .await?;
    tx.commit().await?;
    app.shipping.bump_generation();
    app.shipping.wake.notify_one();
    Ok(view(&app, &access).await?.into_response())
}

// ---------------------------------------------------------------------------------------
// The setup buttons

/// Credentials for one step. Used for that request and dropped: no handler stores them, and
/// none of them is written to the audit log.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Creds {
    kind: String,
    username: Option<String>,
    password: Option<String>,
    key: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Step {
    credentials: Option<Creds>,
    #[serde(default)]
    update: bool,
    #[serde(default)]
    confirm: bool,
    id: Option<String>,
}

/// Everything a step needs: the settings, the one-time sign-in, and a place in the line.
struct Ready {
    settings: Settings,
    once: Option<super::config::Auth>,
    used_once: bool,
    _slot: tokio::sync::OwnedSemaphorePermit,
}

async fn ready(
    app: &App,
    access: &Access,
    creds: Option<Creds>,
) -> Result<Result<Ready, Response>, Fail> {
    let Some(slot) = app.shipping.slot() else {
        let busy = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(
                serde_json::json!({"error": "Too many setup steps are running. Try again in a moment."}),
            ),
        );
        return Ok(Err(busy.into_response()));
    };
    let used_once = creds.is_some();
    let once = match creds {
        None => None,
        Some(c) => match setup::once_auth(&c.kind, c.username, c.password, c.key) {
            Ok(auth) => Some(auth),
            Err(message) => return Ok(Err(bad(message))),
        },
    };
    let settings = shipping::load(&app.store, access).await?;
    Ok(Ok(Ready {
        settings,
        once,
        used_once,
        _slot: slot,
    }))
}

macro_rules! step {
    ($app:expr, $user:expr, $creds:expr) => {
        match ready(&$app, &Access::of(&$user), $creds).await? {
            Ok(ready) => ready,
            Err(response) => return Ok(response),
        }
    };
}

fn with_once(detail: &str, used: bool) -> String {
    if used {
        format!("{detail}, with credentials for this step only")
    } else {
        detail.to_owned()
    }
}

pub async fn test(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Step>,
) -> Result<Response, Fail> {
    let r = step!(app, user, form.credentials);
    let report = setup::test_connection(&app, &r.settings, r.once).await;
    if report.ok {
        app.shipping.note_cluster(format!(
            "{} {} ({})",
            report.cluster_name, report.version, report.health
        ));
    }
    let detail = match &report.failure {
        None => "ok".to_owned(),
        Some(f) => format!("failed: {:?}", f.kind),
    };
    record(
        &app,
        &user,
        "log_shipping_tested",
        &with_once(&detail, r.used_once),
    )
    .await?;
    Ok(Json(report).into_response())
}

pub async fn inspect(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Step>,
) -> Result<Response, Fail> {
    let r = step!(app, user, form.credentials);
    Ok(Json(setup::inspect(&app, &r.settings, r.once).await).into_response())
}

pub async fn template(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Step>,
) -> Result<Response, Fail> {
    let r = step!(app, user, form.credentials);
    let done = setup::apply_template(&app, &r.settings, r.once, form.update).await;
    let version = done.plan.as_ref().map_or(0, |p| p.version);
    record(
        &app,
        &user,
        "log_shipping_template",
        &with_once(&format!("{} v{version}", done.outcome), r.used_once),
    )
    .await?;
    Ok(Json(done).into_response())
}

pub async fn retention(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Step>,
) -> Result<Response, Fail> {
    if !form.confirm {
        return Ok(bad(
            "This policy deletes data in OpenSearch when it ages: confirm it.",
        ));
    }
    let r = step!(app, user, form.credentials);
    let done = setup::apply_policy(&app, &r.settings, r.once, form.update).await;
    let detail = format!(
        "{}, keep {} to {} days",
        done.outcome,
        r.settings.retention_days,
        setup::policy_age_days(&r.settings)
    );
    record(
        &app,
        &user,
        "log_shipping_retention",
        &with_once(&detail, r.used_once),
    )
    .await?;
    Ok(Json(done).into_response())
}

pub async fn index(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Step>,
) -> Result<Response, Fail> {
    let r = step!(app, user, form.credentials);
    let made = setup::create_index(&app, &r.settings, r.once).await;
    record(
        &app,
        &user,
        "log_shipping_index",
        &with_once(&format!("{} {}", made.outcome, made.index), r.used_once),
    )
    .await?;
    Ok(Json(made).into_response())
}

pub async fn test_event(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Step>,
) -> Result<Response, Fail> {
    let r = step!(app, user, form.credentials);
    let sent = setup::send_test_event(&app, &r.settings, r.once).await;
    record(
        &app,
        &user,
        "log_shipping_test_event",
        &with_once(sent.outcome, r.used_once),
    )
    .await?;
    Ok(Json(sent).into_response())
}

pub async fn remove_test_event(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(form): Json<Step>,
) -> Result<Response, Fail> {
    let Some(id) = form.id else {
        return Ok(bad("id: the test event to remove"));
    };
    let r = step!(app, user, form.credentials);
    let removed = setup::remove_test_event(&app, &r.settings, r.once, &id).await;
    record(
        &app,
        &user,
        "log_shipping_test_event_removed",
        &with_once(removed.outcome, r.used_once),
    )
    .await?;
    Ok(Json(removed).into_response())
}
