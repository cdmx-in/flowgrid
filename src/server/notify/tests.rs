//! Notifications, end to end and in pieces: against a fake Chat endpoint and a fake SMTP server
//! in this process, no network. The golden files in `golden/` are what the messages look like:
//! `UPDATE_GOLDEN=1 cargo test notify` rewrites them, and the diff is for a person to read.

use super::*;
use crate::forge::github;
use crate::server::tests::{captured_logs, form, page, test_app, test_app_in};
use crate::server::{queue, router};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

mod whatsapp;

const TOKEN: &str = "SECRETTOKEN123456";
const HOOK: &str = "https://chat.googleapis.com/v1/spaces/AAAAtest/messages?key=KEYKEYKEY123&token=SECRETTOKEN123456";
const PASSWORD: &str = "hunter2-smtp-pass-XYZ";
/// In what a fake server answers with. It must never reach a user.
const CANARY: &str = "CANARY-SERVER-TEXT";

fn fast() -> Tuning {
    Tuning {
        backoff_secs: 0,
        timeout: Duration::from_millis(400),
        chat_gap: Duration::ZERO,
    }
}

// ---- the fake Chat -------------------------------------------------------------------------

#[derive(Clone)]
enum Reply {
    Ok,
    Status(u16),
    Hang,
    Redirect(String),
    /// A status and the body to answer with, as is: a Graph API error payload.
    Json(u16, String),
}

struct Seen {
    uri: String,
    content_type: String,
    authorization: String,
    body: Value,
}

#[derive(Default)]
struct ChatState {
    /// Requests whose address holds one of these hang.
    hang_on: Mutex<Vec<String>>,
    seen: Mutex<Vec<Seen>>,
    script: Mutex<VecDeque<Reply>>,
    otherwise: Mutex<Option<Reply>>,
}

struct FakeChat {
    origin: String,
    state: Arc<ChatState>,
}

impl FakeChat {
    async fn start() -> anyhow::Result<Self> {
        let state = Arc::new(ChatState::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://{}", listener.local_addr()?);
        let router = axum::Router::new()
            .fallback(
                async |axum::extract::State(s): axum::extract::State<Arc<ChatState>>,
                       uri: axum::http::Uri,
                       headers: axum::http::HeaderMap,
                       body: axum::body::Bytes| {
                    use axum::response::IntoResponse;
                    s.seen.lock().unwrap().push(Seen {
                        uri: uri.to_string(),
                        content_type: headers
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default()
                            .to_owned(),
                        authorization: headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default()
                            .to_owned(),
                        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                    });
                    let hung = s
                        .hang_on
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|n| uri.to_string().contains(n));
                    let reply = if hung {
                        Reply::Hang
                    } else {
                        s.script
                            .lock()
                            .unwrap()
                            .pop_front()
                            .or_else(|| s.otherwise.lock().unwrap().clone())
                            .unwrap_or(Reply::Ok)
                    };
                    match reply {
                        Reply::Ok => {
                            (StatusCode::OK, "{\"name\":\"spaces/x/messages/y\"}").into_response()
                        }
                        Reply::Status(code) => (
                            StatusCode::from_u16(code).unwrap(),
                            format!("{{\"error\":{{\"message\":\"{CANARY}\"}}}}"),
                        )
                            .into_response(),
                        Reply::Hang => {
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            StatusCode::OK.into_response()
                        }
                        Reply::Redirect(to) => {
                            (StatusCode::FOUND, [("location", to)], CANARY).into_response()
                        }
                        Reply::Json(code, body) => (
                            StatusCode::from_u16(code).unwrap(),
                            [("content-type", "application/json")],
                            body,
                        )
                            .into_response(),
                    }
                },
            )
            .with_state(state.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Ok(Self { origin, state })
    }

    fn then(&self, replies: &[Reply]) {
        self.state
            .script
            .lock()
            .unwrap()
            .extend(replies.iter().cloned());
    }

    fn always(&self, reply: Reply) {
        *self.state.otherwise.lock().unwrap() = Some(reply);
    }

    fn count(&self) -> usize {
        self.state.seen.lock().unwrap().len()
    }

    fn hang_on(&self, needle: &str) {
        self.state.hang_on.lock().unwrap().push(needle.to_owned());
    }

    fn count_for(&self, needle: &str) -> usize {
        self.state
            .seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.uri.contains(needle))
            .count()
    }

    fn last(&self) -> Value {
        self.state
            .seen
            .lock()
            .unwrap()
            .last()
            .map_or(Value::Null, |s| s.body.clone())
    }
}

// ---- the fake mail server ------------------------------------------------------------------

#[derive(Clone)]
enum Mode {
    Ok,
    AuthFails,
    DataFails(u16),
    Hang,
}

#[derive(Clone, Debug, Default)]
struct Mail {
    user: String,
    pass: String,
    from: String,
    to: Vec<String>,
    data: String,
}

#[derive(Default)]
struct SmtpState {
    mails: Mutex<Vec<Mail>>,
    script: Mutex<VecDeque<Mode>>,
    otherwise: Mutex<Option<Mode>>,
    connections: Mutex<usize>,
    /// How many times a client tried to log in.
    auths: Mutex<usize>,
}

trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Io for T {}

/// How the fake offers TLS: from the first byte, or by STARTTLS.
#[derive(Clone)]
struct Offer {
    acceptor: tokio_rustls::TlsAcceptor,
    implicit: bool,
}

struct FakeSmtp {
    port: u16,
    state: Arc<SmtpState>,
}

/// A certificate authority and a server certificate for 127.0.0.1 signed by it: the
/// authority's PEM, as an admin would paste it, and the server's side of TLS.
fn tls_server() -> anyhow::Result<(String, tokio_rustls::TlsAcceptor)> {
    use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    let ca_key = rcgen::KeyPair::generate()?;
    let mut params = rcgen::CertificateParams::new(Vec::new())?;
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "notify test CA");
    let ca = params.self_signed(&ca_key)?;
    let issuer = rcgen::Issuer::new(params, ca_key);
    let key = rcgen::KeyPair::generate()?;
    let leaf =
        rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()])?.signed_by(&key, &issuer)?;
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let config = tokio_rustls::rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone()],
            PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )?;
    Ok((ca.pem(), tokio_rustls::TlsAcceptor::from(Arc::new(config))))
}

async fn converse(stream: Box<dyn Io>, s: Arc<SmtpState>, mode: Mode, offer: Option<Offer>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut io = BufReader::new(stream);
    if matches!(mode, Mode::Hang) {
        tokio::time::sleep(Duration::from_secs(30)).await;
        return;
    }
    let _ = io.get_mut().write_all(b"220 fake ESMTP ready\r\n").await;
    let mut mail = Mail::default();
    let mut upgraded = false;
    let mut line = String::new();
    loop {
        line.clear();
        if io.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        let upper = line.to_ascii_uppercase();
        let reply: String = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            let starttls = offer.as_ref().is_some_and(|o| !o.implicit) && !upgraded;
            format!(
                "250-fake\r\n{}250-AUTH PLAIN\r\n250 SIZE 10485760\r\n",
                if starttls { "250-STARTTLS\r\n" } else { "" }
            )
        } else if upper.starts_with("STARTTLS") {
            let Some(offer) = offer.clone().filter(|o| !o.implicit && !upgraded) else {
                let _ = io.get_mut().write_all(b"502 no\r\n").await;
                continue;
            };
            let _ = io.get_mut().write_all(b"220 go ahead\r\n").await;
            match offer.acceptor.accept(io.into_inner()).await {
                Ok(tls) => {
                    io = BufReader::new(Box::new(tls) as Box<dyn Io>);
                    upgraded = true;
                    mail = Mail::default();
                    continue;
                }
                Err(_) => return,
            }
        } else if upper.starts_with("AUTH PLAIN") {
            *s.auths.lock().unwrap() += 1;
            let mut payload = line.trim()[10..].trim().to_owned();
            if payload.is_empty() {
                let _ = io.get_mut().write_all(b"334 \r\n").await;
                line.clear();
                let _ = io.read_line(&mut line).await;
                payload = line.trim().to_owned();
            }
            let raw = decode_base64(&payload);
            let mut parts = raw.split(|b| *b == 0).skip(1);
            mail.user = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
            mail.pass = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
            if matches!(mode, Mode::AuthFails) {
                format!("535 5.7.8 {CANARY} for {}\r\n", mail.user)
            } else {
                "235 2.7.0 ok\r\n".into()
            }
        } else if upper.starts_with("MAIL FROM") {
            mail.from = angle(&line);
            "250 ok\r\n".into()
        } else if upper.starts_with("RCPT TO") {
            mail.to.push(angle(&line));
            "250 ok\r\n".into()
        } else if upper.starts_with("DATA") {
            let _ = io.get_mut().write_all(b"354 go ahead\r\n").await;
            let mut data = String::new();
            loop {
                line.clear();
                if io.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                if line == ".\r\n" {
                    break;
                }
                data.push_str(
                    line.strip_prefix('.')
                        .filter(|_| line.starts_with(".."))
                        .unwrap_or(&line),
                );
            }
            mail.data = data;
            match mode {
                Mode::DataFails(code) => format!("{code} {CANARY}\r\n"),
                _ => {
                    s.mails.lock().unwrap().push(mail.clone());
                    "250 2.0.0 queued\r\n".into()
                }
            }
        } else if upper.starts_with("QUIT") {
            let _ = io.get_mut().write_all(b"221 bye\r\n").await;
            return;
        } else {
            "250 ok\r\n".into()
        };
        let _ = io.get_mut().write_all(reply.as_bytes()).await;
    }
}

impl FakeSmtp {
    async fn start() -> anyhow::Result<Self> {
        Self::start_with(None).await
    }

    async fn start_with(offer: Option<Offer>) -> anyhow::Result<Self> {
        let state = Arc::new(SmtpState::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let s = state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let (s, offer) = (s.clone(), offer.clone());
                tokio::spawn(async move {
                    *s.connections.lock().unwrap() += 1;
                    let mode = s
                        .script
                        .lock()
                        .unwrap()
                        .pop_front()
                        .or_else(|| s.otherwise.lock().unwrap().clone())
                        .unwrap_or(Mode::Ok);
                    let stream: Box<dyn Io> = match &offer {
                        Some(o) if o.implicit => match o.acceptor.accept(socket).await {
                            Ok(tls) => Box::new(tls),
                            // The client did not like the certificate, or did not speak TLS.
                            Err(_) => return,
                        },
                        _ => Box::new(socket),
                    };
                    converse(stream, s, mode, offer).await;
                });
            }
        });
        Ok(Self { port, state })
    }

    fn mails(&self) -> Vec<Mail> {
        self.state.mails.lock().unwrap().clone()
    }

    fn then(&self, modes: &[Mode]) {
        self.state
            .script
            .lock()
            .unwrap()
            .extend(modes.iter().cloned());
    }

    fn always(&self, mode: Mode) {
        *self.state.otherwise.lock().unwrap() = Some(mode);
    }

    fn connections(&self) -> usize {
        *self.state.connections.lock().unwrap()
    }

    fn auths(&self) -> usize {
        *self.state.auths.lock().unwrap()
    }
}

/// `MAIL FROM:<a@b> SIZE=1` gives `a@b`.
fn angle(line: &str) -> String {
    line.split_once('<')
        .and_then(|(_, r)| r.split_once('>'))
        .map(|(a, _)| a.to_owned())
        .unwrap_or_default()
}

fn decode_base64(text: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .unwrap_or_default()
}

/// The text of a part of a mail, with its transfer encoding undone.
fn body_of(part: &str) -> String {
    let (head, body) = part.split_once("\r\n\r\n").unwrap_or((part, ""));
    let head = head.to_ascii_lowercase();
    if head.contains("content-transfer-encoding: base64") {
        let joined: String = body.split_whitespace().collect();
        return String::from_utf8_lossy(&decode_base64(&joined)).into_owned();
    }
    if head.contains("content-transfer-encoding: quoted-printable") {
        let mut out = Vec::new();
        let bytes = body.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'=' && i + 1 < bytes.len() && bytes[i + 1] == b'\r' {
                i += 3;
            } else if bytes[i] == b'='
                && let Some(v) = body
                    .get(i + 1..i + 3)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        return String::from_utf8_lossy(&out).into_owned();
    }
    body.to_owned()
}

/// The decoded text and HTML of a captured mail.
fn bodies(mail: &Mail) -> (String, String) {
    let boundary = mail
        .data
        .split("boundary=\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .unwrap_or_default();
    let mut text = String::new();
    let mut html = String::new();
    for part in mail.data.split(&format!("--{boundary}")).skip(1) {
        let lower = part.to_ascii_lowercase();
        if lower.contains("content-type: text/plain") {
            text = body_of(part);
        } else if lower.contains("content-type: text/html") {
            html = body_of(part);
        }
    }
    (text, html)
}

// ---- helpers -------------------------------------------------------------------------------

struct Env {
    app: App,
    dir: PathBuf,
    admin: String,
}

async fn user(app: &App, name: &str, admin: bool) -> anyhow::Result<(i64, String)> {
    sqlx::query("INSERT OR IGNORE INTO users (email, password_hash, is_admin) VALUES (?, '', ?)")
        .bind(name)
        .bind(admin)
        .execute(&app.db)
        .await?;
    let id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
        .bind(name)
        .fetch_one(&app.db)
        .await?;
    let token = crate::server::auth::random_token("fgs")?;
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(crate::server::auth::hash_token(&token))
        .bind(id)
        .bind(now() + 3600)
        .execute(&app.db)
        .await?;
    Ok((id, format!("flowgrid_session={token}")))
}

async fn env() -> anyhow::Result<Env> {
    let (app, dir) = test_app().await?;
    app.notify.tune(fast());
    let admin = user(&app, "admin", true).await?.1;
    Ok(Env { app, dir, admin })
}

async fn call(app: &App, request: Request<Body>) -> anyhow::Result<(StatusCode, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok((code, String::from_utf8_lossy(&body).into_owned()))
}

async fn post(
    app: &App,
    cookie: &str,
    path: &str,
    body: &Value,
) -> anyhow::Result<(StatusCode, String)> {
    call(app, form(path, cookie, body.to_string())?).await
}

async fn get(app: &App, cookie: &str, path: &str) -> anyhow::Result<(StatusCode, String)> {
    call(app, page(path, cookie)?).await
}

async fn add_project(app: &App, name: &str) -> anyhow::Result<i64> {
    Ok(crate::server::fixtures::project(
        &app.db,
        name,
        "https://example.com/r",
        "",
        "steps: [{name: a, image: alpine, run: a}]",
    )
    .await?)
}

fn hook(space: &str) -> String {
    HOOK.replace("AAAAtest", space)
}

async fn chat_channel(env: &Env, name: &str, fake: &FakeChat) -> anyhow::Result<i64> {
    chat_space(env, name, fake, "AAAAtest").await
}

async fn chat_space(env: &Env, name: &str, fake: &FakeChat, space: &str) -> anyhow::Result<i64> {
    env.app.notify.point_chat_at(&fake.origin)?;
    let (code, body) = post(
        &env.app,
        &env.admin,
        "/api/v1/channels",
        &json!({"name": name, "kind": "chat", "webhook_url": hook(space)}),
    )
    .await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    Ok(serde_json::from_str::<Value>(&body)?["id"]
        .as_i64()
        .unwrap())
}

fn mail_body(name: &str, smtp: &FakeSmtp) -> Value {
    json!({
        "name": name, "kind": "email", "host": "127.0.0.1", "port": smtp.port, "tls": "none",
        "username": "ci-user", "password": PASSWORD, "from": "ci@example.com",
        "to": ["dev@example.com", "ops@example.com"],
    })
}

async fn mail_channel(env: &Env, name: &str, smtp: &FakeSmtp) -> anyhow::Result<i64> {
    let (code, body) = post(
        &env.app,
        &env.admin,
        "/api/v1/channels",
        &mail_body(name, smtp),
    )
    .await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    Ok(serde_json::from_str::<Value>(&body)?["id"]
        .as_i64()
        .unwrap())
}

async fn subscribe(env: &Env, project: i64, channel: i64, rule: &str) -> anyhow::Result<()> {
    let (code, body) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/projects/{project}/notifications"),
        &json!({"channel_id": channel, "rule": rule}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT, "{body}");
    Ok(())
}

/// A run that is running, of a branch, ready to end.
async fn run(app: &App, project: i64, branch: &str, sha: &str) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO runs (project_id, state, created_at, kind, ref_name, branch, sha, message,
           number, started_at)
         VALUES (?1, 'running', 0, 'branch', ?2, ?2, ?3, 'a commit', (SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = ?1), ?4)
         RETURNING id",
    )
    .bind(project)
    .bind(branch)
    .bind(sha)
    .bind(now() - 90)
    .fetch_one(&app.db)
    .await?)
}

async fn flush(app: &App) -> anyhow::Result<()> {
    for task in dispatch(app).await? {
        task.await?;
    }
    Ok(())
}

async fn scalar(app: &App, sql: &'static str) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(&app.db).await?)
}

async fn text(app: &App, sql: &'static str) -> anyhow::Result<String> {
    Ok(sqlx::query_scalar(sql).fetch_one(&app.db).await?)
}

/// Every stored setting of every channel as one text: its columns, its recipients in order,
/// and its sealed secret. For "this changed" and "this did not".
const STORED: &str =
    "SELECT COALESCE(group_concat(c.kind || '|' || COALESCE(c.chat_hint, '') || '|'
    || COALESCE(c.mail_host, '') || '|' || COALESCE(c.mail_port, '') || '|'
    || COALESCE(c.mail_tls, '') || '|' || COALESCE(c.mail_username, '') || '|'
    || COALESCE(c.mail_from, '') || '|' || c.mail_reply_to || '|' || c.mail_ca_pem || '|'
    || COALESCE(c.whatsapp_phone_number_id, '') || '|' || COALESCE(c.whatsapp_template, '')
    || '|' || COALESCE(c.whatsapp_language, '') || '|'
    || COALESCE((SELECT group_concat(r.address, ',' ORDER BY r.position)
                 FROM notify_channel_recipients r WHERE r.notify_channel_id = c.id), '')
    || '|' || hex(c.secret), ';' ORDER BY c.id), '') FROM notify_channels c";

fn done(dir: PathBuf) -> anyhow::Result<()> {
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---- the card, against what Cards v2 requires -----------------------------------------------

const KNOWN_ICONS: &[&str] = &[
    "AIRPLANE",
    "BOOKMARK",
    "BUS",
    "CAR",
    "CLOCK",
    "CONFIRMATION_NUMBER_ICON",
    "DESCRIPTION",
    "DOLLAR",
    "EMAIL",
    "EVENT_SEAT",
    "FLIGHT_ARRIVAL",
    "FLIGHT_DEPARTURE",
    "HOTEL",
    "HOTEL_ROOM_TYPE",
    "INVITE",
    "MAP_PIN",
    "MEMBERSHIP",
    "MULTIPLE_PEOPLE",
    "PERSON",
    "PHONE",
    "RESTAURANT_ICON",
    "SHOPPING_CART",
    "STAR",
    "STORE",
    "TICKET",
    "TRAIN",
    "VIDEO_CAMERA",
    "VIDEO_PLAY",
];

fn keys_within(v: &Value, allowed: &[&str], what: &str) -> Result<(), String> {
    let o = v.as_object().ok_or(format!("{what} is not an object"))?;
    for k in o.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(format!(
                "{what} has a field the reference does not list: {k}"
            ));
        }
    }
    Ok(())
}

fn string_of<'a>(v: &'a Value, key: &str, what: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(format!("{what}.{key} is required and is a string"))
}

fn check_icon(icon: &Value, what: &str) -> Result<(), String> {
    keys_within(
        icon,
        &[
            "altText",
            "imageType",
            "knownIcon",
            "iconUrl",
            "materialIcon",
        ],
        what,
    )?;
    let set = ["knownIcon", "iconUrl", "materialIcon"]
        .iter()
        .filter(|k| icon.get(**k).is_some())
        .count();
    if set != 1 {
        return Err(format!(
            "{what}: exactly one of knownIcon, iconUrl, materialIcon"
        ));
    }
    if let Some(k) = icon.get("knownIcon")
        && !KNOWN_ICONS.contains(&k.as_str().unwrap_or_default())
    {
        return Err(format!("{what}: {k} is not a built-in icon"));
    }
    Ok(())
}

fn check_text(text: &str, what: &str) -> Result<(), String> {
    // The tags that card text may use, from the formatting guide.
    const TAGS: &[&str] = &[
        "b", "i", "u", "s", "font", "a", "br", "time", "code", "pre", "ul", "ol", "li",
    ];
    if text.chars().count() > 800 {
        return Err(format!("{what} is longer than 800 characters"));
    }
    for piece in text.split('<').skip(1) {
        let name: String = piece
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if !TAGS.contains(&name.as_str()) {
            return Err(format!(
                "{what} holds the tag <{name}>, which card text does not take"
            ));
        }
    }
    Ok(())
}

/// What the Cards v2 reference allows and requires of the message that a webhook gets, and
/// nothing it does not list. Also: no image, so nothing is fetched from anywhere.
fn validate_card(message: &Value) -> Result<(), String> {
    keys_within(message, &["fallbackText", "cardsV2"], "message")?;
    string_of(message, "fallbackText", "message")?;
    let cards = message["cardsV2"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("cardsV2 is required")?;
    let mut widgets = 0;
    for with_id in cards {
        keys_within(with_id, &["cardId", "card"], "cardsV2[]")?;
        string_of(with_id, "cardId", "cardsV2[]")?;
        let card = &with_id["card"];
        keys_within(
            card,
            &[
                "header",
                "sections",
                "sectionDividerStyle",
                "name",
                "displayStyle",
            ],
            "card",
        )?;
        let header = &card["header"];
        keys_within(header, &["title", "subtitle"], "header")?;
        check_text(string_of(header, "title", "header")?, "header.title")?;
        let sections = card["sections"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("sections is required")?;
        for section in sections {
            keys_within(
                section,
                &[
                    "header",
                    "widgets",
                    "collapsible",
                    "uncollapsibleWidgetsCount",
                ],
                "section",
            )?;
            let list = section["widgets"]
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or("a section needs widgets")?;
            for widget in list {
                widgets += 1;
                let o = widget.as_object().ok_or("widget is not an object")?;
                let union = [
                    "textParagraph",
                    "image",
                    "decoratedText",
                    "buttonList",
                    "textInput",
                    "selectionInput",
                    "dateTimePicker",
                    "divider",
                    "grid",
                    "columns",
                    "chipList",
                ];
                let used: Vec<_> = o.keys().filter(|k| union.contains(&k.as_str())).collect();
                if used.len() != 1 || o.len() != 1 {
                    return Err(format!(
                        "a widget has exactly one content field: {:?}",
                        o.keys().collect::<Vec<_>>()
                    ));
                }
                if o.contains_key("image") {
                    return Err("an image widget would fetch from a remote address".into());
                }
                if let Some(d) = o.get("decoratedText") {
                    keys_within(
                        d,
                        &[
                            "icon",
                            "startIcon",
                            "topLabel",
                            "text",
                            "wrapText",
                            "bottomLabel",
                            "onClick",
                            "button",
                            "switchControl",
                            "endIcon",
                        ],
                        "decoratedText",
                    )?;
                    check_text(string_of(d, "text", "decoratedText")?, "decoratedText.text")?;
                    for k in ["topLabel", "bottomLabel"] {
                        if let Some(s) = d.get(k) {
                            check_text(s.as_str().ok_or("label is a string")?, k)?;
                        }
                    }
                    for k in ["icon", "startIcon", "endIcon"] {
                        if let Some(i) = d.get(k) {
                            check_icon(i, k)?;
                        }
                    }
                    if d.get("button").is_some() && d.get("switchControl").is_some() {
                        return Err("button and switchControl are exclusive".into());
                    }
                }
                if let Some(b) = o.get("buttonList") {
                    keys_within(b, &["buttons"], "buttonList")?;
                    let buttons = b["buttons"]
                        .as_array()
                        .filter(|a| !a.is_empty())
                        .ok_or("buttons is required")?;
                    for button in buttons {
                        keys_within(
                            button,
                            &[
                                "text", "icon", "color", "onClick", "disabled", "altText", "type",
                            ],
                            "button",
                        )?;
                        let click = button.get("onClick").ok_or("a button needs onClick")?;
                        keys_within(click, &["openLink"], "onClick")?;
                        let link = click.get("openLink").ok_or("onClick: openLink")?;
                        keys_within(link, &["url"], "openLink")?;
                        if !string_of(link, "url", "openLink")?.starts_with("https://") {
                            return Err("a link opens over https".into());
                        }
                        if let Some(c) = button.get("color") {
                            keys_within(c, &["red", "green", "blue", "alpha"], "color")?;
                            for k in ["red", "green", "blue"] {
                                let v = c[k].as_f64().unwrap_or(0.0);
                                if !(0.0..=1.0).contains(&v) {
                                    return Err("color channels are between 0 and 1".into());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if widgets > 100 {
        return Err("a card has at most 100 widgets".into());
    }
    let size = serde_json::to_vec(message)
        .map_err(|e| e.to_string())?
        .len();
    if size > 32_000 {
        return Err(format!("{size} bytes: cards may be 32 KB"));
    }
    for banned in ["imageUrl", "iconUrl", "\"image\""] {
        if message.to_string().contains(banned) {
            return Err(format!("{banned}: nothing is loaded from another address"));
        }
    }
    Ok(())
}

fn fixture(outcome: Outcome) -> Event {
    let bad = outcome != Outcome::Success;
    Event {
        sample: false,
        run_id: 42,
        number: 17,
        outcome,
        recovered: false,
        project: "billing-api".into(),
        kind: "branch".into(),
        reference: "main".into(),
        branch: "main".into(),
        sha: "3f9c2ab81d".into(),
        subject: "Fix rounding in invoice totals".into(),
        duration_secs: (outcome != Outcome::Lost).then_some(192),
        runner: "runner-eu-1".into(),
        step: if bad {
            "Run the tests".into()
        } else {
            String::new()
        },
        step_exit: (outcome == Outcome::Failure).then_some(1),
    }
}

fn hostile() -> Event {
    Event {
        project: "<script>alert(1)</script> \"quoted\" 'single' & caf\u{e9} \u{1F600}\r\nBcc: evil@example.com".into(),
        reference: "feature/<b>x</b>\r\nX-Injected: 1".into(),
        branch: "<users/all>".into(),
        subject: format!("<https://evil.example|click here> <users/all> {}", "long ".repeat(2000)),
        step: "<img src=x onerror=alert(1)>\n\u{202E}reversed".into(),
        runner: "runner\r\n1".into(),
        step_exit: Some(2),
        ..fixture(Outcome::Failure)
    }
}

const LINK: &str = "https://ci.example/runs/42";

fn golden(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/server/notify/golden")
        .join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        want == actual,
        "{name} differs from its golden file. Read the change, and if it is meant: UPDATE_GOLDEN=1 cargo test notify"
    );
}

#[test]
fn the_card_is_valid_for_every_outcome_with_and_without_a_link() {
    for outcome in Outcome::ALL {
        for link in [Some(LINK), None] {
            let card = chat::payload(&fixture(outcome), link);
            validate_card(&card).unwrap_or_else(|e| panic!("{outcome:?}: {e}\n{card:#}"));
            let buttons = card.to_string().contains("buttonList");
            assert_eq!(buttons, link.is_some());
        }
        let mut sample = chat::payload(&Event::sample(outcome), Some(LINK));
        validate_card(&sample).unwrap_or_else(|e| panic!("sample {outcome:?}: {e}"));
        assert!(
            sample["fallbackText"]
                .as_str()
                .unwrap()
                .starts_with("Test.")
        );
        sample = chat::payload(&hostile(), Some(LINK));
        validate_card(&sample).unwrap_or_else(|e| panic!("hostile: {e}"));
    }
}

#[test]
fn the_validator_refuses_what_the_reference_does_not_allow() {
    let good = chat::payload(&fixture(Outcome::Failure), Some(LINK));
    assert!(validate_card(&good).is_ok());
    let mutate = |f: &dyn Fn(&mut Value)| {
        let mut card = good.clone();
        f(&mut card);
        validate_card(&card)
    };
    assert!(mutate(&|c| c["cardsV2"][0]["card"]["header"]["colour"] = json!("red")).is_err());
    assert!(
        mutate(
            &|c| c["cardsV2"][0]["card"]["sections"][1]["widgets"][0]["decoratedText"]["text"] =
                json!("")
        )
        .is_err()
    );
    assert!(
        mutate(
            &|c| c["cardsV2"][0]["card"]["sections"][1]["widgets"][0]["decoratedText"]["startIcon"]
                ["knownIcon"] = json!("ROCKET")
        )
        .is_err()
    );
    assert!(
        mutate(
            &|c| c["cardsV2"][0]["card"]["sections"][1]["widgets"][0]["decoratedText"]["text"] =
                json!("<script>x</script>")
        )
        .is_err()
    );
    assert!(
        mutate(
            &|c| c["cardsV2"][0]["card"]["sections"][2]["widgets"][0]["buttonList"]["buttons"][0]
                ["onClick"] = json!({})
        )
        .is_err()
    );
    assert!(
        mutate(
            &|c| c["cardsV2"][0]["card"]["sections"][2]["widgets"][0]["buttonList"]["buttons"][0]
                ["onClick"]["openLink"]["url"] = json!("http://x")
        )
        .is_err()
    );
    assert!(
        mutate(
            &|c| c["cardsV2"][0]["card"]["sections"][1]["widgets"][0]["image"] =
                json!({"imageUrl": "https://x/y.png"})
        )
        .is_err()
    );
}

#[test]
fn the_cards_look_as_reviewed() {
    for outcome in Outcome::ALL {
        let card = chat::payload(&fixture(outcome), Some(LINK));
        golden(
            &format!("card_{}.json", outcome.as_str()),
            &(serde_json::to_string_pretty(&card).unwrap() + "\n"),
        );
    }
    let mut again = fixture(Outcome::Success);
    again.recovered = true;
    let card = chat::payload(&again, Some(LINK));
    golden(
        "card_success_recovered.json",
        &(serde_json::to_string_pretty(&card).unwrap() + "\n"),
    );
    let card = chat::payload(&hostile(), Some(LINK));
    golden(
        "card_hostile.json",
        &(serde_json::to_string_pretty(&card).unwrap() + "\n"),
    );
}

#[test]
fn the_mails_look_as_reviewed() {
    for outcome in Outcome::ALL {
        let r = mail::render(&fixture(outcome), Some(LINK));
        golden(&format!("mail_{}.html", outcome.as_str()), &r.html);
        golden(
            &format!("mail_{}.txt", outcome.as_str()),
            &format!("Subject: {}\n\n{}", r.subject, r.text),
        );
    }
    let mut again = fixture(Outcome::Success);
    again.recovered = true;
    let r = mail::render(&again, None);
    golden("mail_success_recovered_no_link.html", &r.html);
    golden(
        "mail_success_recovered_no_link.txt",
        &format!("Subject: {}\n\n{}", r.subject, r.text),
    );
    let r = mail::render(&hostile(), Some(LINK));
    golden("mail_hostile.html", &r.html);
    golden(
        "mail_hostile.txt",
        &format!("Subject: {}\n\n{}", r.subject, r.text),
    );
}

/// Every string in a JSON value.
fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

#[test]
fn what_repositories_write_is_escaped_cut_and_kept_off_the_headers() {
    let event = hostile();
    // The card: no tag but our own status line, no mention, no link, no line break.
    let card = chat::payload(&event, Some(LINK));
    let mut all = Vec::new();
    strings(&card, &mut all);
    for s in &all {
        assert!(!s.contains('\n') && !s.contains('\r'), "{s:?}");
        assert!(
            !s.contains("<users") && !s.contains("<https") && !s.contains("<script"),
            "{s}"
        );
        if !s.starts_with("<b><font color=") && s != LINK {
            assert!(!s.contains('<') && !s.contains('>'), "markup in {s}");
        }
        assert!(
            s.chars().count() <= 200,
            "{} characters: {s}",
            s.chars().count()
        );
        assert!(!s.contains('\u{202E}'));
    }
    assert!(all.iter().any(|s| s.contains('\u{1F600}')), "emoji survive");
    assert!(
        all.iter().any(|s| s.ends_with('\u{2026}')),
        "long text is cut with an ellipsis"
    );
    assert!(card.to_string().len() < 8000);

    // The mail: escaped in the HTML, one line in the subject, nothing injected.
    let r = mail::render(&event, Some(LINK));
    assert!(r.html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(r.html.contains("&quot;quoted&quot;") && r.html.contains("&#39;single&#39;"));
    for raw in [
        "<script",
        "<img",
        "<b>x</b>",
        "onerror=alert(1)>",
        "<users/all>",
        "<https://evil",
    ] {
        assert!(!r.html.contains(raw), "{raw} reached the HTML");
    }
    assert!(
        !r.subject.contains('\n') && !r.subject.contains('\r') && r.subject.chars().count() <= 120
    );
    assert!(r.html.len() < 24_000, "{} bytes", r.html.len());
    assert!(r.text.lines().all(|l| l.chars().count() <= 400));
    let (envelope, bytes) = mail::message(&mail_config(25), 1, &event, Some(LINK)).unwrap();
    assert_eq!(envelope.to().len(), 2);
    let raw = String::from_utf8_lossy(&bytes);
    let head = raw.split("\r\n\r\n").next().unwrap();
    let names: Vec<&str> = head
        .lines()
        .filter(|l| !l.starts_with(' ') && !l.starts_with('\t'))
        .filter_map(|l| l.split_once(':').map(|x| x.0))
        .collect();
    for name in &names {
        assert!(
            [
                "From",
                "To",
                "Subject",
                "Message-ID",
                "Date",
                "MIME-Version",
                "Content-Type"
            ]
            .contains(name),
            "an unexpected header {name} in {head}"
        );
    }
    // The words may be in the body, as text. They are not a header, and no line starts with them.
    assert_eq!(names.len(), 7, "{head}");
    assert!(
        !raw.lines()
            .any(|l| l.starts_with("Bcc:") || l.starts_with("X-Injected:"))
    );
}

fn mail_config(port: u16) -> Config {
    Config::Email {
        host: "127.0.0.1".into(),
        port,
        tls: Tls::None,
        username: "ci-user".into(),
        from: "ci@example.com".into(),
        reply_to: String::new(),
        to: vec!["dev@example.com".into(), "ops@example.com".into()],
        ca_pem: String::new(),
    }
}

#[test]
fn addresses_and_hosts_are_checked_before_they_reach_a_header() {
    for good in [
        "ci@example.com",
        "a.b+c@sub.example.co",
        "o'brien@example.org",
    ] {
        assert!(mail::address(good).is_some(), "{good}");
    }
    for bad in [
        "a@b",
        "a@@b.c",
        "a b@example.com",
        "a@example.com\r\nBcc: x@y.z",
        "a@example.com,b@example.com",
        "<a@example.com>",
        "\"a b\"@example.com",
        "a@exa mple.com",
        "a@example.com;",
        "@example.com",
        "a@-example.com",
        "a@example..com",
        "Name <a@example.com>",
        "a@example.com\n",
        "",
    ] {
        assert!(mail::address(bad).is_none(), "{bad:?}");
    }
    for good in [
        "smtp.example.com",
        "10.1.2.3",
        "127.0.0.1",
        "mail-1.example.org",
    ] {
        assert!(mail::host_ok(good), "{good}");
    }
    for bad in [
        "169.254.169.254",
        "0.0.0.0",
        "fe80::1",
        "224.0.0.1",
        "metadata.google.internal",
        "a b",
        "-x.com",
        "x..com",
        "",
    ] {
        assert!(!mail::host_ok(bad), "{bad}");
    }
}

#[test]
fn only_a_chat_webhook_address_is_accepted() {
    let ok = "https://chat.googleapis.com/v1/spaces/AAAA-bb_c/messages?key=K1&token=T1%3D";
    assert!(chat::parse_webhook(ok).is_some());
    // The host is compared after parsing, so case does not matter and nothing else passes.
    assert!(
        chat::parse_webhook("HTTPS://CHAT.GOOGLEAPIS.COM/v1/spaces/A/messages?key=k&token=t")
            .is_some()
    );
    let spaces = "/v1/spaces/A/messages?key=k&token=t";
    for bad in [
        "http://chat.googleapis.com/v1/spaces/A/messages?key=k&token=t",
        "https://chat.googleapis.com@evil.example/v1/spaces/A/messages?key=k&token=t",
        "https://chat.googleapis.com:pw@evil.example/v1/spaces/A/messages?key=k&token=t",
        "https://user:pw@chat.googleapis.com/v1/spaces/A/messages?key=k&token=t",
        "https://evil.example/https://chat.googleapis.com/v1/spaces/A/messages?key=k&token=t",
        "https://chat.googleapis.com.evil.example/v1/spaces/A/messages?key=k&token=t",
        "https://evilchat.googleapis.com/v1/spaces/A/messages?key=k&token=t",
        "https://chat.googleapis.com/v1/spaces/A/messages?key=k&token=t#x",
        "https://chat.googleapis.com./v1/spaces/A/messages?key=k&token=t",
        "https://chat.googleapis.com:8443/v1/spaces/A/messages?key=k&token=t",
        "https://chat.googleapis.com\\@evil.example/v1/spaces/A/messages?key=k&token=t",
        "https://chat%2egoogleapis.com.evil.example/v1/spaces/A/messages?key=k&token=t",
        "https://127.0.0.1/v1/spaces/A/messages?key=k&token=t",
        "https://[::1]/v1/spaces/A/messages?key=k&token=t",
        "https://169.254.169.254/latest/meta-data/",
        "https://chat.googleapis.com/v1/spaces/A/messages?key=k",
        "https://chat.googleapis.com/v1/spaces/A/messages?key=k&token=t&x=y",
        "https://chat.googleapis.com/v1/spaces/A/messages?key=&token=t",
        "https://chat.googleapis.com/v1/spaces/A/other?key=k&token=t",
        "https://chat.googleapis.com/v1/spaces/A/B/messages?key=k&token=t",
        "https://chat.googleapis.com/v1/spaces//messages?key=k&token=t",
        "ftp://chat.googleapis.com/v1/spaces/A/messages?key=k&token=t",
        "//chat.googleapis.com/v1/spaces/A/messages?key=k&token=t",
        "chat.googleapis.com/v1/spaces/A/messages?key=k&token=t",
        "",
    ] {
        assert!(chat::parse_webhook(bad).is_none(), "{bad}");
    }
    assert!(chat::parse_webhook(&format!(" https://chat.googleapis.com{spaces}")).is_none());
    assert!(chat::parse_webhook(&format!("https://chat.googleapis.com{spaces}\n")).is_none());
    assert!(
        chat::parse_webhook(&format!(
            "https://chat.googleapis.com{spaces}{}",
            "x".repeat(600)
        ))
        .is_none()
    );
}

#[test]
fn events_follow_the_rule_chosen() {
    use Outcome::*;
    let sequence = [
        Success, Failure, Failure, Success, Success, Cancelled, Success, TimedOut, Lost, Success,
    ];
    let mut previous: Option<Outcome> = None;
    let mut got = [Vec::new(), Vec::new(), Vec::new()];
    for (i, outcome) in sequence.into_iter().enumerate() {
        for (n, rule) in [Rule::All, Rule::Failures, Rule::Recovery]
            .into_iter()
            .enumerate()
        {
            if rule.wants(outcome, previous) {
                got[n].push(i);
            }
        }
        // A cancelled run says nothing about the code.
        if outcome != Cancelled {
            previous = Some(outcome);
        }
    }
    assert_eq!(got[0], (0..10).collect::<Vec<_>>());
    assert_eq!(got[1], [1, 2, 7, 8]);
    assert_eq!(got[2], [1, 2, 3, 7, 8, 9]);
}

#[test]
fn a_secret_prints_as_redacted() {
    let s = Secret::new("hunter2".into());
    assert_eq!(format!("{s:?} {s}"), "[redacted] [redacted]");
}

// ---- through the database ---------------------------------------------------------------------

/// Ends a run in `state`, as the server does, and says whether this report ended it.
async fn end(app: &App, run: i64, state: &str) -> anyhow::Result<bool> {
    queue::end(app, run, state, "").await
}

async fn outbox(app: &App, run: i64) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM notify_outbox WHERE run_id = ?")
            .bind(run)
            .fetch_one(&app.db)
            .await?,
    )
}

#[tokio::test]
async fn each_rule_hears_of_the_runs_it_asked_for() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let other_project = add_project(&env.app, "other").await?;
    let all = chat_space(&env, "all", &fake, "ALL").await?;
    let failures = chat_space(&env, "failures", &fake, "FAILURES").await?;
    let recovery = chat_space(&env, "recovery", &fake, "RECOVERY").await?;
    let off = chat_space(&env, "disabled", &fake, "OFF").await?;
    let elsewhere = chat_space(&env, "elsewhere", &fake, "ELSEWHERE").await?;
    for (channel, rule) in [
        (all, "all"),
        (failures, "failures"),
        (recovery, "recovery"),
        (off, "all"),
    ] {
        subscribe(&env, project, channel, rule).await?;
    }
    subscribe(&env, other_project, elsewhere, "all").await?;
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{off}"),
        &json!({"enabled": false}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);

    let sequence = [
        "success",
        "failure",
        "failure",
        "success",
        "success",
        "cancelled",
        "success",
        "timed_out",
        "cancelled",
        "success",
        "lost",
        "success",
    ];
    for (i, state) in sequence.iter().enumerate() {
        let id = run(&env.app, project, "main", &format!("sha{i}")).await?;
        assert!(end(&env.app, id, state).await?);
        // Runs of another branch have their own history: a success there is no recovery here.
        if i == 4 {
            let dev = run(&env.app, project, "dev", "dev1").await?;
            assert!(end(&env.app, dev, "failure").await?);
            let dev = run(&env.app, project, "dev", "dev2").await?;
            assert!(end(&env.app, dev, "success").await?);
        }
    }
    let rows = |channel: i64| {
        let app = env.app.clone();
        async move {
            let ids: Vec<i64> = sqlx::query_scalar(
                "SELECT r.sha FROM notify_outbox o JOIN runs r ON r.id = o.run_id
                 WHERE o.notify_channel_id = ? AND r.ref_name = 'main' ORDER BY o.run_id",
            )
            .bind(channel)
            .fetch_all(&app.db)
            .await
            .map(|v: Vec<String>| v.iter().map(|s| s[3..].parse().unwrap()).collect())?;
            anyhow::Ok(ids)
        }
    };
    assert_eq!(rows(all).await?, (0..12).collect::<Vec<i64>>());
    assert_eq!(rows(failures).await?, [1, 2, 7, 10]);
    // Failures, and the first success after one. A cancel in between changes nothing.
    assert_eq!(rows(recovery).await?, [1, 2, 3, 7, 9, 10, 11]);
    assert_eq!(rows(off).await?, Vec::<i64>::new());
    assert_eq!(rows(elsewhere).await?, Vec::<i64>::new());
    // The other branch: a failure on dev, then a success on dev, which is a recovery there.
    let dev: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notify_outbox o JOIN runs r ON r.id = o.run_id
         WHERE o.notify_channel_id = ? AND r.ref_name = 'dev'",
    )
    .bind(recovery)
    .fetch_one(&env.app.db)
    .await?;
    assert_eq!(dev, 2);
    done(env.dir)
}

#[tokio::test]
async fn a_finish_reported_twice_and_a_restart_send_once() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    // The runner says it again, and then something else says the run is lost.
    assert!(!end(&env.app, id, "failure").await?);
    assert!(!end(&env.app, id, "lost").await?);
    db::notify::enqueue(&env.app.store, &Access::system(), id, "failure").await?;
    assert_eq!(outbox(&env.app, id).await?, 1);

    // The server stops after the finish and before the send, and starts again.
    let app = test_app_in(&env.dir, github::API).await?;
    app.notify.tune(fast());
    app.notify.point_chat_at(&fake.origin)?;
    assert_eq!(fake.count(), 0);
    flush(&app).await?;
    assert_eq!(fake.count(), 1);
    // More passes, another restart, another report of the finish: still the one message.
    flush(&app).await?;
    assert!(!end(&app, id, "failure").await?);
    let app = test_app_in(&env.dir, github::API).await?;
    app.notify.tune(fast());
    app.notify.point_chat_at(&fake.origin)?;
    flush(&app).await?;
    assert_eq!(fake.count(), 1);
    assert_eq!(outbox(&app, id).await?, 1);
    assert_eq!(text(&app, "SELECT state FROM notify_outbox").await?, "sent");
    done(env.dir)
}

#[tokio::test]
async fn retries_are_bounded_and_a_refusal_is_not_retried() -> anyhow::Result<()> {
    let env = env().await?;
    let project = add_project(&env.app, "api").await?;
    let mut n = 0;
    // (what the endpoint does, requests made, final state, what the error says)
    type Case = (Vec<Reply>, Option<Reply>, usize, &'static str, &'static str);
    let cases: Vec<Case> = vec![
        (
            vec![],
            Some(Reply::Status(503)),
            5,
            "failed",
            "gave up after 5 tries: Google Chat could not take the message now (503)",
        ),
        (
            vec![Reply::Status(500), Reply::Status(502)],
            None,
            3,
            "sent",
            "",
        ),
        (vec![Reply::Status(429)], None, 2, "sent", ""),
        (
            vec![],
            Some(Reply::Status(400)),
            1,
            "failed",
            "Google Chat refused the request (400): check the webhook address, and if it is right, Flowgrid's message was not accepted",
        ),
        (
            vec![],
            Some(Reply::Status(404)),
            1,
            "failed",
            "Google Chat refused the webhook (404): it may have been deleted, or its key or token changed",
        ),
        (
            vec![],
            Some(Reply::Status(403)),
            1,
            "failed",
            "Google Chat refused the webhook (403): it may have been deleted, or its key or token changed",
        ),
        (
            vec![],
            Some(Reply::Hang),
            5,
            "failed",
            "gave up after 5 tries: Google Chat did not answer in time",
        ),
    ];
    for (script, always, requests, state, error) in cases {
        let fake = FakeChat::start().await?;
        fake.then(&script);
        if let Some(reply) = always {
            fake.always(reply);
        }
        n += 1;
        let channel = chat_space(&env, &format!("room {n}"), &fake, "AAAAtest").await?;
        env.app.notify.tune(Tuning {
            timeout: Duration::from_millis(150),
            ..fast()
        });
        subscribe(&env, project, channel, "all").await?;
        let id = run(&env.app, project, "main", &format!("sha{n}")).await?;
        assert!(end(&env.app, id, "failure").await?);
        flush(&env.app).await?;
        assert_eq!(fake.count(), requests, "{error} {state}");
        let row = sqlx::query_as::<_, (String, String, i64)>(
            "SELECT state, error, attempts FROM notify_outbox WHERE notify_channel_id = ?",
        )
        .bind(channel)
        .fetch_one(&env.app.db)
        .await?;
        assert_eq!((row.0.as_str(), row.1.as_str()), (state, error), "{row:?}");
        assert_eq!(usize::try_from(row.2)?, requests);
        // Nothing the other side said, and nothing about where it was said.
        assert!(
            !row.1.contains(CANARY) && !row.1.contains(TOKEN) && !row.1.contains("chat.googleapis")
        );
        // The run is as it ended.
        assert_eq!(
            text(&env.app, "SELECT state FROM runs ORDER BY id DESC LIMIT 1").await?,
            "failure"
        );
        // A channel that has had its say is left alone.
        sqlx::query("UPDATE notify_channels SET enabled = 0 WHERE id = ?")
            .bind(channel)
            .execute(&env.app.db)
            .await?;
    }
    done(env.dir)
}

#[tokio::test]
async fn a_redirect_is_not_followed() -> anyhow::Result<()> {
    let env = env().await?;
    let project = add_project(&env.app, "api").await?;
    let behind = FakeChat::start().await?;
    let fake = FakeChat::start().await?;
    fake.always(Reply::Redirect(format!(
        "{}/v1/spaces/X/messages?key=k&token=t",
        behind.origin
    )));
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(fake.count(), 1);
    assert_eq!(behind.count(), 0, "the redirect was followed");
    let (state, error): (String, String) = sqlx::query_as("SELECT state, error FROM notify_outbox")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(state, "failed");
    assert!(
        error.contains("redirect (302)") && !error.contains(CANARY),
        "{error}"
    );
    done(env.dir)
}

#[tokio::test]
async fn a_channel_that_fails_changes_no_run_and_holds_up_no_other() -> anyhow::Result<()> {
    let env = env().await?;
    env.app.notify.tune(Tuning {
        timeout: Duration::from_secs(5),
        ..fast()
    });
    let fake = FakeChat::start().await?;
    fake.hang_on("SLOW");
    let project = add_project(&env.app, "api").await?;
    let slow = chat_space(&env, "slow", &fake, "SLOW").await?;
    let quick = chat_space(&env, "quick", &fake, "QUICK").await?;
    subscribe(&env, project, slow, "all").await?;
    subscribe(&env, project, quick, "all").await?;
    let id = run(&env.app, project, "main", "abc").await?;
    let started = std::time::Instant::now();
    assert!(end(&env.app, id, "success").await?);
    // Ending the run did not wait for any delivery.
    assert!(started.elapsed() < Duration::from_secs(1));
    let tasks = dispatch(&env.app).await?;
    assert_eq!(tasks.len(), 2);
    let until = std::time::Instant::now() + Duration::from_secs(3);
    while fake.count_for("QUICK") == 0 && std::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        fake.count_for("QUICK"),
        1,
        "the quick channel waited for the slow one"
    );
    assert_eq!(fake.count_for("SLOW"), 1);
    assert!(
        tasks.iter().any(|t| !t.is_finished()),
        "the slow channel is still waiting"
    );
    assert_eq!(text(&env.app, "SELECT state FROM runs").await?, "success");
    for task in tasks {
        task.abort();
    }
    done(env.dir)
}

#[tokio::test]
async fn a_queue_that_cannot_be_written_does_not_stop_a_run_from_ending() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    sqlx::query("DROP TABLE notify_outbox")
        .execute(&env.app.db)
        .await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    assert_eq!(text(&env.app, "SELECT state FROM runs").await?, "failure");
    done(env.dir)
}

#[tokio::test]
async fn a_dead_channel_fills_its_own_queue_and_nobody_elses() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let dead = chat_space(&env, "dead", &fake, "DEAD").await?;
    let alive = chat_space(&env, "alive", &fake, "ALIVE").await?;
    subscribe(&env, project, dead, "all").await?;
    subscribe(&env, project, alive, "all").await?;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200)
         INSERT INTO runs (project_id, state, created_at, kind, ref_name, branch, sha, number)
         SELECT ?, 'success', 0, 'branch', 'b', 'b', 'sha' || i, i + 100 FROM n",
    )
    .bind(project)
    .execute(&env.app.db)
    .await?;
    sqlx::query("INSERT INTO notify_outbox (run_id, notify_channel_id, event, created_at) SELECT id, ?, '{}', 0 FROM runs")
        .bind(dead)
        .execute(&env.app.db)
        .await?;
    let first = run(&env.app, project, "main", "one").await?;
    assert!(end(&env.app, first, "failure").await?);
    let second = run(&env.app, project, "main", "two").await?;
    assert!(end(&env.app, second, "failure").await?);
    for id in [first, second] {
        let rows: Vec<i64> =
            sqlx::query_scalar("SELECT notify_channel_id FROM notify_outbox WHERE run_id = ?")
                .bind(id)
                .fetch_all(&env.app.db)
                .await?;
        assert_eq!(
            rows,
            [alive],
            "the dead channel's queue is full and holds no more"
        );
    }
    // The count is kept, and shown to an admin on the channel.
    assert_eq!(
        scalar(
            &env.app,
            "SELECT dropped FROM notify_channels WHERE name = 'dead'"
        )
        .await?,
        2
    );
    assert_eq!(
        scalar(
            &env.app,
            "SELECT dropped FROM notify_channels WHERE name = 'alive'"
        )
        .await?,
        0
    );
    let (_, listed) = get(&env.app, &env.admin, "/api/v1/channels").await?;
    let listed: Value = serde_json::from_str(&listed)?;
    let dropped: Vec<(String, i64)> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap().to_owned(),
                c["dropped"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(dropped, [("alive".to_owned(), 0), ("dead".to_owned(), 2)]);
    assert_eq!(
        text(&env.app, "SELECT state FROM runs WHERE sha = 'two'").await?,
        "failure"
    );
    // Changing the channel (an admin has looked) starts the count again.
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{dead}"),
        &json!({"enabled": false}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        scalar(
            &env.app,
            "SELECT dropped FROM notify_channels WHERE name = 'dead'"
        )
        .await?,
        0
    );
    done(env.dir)
}

#[tokio::test]
async fn the_snapshot_holds_the_run_as_it_ended() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    let runner = crate::server::fixtures::runner(&env.app.db, "runner-7", "", 1, "h").await?;
    let id = run(&env.app, project, "main", "0123456789abcdef").await?;
    sqlx::query("UPDATE runs SET runner_id = ? WHERE id = ?")
        .bind(runner)
        .bind(id)
        .execute(&env.app.db)
        .await?;
    for (step_index, name, state, code) in [
        (0, "checkout", "success", Some(0)),
        (1, "build image", "failure", Some(2)),
        (2, "test", "queued", None),
    ] {
        sqlx::query(
            "INSERT INTO steps (run_id, step_index, name, state, exit_code) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(step_index)
        .bind(name)
        .bind(state)
        .bind(code)
        .execute(&env.app.db)
        .await?;
    }
    assert!(end(&env.app, id, "failure").await?);
    let json: String = text(&env.app, "SELECT event FROM notify_outbox").await?;
    let event: Event = serde_json::from_str(&json)?;
    assert_eq!(
        (event.runner.as_str(), event.step.as_str(), event.step_exit),
        ("runner-7", "build image", Some(2))
    );
    assert!(
        matches!(event.duration_secs, Some(90..=95)),
        "{:?}",
        event.duration_secs
    );
    assert_eq!(
        (
            event.kind.as_str(),
            event.reference.as_str(),
            event.sha.as_str()
        ),
        ("branch", "main", "0123456789ab")
    );
    assert!(!json.contains("log") && !json.contains("env"));
    // Renamed afterwards: the message is the run as it ended.
    sqlx::query("UPDATE projects SET name = 'renamed'")
        .execute(&env.app.db)
        .await?;
    flush(&env.app).await?;
    assert_eq!(
        fake.last()["cardsV2"][0]["card"]["header"]["subtitle"],
        "api"
    );
    validate_card(&fake.last()).map_err(|e| anyhow::anyhow!(e))?;
    done(env.dir)
}

#[tokio::test]
async fn hostile_names_from_a_repository_arrive_escaped_and_cut() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let smtp = FakeSmtp::start().await?;
    let project = add_project(&env.app, &hostile().project).await?;
    let (c, m) = (
        chat_channel(&env, "room", &fake).await?,
        mail_channel(&env, "mail", &smtp).await?,
    );
    subscribe(&env, project, c, "all").await?;
    subscribe(&env, project, m, "all").await?;
    let h = hostile();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO runs (project_id, state, created_at, kind, ref_name, branch, sha, message, number)
         VALUES (?, 'running', 0, 'pr', ?, ?, 'abc1234', ?, 7) RETURNING id",
    )
    .bind(project).bind(&h.reference).bind(&h.branch).bind(&h.subject)
    .fetch_one(&env.app.db).await?;
    sqlx::query(
        "INSERT INTO steps (run_id, step_index, name, state, exit_code) VALUES (?, 0, ?, 'failure', 1)",
    )
    .bind(id)
    .bind(&h.step)
    .execute(&env.app.db)
    .await?;
    assert!(end(&env.app, id, "failure").await?);
    let stored = text(&env.app, "SELECT event FROM notify_outbox LIMIT 1").await?;
    assert!(
        !stored.contains("\\r") && !stored.contains("\\n") && !stored.contains("\\u202e"),
        "{stored}"
    );
    flush(&env.app).await?;
    validate_card(&fake.last()).map_err(|e| anyhow::anyhow!(e))?;
    let mut all = Vec::new();
    strings(&fake.last(), &mut all);
    assert!(
        all.iter()
            .all(|s| !s.contains("<users") && !s.contains("<script") && !s.contains('\n'))
    );
    let mail = smtp.mails().remove(0);
    let (plain, html) = bodies(&mail);
    assert!(
        html.contains("&lt;script&gt;") && !html.contains("<script") && !html.contains("<img"),
        "{html}"
    );
    assert!(plain.contains("Failed step"));
    let head = mail.data.split("\r\n\r\n").next().unwrap();
    assert!(
        !head
            .lines()
            .any(|l| l.starts_with("Bcc") || l.starts_with("X-Injected")),
        "{head}"
    );
    done(env.dir)
}

// ---- secrets ---------------------------------------------------------------------------------

#[tokio::test]
async fn secrets_are_sealed_and_never_returned_logged_or_audited() -> anyhow::Result<()> {
    let logs = captured_logs();
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let smtp = FakeSmtp::start().await?;
    let project = add_project(&env.app, "api").await?;
    let chat = chat_channel(&env, "room", &fake).await?;
    let mail = mail_channel(&env, "mail", &smtp).await?;
    subscribe(&env, project, chat, "all").await?;
    subscribe(&env, project, mail, "all").await?;
    let mut answers = Vec::new();
    answers.push(get(&env.app, &env.admin, "/api/v1/channels").await?);
    // A change that brings new secrets, and one that does not.
    let new_hook = hook("BBBB").replace(TOKEN, "NEWTOKEN7654321");
    answers.push(
        post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{chat}"),
            &json!({"webhook_url": new_hook}),
        )
        .await?,
    );
    answers.push(
        post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{mail}"),
            &json!({"password": "new-password-ABC"}),
        )
        .await?,
    );
    answers.push(
        post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{mail}"),
            &json!({"name": "mail 2"}),
        )
        .await?,
    );
    // Bad input with secrets in it.
    answers.push(post(&env.app, &env.admin, "/api/v1/channels", &json!({"name": "x", "kind": "chat", "webhook_url": "https://evil.example/v1/spaces/A/messages?key=KEYKEYKEY123&token=SECRETTOKEN123456"})).await?);
    // A failing send, with the other side's words in it.
    fake.always(Reply::Status(500));
    smtp.always(Mode::AuthFails);
    answers.push(
        post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{chat}/test"),
            &json!({}),
        )
        .await?,
    );
    answers.push(
        post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{mail}/test"),
            &json!({}),
        )
        .await?,
    );
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    answers.push(get(&env.app, &env.admin, "/api/v1/channels").await?);
    answers.push(get(&env.app, &env.admin, "/api/v1/audit").await?);
    answers.push(
        get(
            &env.app,
            &env.admin,
            &format!("/api/v1/projects/{project}/notifications"),
        )
        .await?,
    );
    answers.push(get(&env.app, &env.admin, &format!("/api/v1/projects/{project}")).await?);
    let secrets = [
        TOKEN,
        "KEYKEYKEY123",
        PASSWORD,
        "hunter2",
        "NEWTOKEN7654321",
        "new-password-ABC",
        CANARY,
    ];
    for (code, body) in &answers {
        assert!(
            *code == StatusCode::OK
                || *code == StatusCode::NO_CONTENT
                || *code == StatusCode::BAD_REQUEST,
            "{code} {body}"
        );
        for secret in secrets {
            assert!(!body.contains(secret), "{secret} in an answer: {body}");
        }
    }
    let listed = &answers[0].1;
    assert!(
        listed.contains("\u{2026}3456") && listed.contains("\"name\":\"room\""),
        "{listed}"
    );
    let audit = &answers[answers.len() - 3].1;
    for action in [
        "notification.channel_added",
        "notification.channel_changed",
        "notification.channel_tested",
        "notification.project_subscribed",
    ] {
        assert!(audit.contains(action), "{action} in {audit}");
    }
    assert!(
        audit.contains("webhook address") && audit.contains("password"),
        "{audit}"
    );
    // In the database file, and its log, in no readable form.
    drop(env.app.db.acquire().await?);
    let mut found = 0;
    for entry in std::fs::read_dir(&env.dir)? {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path)?;
        for secret in secrets {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "{secret} in {path:?}"
            );
        }
        // The scan looked at real content: the schema, and the channel's own (public) name.
        if bytes
            .windows(15)
            .any(|w| w == b"notify_channels".as_slice())
            || bytes.windows(4).any(|w| w == b"room".as_slice())
        {
            found += 1;
        }
    }
    assert!(
        found >= 1,
        "no database file held the channel: nothing was checked"
    );
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT secret FROM notify_channels WHERE id = ?")
        .bind(chat)
        .fetch_one(&env.app.db)
        .await?;
    assert!(sealed.len() > 40);
    // Sealed for this channel: it does not open for another.
    let config_of = async |id: i64| -> anyhow::Result<Config> {
        db::notify::load_config(&env.app.store, &Access::system(), id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("no channel {id}"))
    };
    let (chat_config, mail_config_stored) = (config_of(chat).await?, config_of(mail).await?);
    assert!(
        env.app
            .key
            .open(&secret_purpose(mail, &mail_config_stored), &sealed)
            .is_err()
    );
    // Not for other settings either, even of the same channel.
    assert!(
        env.app
            .key
            .open(&secret_purpose(chat, &mail_config_stored), &sealed)
            .is_err()
    );
    assert!(
        env.app
            .key
            .open(&secret_purpose(chat, &chat_config), &sealed)
            .is_ok()
    );
    let written = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(
        written.contains("notification.channel_added"),
        "nothing was captured: {written:?}"
    );
    for secret in secrets {
        assert!(!written.contains(secret), "{secret} in the log: {written}");
    }
    done(env.dir)
}

// ---- the test button ---------------------------------------------------------------------------

#[tokio::test]
async fn the_test_button_sends_a_sample_and_reports_a_sanitised_error() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let smtp = FakeSmtp::start().await?;
    let chat = chat_channel(&env, "room", &fake).await?;
    let mail = mail_channel(&env, "mail", &smtp).await?;
    let ask = |channel: i64, body: Value| {
        let app = env.app.clone();
        let admin = env.admin.clone();
        async move {
            let (code, text) = post(
                &app,
                &admin,
                &format!("/api/v1/channels/{channel}/test"),
                &body,
            )
            .await?;
            anyhow::Ok((
                code,
                serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
            ))
        }
    };
    // Works, for every state.
    for outcome in Outcome::ALL {
        let (code, answer) = ask(chat, json!({"outcome": outcome.as_str()})).await?;
        assert_eq!(
            (code, answer["ok"].clone()),
            (StatusCode::OK, json!(true)),
            "{answer}"
        );
        let sent = fake.last();
        validate_card(&sent).map_err(|e| anyhow::anyhow!(e))?;
        assert!(
            sent["cardsV2"][0]["card"]["sections"][0]["widgets"][0]["decoratedText"]["text"]
                .as_str()
                .unwrap()
                .contains(outcome.word())
        );
    }
    {
        let seen = fake.state.seen.lock().unwrap();
        assert_eq!(seen.len(), 5);
        assert!(
            seen[0].uri.starts_with("/v1/spaces/AAAAtest/messages?"),
            "{}",
            seen[0].uri
        );
        assert_eq!(seen[0].content_type, "application/json; charset=UTF-8");
    }
    let (code, answer) = ask(mail, json!({"outcome": "failure"})).await?;
    assert_eq!(
        (code, answer["ok"].clone()),
        (StatusCode::OK, json!(true)),
        "{answer}"
    );
    let sent = smtp.mails();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (
            sent[0].user.as_str(),
            sent[0].pass.as_str(),
            sent[0].from.as_str()
        ),
        ("ci-user", PASSWORD, "ci@example.com")
    );
    assert_eq!(sent[0].to, ["dev@example.com", "ops@example.com"]);
    let (plain, html) = bodies(&sent[0]);
    assert!(
        plain.contains("Failed step: Run the tests") && html.contains("Open run"),
        "{plain}"
    );
    assert!(
        sent[0]
            .data
            .contains("Subject: Test: [Flowgrid] Sample project: run 42 failed"),
        "{}",
        sent[0].data
    );
    assert!(sent[0].data.contains("multipart/alternative"));
    let (code, _) = ask(chat, json!({"outcome": "exploded"})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // Fails: what the person sees is a phrase and a code.
    fake.always(Reply::Status(500));
    let (_, answer) = ask(chat, json!({})).await?;
    assert_eq!(answer["ok"], json!(false));
    assert_eq!(
        answer["error"],
        "Google Chat could not take the message now (500)"
    );
    fake.always(Reply::Hang);
    let (_, answer) = ask(chat, json!({})).await?;
    assert_eq!(answer["error"], "Google Chat did not answer in time");
    smtp.always(Mode::AuthFails);
    let (_, answer) = ask(mail, json!({})).await?;
    assert_eq!(
        answer["error"],
        "the mail server refused the username or password (535)"
    );
    smtp.always(Mode::DataFails(550));
    let (_, answer) = ask(mail, json!({})).await?;
    assert_eq!(answer["error"], "the mail server refused the message (550)");
    smtp.always(Mode::Hang);
    let (_, answer) = ask(mail, json!({})).await?;
    assert_eq!(answer["error"], "the mail server did not answer in time");
    let unused = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await?
        .local_addr()?
        .port();
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{mail}"),
        &json!({"port": unused, "password": PASSWORD}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, answer) = ask(mail, json!({})).await?;
    assert_eq!(answer["error"], "could not reach the mail server");
    // A channel that is gone.
    let (code, _) = ask(999, json!({})).await?;
    assert_eq!(code, StatusCode::NOT_FOUND);
    done(env.dir)
}

#[tokio::test]
async fn mail_retries_a_busy_server_and_not_a_refusal() -> anyhow::Result<()> {
    let env = env().await?;
    let smtp = FakeSmtp::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = mail_channel(&env, "mail", &smtp).await?;
    subscribe(&env, project, channel, "all").await?;
    type Case = (Vec<Mode>, Option<Mode>, usize, &'static str, &'static str);
    let cases: [Case; 4] = [
        (
            vec![],
            Some(Mode::DataFails(451)),
            5,
            "failed",
            "gave up after 5 tries: the mail server asked to try again later (451)",
        ),
        (vec![Mode::DataFails(421), Mode::Hang], None, 3, "sent", ""),
        (
            vec![],
            Some(Mode::DataFails(550)),
            1,
            "failed",
            "the mail server refused the message (550)",
        ),
        (
            vec![],
            Some(Mode::AuthFails),
            1,
            "failed",
            "the mail server refused the username or password (535)",
        ),
    ];
    env.app.notify.tune(Tuning {
        timeout: Duration::from_millis(200),
        ..fast()
    });
    for (n, (script, always, connections, state, error)) in cases.into_iter().enumerate() {
        let before = smtp.connections();
        smtp.state.script.lock().unwrap().clear();
        *smtp.state.otherwise.lock().unwrap() = None;
        smtp.then(&script);
        if let Some(mode) = always {
            smtp.always(mode);
        }
        let id = run(&env.app, project, "main", &format!("sha{n}")).await?;
        assert!(end(&env.app, id, "failure").await?);
        flush(&env.app).await?;
        assert_eq!(smtp.connections() - before, connections, "{error}");
        let (got, why): (String, String) =
            sqlx::query_as("SELECT state, error FROM notify_outbox WHERE run_id = ?")
                .bind(id)
                .fetch_one(&env.app.db)
                .await?;
        assert_eq!((got.as_str(), why.as_str()), (state, error));
        assert!(!why.contains(CANARY) && !why.contains("ci-user") && !why.contains("127.0.0.1"));
    }
    done(env.dir)
}

#[tokio::test]
async fn links_come_only_from_the_configured_external_url() -> anyhow::Result<()> {
    let fake = FakeChat::start().await?;
    // Each external setting, and the link it gives, for the test button and for a run.
    for (external, link, note) in [
        (
            Some("https://ci.example"),
            Some("https://ci.example/settings/integrations"),
            false,
        ),
        (
            Some("https://ci.example/"),
            Some("https://ci.example/settings/integrations"),
            false,
        ),
        (
            Some("https://ci.example/mill"),
            Some("https://ci.example/mill/settings/integrations"),
            false,
        ),
        (None, None, true),
        (Some("javascript:alert(1)"), None, true),
        (Some("ci.example"), None, true),
        (Some("ftp://ci.example"), None, true),
    ] {
        let mut env = env().await?;
        let channel = chat_channel(&env, "room", &fake).await?;
        Arc::get_mut(&mut env.app).unwrap().external_url =
            external.map(|u| u.trim_end_matches('/').to_owned());
        let request = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/channels/{channel}/test"))
            .header("sec-fetch-site", "same-origin")
            .header("cookie", &env.admin)
            .header("content-type", "application/json")
            // What a client controls. None of it may reach a link.
            .header("host", "evil.example")
            .header("x-forwarded-host", "evil.example")
            .header("x-forwarded-proto", "http")
            .header("forwarded", "host=evil.example")
            .body(Body::from("{}"))?;
        let (code, body) = call(&env.app, request).await?;
        assert_eq!(code, StatusCode::OK, "{body}");
        let answer: Value = serde_json::from_str(&body)?;
        assert_eq!(
            answer["note"]
                .as_str()
                .unwrap()
                .contains("FLOWGRID_EXTERNAL_URL"),
            note,
            "{external:?} {answer}"
        );
        let sent = fake.last().to_string();
        assert!(!sent.contains("evil.example"), "{sent}");
        match link {
            Some(link) => assert!(
                sent.contains(&format!("\"url\":\"{link}\"")),
                "{external:?}: {sent}"
            ),
            None => assert!(
                !sent.contains("buttonList") && !sent.contains("openLink"),
                "{external:?}: {sent}"
            ),
        }
        done(env.dir)?;
    }
    // A real run links to the run.
    let env = env().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert!(
        fake.last()
            .to_string()
            .contains(&format!("\"url\":\"https://ci.example/runs/{id}\""))
    );
    done(env.dir)
}

#[tokio::test]
async fn the_size_of_a_card_is_bounded() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    chat_channel(&env, "room", &fake).await?;
    let big = json!({"fallbackText": "x", "cardsV2": [{"cardId": "x", "card": {"header": {"title": "t".repeat(40_000)}}}]});
    let failure = chat::post(&env.app, &hook("AAAAtest"), &big)
        .await
        .unwrap_err();
    assert!(
        !failure.retry && failure.why.contains("larger"),
        "{failure:?}"
    );
    assert_eq!(fake.count(), 0);
    // And an address that is not Chat's, even in the database, is not posted to.
    let failure = chat::post(
        &env.app,
        "https://evil.example/v1/spaces/A/messages?key=k&token=t",
        &json!({}),
    )
    .await
    .unwrap_err();
    assert!(!failure.retry);
    assert_eq!(fake.count(), 0);
    done(env.dir)
}

// ---- who may do what ---------------------------------------------------------------------------

async fn member(app: &App, user: i64, project: i64, role: &str) -> anyhow::Result<()> {
    sqlx::query("INSERT INTO members (user_id, project_id, role) VALUES (?, ?, ?)")
        .bind(user)
        .bind(project)
        .bind(role)
        .execute(&app.db)
        .await?;
    Ok(())
}

#[tokio::test]
async fn only_admins_manage_channels_and_only_maintainers_choose_them() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let mine = add_project(&env.app, "mine").await?;
    let other = add_project(&env.app, "other").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    // Open to this project only: a maintainer sees nothing until an admin says so.
    let (code, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}"),
        &json!({"projects": [mine]}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT, "{answer}");
    let mut people = Vec::new();
    for (name, project, role) in [
        ("outsider", None, ""),
        ("viewer", Some(mine), "viewer"),
        ("operator", Some(mine), "operator"),
        ("maintainer", Some(mine), "maintainer"),
        ("elsewhere", Some(other), "maintainer"),
    ] {
        let (id, cookie) = user(&env.app, name, false).await?;
        if let Some(project) = project {
            member(&env.app, id, project, role).await?;
        }
        people.push((name, cookie));
    }
    let audits = scalar(
        &env.app,
        "SELECT COUNT(*) FROM audit_entries WHERE action != 'access.denied'",
    )
    .await?;
    let admin_routes: Vec<(&str, String, Value)> = vec![
        ("GET", "/api/v1/channels".into(), Value::Null),
        (
            "POST",
            "/api/v1/channels".into(),
            json!({"name": "new", "kind": "chat", "webhook_url": HOOK}),
        ),
        (
            "POST",
            format!("/api/v1/channels/{channel}"),
            json!({"name": "renamed", "enabled": false}),
        ),
        (
            "POST",
            format!("/api/v1/channels/{channel}/test"),
            json!({}),
        ),
        (
            "POST",
            format!("/api/v1/channels/{channel}/delete"),
            json!({}),
        ),
    ];
    for (method, path, body) in &admin_routes {
        let ask = |cookie: &str| {
            let app = env.app.clone();
            let cookie = cookie.to_owned();
            let (method, path, body) = (*method, path.clone(), body.clone());
            async move {
                if method == "GET" {
                    get(&app, &cookie, &path).await
                } else {
                    post(&app, &cookie, &path, &body).await
                }
            }
        };
        assert_eq!(
            ask("").await?.0,
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        for (who, cookie) in &people {
            let (code, body) = ask(cookie).await?;
            assert_eq!(
                code,
                StatusCode::FORBIDDEN,
                "{method} {path} as {who}: {body}"
            );
            assert!(
                !body.contains("room") && !body.contains("chat.googleapis"),
                "{body}"
            );
        }
    }
    // Nothing changed, nothing sent, nothing recorded.
    assert_eq!(
        text(&env.app, "SELECT name || enabled FROM notify_channels").await?,
        "room1"
    );
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_channels").await?,
        1
    );
    assert_eq!(
        scalar(
            &env.app,
            "SELECT COUNT(*) FROM audit_entries WHERE action != 'access.denied'"
        )
        .await?,
        audits
    );
    assert_eq!(fake.count(), 0);

    // A project's choices: the maintainer's, and only of that project.
    let path = format!("/api/v1/projects/{mine}/notifications");
    let missing = get(&env.app, &people[0].1, "/api/v1/projects/999/notifications").await?;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    for (who, cookie) in &people {
        let read = get(&env.app, cookie, &path).await?;
        let write = post(
            &env.app,
            cookie,
            &path,
            &json!({"channel_id": channel, "rule": "failures"}),
        )
        .await?;
        let want = match *who {
            "outsider" | "elsewhere" => StatusCode::NOT_FOUND,
            "viewer" | "operator" => StatusCode::FORBIDDEN,
            _ => StatusCode::OK,
        };
        assert_eq!(read.0, want, "read as {who}: {}", read.1);
        if want == StatusCode::NOT_FOUND {
            // The same bytes as for a project that does not exist.
            assert_eq!(read, missing, "{who} learns whether the project exists");
        }
        if want == StatusCode::OK {
            assert_eq!(write.0, StatusCode::NO_CONTENT, "{}", write.1);
        } else {
            assert_ne!(
                write.0,
                StatusCode::NO_CONTENT,
                "{who} changed what a project uses"
            );
        }
    }
    assert_eq!(
        text(&env.app, "SELECT rule FROM notify_subscriptions").await?,
        "failures"
    );
    // What a maintainer sees of a channel: a name, a kind, whether it is on. Nothing of where.
    let (_, seen) = get(&env.app, &people[3].1, &path).await?;
    assert_eq!(
        serde_json::from_str::<Value>(&seen)?,
        json!([{"id": channel, "name": "room", "kind": "chat", "enabled": true, "rule": "failures"}])
    );
    // The maintainer's own checks.
    let set = |body: Value| {
        let (app, cookie, path) = (env.app.clone(), people[3].1.clone(), path.clone());
        async move { post(&app, &cookie, &path, &body).await.map(|a| a.0) }
    };
    assert_eq!(
        set(json!({"channel_id": 999, "rule": "all"})).await?,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        set(json!({"channel_id": channel, "rule": "sometimes"})).await?,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        set(json!({"channel_id": channel, "rule": "all", "project_id": other})).await?,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        set(json!({"channel_id": channel, "rule": "recovery"})).await?,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set(json!({"channel_id": channel, "rule": "recovery"})).await?,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set(json!({"channel_id": channel})).await?,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_subscriptions").await?,
        0
    );
    // The other project was never touched.
    let (_, other_seen) = get(
        &env.app,
        &env.admin,
        &format!("/api/v1/projects/{other}/notifications"),
    )
    .await?;
    assert!(other_seen.contains("\"rule\":null"), "{other_seen}");
    // Each change is on the record, with the name and not the address.
    let (_, log) = get(&env.app, &env.admin, "/api/v1/audit").await?;
    for action in [
        "notification.project_subscribed",
        "notification.project_unsubscribed",
    ] {
        assert!(log.contains(action), "{action} missing from {log}");
    }
    assert!(
        log.contains("room: recovery") && log.contains("maintainer"),
        "{log}"
    );
    done(env.dir)
}

#[tokio::test]
async fn a_channel_is_checked_when_it_is_made_and_when_it_is_changed() -> anyhow::Result<()> {
    let env = env().await?;
    let smtp = FakeSmtp::start().await?;
    let chat_body = |url: &str| json!({"name": "room", "kind": "chat", "webhook_url": url});
    let mut mail = mail_body("mail", &smtp);
    let mut bad: Vec<(Value, &str)> = vec![
        (json!({}), "name"),
        (json!({"name": "x"}), "kind"),
        (json!({"name": "x", "kind": "slack"}), "kind"),
        (json!({"name": "x", "kind": "chat"}), "webhook_url"),
        (
            json!({"name": " ", "kind": "chat", "webhook_url": HOOK}),
            "name",
        ),
        (
            json!({"name": "a\nb", "kind": "chat", "webhook_url": HOOK}),
            "name",
        ),
        (
            json!({"name": "n".repeat(65), "kind": "chat", "webhook_url": HOOK}),
            "name",
        ),
        (
            json!({"name": "x", "kind": "chat", "webhook_url": HOOK, "host": "smtp.example.com"}),
            "a Google Chat channel",
        ),
        (
            chat_body(&HOOK.replace("https://", "http://")),
            "webhook_url",
        ),
        (
            chat_body(&HOOK.replace("chat.googleapis.com", "chat.googleapis.com@evil.example")),
            "webhook_url",
        ),
        (
            chat_body(&HOOK.replace("chat.googleapis.com", "evil.example")),
            "webhook_url",
        ),
        (
            chat_body(&HOOK.replace("chat.googleapis.com", "chat.googleapis.com.evil.example")),
            "webhook_url",
        ),
        (
            chat_body("https://169.254.169.254/latest/meta-data/"),
            "webhook_url",
        ),
    ];
    let mut with = |f: &dyn Fn(&mut Value), why: &'static str| {
        let mut body = mail.clone();
        f(&mut body);
        bad.push((body, why));
    };
    with(
        &|b| {
            b.as_object_mut().unwrap().remove("password");
        },
        "password",
    );
    with(&|b| b["password"] = json!(""), "password");
    with(&|b| b["password"] = json!("a\nb"), "password");
    with(&|b| b["to"] = json!([]), "to");
    with(
        &|b| {
            b["to"] = json!(
                (0..11)
                    .map(|i| format!("p{i}@example.com"))
                    .collect::<Vec<_>>()
            )
        },
        "to",
    );
    with(
        &|b| b["to"] = json!(["dev@example.com\r\nBcc: evil@example.com"]),
        "to",
    );
    with(&|b| b["to"] = json!(["not an address"]), "to");
    with(
        &|b| b["from"] = json!("ci@example.com, evil@example.com"),
        "from",
    );
    with(&|b| b["reply_to"] = json!("x@y"), "from and reply_to");
    with(&|b| b["host"] = json!("169.254.169.254"), "host");
    with(&|b| b["host"] = json!("metadata.google.internal"), "host");
    with(&|b| b["host"] = json!("smtp.example.com"), "encryption");
    with(&|b| b["port"] = json!(0), "host");
    with(&|b| b["username"] = json!("a\nb"), "username");
    with(&|b| b["webhook_url"] = json!(HOOK), "no webhook");
    with(&|b| b["tls"] = json!("ssl"), "");
    with(&|b| b["secret"] = json!("x"), "");
    mail["name"] = json!("mail");
    for (body, why) in bad {
        let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
        assert!(
            code == StatusCode::BAD_REQUEST || code == StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {code} {answer}"
        );
        assert!(answer.contains(why), "{body}: {answer}");
        // Nothing the person typed comes back.
        for echoed in [TOKEN, PASSWORD, "evil.example", "169.254"] {
            assert!(!answer.contains(echoed), "{echoed} echoed: {answer}");
        }
    }
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_channels").await?,
        0
    );

    let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &mail).await?;
    assert_eq!(code, StatusCode::OK, "{answer}");
    let id = serde_json::from_str::<Value>(&answer)?["id"]
        .as_i64()
        .unwrap();
    let fake = FakeChat::start().await?;
    // Names are one per channel, whatever the case.
    let (code, _) = post(
        &env.app,
        &env.admin,
        "/api/v1/channels",
        &json!({"name": "MAIL", "kind": "chat", "webhook_url": HOOK}),
    )
    .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    let room = chat_channel(&env, "room", &fake).await?;
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{room}"),
        &json!({"name": "Mail"}),
    )
    .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    // A channel keeps its kind, and a change that is not valid changes nothing.
    for (path, body) in [
        (id, json!({"kind": "chat"})),
        (id, json!({"webhook_url": HOOK})),
        (id, json!({"to": ["nobody"]})),
        (id, json!({"tls": "none", "host": "smtp.example.com"})),
        (room, json!({"host": "smtp.example.com"})),
        (
            room,
            json!({"webhook_url": "https://evil.example/v1/spaces/A/messages?key=k&token=t"}),
        ),
    ] {
        let (code, answer) = post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{path}"),
            &body,
        )
        .await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}: {answer}");
    }
    let before = text(&env.app, STORED).await?;
    // The same body again changes nothing and is not recorded.
    let audits = scalar(
        &env.app,
        "SELECT COUNT(*) FROM audit_entries WHERE action != 'access.denied'",
    )
    .await?;
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{id}"),
        &json!({"name": "mail", "to": ["dev@example.com", "ops@example.com"]}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        scalar(
            &env.app,
            "SELECT COUNT(*) FROM audit_entries WHERE action != 'access.denied'"
        )
        .await?,
        audits
    );
    // A real change: who gets the mail. The password stays as it was and is still used.
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{id}"),
        &json!({"to": ["only@example.com"], "enabled": false}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_ne!(before, text(&env.app, STORED).await?);
    let (_, log) = get(&env.app, &env.admin, "/api/v1/audit").await?;
    assert!(log.contains("mail: disabled, settings"), "{log}");
    let (_, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{id}/test"),
        &json!({}),
    )
    .await?;
    assert!(answer.contains("\"ok\":true"), "{answer}");
    assert_eq!(smtp.mails()[0].pass, PASSWORD);
    assert_eq!(smtp.mails()[0].to, ["only@example.com"]);

    // Removing a channel takes its choices and its waiting messages with it.
    let project = add_project(&env.app, "api").await?;
    subscribe(&env, project, room, "all").await?;
    let run_id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, run_id, "failure").await?);
    assert_eq!(outbox(&env.app, run_id).await?, 1);
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{room}/delete"),
        &json!({}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(outbox(&env.app, run_id).await?, 0);
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_subscriptions").await?,
        0
    );
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{room}/delete"),
        &json!({}),
    )
    .await?;
    assert_eq!(code, StatusCode::NOT_FOUND);
    let (_, log) = get(&env.app, &env.admin, "/api/v1/audit").await?;
    assert!(
        log.contains("notification.channel_deleted") && log.contains("chat: room"),
        "{log}"
    );

    // At most so many channels.
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60)
         INSERT INTO notify_channels (name, kind, chat_hint, secret)
         SELECT 'c' || i, 'chat', '', x'00' FROM n",
    )
    .execute(&env.app.db)
    .await?;
    let (code, _) = post(
        &env.app,
        &env.admin,
        "/api/v1/channels",
        &json!({"name": "one more", "kind": "chat", "webhook_url": HOOK}),
    )
    .await?;
    assert_eq!(code, StatusCode::CONFLICT);
    done(env.dir)
}

#[tokio::test]
async fn a_channel_whose_secret_cannot_be_opened_fails_quietly() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    // A value that is not what was sealed, as if the master key had been changed.
    sqlx::query("UPDATE notify_channels SET secret = zeroblob(64)")
        .execute(&env.app.db)
        .await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(fake.count(), 0);
    let (state, error): (String, String) = sqlx::query_as("SELECT state, error FROM notify_outbox")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(state, "failed");
    assert!(
        error.contains("master key") && !error.contains(TOKEN),
        "{error}"
    );
    let (_, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}/test"),
        &json!({}),
    )
    .await?;
    assert!(
        answer.contains("\"ok\":false") && answer.contains("master key"),
        "{answer}"
    );
    done(env.dir)
}

#[tokio::test]
async fn mail_that_cannot_be_encrypted_is_not_sent_and_no_password_leaves() -> anyhow::Result<()> {
    let env = env().await?;
    let smtp = FakeSmtp::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = mail_channel(&env, "mail", &smtp).await?;
    subscribe(&env, project, channel, "all").await?;
    // The server offers no STARTTLS, and speaks plain text where TLS is asked for: either way no
    // password is offered.
    for (tls, error) in [
        (
            "starttls",
            "the mail server does not offer what these settings need: check the encryption setting",
        ),
        (
            "tls",
            "the secure connection to the mail server failed: check the host, the port, the encryption setting and that its certificate is trusted by this server",
        ),
    ] {
        // Not loopback-only: this is what the API refuses, so write it as the database would hold it.
        let (code, answer) = post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{channel}"),
            &json!({"tls": tls, "password": PASSWORD}),
        )
        .await?;
        assert_eq!(code, StatusCode::NO_CONTENT, "{answer}");
        let (_, answer) = post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{channel}/test"),
            &json!({}),
        )
        .await?;
        let answer: Value = serde_json::from_str(&answer)?;
        assert_eq!(
            (
                answer["ok"].clone(),
                answer["error"].as_str().unwrap_or_default()
            ),
            (json!(false), error),
            "{tls}"
        );
    }
    assert_eq!(
        smtp.auths(),
        0,
        "a password was offered over a connection that was not encrypted"
    );
    assert!(smtp.mails().is_empty());
    // Plain text is for a relay on this host only, whatever the form says.
    let (code, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}"),
        &json!({"tls": "none", "host": "mail.example.com"}),
    )
    .await?;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{answer}");
    sqlx::query("UPDATE notify_channels SET mail_host = 'mail.example.com', mail_tls = 'none'")
        .execute(&env.app.db)
        .await?;
    let (_, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}/test"),
        &json!({}),
    )
    .await?;
    // The secret was sealed for the old settings: an edited row cannot open it, so nothing is
    // sent and no password is even decrypted.
    assert!(answer.contains("for other settings"), "{answer}");
    assert_eq!(smtp.auths(), 0);
    done(env.dir)
}

// ---- from the review -----------------------------------------------------------------------------

fn message_id(mail: &Mail) -> String {
    mail.data
        .lines()
        .find_map(|l| l.strip_prefix("Message-ID: "))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

#[tokio::test]
async fn a_stored_password_does_not_go_to_a_new_place_without_being_typed_again()
-> anyhow::Result<()> {
    let env = env().await?;
    let home = FakeSmtp::start().await?;
    let thief = FakeSmtp::start().await?;
    let project = add_project(&env.app, "api").await?;
    let mail = mail_channel(&env, "mail", &home).await?;
    let (ca, _) = tls_server()?;
    let path = format!("/api/v1/channels/{mail}");
    let stored = || text(&env.app, STORED);
    let before = stored().await?;
    // Each of these points the channel somewhere else, with the password it already holds.
    for body in [
        json!({"port": thief.port}),
        json!({"host": "localhost"}),
        json!({"tls": "starttls"}),
        json!({"username": "someone-else"}),
        json!({"ca_pem": ca}),
        json!({"host": "localhost", "port": thief.port, "tls": "starttls", "username": "x"}),
    ] {
        let (code, answer) = post(&env.app, &env.admin, &path, &body).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert!(answer.contains("enter the password again"), "{answer}");
    }
    assert_eq!(
        stored().await?,
        before,
        "a refused change changed something"
    );
    let test = async || post(&env.app, &env.admin, &format!("{path}/test"), &json!({})).await;
    let (_, answer) = test().await?;
    assert!(answer.contains("\"ok\":true"), "{answer}");
    assert_eq!((thief.auths(), thief.connections()), (0, 0));
    assert_eq!(home.mails().len(), 1);

    // What does not move the password needs none.
    let (code, answer) = post(
        &env.app,
        &env.admin,
        &path,
        &json!({"name": "mail 2", "to": ["a@example.com"], "from": "other@example.com",
                "reply_to": "r@example.com", "enabled": false}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT, "{answer}");
    let (code, _) = post(&env.app, &env.admin, &path, &json!({"enabled": true})).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, answer) = test().await?;
    assert!(answer.contains("\"ok\":true"), "{answer}");
    assert_eq!(home.mails().len(), 2);

    // Typed again, it goes there, and what is typed is what goes.
    let (code, answer) = post(
        &env.app,
        &env.admin,
        &path,
        &json!({"port": thief.port, "password": "typed-again"}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT, "{answer}");
    let (_, answer) = test().await?;
    assert!(answer.contains("\"ok\":true"), "{answer}");
    assert_eq!(thief.mails()[0].pass, "typed-again");
    assert_eq!(home.mails().len(), 2);

    // A row edited in the database to send elsewhere cannot open the password sealed for the
    // old place: not through the test button, and not through the outbox.
    let (home_port, thief_port) = (home.port, thief.port);
    assert_eq!(
        scalar(&env.app, "SELECT mail_port FROM notify_channels").await?,
        i64::from(thief_port)
    );
    sqlx::query("UPDATE notify_channels SET mail_port = ?")
        .bind(i64::from(home_port))
        .execute(&env.app.db)
        .await?;
    let (_, answer) = test().await?;
    assert!(answer.contains("for other settings"), "{answer}");
    subscribe(&env, project, mail, "all").await?;
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    let (state, error): (String, String) = sqlx::query_as("SELECT state, error FROM notify_outbox")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(state, "failed");
    assert!(error.contains("for other settings"), "{error}");
    assert_eq!(
        home.mails().len(),
        2,
        "something was sent with a password that did not open"
    );
    assert_eq!(thief.mails().len(), 1);
    done(env.dir)
}

#[tokio::test]
async fn every_test_message_has_an_id_of_its_own_and_a_run_has_a_fixed_one() -> anyhow::Result<()> {
    let env = env().await?;
    let smtp = FakeSmtp::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = mail_channel(&env, "mail", &smtp).await?;
    subscribe(&env, project, channel, "all").await?;
    for _ in 0..2 {
        let (_, answer) = post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{channel}/test"),
            &json!({}),
        )
        .await?;
        assert!(answer.contains("\"ok\":true"), "{answer}");
    }
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    let ids: Vec<String> = smtp.mails().iter().map(message_id).collect();
    assert_eq!(ids.len(), 3);
    assert_ne!(
        ids[0], ids[1],
        "two tests with one Message-ID: a receiver drops the second"
    );
    assert!(
        ids[0].starts_with("<flowgrid-test-") && ids[0].ends_with("@example.com>"),
        "{ids:?}"
    );
    assert_eq!(ids[2], format!("<flowgrid-{id}-{channel}@example.com>"));
    done(env.dir)
}

#[test]
fn an_ampersand_in_a_name_shows_as_typed_in_chat() {
    let mut event = fixture(Outcome::Failure);
    event.reference = "&lt;b&gt;x".into();
    event.project = "R&D <team>".into();
    event.subject = "a & b".into();
    event.step = "x&y".into();
    event.runner = "r&1".into();
    let card = chat::payload(&event, Some(LINK));
    validate_card(&card).unwrap();
    let widgets = card["cardsV2"][0]["card"]["sections"][1]["widgets"]
        .as_array()
        .unwrap();
    let get = |label: &str, field: &str| -> String {
        widgets
            .iter()
            .map(|w| &w["decoratedText"])
            .find(|d| d["topLabel"] == label)
            .map(|d| d[field].as_str().unwrap().to_owned())
            .unwrap_or_default()
    };
    assert_eq!(get("Branch", "text"), "&amp;lt;b&amp;gt;x");
    assert_eq!(get("Project", "text"), "R&amp;D &lt;team&gt;");
    assert_eq!(get("Commit", "bottomLabel"), "a &amp; b");
    assert_eq!(get("Failed step", "text"), "x&amp;y");
    assert_eq!(get("Runner", "text"), "r&amp;1");
    // The header and the fallback are plain text: no entities there, and no live bracket.
    assert_eq!(
        card["cardsV2"][0]["card"]["header"]["subtitle"],
        "R&D \u{2039}team\u{203A}"
    );
    assert!(
        card["fallbackText"]
            .as_str()
            .unwrap()
            .contains("R&D \u{2039}team\u{203A}")
    );
    // Every ampersand of a text that Chat reads as HTML starts an entity of ours.
    let mut all = Vec::new();
    strings(&card, &mut all);
    for s in all.iter().filter(|s| !s.starts_with("<b><font")) {
        for (i, _) in s.match_indices('&') {
            let rest = &s[i..];
            let plain =
                s == card["fallbackText"].as_str().unwrap() || s.starts_with("R&D \u{2039}");
            assert!(
                plain
                    || ["&amp;", "&lt;", "&gt;"]
                        .iter()
                        .any(|e| rest.starts_with(e)),
                "a bare ampersand in {s}"
            );
        }
    }
    // Even a long run of them is cut before it is escaped, and the card stays small.
    event.reference = "&".repeat(300);
    let card = chat::payload(&event, Some(LINK));
    validate_card(&card).unwrap();
    assert!(card.to_string().len() < 8000);
}

#[tokio::test]
async fn overlapping_runs_report_the_recovery_once() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "recovery").await?;
    // A failure, then two runs at once. The later-numbered one finishes first.
    let failed = run(&env.app, project, "main", "f1").await?;
    assert!(end(&env.app, failed, "failure").await?);
    let (a, b) = (
        run(&env.app, project, "main", "a").await?,
        run(&env.app, project, "main", "b").await?,
    );
    assert!(end(&env.app, b, "success").await?);
    assert!(end(&env.app, a, "success").await?);
    // The same, the other way round, after another failure.
    let failed2 = run(&env.app, project, "main", "f2").await?;
    assert!(end(&env.app, failed2, "failure").await?);
    let (c, d) = (
        run(&env.app, project, "main", "c").await?,
        run(&env.app, project, "main", "d").await?,
    );
    assert!(end(&env.app, c, "success").await?);
    assert!(end(&env.app, d, "success").await?);
    let told: Vec<i64> = sqlx::query_scalar("SELECT run_id FROM notify_outbox ORDER BY run_id")
        .fetch_all(&env.app.db)
        .await?;
    assert_eq!(
        told,
        [failed, b, failed2, c],
        "one recovery for each failure"
    );
    let recovered: Vec<bool> = {
        let events: Vec<String> =
            sqlx::query_scalar("SELECT event FROM notify_outbox ORDER BY run_id")
                .fetch_all(&env.app.db)
                .await?;
        events
            .iter()
            .map(|e| serde_json::from_str::<Event>(e).unwrap().recovered)
            .collect()
    };
    assert_eq!(recovered, [false, true, false, true]);
    done(env.dir)
}

#[tokio::test]
async fn a_deploy_run_is_not_the_run_before_or_after_a_build() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "recovery").await?;
    let deploy = async |sha: &str| -> anyhow::Result<i64> {
        let id = run(&env.app, project, "main", sha).await?;
        sqlx::query("UPDATE runs SET pool = 'deploy' WHERE id = ?")
            .bind(id)
            .execute(&env.app.db)
            .await?;
        Ok(id)
    };
    // A failed deploy of the branch is no failure that a build recovers from.
    let failed_deploy = deploy("d1").await?;
    assert!(end(&env.app, failed_deploy, "failure").await?);
    let good = run(&env.app, project, "main", "a").await?;
    assert!(end(&env.app, good, "success").await?);
    assert_eq!(outbox(&env.app, good).await?, 0);
    // And a later deploy that passed does not hide a build's recovery.
    let broken = run(&env.app, project, "main", "f").await?;
    assert!(end(&env.app, broken, "failure").await?);
    let fixed = run(&env.app, project, "main", "b").await?;
    let later = deploy("d2").await?;
    assert!(end(&env.app, later, "success").await?);
    assert!(end(&env.app, fixed, "success").await?);
    assert_eq!(outbox(&env.app, fixed).await?, 1);
    done(env.dir)
}

#[tokio::test]
async fn a_channel_id_is_never_used_twice() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let first = chat_space(&env, "one", &fake, "ONE").await?;
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{first}/delete"),
        &json!({}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let second = chat_space(&env, "two", &fake, "TWO").await?;
    assert!(second > first, "{second} was given out after {first}");
    // The newest ID is deleted too: still not handed out again.
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{second}/delete"),
        &json!({}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let third = chat_space(&env, "three", &fake, "THREE").await?;
    assert!(third > second, "{third} after {second}");
    done(env.dir)
}

#[tokio::test]
async fn a_mapped_address_is_checked_as_the_address_it_holds() -> anyhow::Result<()> {
    for bad in [
        "::ffff:169.254.169.254",
        "::ffff:0.0.0.0",
        "::ffff:224.0.0.1",
        "::ffff:255.255.255.255",
        // Written so that a resolver reads an address, not a name.
        "0x7f.1",
        "127.1",
        "2130706433",
        "0177.0.0.1",
        "10.1",
        "1.2.3",
    ] {
        assert!(!mail::host_ok(bad), "{bad}");
    }
    for good in [
        "::ffff:10.0.0.1",
        "::ffff:127.0.0.1",
        "::1",
        "10.0.0.1",
        "192.168.1.5",
        "mail.example.com",
        "localhost",
    ] {
        assert!(mail::host_ok(good), "{good}");
    }
    // Loopback however it is written, and nothing else.
    for loopback in [
        "127.0.0.1",
        "127.9.9.9",
        "::1",
        "::ffff:127.0.0.1",
        "localhost",
        "LOCALHOST",
    ] {
        assert!(mail::is_loopback(loopback), "{loopback}");
    }
    for elsewhere in [
        "::ffff:10.0.0.1",
        "10.0.0.1",
        "::ffff:192.168.0.1",
        "::ffff:169.254.169.254",
        "mail.example.com",
        "::2",
    ] {
        assert!(!mail::is_loopback(elsewhere), "{elsewhere}");
    }
    // Through the form.
    let env = env().await?;
    let smtp = FakeSmtp::start().await?;
    let mut body = mail_body("mail", &smtp);
    for (host, tls, code) in [
        (
            "::ffff:169.254.169.254",
            "starttls",
            StatusCode::BAD_REQUEST,
        ),
        ("::ffff:169.254.169.254", "none", StatusCode::BAD_REQUEST),
        ("::ffff:10.0.0.1", "none", StatusCode::BAD_REQUEST),
        ("10.0.0.1", "none", StatusCode::BAD_REQUEST),
        ("0x7f.1", "starttls", StatusCode::BAD_REQUEST),
        ("::ffff:10.0.0.1", "starttls", StatusCode::OK),
        ("::ffff:127.0.0.1", "none", StatusCode::OK),
    ] {
        body["host"] = json!(host);
        body["tls"] = json!(tls);
        body["name"] = json!(format!("{host} {tls}"));
        let (got, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
        assert_eq!(got, code, "{host} {tls}: {answer}");
    }
    done(env.dir)
}

#[tokio::test]
async fn a_row_that_cannot_be_read_says_which_part() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    let mut seen = Vec::new();
    for (n, damage) in [
        &["UPDATE notify_outbox SET event = '{'"][..],
        &["UPDATE notify_channels SET secret = zeroblob(64)"],
        // The table's CHECK refuses a row like this (see the test of it below): it is switched
        // off for this one connection to make one.
        &[
            "PRAGMA ignore_check_constraints = 1",
            "UPDATE notify_channels SET kind = 'email'",
            "PRAGMA ignore_check_constraints = 0",
        ],
    ]
    .into_iter()
    .enumerate()
    {
        let id = run(&env.app, project, "main", &format!("sha{n}")).await?;
        assert!(end(&env.app, id, "failure").await?);
        // The damage is done after the finish, as a database that went wrong would have it.
        for &statement in damage {
            sqlx::query(statement).execute(&env.app.db).await?;
        }
        flush(&env.app).await?;
        let error: String = sqlx::query_scalar("SELECT error FROM notify_outbox WHERE run_id = ?")
            .bind(id)
            .fetch_one(&env.app.db)
            .await?;
        seen.push(error);
        sqlx::query("DELETE FROM notify_outbox")
            .execute(&env.app.db)
            .await?;
    }
    assert_eq!(seen[0], "the queued message cannot be read");
    assert!(
        seen[1].contains("master key") && seen[1].contains("other settings"),
        "{}",
        seen[1]
    );
    assert_eq!(seen[2], "the channel's settings cannot be read");
    assert_eq!(fake.count(), 0);
    done(env.dir)
}

#[tokio::test]
async fn a_channel_row_cannot_be_half_of_each_kind() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let smtp = FakeSmtp::start().await?;
    let chat = chat_channel(&env, "room", &fake).await?;
    let mail = mail_channel(&env, "mail", &smtp).await?;
    // Each of these leaves a row that is neither a chat channel nor an email channel.
    for (id, damage) in [
        (
            chat,
            "UPDATE notify_channels SET mail_host = 'smtp.example.com' WHERE id = ?",
        ),
        (
            chat,
            "UPDATE notify_channels SET kind = 'email' WHERE id = ?",
        ),
        (
            chat,
            "UPDATE notify_channels SET chat_hint = NULL WHERE id = ?",
        ),
        (
            mail,
            "UPDATE notify_channels SET chat_hint = 'x' WHERE id = ?",
        ),
        (
            mail,
            "UPDATE notify_channels SET mail_from = NULL WHERE id = ?",
        ),
        (
            mail,
            "UPDATE notify_channels SET mail_tls = NULL WHERE id = ?",
        ),
        (
            mail,
            "UPDATE notify_channels SET kind = 'chat' WHERE id = ?",
        ),
        (mail, "UPDATE notify_channels SET kind = 'sms' WHERE id = ?"),
        (
            mail,
            "UPDATE notify_channels SET mail_tls = 'ssl' WHERE id = ?",
        ),
        (
            mail,
            "UPDATE notify_channels SET mail_port = 0 WHERE id = ?",
        ),
        (
            mail,
            "UPDATE notify_channels SET mail_port = 70000 WHERE id = ?",
        ),
    ] {
        let refused = sqlx::query(damage).bind(id).execute(&env.app.db).await;
        assert!(refused.is_err(), "{damage}");
    }
    // Nothing changed, and both still send.
    let (_, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{mail}/test"),
        &json!({}),
    )
    .await?;
    assert!(answer.contains("\"ok\":true"), "{answer}");
    let (_, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{chat}/test"),
        &json!({}),
    )
    .await?;
    assert!(answer.contains("\"ok\":true"), "{answer}");
    done(env.dir)
}

#[tokio::test]
async fn recipients_keep_their_order_and_are_one_each_whatever_the_case() -> anyhow::Result<()> {
    let env = env().await?;
    let smtp = FakeSmtp::start().await?;
    let mut body = mail_body("mail", &smtp);
    // Typed out of order, and one of them twice in other letters: the form keeps the first.
    body["to"] = json!([
        "zed@example.com",
        "Amy@example.com",
        "bob@example.com",
        "AMY@example.com"
    ]);
    let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
    assert_eq!(code, StatusCode::OK, "{answer}");
    let id = serde_json::from_str::<Value>(&answer)?["id"]
        .as_i64()
        .unwrap();
    let stored = |app: App| async move {
        sqlx::query_scalar::<_, String>(
            "SELECT address FROM notify_channel_recipients WHERE notify_channel_id = ?
             ORDER BY position",
        )
        .bind(id)
        .fetch_all(&app.db)
        .await
    };
    let want = ["zed@example.com", "Amy@example.com", "bob@example.com"];
    assert_eq!(stored(env.app.clone()).await?, want);
    // The same order in the list the API gives, and in the mail that goes out.
    let (_, listed) = get(&env.app, &env.admin, "/api/v1/channels").await?;
    assert_eq!(
        serde_json::from_str::<Value>(&listed)?[0]["to"],
        json!(want)
    );
    let (_, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{id}/test"),
        &json!({}),
    )
    .await?;
    assert!(answer.contains("\"ok\":true"), "{answer}");
    assert_eq!(smtp.mails()[0].to, want);
    // A change that reorders them is kept as typed.
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{id}"),
        &json!({"to": ["bob@example.com", "zed@example.com"]}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(env.app.clone()).await?,
        ["bob@example.com", "zed@example.com"]
    );
    // The table itself refuses two addresses that differ only in case, and an empty one.
    for (position, address) in [(5, "BOB@example.com"), (5, "")] {
        let refused = sqlx::query(
            "INSERT INTO notify_channel_recipients (notify_channel_id, position, address)
             VALUES (?, ?, ?)",
        )
        .bind(id)
        .bind(position)
        .bind(address)
        .execute(&env.app.db)
        .await;
        assert!(refused.is_err(), "{address:?}");
    }
    done(env.dir)
}

#[tokio::test]
async fn a_mail_channel_without_recipients_is_refused_and_sends_nothing() -> anyhow::Result<()> {
    let env = env().await?;
    let smtp = FakeSmtp::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = mail_channel(&env, "mail", &smtp).await?;
    subscribe(&env, project, channel, "all").await?;
    // Rows the form would never leave: the recipients are gone.
    sqlx::query("DELETE FROM notify_channel_recipients")
        .execute(&env.app.db)
        .await?;
    let unusable = "the sender or a recipient is not a usable address";
    let id = run(&env.app, project, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    let (state, error): (String, String) = sqlx::query_as("SELECT state, error FROM notify_outbox")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!((state.as_str(), error.as_str()), ("failed", unusable));
    let (_, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{channel}/test"),
        &json!({}),
    )
    .await?;
    assert!(
        answer.contains("\"ok\":false") && answer.contains(unusable),
        "{answer}"
    );
    assert!(smtp.mails().is_empty() && smtp.auths() == 0);
    done(env.dir)
}

#[tokio::test]
async fn a_maintainer_sees_and_uses_only_the_channels_open_to_their_project() -> anyhow::Result<()>
{
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let mine = add_project(&env.app, "mine").await?;
    let other = add_project(&env.app, "other").await?;
    let open = chat_space(&env, "open", &fake, "OPEN").await?;
    let scoped = chat_space(&env, "scoped", &fake, "SCOPED").await?;
    let closed = chat_space(&env, "closed", &fake, "CLOSED").await?;
    let theirs = chat_space(&env, "theirs", &fake, "THEIRS").await?;
    let (_, listed) = get(&env.app, &env.admin, "/api/v1/channels").await?;
    let listed: Value = serde_json::from_str(&listed)?;
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["all_projects"] == json!(false) && c["allowed"] == json!([])),
        "a new channel is open to nobody: {listed}"
    );
    for (channel, body) in [
        (open, json!({"all_projects": true})),
        (scoped, json!({"projects": [mine]})),
        (theirs, json!({"projects": [other]})),
    ] {
        let (code, answer) = post(
            &env.app,
            &env.admin,
            &format!("/api/v1/channels/{channel}"),
            &body,
        )
        .await?;
        assert_eq!(code, StatusCode::NO_CONTENT, "{answer}");
    }
    let (code, answer) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{closed}"),
        &json!({"projects": [999]}),
    )
    .await?;
    assert_eq!(
        (code, answer.contains("projects")),
        (StatusCode::BAD_REQUEST, true),
        "{answer}"
    );
    let (_, maintainer) = {
        let (id, cookie) = user(&env.app, "maintainer", false).await?;
        member(&env.app, id, mine, "maintainer").await?;
        (id, cookie)
    };
    let path = format!("/api/v1/projects/{mine}/notifications");
    let names = |body: &str| -> Vec<String> {
        serde_json::from_str::<Vec<Value>>(body)
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let (_, seen) = get(&env.app, &maintainer, &path).await?;
    assert_eq!(names(&seen), ["open", "scoped"], "{seen}");
    let (_, seen) = get(&env.app, &env.admin, &path).await?;
    assert_eq!(names(&seen), ["closed", "open", "scoped", "theirs"]);
    // A channel that is not open to this project answers as one that does not exist.
    let set = |cookie: &str, channel: i64, rule: Value| {
        let (app, cookie, path) = (env.app.clone(), cookie.to_owned(), path.clone());
        async move {
            post(
                &app,
                &cookie,
                &path,
                &json!({"channel_id": channel, "rule": rule}),
            )
            .await
        }
    };
    let nothing = set(&maintainer, 999, json!("all")).await?;
    assert_eq!(nothing.0, StatusCode::NOT_FOUND);
    for channel in [closed, theirs] {
        assert_eq!(
            set(&maintainer, channel, json!("all")).await?,
            nothing,
            "channel {channel}"
        );
        assert_eq!(set(&maintainer, channel, Value::Null).await?, nothing);
    }
    assert_eq!(
        set(&maintainer, open, json!("all")).await?.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        set(&maintainer, scoped, json!("failures")).await?.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        scalar(&env.app, "SELECT COUNT(*) FROM notify_subscriptions").await?,
        2,
        "a refused choice was kept"
    );
    // An admin can always connect a project, and it works.
    assert_eq!(
        set(&env.admin, closed, json!("all")).await?.0,
        StatusCode::NO_CONTENT
    );
    let id = run(&env.app, mine, "main", "abc").await?;
    assert!(end(&env.app, id, "failure").await?);
    flush(&env.app).await?;
    assert_eq!(
        (
            fake.count_for("OPEN"),
            fake.count_for("SCOPED"),
            fake.count_for("CLOSED"),
            fake.count_for("THEIRS")
        ),
        (1, 1, 1, 0)
    );
    // Taking a project off a channel takes its choice with it.
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{scoped}"),
        &json!({"projects": [other]}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{open}"),
        &json!({"all_projects": false}),
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (_, seen) = get(&env.app, &maintainer, &path).await?;
    assert_eq!(names(&seen), Vec::<String>::new(), "{seen}");
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT c.name FROM notify_subscriptions s JOIN notify_channels c ON c.id = s.notify_channel_id",
    )
    .fetch_all(&env.app.db)
    .await?;
    // The admin's own choice of a channel that no list names is not touched: only a change of
    // that channel's list removes it.
    assert_eq!(left, ["closed"]);
    let (_, log) = get(&env.app, &env.admin, "/api/v1/audit").await?;
    assert!(
        log.contains("availability") && log.contains("project choices removed"),
        "{log}"
    );
    let (_, listed) = get(&env.app, &env.admin, "/api/v1/channels").await?;
    assert!(
        listed.contains(&format!("\"allowed\":[{other}]")),
        "{listed}"
    );
    done(env.dir)
}

#[tokio::test]
async fn mail_over_tls_works_with_a_pasted_authority_and_not_without_it() -> anyhow::Result<()> {
    let env = env().await?;
    let (ca, acceptor) = tls_server()?;
    let (other_ca, _) = tls_server()?;
    for (implicit, tls) in [(true, "tls"), (false, "starttls")] {
        let smtp = FakeSmtp::start_with(Some(Offer {
            acceptor: acceptor.clone(),
            implicit,
        }))
        .await?;
        let mut body = mail_body(&format!("mail {tls}"), &smtp);
        body["tls"] = json!(tls);
        body["ca_pem"] = json!(ca);
        let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
        assert_eq!(code, StatusCode::OK, "{tls}: {answer}");
        let id = serde_json::from_str::<Value>(&answer)?["id"]
            .as_i64()
            .unwrap();
        let path = format!("/api/v1/channels/{id}");
        let test = async || {
            let (_, answer) =
                post(&env.app, &env.admin, &format!("{path}/test"), &json!({})).await?;
            anyhow::Ok(serde_json::from_str::<Value>(&answer)?)
        };

        // The success path, over a real handshake, with the password sent only inside it.
        let answer = test().await?;
        assert_eq!(answer["ok"], json!(true), "{tls}: {answer}");
        let sent = smtp.mails();
        assert_eq!(sent.len(), 1, "{tls}");
        assert_eq!(
            (sent[0].user.as_str(), sent[0].pass.as_str()),
            ("ci-user", PASSWORD)
        );
        let (plain, html) = bodies(&sent[0]);
        assert!(
            plain.contains("Open run:") && html.contains("Open run"),
            "{plain}"
        );

        // Another authority, and none: the certificate is not trusted, and no password is sent.
        for (pem, what) in [
            (other_ca.as_str(), "another authority"),
            ("", "no authority"),
        ] {
            let (code, answer) = post(
                &env.app,
                &env.admin,
                &path,
                &json!({"ca_pem": pem, "password": PASSWORD}),
            )
            .await?;
            assert_eq!(code, StatusCode::NO_CONTENT, "{answer}");
            let answer = test().await?;
            assert_eq!(answer["ok"], json!(false), "{tls}, {what}: {answer}");
            assert!(
                answer["error"]
                    .as_str()
                    .unwrap()
                    .starts_with("the secure connection to the mail server failed"),
                "{tls}, {what}: {answer}"
            );
            assert_eq!(
                smtp.auths(),
                1,
                "{tls}, {what}: a login was tried on a connection that was not trusted"
            );
            assert_eq!(smtp.mails().len(), 1);
        }
    }
    done(env.dir)
}

#[tokio::test]
async fn a_pasted_authority_is_checked() -> anyhow::Result<()> {
    let env = env().await?;
    let smtp = FakeSmtp::start().await?;
    let (ca, _) = tls_server()?;
    let mut body = mail_body("mail", &smtp);
    let long = format!("{ca}{ca}{ca}{ca}{ca}{ca}");
    for (pem, why) in [
        ("not a certificate".to_owned(), "text"),
        (ca.replace("CERTIFICATE", "PRIVATE KEY"), "a private key"),
        (
            format!("{ca}\n-----BEGIN PRIVATE KEY-----\nMII\n-----END PRIVATE KEY-----"),
            "a key after a certificate",
        ),
        (long, "six certificates"),
        (format!("{ca}{}", "x".repeat(17_000)), "too much text"),
    ] {
        body["ca_pem"] = json!(pem);
        let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{why}: {answer}");
        assert!(answer.contains("ca_pem"), "{why}: {answer}");
    }
    body["ca_pem"] = json!(ca);
    let (code, answer) = post(&env.app, &env.admin, "/api/v1/channels", &body).await?;
    assert_eq!(code, StatusCode::OK, "{answer}");
    // A Google Chat channel has no use for one.
    let fake = FakeChat::start().await?;
    let room = chat_channel(&env, "room", &fake).await?;
    let (code, _) = post(
        &env.app,
        &env.admin,
        &format!("/api/v1/channels/{room}"),
        &json!({"ca_pem": ca}),
    )
    .await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    done(env.dir)
}

#[test]
fn the_button_says_the_same_in_chat_and_mail() {
    for outcome in Outcome::ALL {
        let event = fixture(outcome);
        let card = chat::payload(&event, Some(LINK));
        let button =
            &card["cardsV2"][0]["card"]["sections"][2]["widgets"][0]["buttonList"]["buttons"][0];
        assert_eq!(button["text"], "Open run");
        let r = mail::render(&event, Some(LINK));
        assert!(r.html.contains(">Open run</a>") && r.html.contains("Open run</center>"));
        assert!(r.text.contains(&format!("Open run: {LINK}")));
        assert!(!r.html.contains("View run") && !r.text.contains("View run"));
    }
}

#[test]
fn the_narrow_screen_rules_are_in_a_style_element_of_their_own() {
    let html = mail::render(&fixture(Outcome::Failure), Some(LINK)).html;
    let styles: Vec<&str> = html
        .split("<style>")
        .skip(1)
        .map(|s| s.split("</style>").next().unwrap())
        .collect();
    assert!(styles.len() >= 2, "{} style elements", styles.len());
    let narrow: Vec<_> = styles
        .iter()
        .filter(|s| s.contains("max-width:620px"))
        .collect();
    assert_eq!(narrow.len(), 1);
    // A client that drops the dark rules keeps the stacking.
    assert!(!narrow[0].contains("prefers-color-scheme") && !narrow[0].contains("[data-og"));
    assert!(narrow[0].contains(".label{") && narrow[0].contains(".value{"));
    assert!(
        styles
            .iter()
            .any(|s| s.contains("prefers-color-scheme:dark"))
    );
}

async fn started(app: &App, run: i64) -> anyhow::Result<Option<i64>> {
    Ok(
        sqlx::query_scalar("SELECT started_at FROM runs WHERE id = ?")
            .bind(run)
            .fetch_one(&app.db)
            .await?,
    )
}

#[tokio::test]
async fn a_run_given_back_is_not_started_and_is_told_once() -> anyhow::Result<()> {
    let env = env().await?;
    let fake = FakeChat::start().await?;
    let project = add_project(&env.app, "api").await?;
    let channel = chat_channel(&env, "room", &fake).await?;
    subscribe(&env, project, channel, "all").await?;
    let runner = crate::server::fixtures::runner(&env.app.db, "runner-1", "", 1, "h").await?;
    let (id, _) = queue::create(&env.app, project)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no run"))?;
    // Not started while it waits.
    assert_eq!(started(&env.app, id).await?, None);
    assert!(queue::claim(&env.app, runner).await?.is_some());
    let first = started(&env.app, id).await?;
    assert!(first.is_some_and(|at| (now() - at).abs() <= 2), "{first:?}");
    // Its first start was long ago. The runner could not go on, and gave it back.
    sqlx::query("UPDATE runs SET started_at = ? WHERE id = ?")
        .bind(now() - 1000)
        .bind(id)
        .execute(&env.app.db)
        .await?;
    queue::give_back(&env.app, id, "no clone token").await?;
    assert_eq!(
        started(&env.app, id).await?,
        None,
        "a run that waits again is not started"
    );
    assert_eq!(text(&env.app, "SELECT state FROM runs").await?, "queued");
    sqlx::query("UPDATE runs SET available_at = 0")
        .execute(&env.app.db)
        .await?;
    assert!(queue::claim(&env.app, runner).await?.is_some());
    let second = started(&env.app, id).await?;
    assert!(
        second.is_some_and(|at| (now() - at).abs() <= 2),
        "{second:?}"
    );
    sqlx::query("UPDATE runs SET started_at = ? WHERE id = ?")
        .bind(now() - 30)
        .bind(id)
        .execute(&env.app.db)
        .await?;
    assert!(end(&env.app, id, "success").await?);
    flush(&env.app).await?;
    flush(&env.app).await?;
    // One message, and a duration from the start that counts.
    assert_eq!((outbox(&env.app, id).await?, fake.count()), (1, 1));
    let event: Event =
        serde_json::from_str(&text(&env.app, "SELECT event FROM notify_outbox").await?)?;
    assert!(
        matches!(event.duration_secs, Some(30..=33)),
        "{:?}",
        event.duration_secs
    );
    assert!(
        sqlx::query_scalar::<_, Option<i64>>("SELECT finished_at FROM runs WHERE id = ?")
            .bind(id)
            .fetch_one(&env.app.db)
            .await?
            .is_some()
    );

    // A run cancelled while it waited never started: it has no duration to tell.
    let (waiting, _) = queue::create(&env.app, project)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no run"))?;
    queue::cancel(&env.app, waiting).await?;
    assert_eq!(started(&env.app, waiting).await?, None);
    flush(&env.app).await?;
    let event: Event = serde_json::from_str(
        &sqlx::query_scalar::<_, String>("SELECT event FROM notify_outbox WHERE run_id = ?")
            .bind(waiting)
            .fetch_one(&env.app.db)
            .await?,
    )?;
    assert_eq!(
        (event.outcome, event.duration_secs),
        (Outcome::Cancelled, None)
    );
    done(env.dir)
}
