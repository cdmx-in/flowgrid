//! Tests of the API tokens. Each asserts the safe behaviour.

use super::declared::DECLARED;
use super::*;
use crate::server::auth::Need;
use crate::server::tests::{form, page, test_app};
use crate::server::{router, routes};
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderMap, Method};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;

use crate::server::fixtures;
use crate::server::queue;
use anyhow::Context;

// ---------------------------------------------------------------- helpers

async fn call(app: &App, request: Request) -> anyhow::Result<(StatusCode, HeaderMap, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let (code, headers) = (response.status(), response.headers().clone());
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok((code, headers, String::from_utf8_lossy(&body).into_owned()))
}

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or(Value::Null)
}

/// A request with a token, the way a script sends it: no cookie, no `Origin`.
fn api(method: &str, uri: &str, token: &str, body: &str) -> Request {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

/// The same request, from this client address.
fn from(mut request: Request, address: &str) -> Request {
    let address: SocketAddr = format!("{address}:4000").parse().unwrap();
    request.extensions_mut().insert(ConnectInfo(address));
    request
}

/// A user, and a session cookie. The password hash is empty: like a user who signs in with SSO.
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
    let session = auth::random_token("fgs")?;
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(auth::hash_token(&session))
        .bind(id)
        .bind(now() + auth::SESSION_SECS)
        .execute(&app.db)
        .await?;
    Ok((id, format!("flowgrid_session={session}")))
}

async fn member(app: &App, user: i64, project: i64, role: &str) -> anyhow::Result<()> {
    sqlx::query("INSERT OR REPLACE INTO members (user_id, project_id, role) VALUES (?, ?, ?)")
        .bind(user)
        .bind(project)
        .bind(role)
        .execute(&app.db)
        .await?;
    Ok(())
}

async fn count(app: &App, sql: &'static str) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(&app.db).await?)
}

/// Two projects, `mine` (1) and `secret` (2), with a queued run each (1 and 2). The rate limit
/// is out of the way: the tests that are about it make their own app.
async fn world() -> anyhow::Result<(App, PathBuf)> {
    let (app, dir) = test_app().await?;
    app.tokens.relax();
    for name in ["mine", "secret"] {
        fixtures::project(
            &app.db,
            name,
            "https://example.com/r",
            "",
            "steps: [{name: a, image: alpine, run: a}, {name: b, image: alpine, run: b}]",
        )
        .await?;
    }
    for project in [1, 2] {
        queue::create(&app, project).await?.context("no run")?;
    }
    Ok((app, dir))
}

/// Makes a token through the API, as the user of `cookie`.
async fn make(app: &App, cookie: &str, body: Value) -> anyhow::Result<(StatusCode, Value)> {
    let (code, _, text) = call(app, form("/api/v1/tokens", cookie, body.to_string())?).await?;
    Ok((code, json_of(&text)))
}

async fn token(
    app: &App,
    cookie: &str,
    scope: &str,
    projects: Option<Vec<i64>>,
) -> anyhow::Result<String> {
    let body = json!({"name": "ci", "scope": scope, "expires_in_days": 90, "projects": projects});
    let (code, made) = make(app, cookie, body).await?;
    anyhow::ensure!(code == StatusCode::OK, "{code} {made}");
    Ok(made["token"].as_str().context("no token")?.to_owned())
}

fn secret_of(token: &str) -> &str {
    token.rsplit('_').next().unwrap_or_default()
}

fn id_of(token: &str) -> &str {
    token.split('_').nth(1).unwrap_or_default()
}

/// Log output, for the tests that look for what must not be in it.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
    type Writer = Log;
    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

impl Log {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn capture() -> (Log, tracing::subscriber::DefaultGuard) {
    // A process-wide subscriber first, as the other captures do. At TRACE, the scoped one below
    // would see the begin and commit of the database layer, and recording their arguments hangs
    // the one connection once the process-wide subscriber exists too: DEBUG is enough here.
    let _ = crate::server::tests::captured_logs();
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .finish();
    (log, tracing::subscriber::set_default(subscriber))
}

// ---------------------------------------------------------------- format and secrecy

#[tokio::test]
async fn a_token_is_shown_once_and_only_its_hash_is_kept() -> anyhow::Result<()> {
    let (log, _guard) = capture();
    let (app, dir) = world().await?;
    let (admin_id, admin) = user(&app, "admin", true).await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;

    let (code, made) = make(
        &app,
        &bob,
        json!({"name": "deploy", "scope": "write", "expires_in_days": 30, "projects": [1]}),
    )
    .await?;
    assert_eq!(code, StatusCode::OK, "{made}");
    let full = made["token"].as_str().context("no token")?.to_owned();
    let secret = secret_of(&full).to_owned();
    let public = made["public_id"].as_str().context("no id")?.to_owned();
    // The format a secret scanner is told about.
    assert!(
        regex_like(&full) && full == format!("fgt_{public}_{secret}"),
        "{full}"
    );
    assert_eq!((public.len(), secret.len()), (12, 64));
    assert_eq!(made["prefix"], format!("fgt_{public}"));

    // Used: reads, a write, a refusal, a bad attempt.
    for request in [
        api("GET", "/api/v1/me", &full, ""),
        api("GET", "/api/v1/projects", &full, ""),
        api("POST", "/api/v1/projects/1/runs", &full, ""),
        api("POST", "/api/v1/tokens", &full, "{}"),
        api(
            "GET",
            "/api/v1/me",
            &format!("fgt_{public}_{}", "0".repeat(64)),
            "",
        ),
    ] {
        call(&app, request).await?;
    }
    // Everything that can be asked about it afterwards.
    let mut seen = String::new();
    for (cookie, uri) in [
        (&bob, "/api/v1/tokens"),
        (&admin, "/api/v1/admin/tokens"),
        (&admin, "/api/v1/audit"),
        (&bob, "/api/v1/session"),
        (&bob, "/api/v1/projects"),
        (&bob, "/api/v1/projects/1"),
        (&bob, "/api/v1/runs/1"),
    ] {
        let (code, _, body) = call(&app, page(uri, cookie)?).await?;
        assert_eq!(code, StatusCode::OK, "{uri}");
        seen += &body;
    }
    let (_, _, me) = call(&app, api("GET", "/api/v1/me", &full, "")).await?;
    seen += &me;
    assert!(seen.contains(&public), "the public id is shown: {seen}");
    assert!(
        !seen.contains(&secret),
        "the secret came back in a response"
    );

    // The database file, the way `strings` would read it, with its write-ahead log.
    for file in ["flowgrid.db", "flowgrid.db-wal"] {
        let bytes = std::fs::read(dir.join(file)).unwrap_or_default();
        assert!(
            !contains(&bytes, secret.as_bytes()),
            "the secret is in {file}"
        );
        assert!(!contains(&bytes, full.as_bytes()), "the token is in {file}");
    }
    let kept: String = sqlx::query_scalar("SELECT secret_hash FROM api_tokens")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(kept, auth::hash_token(&secret));
    let audit: String = sqlx::query_scalar("SELECT group_concat(note, '|') FROM audit_entries")
        .fetch_one(&app.db)
        .await?;
    assert!(audit.contains(&public) && !audit.contains(&secret));
    assert!(!log.text().contains(&secret), "the secret is in the log");
    let _ = admin_id;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn regex_like(token: &str) -> bool {
    split(token).is_some() && token.len() == 4 + 12 + 1 + 64
}

#[test]
fn the_token_format_and_its_parts() -> anyhow::Result<()> {
    let a = generate()?;
    let b = generate()?;
    let (a_token, b_token) = (a.token.expose(), b.token.expose());
    assert_ne!(a_token, b_token);
    assert_ne!(a.public_id, b.public_id);
    assert_eq!(a.secret_hash, auth::hash_token(secret_of(a_token)));
    let (id, secret) = split(a_token).context("split")?;
    assert_eq!((id, secret.len()), (a.public_id.as_str(), 64));
    // 256 bits of secret, as hex.
    assert!(secret.bytes().all(|c| c.is_ascii_hexdigit()));
    for bad in [
        "",
        "fgt_",
        "fgt_x_y",
        &a_token[..a_token.len() - 1],
        &format!("{a_token}0"),
        &a_token.to_uppercase(),
        &a_token.replace("fgt_", "fgr_"),
    ] {
        assert!(split(bad).is_none(), "{bad}");
    }
    assert!(looks_like_token(&format!("my {a_token} key")));
    assert!(!looks_like_token("fgt_ is the prefix"));
    // A token prints as nothing, so that no log line or error that shows one can leak it.
    assert_eq!(
        format!("{:?} {}", a.token, b.token),
        "[redacted] [redacted]"
    );
    Ok(())
}

#[test]
fn only_a_bearer_credential_of_ours_is_a_token() {
    let with = |values: &[&str]| {
        let mut headers = HeaderMap::new();
        for v in values {
            headers.append("authorization", v.parse().unwrap());
        }
        headers
    };
    let pick = |headers: &HeaderMap| bearer(headers).map(str::to_owned);
    assert_eq!(pick(&with(&["Bearer fgt_a"])).as_deref(), Some("fgt_a"));
    assert_eq!(pick(&with(&["bearer fgt_a"])).as_deref(), Some("fgt_a"));
    // Not ours: a proxy's, a runner's, another scheme.
    for other in [
        "Bearer eyJhbGciOi",
        "Bearer fgr_a",
        "Basic bWd0Xw==",
        "fgt_a",
        "Bearer",
    ] {
        assert_eq!(pick(&with(&[other])), None, "{other}");
    }
    // Two of ours: ambiguous, and never valid.
    assert_eq!(
        pick(&with(&["Bearer fgt_a", "Bearer fgt_b"])).as_deref(),
        Some("")
    );
    assert_eq!(
        pick(&with(&["Bearer eyJ", "Bearer fgt_b"])).as_deref(),
        Some("fgt_b")
    );
}

// ---------------------------------------------------------------- failure modes

#[tokio::test]
async fn every_kind_of_bad_token_gets_the_same_answer() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let good = token(&app, &bob, "write", None).await?;
    let id = id_of(&good).to_owned();
    let expired = token(&app, &bob, "write", None).await?;
    let revoked = token(&app, &bob, "write", None).await?;
    let of_disabled = {
        let (other, cookie) = user(&app, "off", false).await?;
        let t = token(&app, &cookie, "write", None).await?;
        sqlx::query("UPDATE users SET disabled = 1 WHERE id = ?")
            .bind(other)
            .execute(&app.db)
            .await?;
        t
    };
    let of_deleted = {
        let (other, cookie) = user(&app, "gone", false).await?;
        let t = token(&app, &cookie, "write", None).await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(other)
            .execute(&app.db)
            .await?;
        sqlx::query("DELETE FROM users WHERE id = ?")
            .bind(other)
            .execute(&app.db)
            .await?;
        t
    };
    sqlx::query("UPDATE api_tokens SET expires_at = ? WHERE public_id = ?")
        .bind(now() - 5)
        .bind(id_of(&expired))
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE public_id = ?")
        .bind(now())
        .bind(id_of(&revoked))
        .execute(&app.db)
        .await?;
    let unknown = format!("fgt_{}_{}", "a".repeat(12), "b".repeat(64));
    let wrong_secret = format!("fgt_{id}_{}", "c".repeat(64));
    let cases = [
        ("unknown id", unknown),
        ("wrong secret", wrong_secret),
        ("empty", "fgt_".to_owned()),
        ("short", "fgt_abc".to_owned()),
        (
            "not hex",
            format!("fgt_{}_{}", "z".repeat(12), "y".repeat(64)),
        ),
        ("too long", format!("{good}00")),
        ("expired", expired),
        ("revoked", revoked),
        ("user disabled", of_disabled),
        ("user deleted", of_deleted),
    ];
    let mut answers = BTreeSet::new();
    for (n, (what, token)) in cases.iter().enumerate() {
        // Each from its own address, so that the limit on failures stays out of it.
        let request = from(api("GET", "/api/v1/me", token, ""), &format!("10.0.0.{n}"));
        let (code, headers, body) = call(&app, request).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED, "{what}");
        assert!(headers.contains_key("x-request-id"), "{what}");
        answers.insert(body);
    }
    assert_eq!(answers.len(), 1, "{answers:?}");
    let body = json_of(answers.iter().next().context("none")?);
    assert_eq!(body["error"]["code"], "invalid_token");
    // And the good one still works.
    let (code, _, _) = call(&app, api("GET", "/api/v1/me", &good, "")).await?;
    assert_eq!(code, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_token_in_the_url_the_body_or_a_cookie_is_never_accepted() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let good = token(&app, &bob, "write", None).await?;
    let plain = |uri: &str| Request::builder().uri(uri).body(Body::empty()).unwrap();
    for uri in [
        format!("/api/v1/projects?token={good}"),
        format!("/api/v1/projects?access_token={good}"),
        format!("/api/v1/projects?api_key={good}&authorization=Bearer%20{good}"),
    ] {
        let (code, _, _) = call(&app, plain(&uri)).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED, "{uri}");
    }
    // A body, and a cookie of any name.
    let mut post = Request::builder()
        .method("POST")
        .uri("/api/v1/projects/1/runs")
        .header("content-type", "application/json")
        .header(
            "cookie",
            format!("token={good}; flowgrid_token={good}; flowgrid_session={good}"),
        )
        .body(Body::from(
            json!({"token": good, "authorization": good}).to_string(),
        ))?;
    post.headers_mut()
        .insert("origin", "https://ci.example".parse()?);
    let (code, _, _) = call(&app, post).await?;
    assert_eq!(code, StatusCode::UNAUTHORIZED);
    // Another scheme with the same text is not it either.
    let basic = Request::builder()
        .uri("/api/v1/projects")
        .header("authorization", format!("Basic {good}"))
        .body(Body::empty())?;
    assert_eq!(call(&app, basic).await?.0, StatusCode::UNAUTHORIZED);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 2);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_token_and_a_cookie_are_never_mixed_up() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    let (carol_id, carol) = user(&app, "carol", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    member(&app, carol_id, 2, "operator").await?;
    let bobs = token(&app, &bob, "write", None).await?;

    // A valid token with someone else's cookie is the token's user, and nobody else.
    let mut request = api("GET", "/api/v1/projects", &bobs, "");
    request.headers_mut().insert("cookie", carol.parse()?);
    let (code, _, body) = call(&app, request).await?;
    assert_eq!(code, StatusCode::OK);
    assert!(body.contains("mine") && !body.contains("secret"), "{body}");

    // A bad token with a valid cookie is 401: no fallback to the cookie.
    for bad in [
        format!("fgt_{}_{}", "a".repeat(12), "b".repeat(64)),
        "fgt_nonsense".to_owned(),
    ] {
        let mut request = api("GET", "/api/v1/projects", &bad, "");
        request.headers_mut().insert("cookie", carol.parse()?);
        assert_eq!(call(&app, request).await?.0, StatusCode::UNAUTHORIZED);
    }
    // Two tokens in two headers.
    let mut request = api("GET", "/api/v1/projects", &bobs, "");
    request
        .headers_mut()
        .append("authorization", format!("Bearer {bobs}").parse()?);
    request.headers_mut().insert("cookie", carol.parse()?);
    assert_eq!(call(&app, request).await?.0, StatusCode::UNAUTHORIZED);
    // A bearer credential that is not ours is not a token: the cookie decides, as before.
    let mut request = api("GET", "/api/v1/projects", "eyJhbGciOiJIUzI1NiJ9.e30.x", "");
    request.headers_mut().insert("cookie", carol.parse()?);
    let (code, _, body) = call(&app, request).await?;
    assert!(
        code == StatusCode::OK && body.contains("secret"),
        "{code} {body}"
    );

    // The origin check is for cookies. A cookie request without an origin is refused. A token
    // request needs none, and a cross-site hint on it changes nothing: it carries no ambient
    // credential. A cookie request cannot pass as one.
    let cookie_only = |origin: Option<&str>| {
        let mut b = Request::builder()
            .method("POST")
            .uri("/api/v1/projects/1/runs")
            .header("cookie", &bob);
        if let Some(o) = origin {
            b = b.header("origin", o);
        }
        b.body(Body::empty()).unwrap()
    };
    assert_eq!(
        call(&app, cookie_only(None)).await?.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, cookie_only(Some("https://evil.example")))
            .await?
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, cookie_only(Some("https://ci.example"))).await?.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, api("POST", "/api/v1/projects/1/runs", &bobs, ""))
            .await?
            .0,
        StatusCode::OK
    );
    let mut cross = api("POST", "/api/v1/projects/1/runs", &bobs, "");
    cross
        .headers_mut()
        .insert("sec-fetch-site", "cross-site".parse()?);
    assert_eq!(call(&app, cross).await?.0, StatusCode::OK);
    // `Bearer eyJ…` is not ours, so it does not lift the check from a cookie request.
    let mut disguised = cookie_only(None);
    disguised
        .headers_mut()
        .insert("authorization", "Bearer eyJhbGciOiJIUzI1NiJ9".parse()?);
    assert_eq!(call(&app, disguised).await?.0, StatusCode::FORBIDDEN);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- scope, allowlist, live roles

#[tokio::test]
async fn a_read_token_is_refused_on_every_write_route() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (admin_id, admin) = user(&app, "admin", true).await?;
    let read = token(&app, &admin, "read", None).await?;
    let mut tried = 0;
    for (method, path, need, _) in routes() {
        // `/mcp` takes a read token: each of its tools asks for the scope it needs, which
        // the MCP tests check.
        if method == Method::GET || matches!(need, Need::Public | Need::Runner | Need::Mcp) {
            continue;
        }
        let uri = path.replace("{id}", "1");
        let (code, _, body) = call(
            &app,
            from(api(method.as_str(), &uri, &read, "{}"), "10.0.0.1"),
        )
        .await?;
        assert_eq!(code, StatusCode::FORBIDDEN, "{method} {path}: {body}");
        tried += 1;
    }
    assert!(tried > 20);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM runs WHERE state != 'queued'").await?,
        0
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 2);
    // It can still read.
    assert_eq!(
        call(&app, api("GET", "/api/v1/runs/1", &read, "")).await?.0,
        StatusCode::OK
    );
    let _ = admin_id;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_token_with_a_project_list_learns_nothing_of_the_others() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    member(&app, bob_id, 2, "operator").await?;
    // The same user, two tokens: one for everything, one for project 1 only.
    let wide = token(&app, &bob, "write", None).await?;
    let narrow = token(&app, &bob, "write", Some(vec![1])).await?;
    // Ids that exist and are not allowed, and ids that do not exist, up to 12.
    let mut hidden = BTreeSet::new();
    for n in 2..=12 {
        for (method, path) in [
            ("GET", "/api/v1/projects/ID"),
            ("GET", "/api/v1/projects/ID/runs"),
            ("POST", "/api/v1/projects/ID/runs"),
            ("GET", "/api/v1/runs/ID"),
            ("POST", "/api/v1/runs/ID/cancel"),
        ] {
            let uri = path.replace("ID", &n.to_string());
            let (code, _, body) = call(&app, api(method, &uri, &narrow, "")).await?;
            assert_eq!(code, StatusCode::NOT_FOUND, "{method} {uri}");
            hidden.insert(body);
        }
    }
    // Project 2 exists and run 2 does, and 3 to 12 do not: one answer for all of it.
    assert_eq!(hidden.len(), 1, "{hidden:?}");
    // What is allowed works. What is not, was not changed by the attempts.
    assert_eq!(
        call(&app, api("GET", "/api/v1/projects/1", &narrow, ""))
            .await?
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, api("GET", "/api/v1/runs/1", &narrow, ""))
            .await?
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, api("GET", "/api/v1/runs/2", &wide, "")).await?.0,
        StatusCode::OK
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 2);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM runs WHERE cancel_requested = 1").await?,
        0
    );
    // Lists, counts and pages leave project 2 out, and say nothing about it.
    let (_, _, list) = call(&app, api("GET", "/api/v1/projects", &narrow, "")).await?;
    assert!(list.contains("mine") && !list.contains("secret"), "{list}");
    let (_, headers, paged) =
        call(&app, api("GET", "/api/v1/projects?limit=1", &narrow, "")).await?;
    assert!(
        !paged.contains("secret") && !headers.contains_key("x-next-cursor"),
        "{headers:?}"
    );
    let (_, _, runs) = call(&app, api("GET", "/api/v1/projects/1/runs", &narrow, "")).await?;
    assert_eq!(json_of(&runs).as_array().map(Vec::len), Some(1));
    // The list of runs of every project (the Jobs list) is scoped the same way: a token that names
    // project 1 sees its runs and nothing of project 2, and a read token never may cancel.
    let ids = |body: &str| -> Vec<i64> {
        let page = json_of(body);
        page["items"].as_array().map_or(vec![], |items| {
            items
                .iter()
                .filter_map(|i| i["project_id"].as_i64())
                .collect()
        })
    };
    let (code, _, all) = call(&app, api("GET", "/api/v1/runs", &narrow, "")).await?;
    assert_eq!(code, StatusCode::OK, "{all}");
    assert_eq!(ids(&all), [1], "{all}");
    assert!(!all.contains("secret"), "{all}");
    let (_, _, wide_all) = call(&app, api("GET", "/api/v1/runs", &wide, "")).await?;
    assert_eq!(ids(&wide_all).len(), 2, "{wide_all}");
    let read = token(&app, &bob, "read", None).await?;
    let (_, _, seen) = call(&app, api("GET", "/api/v1/runs", &read, "")).await?;
    let seen = json_of(&seen);
    assert!(seen["items"].as_array().is_some_and(|i| !i.is_empty()));
    assert!(
        seen["items"]
            .as_array()
            .is_some_and(|i| i.iter().all(|r| r["can_cancel"] == false))
    );
    // `me` says what the token is limited to.
    let (_, _, me) = call(&app, api("GET", "/api/v1/me", &narrow, "")).await?;
    let me = json_of(&me);
    assert_eq!(
        me["credential"]["projects"],
        json!([{"id": 1, "name": "mine"}])
    );
    assert_eq!(me["credential"]["scope"], "write");
    let (_, _, me) = call(&app, api("GET", "/api/v1/me", &wide, "")).await?;
    assert_eq!(json_of(&me)["credential"]["projects"], Value::Null);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_list_of_projects_cannot_be_widened_by_deleting_one() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "viewer").await?;
    member(&app, bob_id, 2, "viewer").await?;
    let only_secret = token(&app, &bob, "read", Some(vec![2])).await?;
    // The listed project goes away. The token must not turn into one for everything.
    sqlx::query("DELETE FROM steps WHERE run_id = 2")
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM runs WHERE project_id = 2")
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM members WHERE project_id = 2")
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM projects WHERE id = 2")
        .execute(&app.db)
        .await?;
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM api_token_projects").await?,
        0
    );
    let (code, _, body) = call(&app, api("GET", "/api/v1/projects", &only_secret, "")).await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(json_of(&body), json!([]), "{body}");
    assert_eq!(
        call(&app, api("GET", "/api/v1/projects/1", &only_secret, ""))
            .await?
            .0,
        StatusCode::NOT_FOUND
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_token_never_exceeds_its_user_and_follows_the_user_live() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (admin_id, admin) = user(&app, "admin", true).await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "viewer").await?;
    let write = token(&app, &bob, "write", None).await?;

    // A viewer's write token reads, and cannot start or cancel anything.
    assert_eq!(
        call(&app, api("GET", "/api/v1/projects/1", &write, ""))
            .await?
            .0,
        StatusCode::OK
    );
    let (code, _, body) = call(&app, api("POST", "/api/v1/projects/1/runs", &write, "")).await?;
    assert_eq!(code, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        call(&app, api("POST", "/api/v1/runs/1/cancel", &write, ""))
            .await?
            .0,
        StatusCode::FORBIDDEN
    );
    let (_, _, list) = call(&app, api("GET", "/api/v1/projects", &write, "")).await?;
    assert_eq!(json_of(&list)[0]["role"], "viewer");

    // Promoted: the next request can write.
    member(&app, bob_id, 1, "operator").await?;
    assert_eq!(
        call(&app, api("POST", "/api/v1/projects/1/runs", &write, ""))
            .await?
            .0,
        StatusCode::OK
    );
    // Demoted again: refused at once.
    member(&app, bob_id, 1, "viewer").await?;
    assert_eq!(
        call(&app, api("POST", "/api/v1/projects/1/runs", &write, ""))
            .await?
            .0,
        StatusCode::FORBIDDEN
    );
    // Removed from the project: it is gone, as for a project that does not exist.
    sqlx::query("DELETE FROM members WHERE user_id = ?")
        .bind(bob_id)
        .execute(&app.db)
        .await?;
    assert_eq!(
        call(&app, api("GET", "/api/v1/projects/1", &write, ""))
            .await?
            .0,
        StatusCode::NOT_FOUND
    );
    member(&app, bob_id, 1, "operator").await?;
    assert_eq!(
        call(&app, api("GET", "/api/v1/projects/1", &write, ""))
            .await?
            .0,
        StatusCode::OK
    );
    // Disabled by an admin through the API: the token is dead on the next request.
    let off = form(
        &format!("/api/v1/users/{bob_id}"),
        &admin,
        r#"{"disabled":true}"#,
    )?;
    assert_eq!(call(&app, off).await?.0, StatusCode::NO_CONTENT);
    assert_eq!(
        call(&app, api("GET", "/api/v1/me", &write, "")).await?.0,
        StatusCode::UNAUTHORIZED
    );
    let on = form(
        &format!("/api/v1/users/{bob_id}"),
        &admin,
        r#"{"disabled":false}"#,
    )?;
    assert_eq!(call(&app, on).await?.0, StatusCode::NO_CONTENT);
    assert_eq!(
        call(&app, api("GET", "/api/v1/me", &write, "")).await?.0,
        StatusCode::OK
    );

    // An admin's write token acts as an operator at most, even on a project nobody gave it.
    let admins = token(&app, &admin, "write", None).await?;
    let (_, _, list) = call(&app, api("GET", "/api/v1/projects", &admins, "")).await?;
    let roles: BTreeSet<String> = json_of(&list)
        .as_array()
        .context("list")?
        .iter()
        .map(|p| p["role"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(roles, BTreeSet::from(["operator".to_owned()]));
    let (_, _, project) = call(&app, api("GET", "/api/v1/projects/2", &admins, "")).await?;
    assert_eq!(json_of(&project)["role"], "operator");
    let (_, _, me) = call(&app, api("GET", "/api/v1/me", &admins, "")).await?;
    assert_eq!(json_of(&me)["credential"]["max_role"], "operator");
    let _ = admin_id;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- the route table

#[test]
fn every_route_declares_what_a_token_may_do() {
    let in_table: BTreeSet<(String, String)> = routes()
        .iter()
        .map(|(m, p, _, _)| (m.to_string(), (*p).to_owned()))
        .collect();
    let named: BTreeSet<(String, String)> = DECLARED
        .iter()
        .map(|(m, p, _)| ((*m).to_owned(), (*p).to_owned()))
        .collect();
    let undeclared: Vec<_> = in_table.difference(&named).collect();
    assert!(
        undeclared.is_empty(),
        "routes without a declaration in declared.rs: {undeclared:?}"
    );
    let unknown: Vec<_> = named.difference(&in_table).collect();
    assert!(
        unknown.is_empty(),
        "declarations of routes that do not exist: {unknown:?}"
    );
    assert_eq!(DECLARED.len(), named.len(), "a route declared twice");
    // What is not declared is closed.
    assert_eq!(declared_use("DELETE", "/api/v1/projects"), TokenUse::None);
    assert_eq!(declared_use("GET", "/api/v1/new-thing"), TokenUse::None);
    // Only routes that name a user or a project may be opened: never admin, runner or public.
    for (method, path, need, _) in routes() {
        let usage = declared(&method, path);
        if usage != TokenUse::None {
            assert!(
                matches!(
                    need,
                    Need::User | Need::Project(_) | Need::Run(_) | Need::Mcp
                ),
                "{method} {path} is open to tokens and asks {need:?}"
            );
        }
        // A route that changes something needs a token that may write.
        if usage == TokenUse::Read && need != Need::Mcp {
            assert_eq!(
                method,
                Method::GET,
                "{method} {path}: a read token on a change"
            );
        }
    }
}

fn declared_use(method: &str, path: &str) -> TokenUse {
    declared(&method.parse::<Method>().unwrap(), path)
}

/// An admin's token of write scope, on every route: all that is not declared is refused.
#[tokio::test]
async fn an_admins_write_token_is_refused_on_every_route_that_is_not_declared() -> anyhow::Result<()>
{
    let (app, dir) = world().await?;
    let (admin_id, admin) = user(&app, "admin", true).await?;
    let write = token(&app, &admin, "write", None).await?;
    let tables = [
        "users",
        "api_tokens",
        "runners",
        "registration_tokens",
        "projects",
        "members",
        "audit_entries",
        "sessions",
    ];
    let snapshot = async |app: &App| -> anyhow::Result<Vec<i64>> {
        let mut all = Vec::new();
        for table in tables {
            let sql = sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}"));
            all.push(sqlx::query_scalar(sql).fetch_one(&app.db).await?);
        }
        Ok(all)
    };
    let before = snapshot(&app).await?;
    let mut refused = 0;
    for (n, (method, path, need, _)) in routes().into_iter().enumerate() {
        if need == Need::Public
            || need == Need::Metrics
            || declared(&method, path) != TokenUse::None
        {
            continue;
        }
        let uri = path.replace("{id}", "1").replace("{idx}", "1");
        let bodies = [
            "{}",
            r#"{"email":"x","password":"a long enough password","admin":true}"#,
        ];
        for body in bodies {
            let request = from(
                api(method.as_str(), &uri, &write, body),
                &format!("10.1.0.{n}"),
            );
            let (code, _, answer) = call(&app, request).await?;
            assert!(
                code == StatusCode::UNAUTHORIZED || code == StatusCode::FORBIDDEN,
                "{method} {path} answered {code}: {answer}"
            );
        }
        refused += 1;
    }
    assert!(refused > 30, "{refused}");
    // Nothing happened: no user, token, runner, project, member, audit row or session was made.
    assert_eq!(snapshot(&app).await?, before);
    // It cannot make another token, list tokens, or change the password.
    for (method, uri, body) in [
        (
            "POST",
            "/api/v1/tokens",
            r#"{"name":"n","scope":"write","expires_in_days":7}"#,
        ),
        ("GET", "/api/v1/tokens", ""),
        ("POST", "/api/v1/tokens/revoke-all", ""),
        (
            "POST",
            "/api/v1/password",
            r#"{"current":"a","new":"another long password"}"#,
        ),
    ] {
        let (code, _, answer) = call(&app, api(method, uri, &write, body)).await?;
        assert_eq!(code, StatusCode::FORBIDDEN, "{uri}");
        assert_eq!(json_of(&answer)["error"]["code"], "token_not_allowed");
    }
    let _ = admin_id;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// Every route, for tokens of every kind, and the answer each has to give.
#[tokio::test]
async fn the_role_matrix_holds_for_token_principals() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    // Something to download for step 1 of run 1.
    sqlx::query(
        "INSERT INTO artifacts (id, run_id, step_index, name, sha256, size, created_at) \
         VALUES (1, 1, 1, 'a', ?, 1, 0)",
    )
    .bind("0".repeat(64))
    .execute(&app.db)
    .await?;
    std::fs::create_dir_all(dir.join("artifacts"))?;
    std::fs::write(dir.join("artifacts/1.tar.gz"), "x")?;
    let (op_id, op) = user(&app, "operator", false).await?;
    let (vw_id, viewer) = user(&app, "viewer", false).await?;
    for project in [1, 2] {
        member(&app, op_id, project, "operator").await?;
    }
    member(&app, vw_id, 1, "viewer").await?;
    struct Who {
        name: &'static str,
        token: String,
        scope: Scope,
        user_role: Role,
        /// Dead: expired or revoked.
        dead: bool,
        /// Limited to project 2, while the routes name project 1 and run 1.
        only_two: bool,
    }
    let mut people = Vec::new();
    for (name, cookie, scope, role, projects, dead) in [
        ("read", &op, "read", Role::Operator, None, false),
        ("write", &op, "write", Role::Operator, None, false),
        (
            "write for the project 2",
            &op,
            "write",
            Role::Operator,
            Some(vec![2]),
            false,
        ),
        ("expired", &op, "write", Role::Operator, None, true),
        ("revoked", &op, "write", Role::Operator, None, true),
        (
            "a viewer's write",
            &viewer,
            "write",
            Role::Viewer,
            None,
            false,
        ),
    ] {
        let token = token(&app, cookie, scope, projects.clone()).await?;
        match name {
            "expired" => sqlx::query("UPDATE api_tokens SET expires_at = ? WHERE public_id = ?")
                .bind(now() - 1)
                .bind(id_of(&token))
                .execute(&app.db)
                .await
                .map(drop)?,
            "revoked" => sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE public_id = ?")
                .bind(now())
                .bind(id_of(&token))
                .execute(&app.db)
                .await
                .map(drop)?,
            _ => {}
        }
        people.push(Who {
            name,
            token,
            scope: Scope::parse(scope).context("scope")?,
            user_role: role,
            dead,
            only_two: projects.is_some(),
        });
    }
    let mut n = 0;
    for (method, path, need, _) in routes() {
        // The metrics page has a gate of its own (its own secret, and 404 while off): no token is asked.
        // What a token may do through `/mcp` is per tool: see the MCP tests.
        if matches!(need, Need::Public | Need::Metrics | Need::Mcp) {
            continue;
        }
        let usage = declared(&method, path);
        // The runs list refuses a parameter it does not know, so it gets none.
        let query = if path == "/api/v1/runs" {
            ""
        } else {
            "?offsets=0&signature=x"
        };
        let uri = path
            .replace("{id}", "1")
            .replace("{idx}", "1")
            .replace("{finding}", "1")
            + query;
        for who in &people {
            n += 1;
            let request = from(
                api(method.as_str(), &uri, &who.token, "{}"),
                &format!("10.2.{}.{}", n / 250, n % 250),
            );
            let (code, _, body) = call(&app, request).await?;
            let gate = format!("{method} {path} with the {} token", who.name);
            let refusal = if need == Need::Runner || who.dead {
                Some(StatusCode::UNAUTHORIZED)
            } else if usage == TokenUse::None
                || (usage == TokenUse::Write && who.scope == Scope::Read)
            {
                Some(StatusCode::FORBIDDEN)
            } else {
                match need {
                    Need::Project(min) | Need::Run(min) if who.only_two => {
                        let _ = min;
                        Some(StatusCode::NOT_FOUND)
                    }
                    Need::Project(min) | Need::Run(min) if who.user_role < min => {
                        Some(StatusCode::FORBIDDEN)
                    }
                    _ => None,
                }
            };
            match refusal {
                Some(expected) => assert_eq!(code, expected, "{gate}: {body}"),
                // Run 1 is a build: past the gate, there is no check to run again.
                None if path.ends_with("/rerun") => {
                    assert_eq!(code, StatusCode::CONFLICT, "{gate}: {body}");
                }
                None => assert!(code.is_success(), "{gate} answered {code}: {body}"),
            }
        }
    }
    assert!(n > 250);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- limits

#[tokio::test]
async fn limits_on_how_many_tokens_and_for_how_long() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (_, bob) = user(&app, "bob", false).await?;
    let new = |days: Value| json!({"name": "t", "scope": "read", "expires_in_days": days});
    for days in [json!(0), json!(366), json!(-1), json!(1000)] {
        let (code, made) = make(&app, &bob, new(days.clone())).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{days}");
        assert_eq!(made["error"]["code"], "invalid_expiry");
    }
    // An expiry is required, and the two ways to say it are not both.
    let (code, made) = make(&app, &bob, json!({"name": "t", "scope": "read"})).await?;
    assert_eq!(
        (code, &made["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!("expiry_required"))
    );
    let both = json!({"name": "t", "scope": "read", "expires_in_days": 5, "no_expiry": true});
    assert_eq!(make(&app, &bob, both).await?.0, StatusCode::BAD_REQUEST);
    // Other bad forms.
    for body in [
        json!({"name": "", "scope": "read", "expires_in_days": 5}),
        json!({"name": "x".repeat(65), "scope": "read", "expires_in_days": 5}),
        json!({"name": "two\nlines", "scope": "read", "expires_in_days": 5}),
        json!({"name": "t", "scope": "admin", "expires_in_days": 5}),
        json!({"name": "t", "scope": "read", "expires_in_days": 5, "projects": []}),
        json!({"name": "t", "scope": "read", "expires_in_days": 5, "projects": [1, 1]}),
        json!({"name": "t", "scope": "read", "expires_in_days": 5, "role": "admin"}),
    ] {
        assert_eq!(
            make(&app, &bob, body.clone()).await?.0.as_u16() / 100,
            4,
            "{body}"
        );
    }
    // A token pasted into the name field is not kept.
    let pasted = generate()?.token.expose().to_owned();
    let (code, made) = make(
        &app,
        &bob,
        json!({"name": format!("key {pasted}"), "scope": "read", "expires_in_days": 5}),
    )
    .await?;
    assert_eq!(
        (code, &made["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!("invalid_name"))
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM api_tokens").await?, 0);
    // Projects the user cannot reach: the same answer for one that exists and one that does not.
    let (code1, a) = make(
        &app,
        &bob,
        json!({"name": "t", "scope": "read", "expires_in_days": 5, "projects": [2]}),
    )
    .await?;
    let (code2, b) = make(
        &app,
        &bob,
        json!({"name": "t", "scope": "read", "expires_in_days": 5, "projects": [99]}),
    )
    .await?;
    assert_eq!(
        (code1, code2),
        (StatusCode::BAD_REQUEST, StatusCode::BAD_REQUEST)
    );
    assert_eq!(a, b);

    // No expiry: only when an admin allows it.
    let never = json!({"name": "forever", "scope": "read", "no_expiry": true});
    let (code, made) = make(&app, &bob, never.clone()).await?;
    assert_eq!(
        (code, &made["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("no_expiry_disabled"))
    );
    let on = form(
        "/api/v1/admin/api-settings",
        &admin,
        r#"{"allow_no_expiry":true}"#,
    )?;
    assert_eq!(call(&app, on).await?.0, StatusCode::OK);
    let (_, _, bob_listing) = call(&app, page("/api/v1/tokens", &bob)?).await?;
    assert_eq!(json_of(&bob_listing)["limits"]["allow_no_expiry"], true);
    let (code, made) = make(&app, &bob, never).await?;
    assert_eq!(code, StatusCode::OK, "{made}");
    assert_eq!(made["expires_at"], Value::Null);
    // A user cannot allow it for themselves.
    let own = form(
        "/api/v1/admin/api-settings",
        &bob,
        r#"{"allow_no_expiry":false}"#,
    )?;
    assert_eq!(call(&app, own).await?.0, StatusCode::FORBIDDEN);
    // Turned off, the ones that exist get an end, 30 days away. And it is audited.
    let off = form(
        "/api/v1/admin/api-settings",
        &admin,
        r#"{"allow_no_expiry":false}"#,
    )?;
    let (_, _, changed) = call(&app, off).await?;
    assert_eq!(json_of(&changed)["ended"], 1);
    let ends: i64 = sqlx::query_scalar("SELECT expires_at FROM api_tokens WHERE name = 'forever'")
        .fetch_one(&app.db)
        .await?;
    assert!((ends - now() - 30 * 86400).abs() < 5);
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_entries WHERE action LIKE 'token.no_expiry%' ORDER BY id",
    )
    .fetch_all(&app.db)
    .await?;
    assert_eq!(
        actions,
        ["token.no_expiry_allowed", "token.no_expiry_disallowed"]
    );

    // 20 that work, and then no more. A dead one does not count.
    sqlx::query("DELETE FROM api_tokens")
        .execute(&app.db)
        .await?;
    for n in 0..20 {
        let (code, made) = make(
            &app,
            &bob,
            json!({"name": format!("t{n}"), "scope": "read", "expires_in_days": 365}),
        )
        .await?;
        assert_eq!(code, StatusCode::OK, "{n}: {made}");
    }
    let (code, made) = make(&app, &bob, new(json!(7))).await?;
    assert_eq!(
        (code, &made["error"]["code"]),
        (StatusCode::CONFLICT, &json!("too_many_tokens"))
    );
    // Another user is not held back by it.
    assert_eq!(make(&app, &admin, new(json!(7))).await?.0, StatusCode::OK);
    sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE name = 't0'")
        .bind(now() - 60)
        .execute(&app.db)
        .await?;
    assert_eq!(make(&app, &bob, new(json!(7))).await?.0, StatusCode::OK);
    // Dead tokens are forgotten a month after they died.
    sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE name = 't0'")
        .bind(now() - 31 * 86400)
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE name = 't1'")
        .bind(now() - 5 * 86400)
        .execute(&app.db)
        .await?;
    assert_eq!(make(&app, &bob, new(json!(7))).await?.0, StatusCode::OK);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM api_tokens WHERE name = 't0'").await?,
        0
    );
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM api_tokens WHERE name = 't1'").await?,
        1
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_token_that_sends_too_many_requests_is_slowed_and_recovers() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    // The default is 60 a minute. A test cannot wait that long, so this one asks for 120: two a
    // second, after a burst of 20.
    assert_eq!(State::default().buckets.per_minute(), 60);
    app.tokens.set_rate(120);
    let (_, bob) = user(&app, "bob", false).await?;
    let (_, other) = user(&app, "other", false).await?;
    let mine = token(&app, &bob, "read", None).await?;
    let theirs = token(&app, &other, "read", None).await?;
    let mut remaining = Vec::new();
    let mut limited = None;
    for n in 0..60 {
        let (code, headers, body) = call(&app, api("GET", "/api/v1/me", &mine, "")).await?;
        if code == StatusCode::TOO_MANY_REQUESTS {
            limited = Some((n, headers, body));
            break;
        }
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers["x-ratelimit-limit"], "120");
        remaining.push(headers["x-ratelimit-remaining"].to_str()?.parse::<u32>()?);
    }
    assert_eq!(remaining.first(), Some(&19));
    let (n, headers, body) = limited.context("never limited")?;
    assert!((20..=40).contains(&n), "{n}");
    assert_eq!(json_of(&body)["error"]["code"], "rate_limited");
    assert!(headers["retry-after"].to_str()?.parse::<u32>()? >= 1);
    assert_eq!(headers["x-ratelimit-remaining"], "0");
    assert!(headers.contains_key("x-request-id"));
    // Another token is not held back by it, and neither is the same user's UI.
    assert_eq!(
        call(&app, api("GET", "/api/v1/me", &theirs, "")).await?.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, page("/api/v1/projects", &bob)?).await?.0,
        StatusCode::OK
    );
    // Two a second at 120 a minute.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(
        call(&app, api("GET", "/api/v1/me", &mine, "")).await?.0,
        StatusCode::OK
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- limits on failed attempts

/// Takes the table away, so that any request that looks a token up fails with a 500. What is
/// answered while it is away was answered without a lookup.
async fn without_lookups(app: &App, on: bool) -> anyhow::Result<()> {
    let sql = if on {
        "ALTER TABLE api_tokens RENAME TO api_tokens_away"
    } else {
        "ALTER TABLE api_tokens_away RENAME TO api_tokens"
    };
    sqlx::query(sql).execute(&app.db).await?;
    Ok(())
}

fn made_up(n: usize) -> String {
    format!("fgt_{n:012x}_{}", "0".repeat(64))
}

#[tokio::test]
async fn only_ids_that_do_not_exist_count_against_an_address() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let shared = "198.51.100.7";
    let good = token(&app, &bob, "write", None).await?;
    let expired = token(&app, &bob, "read", None).await?;
    sqlx::query("UPDATE api_tokens SET expires_at = ? WHERE public_id = ?")
        .bind(now() - 5)
        .bind(id_of(&expired))
        .execute(&app.db)
        .await?;
    let revoked = token(&app, &bob, "read", None).await?;
    sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE public_id = ?")
        .bind(now())
        .bind(id_of(&revoked))
        .execute(&app.db)
        .await?;
    let ask = async |token: &str, address: &str| -> anyhow::Result<(StatusCode, String)> {
        let (code, _, body) =
            call(&app, from(api("GET", "/api/v1/me", token, ""), address)).await?;
        Ok((code, body))
    };
    assert_eq!(ask(&good, shared).await?.0, StatusCode::OK);

    // Three scripts on one host keep presenting a token that has expired, and one a revoked
    // one: the right secret each time. That is a script to fix, not an attack, and it counts for
    // nothing: not against the address, not against the token, and it is never answered 429.
    let mut answers = BTreeSet::new();
    for _ in 0..40 {
        for t in [&expired, &expired, &expired, &revoked] {
            let (code, body) = ask(t, shared).await?;
            assert_eq!(code, StatusCode::UNAUTHORIZED, "{body}");
            answers.insert(body);
        }
    }
    assert_eq!(answers.len(), 1);
    // Someone on the same address sprays ids that do not exist. They get all 300 of theirs, even
    // after those 160 attempts, and then 429.
    for n in 0..300 {
        assert_eq!(
            ask(&made_up(n), shared).await?.0,
            StatusCode::UNAUTHORIZED,
            "{n}"
        );
    }
    let (code, headers, body) = call(
        &app,
        from(api("GET", "/api/v1/me", &made_up(300), ""), shared),
    )
    .await?;
    assert_eq!(code, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key("retry-after"));
    assert_eq!(json_of(&body)["error"]["code"], "rate_limited");
    // That answer needed no lookup, so spraying costs the database nothing more.
    without_lookups(&app, true).await?;
    assert_eq!(
        ask(&made_up(301), shared).await?.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        ask("fgt_malformed", shared).await?.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    without_lookups(&app, false).await?;
    // The scripts with the expired and the revoked token, and the token that works, are not
    // locked out by what the sprayer did. Another address was never touched.
    assert_eq!(ask(&expired, shared).await?.0, StatusCode::UNAUTHORIZED);
    assert_eq!(ask(&revoked, shared).await?.0, StatusCode::UNAUTHORIZED);
    assert_eq!(ask(&good, shared).await?.0, StatusCode::OK);
    assert_eq!(
        ask(&made_up(1), "192.0.2.1").await?.0,
        StatusCode::UNAUTHORIZED
    );
    // Success for one token lifted nothing for the others: a token that was never used is
    // answered like any unknown one while the address is over its limit.
    let fresh = token(&app, &bob, "read", None).await?;
    assert_eq!(ask(&fresh, shared).await?.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(ask(&fresh, "192.0.2.1").await?.0, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn spraying_a_known_public_id_locks_that_id_and_nothing_else() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let target = token(&app, &bob, "write", None).await?;
    let unused = token(&app, &bob, "read", None).await?;
    let other = token(&app, &bob, "read", None).await?;
    let attacker = "203.0.113.9";
    let ask = async |token: &str, address: &str| -> anyhow::Result<(StatusCode, String)> {
        let (code, _, body) =
            call(&app, from(api("GET", "/api/v1/me", token, ""), address)).await?;
        Ok((code, body))
    };
    // The owner's script has used it, so the server has seen the right secret.
    assert_eq!(ask(&target, "192.0.2.50").await?.0, StatusCode::OK);
    let guess = |id: &str, n: usize| format!("fgt_{id}_{n:064x}");

    // The public id is not secret: it is in the audit log and the list. Ten wrong secrets in a
    // minute lock it, with the answer every bad token gets.
    let ordinary = ask(&made_up(77), attacker).await?;
    for n in 0..10 {
        assert_eq!(
            ask(&guess(id_of(&target), n), attacker).await?,
            ordinary,
            "{n}"
        );
        assert_eq!(
            ask(&guess(id_of(&unused), n), attacker).await?,
            ordinary,
            "{n}"
        );
    }
    // Locked, so no lookup is made: with the table away the answer is still the same 401.
    without_lookups(&app, true).await?;
    for n in 10..60 {
        assert_eq!(
            ask(&guess(id_of(&unused), n), attacker).await?,
            ordinary,
            "{n}"
        );
        assert_eq!(
            ask(&guess(id_of(&target), n), "203.0.113.10").await?,
            ordinary,
            "{n}"
        );
    }
    without_lookups(&app, false).await?;
    // The owner is not shut out by someone else's guesses, from this address or another: not of a
    // token that has worked, and not of one that was never used, whose right secret is the only
    // thing that tells it from a guess. Another id is untouched.
    assert_eq!(ask(&target, attacker).await?.0, StatusCode::OK);
    assert_eq!(ask(&target, "192.0.2.50").await?.0, StatusCode::OK);
    assert_eq!(ask(&unused, "192.0.2.50").await?.0, StatusCode::OK);
    assert_eq!(ask(&unused, attacker).await?.0, StatusCode::OK);
    assert_eq!(ask(&other, attacker).await?.0, StatusCode::OK);
    // None of that counted against the address: the attacker still has all 300 for ids that do
    // not exist, less the one that set the ordinary answer above.
    for n in 0..299 {
        assert_eq!(
            ask(&made_up(1000 + n), attacker).await?.0,
            StatusCode::UNAUTHORIZED,
            "{n}"
        );
    }
    assert_eq!(
        ask(&made_up(2000), attacker).await?.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    // After a restart the server knows nothing. The guessing teaches it the hash again, and the
    // owner of a token that was never used still gets in while it is locked.
    let fresh = token(&app, &bob, "read", None).await?;
    app.tokens.forget();
    for n in 0..10 {
        assert_eq!(
            ask(&guess(id_of(&fresh), n), attacker).await?,
            ordinary,
            "{n}"
        );
    }
    without_lookups(&app, true).await?;
    assert_eq!(ask(&guess(id_of(&fresh), 99), attacker).await?, ordinary);
    without_lookups(&app, false).await?;
    assert_eq!(ask(&fresh, "192.0.2.51").await?.0, StatusCode::OK);

    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- public routes and tokens

#[tokio::test]
async fn a_token_is_refused_on_a_public_route_that_changes_something() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let good = token(&app, &bob, "write", None).await?;
    let sessions = count(&app, "SELECT COUNT(*) FROM sessions").await?;
    let public: Vec<_> = routes()
        .into_iter()
        .filter(|(m, _, need, _)| *m != Method::GET && *need == Need::Public)
        .map(|(m, p, _, _)| (m, p))
        .collect();
    assert!(public.len() >= 3, "{public:?}");
    for (method, path) in public {
        for (n, token) in [good.clone(), "fgt_malformed".to_owned(), made_up(5)]
            .into_iter()
            .enumerate()
        {
            // With no `Origin`, as a script sends it, and with a cookie, as a browser could.
            for cookie in ["", bob.as_str()] {
                let mut request = api(
                    method.as_str(),
                    path,
                    &token,
                    r#"{"email":"bob","password":"x"}"#,
                );
                if !cookie.is_empty() {
                    request.headers_mut().insert("cookie", cookie.parse()?);
                }
                let (code, _, body) = call(&app, from(request, &format!("10.9.{n}.1"))).await?;
                assert_eq!(code, StatusCode::FORBIDDEN, "{method} {path}: {body}");
                assert_eq!(json_of(&body)["error"]["code"], "token_not_allowed");
            }
        }
    }
    // It did nothing: the session of the cookie is still there, and no user or runner was made.
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM sessions").await?,
        sessions
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runners").await?, 0);
    // Without a token nothing changed: a cookie post still needs its origin, and a get is free.
    let login = Request::builder()
        .method("POST")
        .uri("/api/v1/login")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"email":"bob","password":"x"}"#))?;
    assert_eq!(call(&app, login).await?.0, StatusCode::FORBIDDEN);
    let mut get = api("GET", "/api/v1/session", &good, "");
    get.headers_mut().insert("cookie", bob.parse()?);
    assert_eq!(call(&app, get).await?.0, StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- inserting

#[tokio::test]
async fn only_a_clash_of_public_ids_is_tried_again() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (id, bob) = user(&app, "bob", false).await?;
    let made = generate()?;
    let access = Access::Member { user: id };
    let new = |scope: &'static str, public_id: &'static str| db::tokens::New {
        name: "n",
        public_id,
        secret_hash: &made.secret_hash,
        scope,
        all_projects: true,
        expires_at: None,
        now: now(),
        max_active: 20,
    };
    // A scope the table refuses is an error and not a reason to draw again.
    let bad = db::tokens::insert(&app.store, &access, &new("root", "abcdefabcdef"), &[]).await;
    assert!(bad.is_err(), "{bad:?}");
    assert_eq!(
        db::tokens::insert(&app.store, &access, &new("read", "abcdefabcdef"), &[]).await?,
        db::tokens::Inserted::Made(1)
    );
    assert_eq!(
        db::tokens::insert(&app.store, &access, &new("read", "abcdefabcdef"), &[]).await?,
        db::tokens::Inserted::Taken
    );

    // Through the route, a clash on every draw ends after three, with an error, and does not
    // keep the one connection for ever.
    sqlx::raw_sql(
        "CREATE TRIGGER force_a_clash BEFORE INSERT ON api_tokens WHEN NEW.name = 'collide'
         BEGIN
           INSERT INTO api_tokens (user_id, name, public_id, secret_hash, scope, all_projects, created_at)
             VALUES (NEW.user_id, 'other', NEW.public_id, NEW.secret_hash, 'read', 1, 0);
         END;",
    )
    .execute(&app.db)
    .await?;
    let attempt = make(
        &app,
        &bob,
        json!({"name": "collide", "scope": "read", "expires_in_days": 5}),
    );
    let (code, made) = tokio::time::timeout(Duration::from_secs(10), attempt)
        .await
        .context("it did not end")??;
    assert_eq!(
        (code, &made["error"]["code"]),
        (StatusCode::INTERNAL_SERVER_ERROR, &json!("internal_error"))
    );
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM api_tokens WHERE name = 'other'").await?,
        0
    );
    // And the server still answers.
    assert_eq!(
        make(
            &app,
            &bob,
            json!({"name": "fine", "scope": "read", "expires_in_days": 5})
        )
        .await?
        .0,
        StatusCode::OK
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_limit_of_twenty_holds_with_several_connections_and_many_at_once() -> anyhow::Result<()>
{
    let (app, dir) = world().await?;
    let (id, bob) = user(&app, "bob", false).await?;
    // The statement alone, on a pool of eight connections, forty at once.
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(dir.join("flowgrid.db"))
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .foreign_keys(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await?;
    let secret_hash = generate()?.secret_hash;
    let mut tasks = Vec::new();
    for n in 0..40_usize {
        let (pool, secret_hash) = (pool.clone(), secret_hash.clone());
        tasks.push(tokio::spawn(async move {
            let public_id = format!("{n:012x}");
            let new = db::tokens::New {
                name: "n",
                public_id: &public_id,
                secret_hash: &secret_hash,
                scope: "read",
                all_projects: true,
                expires_at: None,
                now: now(),
                max_active: 20,
            };
            let access = Access::Member { user: id };
            db::tokens::insert(&db::Db::from_pool(pool), &access, &new, &[]).await
        }));
    }
    let mut outcomes = Vec::new();
    for task in tasks {
        outcomes.push(task.await??);
    }
    let made = outcomes
        .iter()
        .filter(|o| matches!(o, db::tokens::Inserted::Made(_)))
        .count();
    let full = outcomes
        .iter()
        .filter(|o| **o == db::tokens::Inserted::Full)
        .count();
    assert_eq!((made, full), (20, 20), "{outcomes:?}");
    assert_eq!(count(&app, "SELECT COUNT(*) FROM api_tokens").await?, 20);
    pool.close().await;

    // And through the route: thirty at once for a user who has none yet.
    sqlx::query("DELETE FROM api_tokens")
        .execute(&app.db)
        .await?;
    let mut tasks = Vec::new();
    for n in 0..30 {
        let (app, bob) = (app.clone(), bob.clone());
        tasks.push(tokio::spawn(async move {
            make(
                &app,
                &bob,
                json!({"name": format!("t{n}"), "scope": "read", "expires_in_days": 5}),
            )
            .await
        }));
    }
    let mut codes = Vec::new();
    for task in tasks {
        codes.push(task.await??.0);
    }
    assert_eq!(
        codes.iter().filter(|c| **c == StatusCode::OK).count(),
        20,
        "{codes:?}"
    );
    assert_eq!(
        codes.iter().filter(|c| **c == StatusCode::CONFLICT).count(),
        10,
        "{codes:?}"
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM api_tokens").await?, 20);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- logging

#[tokio::test]
async fn refused_tokens_are_logged_a_little_and_never_with_their_secret() -> anyhow::Result<()> {
    let (log, _guard) = capture();
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let read = token(&app, &bob, "read", None).await?;
    let write = token(&app, &bob, "write", None).await?;
    for n in 0..100 {
        let request = from(
            api("POST", "/api/v1/projects/1/runs", &read, ""),
            &format!("10.7.0.{n}"),
        );
        assert_eq!(call(&app, request).await?.0, StatusCode::FORBIDDEN);
    }
    let text = log.text();
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("api token refused"))
        .collect();
    // A flood leaves twenty lines, not a hundred.
    assert_eq!(lines.len(), 20, "{}", lines.len());
    let first = lines[0];
    for part in [
        "refusal=\"insufficient_scope\"".to_owned(),
        "status=403".to_owned(),
        format!("public_id=\"{}\"", id_of(&read)),
        "route=\"/api/v1/projects/{id}/runs\"".to_owned(),
        "method=POST".to_owned(),
        "address=\"10.7.0.0\"".to_owned(),
    ] {
        assert!(first.contains(&part), "{part} is not in {first}");
    }
    assert!(
        !text.contains(secret_of(&read)) && !text.contains(secret_of(&write)),
        "a secret is in the log"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn every_kind_of_refusal_is_logged_except_a_bad_token() -> anyhow::Result<()> {
    let (log, _guard) = capture();
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let write = token(&app, &bob, "write", None).await?;
    call(
        &app,
        from(api("GET", "/api/v1/users", &write, ""), "10.8.0.1"),
    )
    .await?;
    call(
        &app,
        from(api("GET", "/api/v1/me", &made_up(9), ""), "10.8.0.2"),
    )
    .await?;
    call(
        &app,
        from(api("POST", "/api/v1/login", &write, "{}"), "10.8.0.4"),
    )
    .await?;
    app.tokens.set_rate(1);
    for _ in 0..30 {
        call(&app, from(api("GET", "/api/v1/me", &write, ""), "10.8.0.3")).await?;
    }
    for n in 0..301 {
        call(
            &app,
            from(api("GET", "/api/v1/me", &made_up(n + 5000), ""), "10.8.0.5"),
        )
        .await?;
    }
    let text = log.text();
    for refusal in ["token_not_allowed", "rate_limited"] {
        assert!(
            text.contains(&format!("refusal=\"{refusal}\"")),
            "{refusal} is not logged: {text}"
        );
    }
    // The public route and the closed route both said so.
    assert!(
        text.contains("route=\"/api/v1/login\"") && text.contains("route=\"/api/v1/users\""),
        "{text}"
    );
    // The address that sprayed is in the log once it was refused, and the ids it made up are not.
    assert!(text.contains("address=\"10.8.0.5\""));
    assert!(
        !text.contains(&made_up(9)[4..16]) && !text.contains(&made_up(5000)[4..16]),
        "a bad token was logged"
    );
    assert!(!text.contains(secret_of(&write)), "a secret is in the log");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A token that asks for a project outside its list is turned away like a stranger, and the audit
/// log says who it was: the owner of the token, by token. A refusal that names nobody hides the
/// probing of a stolen token from the one place that exists to show it.
#[tokio::test]
async fn a_token_turned_away_from_another_project_is_recorded_with_the_token() -> anyhow::Result<()>
{
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    member(&app, bob_id, 2, "operator").await?;
    let narrow = token(&app, &bob, "write", Some(vec![1])).await?;
    let (code, ..) = call(&app, api("POST", "/api/v1/projects/2/runs", &narrow, "{}")).await?;
    assert_eq!(code, StatusCode::NOT_FOUND);
    let rows: Vec<(String, String, Option<i64>)> = sqlx::query_as(
        "SELECT actor_name, via, credential_id FROM audit_entries WHERE action = 'access.denied'",
    )
    .fetch_all(&app.db)
    .await?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        (rows[0].0.as_str(), rows[0].1.as_str()),
        ("bob", "api_token")
    );
    assert!(rows[0].2.is_some(), "the token is named");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- proof at creation

const PW: &str = "correct horse battery";

/// A user who has a password, and a session as fresh as can be.
async fn with_password(app: &App, name: &str, admin: bool) -> anyhow::Result<(i64, String)> {
    let (id, cookie) = user(app, name, admin).await?;
    let hash = auth::hash_password(app, PW.into())
        .await
        .map_err(|_| anyhow::anyhow!("hash"))?;
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(hash)
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok((id, cookie))
}

/// A session that began `age` seconds ago.
async fn session_aged(app: &App, user: i64, age: i64) -> anyhow::Result<String> {
    let session = auth::random_token("fgs")?;
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(auth::hash_token(&session))
    .bind(user)
    .bind(now() + auth::SESSION_SECS)
    .bind(now() - age)
    .execute(&app.db)
    .await?;
    Ok(format!("flowgrid_session={session}"))
}

fn new_token(extra: Value) -> Value {
    let mut body = json!({"name": "t", "scope": "read", "expires_in_days": 5});
    if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
        b.extend(e.clone());
    }
    body
}

#[tokio::test]
async fn a_stolen_session_cannot_make_a_token_without_the_password() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (id, cookie) = with_password(&app, "bob", false).await?;
    member(&app, id, 1, "operator").await?;
    let listing = json_of(&call(&app, page("/api/v1/tokens", &cookie)?).await?.2);
    assert_eq!(
        (listing["proof"].as_str(), listing["recent"].as_bool()),
        (Some("password"), Some(true))
    );
    let ask = |body: Value| {
        let request = from(
            form("/api/v1/tokens", &cookie, body.to_string()).unwrap(),
            "192.0.2.9",
        );
        async { make_from(&app, request).await }
    };
    // Without it, with a wrong one, and with an old session: refused, and nothing is made.
    let (code, body) = ask(new_token(json!({}))).await?;
    assert_eq!(
        (code, &body["error"]["code"]),
        (StatusCode::BAD_REQUEST, &json!("password_required"))
    );
    let (code, body) = ask(new_token(json!({"current_password": "not it, at all"}))).await?;
    assert_eq!(
        (code, &body["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("wrong_password"))
    );
    let old = session_aged(&app, id, 3 * 3600).await?;
    let request = from(
        form("/api/v1/tokens", &old, new_token(json!({})).to_string())?,
        "192.0.2.9",
    );
    assert_eq!(make_from(&app, request).await?.0, StatusCode::BAD_REQUEST);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM api_tokens").await?, 0);
    // With it, an old session is enough: the password is the proof.
    let request = from(
        form(
            "/api/v1/tokens",
            &old,
            new_token(json!({"current_password": PW})).to_string(),
        )?,
        "192.0.2.9",
    );
    assert_eq!(make_from(&app, request).await?.0, StatusCode::OK);
    // The address is in the audit row, and the password is not.
    let (code, body) = ask(new_token(json!({"current_password": PW, "name": "second"}))).await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    let details: Vec<String> =
        sqlx::query_scalar("SELECT note FROM audit_entries WHERE action = 'token.created'")
            .fetch_all(&app.db)
            .await?;
    assert_eq!(details.len(), 2);
    assert!(
        details
            .iter()
            .all(|d| d.contains("from 192.0.2.9") && !d.contains(PW)),
        "{details:?}"
    );
    // Guessing the password is limited like guessing it at the login.
    let (id2, cookie2) = with_password(&app, "carol", false).await?;
    let _ = id2;
    let mut last = StatusCode::OK;
    for _ in 0..12 {
        let request = from(
            form(
                "/api/v1/tokens",
                &cookie2,
                new_token(json!({"current_password": "wrong"})).to_string(),
            )?,
            "192.0.2.77",
        );
        last = make_from(&app, request).await?.0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

async fn make_from(app: &App, request: Request) -> anyhow::Result<(StatusCode, Value)> {
    let (code, _, text) = call(app, request).await?;
    Ok((code, json_of(&text)))
}

#[tokio::test]
async fn an_account_without_a_password_needs_a_sign_in_from_the_last_ten_minutes()
-> anyhow::Result<()> {
    let (app, dir) = world().await?;
    // No hash, the SSO marker, and some other marker: none is a password.
    for (name, marker) in [("empty", ""), ("bang", "!"), ("sso", "sso:keycloak:1234")] {
        let (id, _) = user(&app, name, false).await?;
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(marker)
            .bind(id)
            .execute(&app.db)
            .await?;
        let stale = session_aged(&app, id, 11 * 60).await?;
        let (code, body) = make(&app, &stale, new_token(json!({}))).await?;
        assert_eq!(
            (code, &body["error"]["code"]),
            (StatusCode::FORBIDDEN, &json!("recent_sign_in_required")),
            "{name}"
        );
        let listing = json_of(&call(&app, page("/api/v1/tokens", &stale)?).await?.2);
        assert_eq!(
            (listing["proof"].as_str(), listing["recent"].as_bool()),
            (Some("recent_sign_in"), Some(false)),
            "{name}"
        );
        // A password sent anyway proves nothing here.
        let (code, _) = make(&app, &stale, new_token(json!({"current_password": PW}))).await?;
        assert_eq!(code, StatusCode::FORBIDDEN, "{name}");
        for age in [0, 9 * 60] {
            let recent = session_aged(&app, id, age).await?;
            assert_eq!(
                make(&app, &recent, new_token(json!({}))).await?.0,
                StatusCode::OK,
                "{name} {age}"
            );
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn changing_a_password_ends_the_tokens_unless_the_box_is_unticked() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (id, cookie) = with_password(&app, "bob", false).await?;
    member(&app, id, 1, "viewer").await?;
    let works = async |t: &str| -> anyhow::Result<bool> {
        Ok(call(&app, api("GET", "/api/v1/me", t, "")).await?.0 == StatusCode::OK)
    };
    let mut tokens = Vec::new();
    for n in 0..2 {
        let (code, body) = make(
            &app,
            &cookie,
            new_token(json!({"name": format!("t{n}"), "current_password": PW})),
        )
        .await?;
        assert_eq!(code, StatusCode::OK, "{body}");
        tokens.push(body["token"].as_str().context("token")?.to_owned());
    }
    // Ticked, or not said: they end.
    let (code, headers, body) = call(
        &app,
        form(
            "/api/v1/password",
            &cookie,
            json!({"current": PW, "new": "another long password"}).to_string(),
        )?,
    )
    .await?;
    assert_eq!(code, StatusCode::NO_CONTENT, "{body}");
    assert!(!works(&tokens[0]).await? && !works(&tokens[1]).await?);
    let (actor, detail): (String, String) = sqlx::query_as(
        "SELECT actor_name, note FROM audit_entries WHERE action = 'token.revoked_all'",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!(
        (actor.as_str(), detail.as_str()),
        ("bob", "2 api token(s), with a password change")
    );
    // Unticked: they stay.
    let cookie = headers["set-cookie"]
        .to_str()?
        .split(';')
        .next()
        .unwrap_or_default()
        .to_owned();
    let (_, body) = make(
        &app,
        &cookie,
        new_token(json!({"current_password": "another long password"})),
    )
    .await?;
    let kept = body["token"].as_str().context("token")?.to_owned();
    let change = json!({"current": "another long password", "new": "a third long password", "revoke_tokens": false});
    assert_eq!(
        call(&app, form("/api/v1/password", &cookie, change.to_string())?)
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    assert!(works(&kept).await?);
    // And a token cannot change a password to begin with.
    let (code, _, _) = call(
        &app,
        api(
            "POST",
            "/api/v1/password",
            &kept,
            r#"{"current":"a","new":"b"}"#,
        ),
    )
    .await?;
    assert_eq!(code, StatusCode::FORBIDDEN);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn an_admin_resetting_a_password_ends_the_tokens_of_that_user_by_default()
-> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "viewer").await?;
    let (_, carol) = user(&app, "carol", false).await?;
    let mut mine = Vec::new();
    for _ in 0..3 {
        mine.push(token(&app, &bob, "read", None).await?);
    }
    let carols = token(&app, &carol, "read", None).await?;
    let works = async |t: &str| -> anyhow::Result<bool> {
        Ok(call(&app, api("GET", "/api/v1/me", t, "")).await?.0 == StatusCode::OK)
    };
    let uri = format!("/api/v1/users/{bob_id}");
    // A change that is no reset leaves them. A reset that says so leaves them.
    assert_eq!(
        call(&app, form(&uri, &admin, r#"{"admin":false}"#)?)
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    let keep = r#"{"password":"a brand new password","revoke_tokens":false}"#;
    assert_eq!(
        call(&app, form(&uri, &admin, keep)?).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(works(&mine[0]).await?);
    // A reset ends them, and only that user's, and says how many.
    let reset = r#"{"password":"yet another password"}"#;
    assert_eq!(
        call(&app, form(&uri, &admin, reset)?).await?.0,
        StatusCode::NO_CONTENT
    );
    for t in &mine {
        assert!(!works(t).await?);
    }
    assert!(works(&carols).await?);
    let (actor, target, detail): (String, i64, String) = sqlx::query_as(
        "SELECT actor_name, target_id, note FROM audit_entries WHERE action = 'token.revoked_all'",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!(
        (actor.as_str(), target, detail.as_str()),
        ("admin", bob_id, "3 api token(s), with a password change")
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_last_use_is_written_at_most_once_a_minute() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (_, bob) = user(&app, "bob", false).await?;
    let t = token(&app, &bob, "read", None).await?;
    sqlx::raw_sql(
        "CREATE TABLE touch_log (n INTEGER);
         CREATE TRIGGER touch_count AFTER UPDATE OF last_used_at ON api_tokens
           BEGIN INSERT INTO touch_log VALUES (1); END;",
    )
    .execute(&app.db)
    .await?;
    let (used, address): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT last_used_at, last_used_address FROM api_tokens")
            .fetch_one(&app.db)
            .await?;
    assert_eq!((used, address), (None, None));
    for _ in 0..40 {
        let request = from(api("GET", "/api/v1/me", &t, ""), "192.0.2.44");
        assert_eq!(call(&app, request).await?.0, StatusCode::OK);
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM touch_log").await?, 1);
    let (used, address): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT last_used_at, last_used_address FROM api_tokens")
            .fetch_one(&app.db)
            .await?;
    assert!(used.is_some_and(|u| (now() - u).abs() < 5));
    assert_eq!(address.as_deref(), Some("192.0.2.44"));
    // A minute later, once more.
    sqlx::query("UPDATE api_tokens SET last_used_at = last_used_at - 61")
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM touch_log")
        .execute(&app.db)
        .await?;
    for _ in 0..10 {
        call(&app, from(api("GET", "/api/v1/me", &t, ""), "192.0.2.45")).await?;
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM touch_log").await?, 1);
    let address: Option<String> = sqlx::query_scalar("SELECT last_used_address FROM api_tokens")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(address.as_deref(), Some("192.0.2.45"));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- revocation and audit

#[tokio::test]
async fn revoking_ends_a_token_at_once_and_is_audited() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    let (_, carol) = user(&app, "carol", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let one = token(&app, &bob, "write", None).await?;
    let two = token(&app, &bob, "write", None).await?;
    let three = token(&app, &bob, "read", None).await?;
    let works = async |t: &str| -> anyhow::Result<bool> {
        Ok(call(&app, api("GET", "/api/v1/me", t, "")).await?.0 == StatusCode::OK)
    };
    let row = async |public: &str| -> anyhow::Result<i64> {
        Ok(
            sqlx::query_scalar("SELECT id FROM api_tokens WHERE public_id = ?")
                .bind(public)
                .fetch_one(&app.db)
                .await?,
        )
    };
    assert!(works(&one).await? && works(&two).await? && works(&three).await?);

    // Revoke one. Someone else cannot, and cannot tell it exists.
    let id_one = row(id_of(&one)).await?;
    let (code, _, theirs) = call(
        &app,
        form(&format!("/api/v1/tokens/{id_one}/revoke"), &carol, "")?,
    )
    .await?;
    let (code_none, _, none) = call(&app, form("/api/v1/tokens/999/revoke", &carol, "")?).await?;
    assert_eq!((code, &theirs), (StatusCode::NOT_FOUND, &none));
    assert_eq!(code_none, StatusCode::NOT_FOUND);
    assert!(works(&one).await?);
    assert_eq!(
        call(
            &app,
            form(&format!("/api/v1/tokens/{id_one}/revoke"), &bob, "")?
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(!works(&one).await? && works(&two).await?);
    // Again: nothing more to do, and no second audit row.
    assert_eq!(
        call(
            &app,
            form(&format!("/api/v1/tokens/{id_one}/revoke"), &bob, "")?
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'token.revoked'"
        )
        .await?,
        1
    );

    // An admin revokes someone else's.
    let id_two = row(id_of(&two)).await?;
    let uri = format!("/api/v1/admin/tokens/{id_two}/revoke");
    assert_eq!(
        call(&app, form(&uri, &bob, "")?).await?.0,
        StatusCode::FORBIDDEN
    );
    assert!(works(&two).await?);
    assert_eq!(
        call(&app, form(&uri, &admin, "")?).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(!works(&two).await?);
    let (actor, target, detail): (String, i64, String) = sqlx::query_as(
        "SELECT actor_name, target_id, note FROM audit_entries WHERE action = 'token.revoked' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!((actor.as_str(), target), ("admin", bob_id));
    assert!(
        detail.contains(id_of(&two))
            && detail.contains("by an admin")
            && !detail.contains(secret_of(&two)),
        "{detail}"
    );

    // Revoke all of one's own.
    let (code, _, body) = call(&app, form("/api/v1/tokens/revoke-all", &bob, "")?).await?;
    assert_eq!(
        (code, json_of(&body)["revoked"].as_i64()),
        (StatusCode::OK, Some(1))
    );
    assert!(!works(&three).await?);
    let detail: String =
        sqlx::query_scalar("SELECT note FROM audit_entries WHERE action = 'token.revoked_all'")
            .fetch_one(&app.db)
            .await?;
    assert_eq!(detail, "1 api token(s)");

    // Disabling the user stops them all at once, and enabling does not bring a revoked one back.
    let four = token(&app, &bob, "write", None).await?;
    sqlx::query("UPDATE users SET disabled = 1 WHERE id = ?")
        .bind(bob_id)
        .execute(&app.db)
        .await?;
    assert!(!works(&four).await?);
    sqlx::query("UPDATE users SET disabled = 0 WHERE id = ?")
        .bind(bob_id)
        .execute(&app.db)
        .await?;
    assert!(works(&four).await? && !works(&one).await?);

    // Deleting the user deletes the tokens, and with them their project lists.
    let limited = token(&app, &bob, "read", Some(vec![1])).await?;
    assert!(count(&app, "SELECT COUNT(*) FROM api_token_projects").await? > 0);
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(bob_id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM members WHERE user_id = ?")
        .bind(bob_id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(bob_id)
        .execute(&app.db)
        .await?;
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_tokens WHERE user_id = ?")
        .bind(bob_id)
        .fetch_one(&app.db)
        .await?;
    assert_eq!(left, 0);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM api_token_projects").await?,
        0
    );
    assert!(!works(&four).await? && !works(&limited).await?);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn what_a_token_does_is_audited_with_the_token_and_never_its_secret() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let (_, made) = make(
        &app,
        &bob,
        json!({"name": "nightly job", "scope": "write", "expires_in_days": 30, "projects": [1]}),
    )
    .await?;
    let full = made["token"].as_str().context("token")?.to_owned();
    let (code, _, started) = call(&app, api("POST", "/api/v1/projects/1/runs", &full, "")).await?;
    assert_eq!(code, StatusCode::OK);
    let run = json_of(&started)["id"].as_i64().context("run id")?;
    assert_eq!(
        call(
            &app,
            api("POST", &format!("/api/v1/runs/{run}/cancel"), &full, "")
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    let rows: Vec<(String, String, String, Option<i64>, String)> =
        sqlx::query_as("SELECT action, actor_name, via, credential_id, note FROM audit_entries WHERE action IN ('run.triggered', 'run.cancel_requested', 'token.created') ORDER BY id")
            .fetch_all(&app.db)
            .await?;
    assert_eq!(rows.len(), 3, "{rows:?}");
    for (action, actor, via, credential, note) in &rows {
        assert_eq!(actor, "bob", "{action}");
        // The token is named by its id, which is its public part: the entry has never held the secret.
        if action == "token.created" {
            assert_eq!(via, "session", "{action}");
        } else {
            assert_eq!(
                (via.as_str(), credential.is_some()),
                ("api_token", true),
                "{action}"
            );
        }
        assert!(!note.contains(secret_of(&full)), "{action}: {note}");
    }
    // Without a token the same action says nothing of one.
    call(&app, form("/api/v1/projects/1/runs", &bob, "")?).await?;
    let (via, detail): (String, String) = sqlx::query_as(
        "SELECT via, note FROM audit_entries WHERE action = 'run.triggered' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!(via, "session");
    assert!(!detail.contains("api token"), "{detail}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn use_of_an_expired_token_is_audited_in_aggregate() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (_, bob) = user(&app, "bob", false).await?;
    let t = token(&app, &bob, "read", None).await?;
    sqlx::query("UPDATE api_tokens SET expires_at = ?")
        .bind(now() - 10)
        .execute(&app.db)
        .await?;
    for n in 0..25 {
        let request = from(api("GET", "/api/v1/me", &t, ""), &format!("10.3.0.{n}"));
        assert_eq!(call(&app, request).await?.0, StatusCode::UNAUTHORIZED);
    }
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT note FROM audit_entries WHERE action = 'token.expired_used'")
            .fetch_all(&app.db)
            .await?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains(id_of(&t)) && !rows[0].contains(secret_of(&t)));
    // A wrong secret on the same id is just a failure, and is not recorded as one.
    let wrong = format!("fgt_{}_{}", id_of(&t), "d".repeat(64));
    call(&app, from(api("GET", "/api/v1/me", &wrong, ""), "10.4.0.1")).await?;
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM audit_entries WHERE action = 'token.expired_used'"
        )
        .await?,
        1
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_user_without_a_password_can_make_and_use_a_token() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (id, cookie) = user(&app, "sso-user", false).await?;
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    assert_eq!(hash, "");
    member(&app, id, 1, "viewer").await?;
    let t = token(&app, &cookie, "read", None).await?;
    assert_eq!(
        call(&app, api("GET", "/api/v1/projects", &t, "")).await?.0,
        StatusCode::OK
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_authorization_header_never_reaches_the_log() -> anyhow::Result<()> {
    let (log, _guard) = capture();
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let read = token(&app, &bob, "read", None).await?;
    let write = token(&app, &bob, "write", None).await?;
    let unknown = format!("fgt_{}_{}", "e".repeat(12), "f".repeat(64));
    for (n, request) in [
        api("GET", "/api/v1/me", &read, ""),
        api("POST", "/api/v1/projects/1/runs", &read, ""),
        api("POST", "/api/v1/projects/1/runs", &write, ""),
        api("GET", "/api/v1/users", &write, ""),
        api("GET", "/api/v1/projects/9", &write, ""),
        api("GET", "/api/v1/me", &unknown, ""),
        api("GET", "/api/v1/me", "fgt_x", ""),
    ]
    .into_iter()
    .enumerate()
    {
        call(&app, from(request, &format!("10.5.0.{n}"))).await?;
    }
    let text = log.text();
    assert!(
        text.contains("request refused"),
        "the log has nothing: {text}"
    );
    for secret in [secret_of(&read), secret_of(&write), secret_of(&unknown)] {
        assert!(!text.contains(secret), "a secret is in the log");
    }
    let lower = text.to_lowercase();
    assert!(
        !lower.contains("authorization") && !lower.contains("bearer"),
        "{text}"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- errors and pagination

#[tokio::test]
async fn errors_have_one_shape_and_every_response_has_a_request_id() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "viewer").await?;
    let read = token(&app, &bob, "read", None).await?;
    let mut ids = BTreeSet::new();
    let cases = [
        (
            api("GET", "/api/v1/projects/99", &read, ""),
            404,
            "not_found",
        ),
        (
            api("GET", "/api/v1/projects/abc", &read, ""),
            404,
            "not_found",
        ),
        (
            api("POST", "/api/v1/projects/1/runs", &read, ""),
            403,
            "insufficient_scope",
        ),
        (
            api("GET", "/api/v1/users", &read, ""),
            403,
            "token_not_allowed",
        ),
        (
            api("GET", "/api/v1/me", "fgt_bad", ""),
            401,
            "invalid_token",
        ),
        (
            api("GET", "/api/v1/projects?limit=0", &read, ""),
            400,
            "invalid_limit",
        ),
        (
            api("GET", "/api/v1/projects?limit=500", &read, ""),
            400,
            "invalid_limit",
        ),
        (
            api("GET", "/api/v1/projects?cursor=%25%25", &read, ""),
            400,
            "invalid_cursor",
        ),
        (page("/api/v1/projects", "")?, 401, "unauthorized"),
        (page("/api/v1/nothing-here", "")?, 404, ""),
        (
            form("/api/v1/projects/1/runs", "flowgrid_session=x", "")?,
            401,
            "unauthorized",
        ),
    ];
    for (request, status, code) in cases {
        let uri = request.uri().to_string();
        let (got, headers, body) = call(&app, request).await?;
        assert_eq!(got.as_u16(), status, "{uri}: {body}");
        let id = headers
            .get("x-request-id")
            .context(uri.clone())?
            .to_str()?
            .to_owned();
        assert!(id.len() >= 8 && ids.insert(id), "{uri}");
        if !code.is_empty() {
            let error = &json_of(&body)["error"];
            assert_eq!(error["code"], code, "{uri}: {body}");
            assert!(
                error["message"].as_str().is_some_and(|m| !m.is_empty()),
                "{uri}"
            );
        }
    }
    // A success has one too, and so does a refused cross-origin post.
    for request in [
        api("GET", "/api/v1/projects", &read, ""),
        Request::builder()
            .method("POST")
            .uri("/api/v1/login")
            .header("origin", "https://evil.example")
            .body(Body::empty())?,
    ] {
        let (_, headers, _) = call(&app, request).await?;
        assert!(headers.contains_key("x-request-id"));
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn pages_of_runs_are_stable_while_new_runs_arrive() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let t = token(&app, &admin, "read", None).await?;
    for _ in 0..6 {
        queue::create(&app, 1).await?.context("run")?;
    }
    let all: Vec<i64> = {
        let (_, _, body) = call(
            &app,
            api("GET", "/api/v1/projects/1/runs?limit=100", &t, ""),
        )
        .await?;
        json_of(&body)
            .as_array()
            .context("array")?
            .iter()
            .filter_map(|r| r["id"].as_i64())
            .collect()
    };
    assert_eq!(all.len(), 7);
    assert!(all.windows(2).all(|w| w[0] > w[1]), "newest first: {all:?}");
    let mut seen = Vec::new();
    let mut uri = "/api/v1/projects/1/runs?limit=3".to_owned();
    for page_no in 0.. {
        let (code, headers, body) = call(&app, api("GET", &uri, &t, "")).await?;
        assert_eq!(code, StatusCode::OK);
        seen.extend(
            json_of(&body)
                .as_array()
                .context("array")?
                .iter()
                .filter_map(|r| r["id"].as_i64()),
        );
        // Runs arrive while the client is paging: they must change nothing about what is left.
        queue::create(&app, 1).await?.context("run")?;
        match headers.get("x-next-cursor") {
            Some(cursor) => {
                let link = headers["link"].to_str()?;
                assert!(
                    link.starts_with("</api/v1/projects/1/runs?limit=3&cursor=")
                        && link.ends_with("rel=\"next\""),
                    "{link}"
                );
                uri = format!(
                    "/api/v1/projects/1/runs?limit=3&cursor={}",
                    cursor.to_str()?
                );
            }
            None => break,
        }
        assert!(page_no < 5);
    }
    assert_eq!(
        seen, all,
        "no run twice, none skipped, none of the new ones"
    );
    // The projects list pages the same way, by name.
    fixtures::project(&app.db, "third", "https://example.com/r", "", "").await?;
    let (_, headers, first) = call(&app, api("GET", "/api/v1/projects?limit=2", &t, "")).await?;
    let (_, _, second) = call(
        &app,
        api(
            "GET",
            &format!(
                "/api/v1/projects?limit=2&cursor={}",
                headers["x-next-cursor"].to_str()?
            ),
            &t,
            "",
        ),
    )
    .await?;
    let names = |body: &str| -> Vec<String> {
        json_of(body)
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|p| p["name"].as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    assert_eq!(
        [names(&first), names(&second)].concat(),
        ["mine", "secret", "third"]
    );
    // Without a limit, all of them: what the UI asks for.
    let (_, headers, body) = call(&app, api("GET", "/api/v1/projects", &t, "")).await?;
    assert_eq!(
        (names(&body).len(), headers.contains_key("x-next-cursor")),
        (3, false)
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- OpenAPI

fn spec() -> Value {
    serde_json::from_str(openapi::SPEC).unwrap()
}

#[test]
fn the_openapi_document_is_a_valid_3_1_document() {
    let spec = spec();
    assert!(
        spec["openapi"]
            .as_str()
            .is_some_and(|v| v.starts_with("3.1"))
    );
    assert!(spec["info"]["title"].is_string() && spec["info"]["version"].is_string());
    let paths = spec["paths"].as_object().unwrap();
    assert!(!paths.is_empty());
    let mut operation_ids = BTreeSet::new();
    let mut refs = Vec::new();
    collect_refs(&spec, &mut refs);
    for r in refs {
        let pointer = r.strip_prefix('#').unwrap();
        assert!(spec.pointer(pointer).is_some(), "{r} points at nothing");
    }
    for (path, item) in paths {
        assert!(path.starts_with('/'));
        for (method, op) in item.as_object().unwrap() {
            assert!(
                ["get", "post", "put", "delete", "patch"].contains(&method.as_str()),
                "{path} {method}"
            );
            assert!(
                operation_ids.insert(op["operationId"].as_str().unwrap().to_owned()),
                "{path} {method}"
            );
            assert!(
                op["responses"].as_object().is_some_and(|r| !r.is_empty()),
                "{path} {method}"
            );
            assert!(op["summary"].is_string());
            // Every `{name}` of the path is a declared path parameter.
            for name in path.split('{').skip(1).filter_map(|s| s.split('}').next()) {
                let declared = op["parameters"].as_array().into_iter().flatten().any(|p| {
                    let p = if let Some(r) = p["$ref"].as_str() {
                        spec.pointer(r.strip_prefix('#').unwrap()).unwrap()
                    } else {
                        p
                    };
                    p["in"] == "path" && p["name"] == name
                });
                assert!(declared, "{path}: {name}");
            }
        }
    }
    // No secret, and nothing of an instance, in a document served to anyone.
    assert!(!looks_like_token(openapi::SPEC));
    for scheme in spec["components"]["securitySchemes"]
        .as_object()
        .unwrap()
        .values()
    {
        assert_eq!(
            (scheme["type"].as_str(), scheme["scheme"].as_str()),
            (Some("http"), Some("bearer"))
        );
    }
}

fn collect_refs(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if k == "$ref" {
                    out.extend(v.as_str().map(str::to_owned));
                } else {
                    collect_refs(v, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect_refs(v, out)),
        _ => {}
    }
}

#[test]
fn the_openapi_document_and_the_route_table_agree() {
    let spec = spec();
    let mut documented = BTreeSet::new();
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            let method = method.to_uppercase();
            let need = op["security"].as_array().unwrap_or(&Vec::new()).clone();
            let usage = match need.as_slice() {
                [] => TokenUse::None,
                [one] => match one["bearerToken"].as_array().unwrap().as_slice() {
                    [scope] if scope == "read" => TokenUse::Read,
                    [scope] if scope == "write" => TokenUse::Write,
                    other => panic!("{method} {path}: {other:?}"),
                },
                _ => panic!("{method} {path}: more than one requirement"),
            };
            // What the document says is what the table says. The one without a requirement is
            // the public document itself.
            let row = DECLARED.iter().find(|(m, p, _)| *m == method && p == path);
            let (_, _, declared) = row.unwrap_or_else(|| panic!("{method} {path} is not a route"));
            assert_eq!(*declared, usage, "{method} {path}");
            if usage == TokenUse::None {
                assert_eq!(path, "/api/v1/openapi.json");
            }
            documented.insert((method, path.clone()));
        }
    }
    // Every route a token may use is in the document.
    for (method, path, usage) in DECLARED {
        if *usage != TokenUse::None {
            assert!(
                documented.contains(&((*method).to_owned(), (*path).to_owned())),
                "{method} {path} is open to tokens and not documented"
            );
        }
    }
    // And the document is served, to anyone.
    assert!(routes().iter().any(|(m, p, n, _)| *m == Method::GET
        && *p == "/api/v1/openapi.json"
        && *n == Need::Public));
}

/// The same keys and the same kinds of value. Null stands for anything, and so does an empty list.
fn same_shape(example: &Value, real: &Value, at: &str) -> Result<(), String> {
    match (example, real) {
        (Value::Null, _) | (_, Value::Null) => Ok(()),
        (Value::Object(a), Value::Object(b)) => {
            let keys =
                |m: &serde_json::Map<String, Value>| m.keys().cloned().collect::<BTreeSet<_>>();
            if keys(a) != keys(b) {
                return Err(format!("{at}: keys {:?} against {:?}", keys(a), keys(b)));
            }
            a.iter()
                .try_for_each(|(k, v)| same_shape(v, &b[k], &format!("{at}.{k}")))
        }
        (Value::Array(a), Value::Array(b)) => match (a.first(), b.first()) {
            (Some(x), Some(y)) => same_shape(x, y, &format!("{at}[0]")),
            _ => Ok(()),
        },
        (Value::String(_), Value::String(_))
        | (Value::Bool(_), Value::Bool(_))
        | (Value::Number(_), Value::Number(_)) => Ok(()),
        _ => Err(format!("{at}: {example} against {real}")),
    }
}

#[tokio::test]
async fn the_examples_in_the_document_match_real_responses() -> anyhow::Result<()> {
    let (app, dir) = world().await?;
    let (bob_id, bob) = user(&app, "bob", false).await?;
    member(&app, bob_id, 1, "operator").await?;
    let t = token(&app, &bob, "write", Some(vec![1])).await?;
    let read = token(&app, &bob, "read", None).await?;
    let spec = spec();
    let example = |path: &str, method: &str, status: &str| -> Value {
        let response = &spec["paths"][path][method]["responses"][status];
        let response = match response["$ref"].as_str() {
            Some(r) => spec.pointer(r.strip_prefix('#').unwrap()).unwrap(),
            None => response,
        };
        response["content"]["application/json"]["example"].clone()
    };
    let checks = [
        ("/api/v1/me", "get", "200", api("GET", "/api/v1/me", &t, "")),
        (
            "/api/v1/projects",
            "get",
            "200",
            api("GET", "/api/v1/projects", &t, ""),
        ),
        (
            "/api/v1/projects/{id}",
            "get",
            "200",
            api("GET", "/api/v1/projects/1", &t, ""),
        ),
        (
            "/api/v1/projects/{id}/runs",
            "get",
            "200",
            api("GET", "/api/v1/projects/1/runs", &t, ""),
        ),
        (
            "/api/v1/projects/{id}/runs",
            "post",
            "200",
            api("POST", "/api/v1/projects/1/runs", &t, ""),
        ),
        (
            "/api/v1/runs",
            "get",
            "200",
            api("GET", "/api/v1/runs", &t, ""),
        ),
        (
            "/api/v1/runs/{id}",
            "get",
            "200",
            api("GET", "/api/v1/runs/1", &t, ""),
        ),
        (
            "/api/v1/projects/{id}",
            "get",
            "404",
            api("GET", "/api/v1/projects/2", &t, ""),
        ),
        (
            "/api/v1/projects/{id}",
            "get",
            "401",
            api("GET", "/api/v1/projects/1", "fgt_x", ""),
        ),
        (
            "/api/v1/projects/{id}/runs",
            "post",
            "403",
            api("POST", "/api/v1/projects/1/runs", &read, ""),
        ),
    ];
    for (path, method, status, request) in checks {
        let (code, _, body) = call(&app, request).await?;
        assert_eq!(code.as_u16().to_string(), status, "{path} {method}: {body}");
        let want = example(path, method, status);
        assert!(!want.is_null(), "{path} {method} {status} has no example");
        same_shape(&want, &json_of(&body), "")
            .map_err(|e| anyhow::anyhow!("{method} {path} {status}: {e}"))?;
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- the schema

/// Names are snake_case in every table, column, index and trigger, and the new tables are as
/// the project's rules say: plural, STRICT, `_at` timestamps, `<singular>_id` keys, and an
/// index for every foreign key.
#[tokio::test]
async fn every_name_in_the_database_is_snake_case() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let ok = |name: &str| {
        let mut parts = name.split('_');
        parts.next().is_some_and(|p| {
            p.starts_with(|c: char| c.is_ascii_lowercase())
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        }) && parts.all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
    };
    assert!(
        ok("api_tokens")
            && ok("step1")
            && !ok("Api")
            && !ok("api__x")
            && !ok("_x")
            && !ok("a_")
            && !ok("1a")
    );
    let objects: Vec<(String, String, String)> =
        sqlx::query_as("SELECT type, name, tbl_name FROM sqlite_master WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name NOT LIKE '\\_sqlx%' ESCAPE '\\'")
            .fetch_all(&app.db)
            .await?;
    assert!(objects.len() > 20);
    let mut bad = Vec::new();
    for (kind, name, table) in &objects {
        if !ok(name) {
            bad.push(format!("{kind} {name}"));
        }
        if kind == "table" {
            let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
                .bind(table)
                .fetch_all(&app.db)
                .await?;
            bad.extend(
                columns
                    .into_iter()
                    .filter(|c| !ok(c))
                    .map(|c| format!("column {table}.{c}")),
            );
        }
    }
    assert!(bad.is_empty(), "not snake_case: {bad:?}");
    // The tables of the API tokens.
    for table in ["api_tokens", "api_token_projects", "api_settings"] {
        let strict: i64 = sqlx::query_scalar("SELECT strict FROM pragma_table_list WHERE name = ?")
            .bind(table)
            .fetch_one(&app.db)
            .await?;
        assert_eq!(strict, 1, "{table}");
    }
    for (table, column) in [
        ("api_tokens", "user_id"),
        ("api_token_projects", "api_token_id"),
        ("api_token_projects", "project_id"),
    ] {
        let indexed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_index_list(?) i JOIN pragma_index_info(i.name) c WHERE c.seqno = 0 AND c.name = ?",
        )
        .bind(table)
        .bind(column)
        .fetch_one(&app.db)
        .await?;
        assert!(indexed > 0, "{table}.{column} has no index");
    }
    let lookup: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_index_list('api_tokens') i JOIN pragma_index_info(i.name) c WHERE c.name = 'public_id' AND i.\"unique\" = 1",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!(lookup, 1);
    // The checks the table makes itself: a scope, a flag and a hash that are wrong are refused.
    sqlx::query("INSERT INTO users (email, password_hash) VALUES ('u', '')")
        .execute(&app.db)
        .await?;
    for (scope, flag, hash) in [
        ("root", 1, "a".repeat(64)),
        ("read", 2, "a".repeat(64)),
        ("read", 1, "short".to_owned()),
    ] {
        let made = sqlx::query(
            "INSERT INTO api_tokens (user_id, name, public_id, secret_hash, scope, all_projects, created_at) VALUES (1, 'n', 'abcdefabcdef', ?, ?, ?, 0)",
        )
        .bind(hash)
        .bind(scope)
        .bind(flag)
        .execute(&app.db)
        .await;
        assert!(made.is_err(), "{scope} {flag}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---------------------------------------------------------------- the second lock

/// What keeps a token off an admin route is the table above, and the table is one edit away from
/// opening one. The gate itself must refuse a token on an `Admin` route, whatever the table says,
/// and whatever the token's owner and scope are: admin work is for a person with a session.
#[tokio::test]
async fn an_admins_token_is_refused_on_an_admin_route_whatever_the_table_says() -> anyhow::Result<()>
{
    use axum::routing::get;
    let (app, dir) = world().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let (_, bob) = user(&app, "bob", false).await?;
    let tokens = [
        (
            "read, every project",
            token(&app, &boss, "read", None).await?,
        ),
        (
            "write, every project",
            token(&app, &boss, "write", None).await?,
        ),
        (
            "read, one project",
            token(&app, &boss, "read", Some(vec![1])).await?,
        ),
        (
            "write, one project",
            token(&app, &boss, "write", Some(vec![1])).await?,
        ),
    ];
    for usage in [TokenUse::Read, TokenUse::Write] {
        // The route as a mistaken table would have it: open to tokens, and admin only.
        let gate = axum::middleware::from_fn_with_state(
            (app.clone(), Need::Admin, usage),
            crate::server::auth::authorize,
        );
        let probe = axum::Router::new().route("/probe", get(|| async { "reached" }).layer(gate));
        let ask = |request: Request| {
            let probe = probe.clone();
            async move {
                let response = probe.oneshot(request).await?;
                let code = response.status();
                let body = axum::body::to_bytes(response.into_body(), 1 << 16).await?;
                anyhow::Ok((code, String::from_utf8_lossy(&body).into_owned()))
            }
        };
        for (what, secret) in &tokens {
            let (code, body) = ask(api("GET", "/probe", secret, "")).await?;
            assert_eq!(code, StatusCode::FORBIDDEN, "{what} under {usage:?}");
            // A read token on a route declared for writes is turned away for its scope first.
            let why = if usage == TokenUse::Write && what.starts_with("read") {
                "insufficient_scope"
            } else {
                "token_not_allowed"
            };
            assert!(body.contains(why), "{what} under {usage:?}: {body}");
        }
        // The same admin, with a session, is let in; someone who is not an admin is not.
        assert_eq!(ask(page("/probe", &boss)?).await?.0, StatusCode::OK);
        assert_eq!(ask(page("/probe", &bob)?).await?.0, StatusCode::FORBIDDEN);
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
