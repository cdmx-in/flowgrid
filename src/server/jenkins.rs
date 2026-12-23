//! The Jenkins migration wizard's API. Admin only, all of it. The token is sealed under the
//! master key, bound to its connection and address, and no response or log line ever holds it.

use super::auth::Caller;
use super::db::jenkins as store;
use super::db::{self, Access};
use super::{App, Fail, audit, now, projects};
use crate::jenkins::analyze::{self, Kind};
use crate::jenkins::client::{self, Client, Config, Limits, Secret};
use crate::jenkins::findings::{self, Class};
use crate::jenkins::migrate::{self, Phase, project_name};
use crate::jenkins::report::{self, JobLine, Overview};
use crate::jenkins::scan;
use axum::Extension;
use axum::extract::{Json, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zeroize::Zeroizing;

fn bad(message: &'static str) -> Fail {
    Fail::Status(StatusCode::BAD_REQUEST, message)
}

fn missing() -> Fail {
    Fail::Status(StatusCode::NOT_FOUND, "not found")
}

/// What an admin may learn when Jenkins cannot be used: a few classes, not the detail. An admin
/// can point this server at any address, so the way it fails must not describe the network
/// behind it (a refused connection, a timeout and a bad certificate read the same).
fn coarse(error: &client::Error) -> String {
    use client::Error as E;
    match error {
        E::Config(why) => (*why).to_owned(),
        E::Status(401 | 403) => "Jenkins refused the user name or token".to_owned(),
        E::Connect | E::Timeout | E::Certificate => {
            "could not reach Jenkins: check the address, the port and the certificate".to_owned()
        }
        E::Cancelled => "cancelled by an admin".to_owned(),
        E::Budget => "the request budget for one scan is used up".to_owned(),
        E::TooLarge | E::Redirected | E::Format(_) | E::Status(_) => {
            "Jenkins did not answer as expected".to_owned()
        }
    }
}

fn refused(error: &client::Error) -> Response {
    let (status, code) = match error {
        client::Error::Config(_) => (StatusCode::BAD_REQUEST, "bad_request"),
        _ => (StatusCode::BAD_GATEWAY, "bad_gateway"),
    };
    super::error_response(status, code, &coarse(error))
}

/// Where a sealed token may be opened again: this connection, this address, this user.
fn purpose(id: i64, url: &str, user: &str) -> String {
    format!("jenkins-token:{id}:{url}:{user}")
}

fn one_line(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

#[derive(Serialize)]
pub struct ScanView {
    state: String,
    phase: String,
    done: i64,
    total: i64,
    requests: i64,
    error: String,
    started_at: i64,
    finished_at: Option<i64>,
}

fn scan_view(s: store::Scan) -> ScanView {
    ScanView {
        state: s.state,
        phase: s.phase,
        done: s.done,
        total: s.total,
        requests: s.requests,
        error: s.error,
        started_at: s.started_at,
        finished_at: s.finished_at,
    }
}

#[derive(Serialize)]
pub struct ConnectionView {
    id: i64,
    name: String,
    url: String,
    user: String,
    has_token: bool,
    allow_plain_http: bool,
    has_ca: bool,
    jobs: i64,
    imported: i64,
    scan: Option<ScanView>,
}

pub async fn connections(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
) -> Result<Json<Vec<ConnectionView>>, Fail> {
    let lines = store::connections(&app.store, &Access::of(&user)).await?;
    Ok(Json(
        lines
            .into_iter()
            .map(|l| ConnectionView {
                id: l.connection.id,
                name: l.connection.name,
                url: l.connection.base_url,
                user: l.connection.username,
                has_token: l.connection.token_sealed.is_some(),
                allow_plain_http: l.connection.allow_plain_http,
                has_ca: !l.connection.ca_pem.is_empty(),
                jobs: l.jobs,
                imported: l.imported,
                scan: l.scan.map(scan_view),
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    id: Option<i64>,
    name: String,
    url: String,
    user: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    store_token: bool,
    #[serde(default)]
    ca_pem: String,
    #[serde(default)]
    allow_plain_http: bool,
}

const MAX_CA: usize = 64 * 1024;

/// A configuration that would work, checked as far as it can be without calling Jenkins.
fn checked_client(
    url: &str,
    user: &str,
    token: &str,
    ca: &str,
    plain: bool,
) -> Result<Client, Response> {
    Client::new(Config {
        url: url.to_owned(),
        user: user.to_owned(),
        token: Secret::new(token),
        ca_pem: (!ca.trim().is_empty()).then(|| ca.to_owned()),
        allow_plain_http: plain,
        limits: Limits::default(),
    })
    .map_err(|e| refused(&e))
}

/// A connection is one per address and user: a second one for the same pair, made or edited into
/// being, is a conflict, not an internal error.
fn connection_error(error: db::Error) -> Fail {
    if db::is_unique_violation(&error) {
        Fail::Status(
            StatusCode::CONFLICT,
            "this Jenkins is connected already, for this user",
        )
    } else {
        error.into()
    }
}

pub async fn save(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(mut form): Json<Save>,
) -> Result<Response, Fail> {
    let token = Zeroizing::new(std::mem::take(&mut form.token));
    if !one_line(&form.name, 64) {
        return Err(bad("name: 1 to 64 characters, one line"));
    }
    if !one_line(&form.user, 128) {
        return Err(bad("user: 1 to 128 characters, one line"));
    }
    if token.len() > 512 || form.ca_pem.len() > MAX_CA {
        return Err(bad("the token or the certificate is too long"));
    }
    let parsed = client::check_url(&form.url, form.allow_plain_http).map_err(|e| match e {
        client::Error::Config(why) => Fail::Status(StatusCode::BAD_REQUEST, why),
        _ => bad("the address is not usable"),
    })?;
    if form.allow_plain_http && parsed.scheme() != "http" {
        return Err(bad("the plain http box is only for http addresses"));
    }
    let base = parsed.as_str().trim_end_matches('/').to_owned();
    // Rejects a certificate that is not PEM before anything is stored.
    if let Err(response) =
        checked_client(&base, &form.user, "x", &form.ca_pem, form.allow_plain_http)
    {
        return Ok(response);
    }
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let id = match form.id {
        None => {
            if form.store_token && token.is_empty() {
                return Err(bad(
                    "enter the API token, or choose to use it for this session only",
                ));
            }
            let new = store::NewConnection {
                name: &form.name,
                base_url: &base,
                username: &form.user,
                ca_pem: &form.ca_pem,
                allow_plain_http: form.allow_plain_http,
            };
            let made = store::insert_connection(&tx, &access, now(), &new).await;
            match made {
                Ok(id) => id,
                Err(e) => return Err(connection_error(e)),
            }
        }
        Some(id) => {
            let old = store::connection(&tx, &access, id)
                .await?
                .ok_or_else(missing)?;
            if old.base_url != base || old.allow_plain_http != form.allow_plain_http {
                return Err(bad(
                    "the address and the plain http choice cannot change: add a new connection",
                ));
            }
            store::update_connection(
                &tx,
                &access,
                now(),
                id,
                &form.name,
                &form.user,
                if form.ca_pem.is_empty() {
                    &old.ca_pem
                } else {
                    &form.ca_pem
                },
            )
            .await
            .map_err(connection_error)?;
            if old.username != form.user {
                // The sealed token belongs to the old user name.
                store::set_token(&tx, &access, id, None).await?;
                if form.store_token && token.is_empty() {
                    return Err(bad("enter the API token of the new user"));
                }
            } else if form.store_token && token.is_empty() && old.token_sealed.is_none() {
                return Err(bad(
                    "enter the API token, or choose to use it for this session only",
                ));
            }
            id
        }
    };
    if form.store_token && !token.is_empty() {
        let sealed = app
            .key
            .seal(&purpose(id, &base, &form.user), token.as_bytes())?;
        store::set_token(&tx, &access, id, Some(&sealed)).await?;
    } else if !form.store_token {
        store::set_token(&tx, &access, id, None).await?;
    }
    let mut detail = format!(
        "{base} as {}, token {}",
        form.user,
        if form.store_token {
            "stored, sealed"
        } else {
            "for this session only"
        }
    );
    if form.allow_plain_http {
        detail.push_str(", plain http acknowledged: credentials are sent unencrypted");
    }
    let action = if form.id.is_some() {
        "jenkins_connection_changed"
    } else {
        "jenkins_connection_added"
    };
    audit::record(
        &tx,
        audit::by(&user),
        action,
        audit::Target::default(),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(super::api::Id { id }).into_response())
}

pub async fn remove(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    // A scan that is running for it stops at its next request.
    if let Some(flag) = running_scan(&app, id) {
        flag.store(true, Ordering::Relaxed);
    }
    let access = Access::of(&user);
    let tx = app.store.begin().await?;
    let old = store::connection(&tx, &access, id)
        .await?
        .ok_or_else(missing)?;
    store::delete_connection(&tx, &access, id).await?;
    let detail = format!("{} ({})", old.name, old.base_url);
    audit::record(
        &tx,
        audit::by(&user),
        "jenkins_connection_removed",
        audit::Target::default(),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// At start-up: nothing is running, whatever a stopped server left behind.
pub async fn fail_interrupted(data: &db::Db) -> Result<(), db::Error> {
    store::fail_interrupted(data, &Access::system(), now()).await
}

/// The cancel flag of the scan that is running for this connection, if one is.
fn running_scan(app: &App, id: i64) -> Option<Arc<AtomicBool>> {
    app.jenkins_scans.lock().ok()?.get(&id).cloned()
}

/// A scan task that is alive. Dropping it, however the task ends, makes room for the next.
struct Running {
    app: App,
    id: i64,
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Ok(mut running) = self.app.jenkins_scans.lock() {
            running.remove(&self.id);
        }
    }
}

/// The client for a saved connection. The token is the one given now, else the stored one.
async fn client_of(
    app: &App,
    access: &Access,
    id: i64,
    given: &str,
) -> Result<(store::Connection, Client), Response> {
    let internal =
        |_| Fail::Status(StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response();
    let Some(connection) = store::connection(&app.store, access, id)
        .await
        .map_err(internal)?
    else {
        return Err(missing().into_response());
    };
    let token = if !given.is_empty() {
        Zeroizing::new(given.to_owned())
    } else {
        stored_token(app, &connection).map_err(|f| f.into_response())?
    };
    let client = checked_client(
        &connection.base_url,
        &connection.username,
        &token,
        &connection.ca_pem,
        connection.allow_plain_http,
    )?;
    Ok((connection, client))
}

/// The sealed token of a connection, opened. It opens only for its own connection, address and user.
fn stored_token(app: &App, connection: &store::Connection) -> Result<Zeroizing<String>, Fail> {
    let Some(sealed) = &connection.token_sealed else {
        return Err(bad("enter the API token: it is not stored"));
    };
    let opened = app
        .key
        .open(
            &purpose(connection.id, &connection.base_url, &connection.username),
            sealed,
        )
        .map(Zeroizing::new);
    opened
        .ok()
        .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok())
        .map(Zeroizing::new)
        .ok_or_else(|| bad("the stored token cannot be opened: enter it again"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Test {
    connection_id: Option<i64>,
    url: String,
    user: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    ca_pem: String,
    /// Not trusted: plain http is only ever used for a saved connection that has the
    /// acknowledgement stored.
    #[serde(default)]
    #[allow(dead_code)]
    allow_plain_http: bool,
}

#[derive(Serialize)]
struct Permission {
    key: &'static str,
    label: &'static str,
    ok: bool,
}

#[derive(Serialize)]
struct Tested {
    version: String,
    user: String,
    full_name: String,
    anonymous: bool,
    permissions: Vec<Permission>,
}

/// Connects once and says who it is and what it may read. Nothing is stored, and each test
/// is in the audit log (the address, never the token).
pub async fn test(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Json(mut form): Json<Test>,
) -> Result<Response, Fail> {
    if form.token.len() > 512 || form.ca_pem.len() > MAX_CA || !one_line(&form.user, 128) {
        return Err(bad("the user, the token or the certificate is not usable"));
    }
    let given = Zeroizing::new(std::mem::take(&mut form.token));
    let parsed = client::check_url(&form.url, true).map_err(|e| match e {
        client::Error::Config(why) => Fail::Status(StatusCode::BAD_REQUEST, why),
        _ => bad("the address is not usable"),
    })?;
    let base = parsed.as_str().trim_end_matches('/').to_owned();
    let plain = parsed.scheme() == "http";
    let saved = match form.connection_id {
        Some(id) => Some(
            store::connection(&app.store, &Access::of(&user), id)
                .await?
                .ok_or_else(missing)?,
        ),
        None => None,
    };
    // A saved connection's token, and plain http, go only to the address and user they were
    // saved with.
    let same = |c: &store::Connection| c.base_url == base && c.username == form.user;
    if plain
        && !saved
            .as_ref()
            .is_some_and(|c| same(c) && c.allow_plain_http)
    {
        return Err(bad(
            "plain http: save the connection with the plain http acknowledgement first, then test it",
        ));
    }
    let mut ca = form.ca_pem.clone();
    let token = if !given.is_empty() {
        given
    } else {
        let Some(c) = saved.as_ref().filter(|c| same(c)) else {
            return Err(bad("enter the API token"));
        };
        if ca.is_empty() {
            ca = c.ca_pem.clone();
        }
        stored_token(&app, c)?
    };
    {
        let tx = app.store.begin().await?;
        let host = parsed.host_str().unwrap_or("");
        let port = parsed.port().map_or(String::new(), |p| format!(":{p}"));
        let detail = format!(
            "{host}{port}, plain http {}",
            if plain { "yes" } else { "no" }
        );
        audit::record(
            &tx,
            audit::by(&user),
            "jenkins_connection_tested",
            audit::Target::default(),
            &detail,
        )
        .await?;
        tx.commit().await?;
    }
    let client = match checked_client(&base, &form.user, &token, &ca, plain) {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    let who = match client.identity().await {
        Ok(who) => who,
        Err(e) => return Ok(refused(&e)),
    };
    let readable = |r: Result<(), client::Error>| r.is_ok();
    let permissions = vec![
        Permission {
            key: "jobs",
            label: "Read jobs",
            ok: readable(client.jobs_visible().await),
        },
        Permission {
            key: "nodes",
            label: "Read nodes and labels",
            ok: readable(client.nodes().await.map(drop)),
        },
        Permission {
            key: "plugins",
            label: "Read the plugin list",
            ok: readable(client.plugins().await.map(drop)),
        },
    ];
    Ok(Json(Tested {
        version: who.version,
        user: who.name,
        full_name: who.full_name,
        anonymous: who.anonymous,
        permissions,
    })
    .into_response())
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ScanRequest {
    #[serde(default)]
    token: String,
}

pub async fn start_scan(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    body: Option<Json<ScanRequest>>,
) -> Result<Response, Fail> {
    let given = Zeroizing::new(
        body.map(|mut b| std::mem::take(&mut b.0.token))
            .unwrap_or_default(),
    );
    if given.len() > 512 {
        return Err(bad("the token is too long"));
    }
    let (connection, client) = match client_of(&app, &Access::of(&user), id, &given).await {
        Ok(found) => found,
        Err(response) => return Ok(response),
    };
    // Only one scan task per connection, for as long as the task is alive.
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut running = app
            .jenkins_scans
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned"))?;
        if running.contains_key(&id) {
            return Err(Fail::Status(
                StatusCode::CONFLICT,
                "a scan of this Jenkins is running",
            ));
        }
        running.insert(id, cancel.clone());
    }
    let alive = Running {
        app: app.clone(),
        id,
    };
    let Some(scan) = store::start_scan(&app.store, &Access::of(&user), now(), id).await? else {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "a scan of this Jenkins is running",
        ));
    };
    let tx = app.store.begin().await?;
    audit::record(
        &tx,
        audit::by(&user),
        "jenkins_scan_started",
        audit::Target::default(),
        &format!("{} ({})", connection.name, connection.base_url),
    )
    .await?;
    tx.commit().await?;
    let client = client.with_cancel(cancel.clone());
    tokio::spawn(async move {
        let limit = Duration::from_secs(store::STALE_SECS.unsigned_abs());
        let work = scan_work(&app, id, scan, &client, &cancel);
        if tokio::time::timeout(limit, work).await.is_err() {
            let _ = store::fail_scan(
                &app.store,
                &Access::system(),
                now(),
                scan,
                "the scan took too long and was stopped",
            )
            .await;
        }
        drop(alive);
    });
    Ok((StatusCode::ACCEPTED, Json(serde_json::json!({}))).into_response())
}

/// Asks the scan that is running to stop. It ends as `failed`, "cancelled by an admin".
pub async fn cancel_scan(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Fail> {
    let Some(flag) = running_scan(&app, id) else {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "no scan of this Jenkins is running",
        ));
    };
    flag.store(true, Ordering::Relaxed);
    let tx = app.store.begin().await?;
    audit::record(
        &tx,
        audit::by(&user),
        "jenkins_scan_cancelled",
        audit::Target::default(),
        &format!("connection {id}"),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stops the progress writer however the scan ends, a timeout included.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Lists, reads and analyses, and keeps the scan's row up to date. Ends as `done` or `failed`.
async fn scan_work(app: &App, connection: i64, scan: i64, client: &Client, cancel: &AtomicBool) {
    type Latest = Arc<Mutex<Option<(Phase, usize, usize, usize)>>>;
    let latest: Latest = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    let _stopper = StopOnDrop(stop.clone());
    let ticker = {
        let (app, latest, stop) = (app.clone(), latest.clone(), stop.clone());
        tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let now = latest.lock().ok().and_then(|l| *l);
                if let Some((phase, done, total, requests)) = now {
                    let name = if phase == Phase::Listing {
                        "listing"
                    } else {
                        "analysing"
                    };
                    let (d, t, r) = (
                        i64::try_from(done).unwrap_or(0),
                        i64::try_from(total).unwrap_or(0),
                        i64::try_from(requests).unwrap_or(0),
                    );
                    if let Err(e) =
                        store::progress(&app.store, &Access::system(), scan, name, d, t, r).await
                    {
                        tracing::warn!(error = format!("{e:#}"), "scan progress not saved");
                    }
                }
            }
        })
    };
    let result = migrate::scan(client, |p| {
        if let Ok(mut l) = latest.lock() {
            *l = Some((p.phase, p.done, p.total, p.requests));
        }
    })
    .await;
    stop.store(true, Ordering::Relaxed);
    let _ = ticker.await;
    match result {
        Ok(_) if cancel.load(Ordering::Relaxed) => {
            let _ = store::fail_scan(
                &app.store,
                &Access::system(),
                now(),
                scan,
                "cancelled by an admin",
            )
            .await;
        }
        Ok(scanned) => {
            let _ = store::progress(
                &app.store,
                &Access::system(),
                scan,
                "saving",
                i64::try_from(scanned.jobs.len()).unwrap_or(0),
                i64::try_from(scanned.jobs.len()).unwrap_or(0),
                i64::try_from(scanned.requests).unwrap_or(0),
            )
            .await;
            if let Err(e) = store::save_scan(
                &app.store,
                &Access::system(),
                now,
                connection,
                scan,
                &scanned,
            )
            .await
            {
                tracing::error!(error = format!("{e:#}"), "scan not saved");
                let _ = store::fail_scan(
                    &app.store,
                    &Access::system(),
                    now(),
                    scan,
                    "the result could not be saved",
                )
                .await;
            }
        }
        Err(e) => {
            let _ = store::fail_scan(&app.store, &Access::system(), now(), scan, &coarse(&e)).await;
        }
    }
}

pub async fn scan_state(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Json<Option<ScanView>>, Fail> {
    let access = Access::of(&user);
    if store::connection(&app.store, &access, id).await?.is_none() {
        return Err(missing());
    }
    Ok(Json(
        store::scan_state(&app.store, &access, id)
            .await?
            .map(scan_view),
    ))
}

#[derive(Serialize)]
pub struct JobView {
    id: i64,
    path: String,
    kind: String,
    class: String,
    status: String,
    disabled: bool,
    scm_url: String,
    labels: Vec<String>,
    suggested_labels: Vec<String>,
    plugins: Vec<String>,
    findings: Vec<findings::View>,
    project_id: Option<i64>,
    has_draft: bool,
    draft_edited: bool,
    placeholder_image: bool,
}

fn view(job: &store::Job) -> JobView {
    let mut suggested: Vec<String> = job
        .labels
        .iter()
        .filter(|(_, r)| !r.is_empty())
        .map(|(_, r)| r.clone())
        .collect();
    suggested.sort();
    suggested.dedup();
    JobView {
        id: job.id,
        path: job.path.clone(),
        kind: job.kind.clone(),
        class: job.class.clone(),
        status: job.status.clone(),
        disabled: job.disabled,
        scm_url: job.scm_url.clone(),
        labels: job.labels.iter().map(|(l, _)| l.clone()).collect(),
        suggested_labels: suggested,
        plugins: job.plugins.clone(),
        findings: job.findings.iter().map(findings::view).collect(),
        project_id: job.project_id,
        has_draft: job.draft.is_some(),
        draft_edited: job.draft_edited,
        placeholder_image: job.placeholder_image,
    }
}

fn status_name(status: &str) -> &'static str {
    match status {
        "draft_ready" => "draft_ready",
        "imported" => "imported",
        "needs_manual_work" => "needs_manual_work",
        _ => "not_started",
    }
}

/// The stored jobs as a report, with the projects they became.
async fn overview(app: &App, access: &Access, connection: i64) -> Result<(Overview, i64), Fail> {
    let jobs = store::jobs(&app.store, access, connection).await?;
    let inventory = store::inventory(&app.store, access, connection).await?;
    let names: HashMap<i64, String> = store::project_names(&app.store, access, connection)
        .await?
        .into_iter()
        .map(|p| (p.job_id, p.name))
        .collect();
    let lines = jobs
        .into_iter()
        .map(|j| JobLine {
            kind: Kind::parse(&j.kind).unwrap_or(Kind::Other),
            class: Class::parse(&j.class).unwrap_or(Class::Manual),
            status: status_name(&j.status),
            scm_url: j.scm_url.clone(),
            labels: j.labels.iter().map(|(l, _)| l.clone()).collect(),
            suggested_labels: j
                .labels
                .iter()
                .filter(|(_, r)| !r.is_empty())
                .map(|(_, r)| r.clone())
                .collect(),
            plugins: j.plugins.clone(),
            findings: j.findings.clone(),
            uses_credentials: j.uses_credentials,
            has_draft: j.draft.is_some(),
            placeholder_image: j.placeholder_image,
            project: names.get(&j.id).cloned(),
            path: j.path,
        })
        .collect();
    let nodes = inventory
        .nodes
        .into_iter()
        .map(|(name, labels, executors, online)| client::Node {
            name,
            labels,
            executors: u32::try_from(executors).unwrap_or(0),
            online,
        })
        .collect();
    let overview = Overview {
        version: inventory.version,
        folders: usize::try_from(inventory.folders).unwrap_or(0),
        jobs: lines,
        nodes,
        notes: inventory.notes,
    };
    Ok((overview, inventory.scanned_at))
}

#[derive(Serialize)]
pub struct Jobs {
    summary: report::Summary,
    jobs: Vec<JobView>,
}

pub async fn jobs(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Json<Jobs>, Fail> {
    let access = Access::of(&user);
    if store::connection(&app.store, &access, id).await?.is_none() {
        return Err(missing());
    }
    let (overview, at) = overview(&app, &access, id).await?;
    let jobs = store::jobs(&app.store, &access, id).await?;
    Ok(Json(Jobs {
        summary: overview.summary(at),
        jobs: jobs.iter().map(view).collect(),
    }))
}

#[derive(Serialize)]
pub struct JobDetail {
    #[serde(flatten)]
    job: JobView,
    draft: String,
    facts: Vec<Fact>,
}

#[derive(Serialize)]
struct Fact {
    label: String,
    value: String,
}

pub async fn job(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Json<JobDetail>, Fail> {
    let (_, job) = store::job(&app.store, &Access::of(&user), id)
        .await?
        .ok_or_else(missing)?;
    Ok(Json(JobDetail {
        job: view(&job),
        // Drafts are made without secrets and edits are refused with them. A row from before
        // that is cleaned on its way out: the page is not where an old secret is shown.
        draft: scan::redact(job.draft.as_deref().unwrap_or_default()),
        facts: job
            .facts
            .into_iter()
            .map(|(label, value)| Fact { label, value })
            .collect(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    source: String,
}

/// Which kind of secret is on which line, for the person who typed it: never the text, and not
/// the preview, which is a piece of it.
fn secrets_refused(hits: &[scan::Hit]) -> Option<String> {
    if hits.is_empty() {
        return None;
    }
    let listed: Vec<String> = hits
        .iter()
        .take(5)
        .map(|h| format!("line {} ({})", h.line, h.kind.replace('_', " ")))
        .collect();
    let more = match hits.len() - listed.len() {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let (verb, noun) = if hits.len() == 1 {
        ("looks", "a secret")
    } else {
        ("look", "secrets")
    };
    Some(format!(
        "Not saved: {}{more} {verb} like {noun}. A draft is stored as plain text, so it must not hold any. Take the text out, put a variable such as $NAME in its place, and save again.",
        listed.join(", ")
    ))
}

pub async fn save_draft(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Draft>,
) -> Result<Response, Fail> {
    let access = Access::of(&user);
    let (_, job) = store::job(&app.store, &access, id)
        .await?
        .ok_or_else(missing)?;
    // The staging table is not a place for secrets: what the scanner takes out when a draft is
    // made, a person does not get to put back.
    if let Some(message) = secrets_refused(&scan::scan(&form.source)) {
        return Ok(super::error_response(
            StatusCode::BAD_REQUEST,
            "possible_secret",
            &message,
        ));
    }
    if let Err(problem) = projects::parse(&app, &form.source) {
        return Ok(projects::refused(&problem));
    }
    store::save_draft(&app.store, &access, now(), id, &form.source).await?;
    let sha256 = super::auth::hash_token(&form.source);
    let tx = app.store.begin().await?;
    let detail = format!(
        "{}: pipeline {sha256}",
        findings::clean(&job.path.chars().take(100).collect::<String>())
    );
    audit::record(
        &tx,
        audit::by(&user),
        "jenkins_draft_changed",
        audit::Target::default(),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "sha256": sha256 })).into_response())
}

// ----- import -----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    jobs: Vec<i64>,
    dry_run: bool,
    plan: Option<String>,
    /// Jobs with what looks like a secret in a script, which the admin agrees to import with the
    /// secret text taken out of the pipeline. Without the agreement they are not imported.
    #[serde(default)]
    acknowledge_secrets: Vec<i64>,
}

#[derive(Serialize, Clone)]
pub struct Item {
    job_id: i64,
    path: String,
    action: &'static str,
    project_name: String,
    repo_url: String,
    labels: Vec<String>,
    steps: usize,
    flags: Vec<&'static str>,
    project_id: Option<i64>,
    reason: String,
    /// What the project's pipeline will be: the draft, with any secret text taken out.
    #[serde(skip)]
    pipeline: String,
}

#[derive(Serialize)]
pub struct Imported {
    dry_run: bool,
    plan: String,
    will_create: usize,
    created: usize,
    items: Vec<Item>,
}

/// What importing these jobs would do. The preview and the real import decide it the same way,
/// and the real one only goes ahead if it comes out as the preview said. The database is read
/// in two short queries and the rest is computation, so that the one connection is not held.
async fn plan(
    app: &App,
    access: &Access,
    connection: i64,
    ids: &[i64],
    acknowledged: &HashSet<i64>,
) -> Result<Vec<Item>, Fail> {
    let mut candidates = store::candidates(&app.store, access, connection, ids).await?;
    candidates.sort_by(|a, b| a.path.cmp(&b.path));
    let mut taken = store::taken_names(&app.store, access).await?;
    let mut items = Vec::new();
    for c in candidates {
        let mut item = Item {
            job_id: c.id,
            path: c.path.clone(),
            action: "create",
            project_name: project_name(&c.path),
            repo_url: String::new(),
            labels: Vec::new(),
            steps: 0,
            flags: Vec::new(),
            project_id: c.project_id,
            reason: String::new(),
            pipeline: String::new(),
        };
        let Some(draft) = c.draft.as_deref().filter(|_| c.project_id.is_none()) else {
            if c.project_id.is_some() {
                item.action = "already_imported";
            } else {
                item.action = "no_draft";
                item.reason = "no faithful draft exists for this job".into();
            }
            items.push(item);
            continue;
        };
        if analyze::usable_https(&c.scm_url) && projects::check_repo(&c.scm_url).is_ok() {
            item.repo_url = c.scm_url.clone();
        } else {
            item.flags.push("no_source");
        }
        if c.placeholder_image {
            item.flags.push("placeholder_image");
        }
        item.pipeline = draft.to_owned();
        // A draft of an earlier version, or one edited since, may hold a secret with no finding.
        if c.has_secret || !scan::scan(draft).is_empty() {
            item.flags.push("possible_secret");
            if !acknowledged.contains(&c.id) {
                item.action = "needs_acknowledgement";
                item.reason = "this job has what looks like a secret in its script".into();
                items.push(item);
                continue;
            }
            item.pipeline = scan::redact(draft);
            if scan::scan(&item.pipeline).is_empty() {
                item.flags.push("secret_redacted");
            } else {
                item.action = "invalid_draft";
                item.reason = "the secret text could not be taken out cleanly".into();
                items.push(item);
                continue;
            }
        }
        let checked = (|| -> Result<(usize, Vec<String>), String> {
            projects::check_name(&item.project_name).map_err(|f| text(&f))?;
            let labels = projects::check_labels(c.runner_labels.join(",")).map_err(|f| text(&f))?;
            let labels: Vec<String> = labels
                .split(',')
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect();
            match projects::parse(app, &item.pipeline) {
                Ok(p) => Ok((p.steps.len(), labels)),
                Err(problem) => Err(format!("line {}: {}", problem.line, problem.message)),
            }
        })();
        match checked {
            Err(reason) => {
                item.action = "invalid_draft";
                item.reason = reason;
            }
            Ok((steps, labels)) => {
                item.steps = steps;
                item.labels = labels;
                // The set grows as names are given out, so two jobs of one name do not both win.
                if !taken.insert(item.project_name.to_lowercase()) {
                    item.action = "name_taken";
                    item.reason = "a project with this name exists".into();
                }
            }
        }
        items.push(item);
    }
    Ok(items)
}

fn text(fail: &Fail) -> String {
    match fail {
        Fail::Status(_, message) | Fail::Coded(_, _, message) => (*message).to_owned(),
        Fail::Limited(_) => "too many requests".to_owned(),
        Fail::Internal(_) => "internal error".to_owned(),
    }
}

fn plan_hash(items: &[Item]) -> String {
    let mut text = String::new();
    for i in items {
        text.push_str(&format!(
            "{}|{}|{}|{}|{}|{}|{:?}|{}\n",
            i.job_id,
            i.action,
            i.project_name,
            i.repo_url,
            i.labels.join(","),
            super::auth::hash_token(&i.pipeline),
            i.project_id,
            i.flags.join(",")
        ));
    }
    super::auth::hash_token(&text)
}

pub async fn import(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Import>,
) -> Result<Response, Fail> {
    if form.jobs.is_empty() || form.jobs.len() > 5000 || form.acknowledge_secrets.len() > 5000 {
        return Err(bad("jobs: 1 to 5000"));
    }
    let mut ids = form.jobs.clone();
    ids.sort_unstable();
    ids.dedup();
    let acknowledged: HashSet<i64> = form.acknowledge_secrets.iter().copied().collect();
    let access = Access::of(&user);
    let connection = store::connection(&app.store, &access, id)
        .await?
        .ok_or_else(missing)?;
    let mut items = plan(&app, &access, id, &ids, &acknowledged).await?;
    if items.len() != ids.len() {
        return Err(bad("some of these jobs are not in this connection"));
    }
    let hash = plan_hash(&items);
    let will_create = items.iter().filter(|i| i.action == "create").count();
    if form.dry_run {
        return Ok(Json(Imported {
            dry_run: true,
            plan: hash,
            will_create,
            created: 0,
            items,
        })
        .into_response());
    }
    if form.plan.as_deref() != Some(hash.as_str()) {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "the preview is out of date: preview again",
        ));
    }
    let tx = app.store.begin().await?;
    let mut created = 0;
    let mut redacted = 0;
    for item in items.iter_mut().filter(|i| i.action == "create") {
        // Somebody may have made it, or a project of that name, since the preview.
        if !store::still_free(&tx, &access, item.job_id, &item.project_name).await? {
            return Err(Fail::Status(
                StatusCode::CONFLICT,
                "the preview is out of date: preview again",
            ));
        }
        let labels = item.labels.join(",");
        let project = projects::create(
            &tx,
            &user,
            &item.project_name,
            &item.repo_url,
            &labels,
            &item.pipeline,
        )
        .await?;
        store::mark_imported(&tx, &access, now(), item.job_id, project).await?;
        item.project_id = Some(project);
        created += 1;
        redacted += usize::from(item.flags.contains(&"secret_redacted"));
    }
    let skipped = items.len() - created;
    let detail = format!(
        "{created} projects from {} ({}), {skipped} skipped, {redacted} with secret text taken out",
        connection.name, connection.base_url
    );
    audit::record(
        &tx,
        audit::by(&user),
        "jenkins_import",
        audit::Target::default(),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Imported {
        dry_run: false,
        plan: hash,
        will_create,
        created,
        items,
    })
    .into_response())
}

// ----- report -----

#[derive(Deserialize)]
pub struct ReportQuery {
    format: Option<String>,
}

pub async fn report(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Query(q): Query<ReportQuery>,
) -> Result<Response, Fail> {
    let access = Access::of(&user);
    if store::connection(&app.store, &access, id).await?.is_none() {
        return Err(missing());
    }
    let (overview, _) = overview(&app, &access, id).await?;
    let (body, kind, name) = match q.format.as_deref() {
        Some("csv") => (
            overview.csv(),
            "text/csv; charset=utf-8",
            "jenkins-migration-report.csv",
        ),
        Some("markdown" | "md") | None => (
            overview.markdown(),
            "text/markdown; charset=utf-8",
            "jenkins-migration-report.md",
        ),
        _ => return Err(bad("format: markdown or csv")),
    };
    Ok((
        [
            (header::CONTENT_TYPE, kind.to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        body,
    )
        .into_response())
}
