//! The setup buttons, the settings, and what must never leak.

use super::client::Kind;
use super::config::{Rotation, index_name};
use super::fake_os::{Effect, Fake, TestCa};
use super::setup;
use super::tests::{
    H, capture, configure, drain, fast, harness, log, of_type, project, run, turn_on,
};
use crate::server::auth::Need;
use crate::server::db::Access;
use crate::server::db::shipping;
use crate::server::tests::{form, page};
use crate::server::{now, router};
use serde_json::{Value, json};
use std::time::Duration;
use tower::ServiceExt;

/// Every route of log shipping and what it asks. The role-matrix test checks the router
/// against this list, as it does against its own.
pub(crate) const ROUTES: &[(&str, &str, Need)] = &[
    ("GET", "/api/v1/shipping", Need::Admin),
    ("POST", "/api/v1/shipping/settings", Need::Admin),
    ("POST", "/api/v1/shipping/switch", Need::Admin),
    ("POST", "/api/v1/shipping/reset", Need::Admin),
    ("POST", "/api/v1/shipping/test", Need::Admin),
    ("POST", "/api/v1/shipping/inspect", Need::Admin),
    ("POST", "/api/v1/shipping/template", Need::Admin),
    ("POST", "/api/v1/shipping/retention", Need::Admin),
    ("POST", "/api/v1/shipping/index", Need::Admin),
    ("POST", "/api/v1/shipping/test-event", Need::Admin),
    ("POST", "/api/v1/shipping/test-event/remove", Need::Admin),
];

pub(super) async fn post(h: &H, path: &str, body: Value) -> (u16, Value) {
    let request = form(path, &h.cookie, body.to_string()).unwrap();
    let response = router(h.app.clone()).oneshot(request).await.unwrap();
    let code = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 8 << 20)
        .await
        .unwrap();
    (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

pub(super) async fn get(h: &H, path: &str) -> (u16, Value) {
    let response = router(h.app.clone())
        .oneshot(page(path, &h.cookie).unwrap())
        .await
        .unwrap();
    let code = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 8 << 20)
        .await
        .unwrap();
    (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn basic(user: &str, password: &str) -> Value {
    json!({"credentials": {"kind": "basic", "username": user, "password": password}})
}

async fn configured() -> H {
    let h = harness().await;
    configure(&h, |_| {}).await;
    h
}

/// A loopback address nothing listens on.
fn nothing_listens() -> String {
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", socket.local_addr().unwrap())
}

fn db_bytes(h: &H) -> Vec<u8> {
    let mut all = Vec::new();
    for name in ["flowgrid.db", "flowgrid.db-wal"] {
        all.extend(std::fs::read(h.dir.join(name)).unwrap_or_default());
    }
    all
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[test]
fn the_routes_are_the_ones_listed_and_all_admin() {
    let actual: Vec<_> = super::routes()
        .iter()
        .map(|(m, p, n, _)| (m.to_string(), *p, *n))
        .collect();
    let listed: Vec<_> = ROUTES
        .iter()
        .map(|(m, p, n)| ((*m).to_owned(), *p, *n))
        .collect();
    assert_eq!(actual, listed);
    for (_, path, need, _) in super::routes() {
        assert!(need == Need::Admin, "{path}");
    }
}

// ---------------------------------------------------------------------------------------
// Test connection

#[tokio::test]
async fn the_connection_test_reads_the_cluster_and_never_calls_an_unchecked_thing_ok() {
    let h = configured().await;
    let (code, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(code, 200);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["cluster_name"], "fake-cluster");
    assert_eq!(
        (
            report["version"].as_str(),
            report["distribution"].as_str(),
            report["health"].as_str()
        ),
        (Some("2.19.1"), Some("opensearch"), Some("yellow"))
    );
    assert_eq!(report["tls"], "not used (loopback)");
    let checks = report["checks"].as_array().unwrap();
    let writing = checks
        .iter()
        .find(|c| c["name"] == "Writing documents")
        .unwrap();
    assert_eq!(writing["state"], "unverified");
    // Roles are names, not permissions: the page says who is signed in, and no more.
    assert!(
        checks
            .iter()
            .any(|c| c["name"] == "Signed in as" && c["state"] == "ok")
    );
    assert!(
        h.fake.requests("POST", "/_bulk").is_empty(),
        "the test wrote something"
    );
}

#[tokio::test]
async fn the_connection_test_names_what_is_wrong() {
    type Case = (&'static str, Kind, Box<dyn Fn(&Fake)>);
    let cases: Vec<Case> = vec![
        (
            "401",
            Kind::Unauthorized,
            Box::new(|f| f.with(|s| s.basic = Some(("a".into(), "b".into())))),
        ),
        (
            "403",
            Kind::Forbidden,
            Box::new(|f| {
                f.with(|s| {
                    s.deny.insert("root".into());
                })
            }),
        ),
        (
            "html",
            Kind::NotOpensearch,
            Box::new(|f| f.inject("/", 1, Effect::Html)),
        ),
        (
            "bad json",
            Kind::NotOpensearch,
            Box::new(|f| f.inject("/", 1, Effect::BadJson)),
        ),
        (
            "elasticsearch",
            Kind::NotOpensearch,
            Box::new(|f| f.with(|s| s.distribution.clear())),
        ),
        (
            "old",
            Kind::VersionTooOld,
            Box::new(|f| f.with(|s| s.version = "1.3.14".into())),
        ),
        (
            "429",
            Kind::RateLimited,
            Box::new(|f| f.inject("/", 1, Effect::Status(429))),
        ),
        (
            "503",
            Kind::ServerError,
            Box::new(|f| f.inject("/", 1, Effect::Status(503))),
        ),
        (
            "404",
            Kind::NotFound,
            Box::new(|f| f.inject("/", 1, Effect::Status(404))),
        ),
        (
            "giant",
            Kind::TooLarge,
            Box::new(|f| f.inject("/", 1, Effect::Giant(3 << 20))),
        ),
        (
            "redirect",
            Kind::Redirect,
            Box::new(|f| f.inject("/", 1, Effect::Redirect)),
        ),
    ];
    for (name, kind, set_up) in cases {
        let h = configured().await;
        set_up(&h.fake);
        let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
        assert_eq!(report["ok"], false, "{name}");
        let failure = &report["failure"];
        let want = serde_json::to_value(kind).unwrap();
        assert_eq!(failure["kind"], want, "{name}: {report}");
        assert!(!failure["hint"].as_str().unwrap().is_empty(), "{name}");
        if name == "redirect" {
            // Not followed: one request, and the target was never asked.
            assert_eq!(h.fake.all_requests(), 1);
        }
        if name == "html" {
            assert!(
                !report.to_string().contains("Sign in"),
                "the page was echoed"
            );
        }
        if name == "403" {
            assert!(
                failure["hint"]
                    .as_str()
                    .unwrap()
                    .contains("cluster:monitor/main")
            );
        }
    }
}

#[tokio::test]
async fn a_slow_cluster_is_a_timeout_and_a_closed_port_is_a_refusal() {
    let h = configured().await;
    let mut tuning = fast();
    tuning.request_timeout = Duration::from_millis(300);
    h.app.shipping.set_tuning(tuning);
    h.fake.inject("/", 1, Effect::Delay(Duration::from_secs(5)));
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["failure"]["kind"], "timeout", "{report}");
    configure(&h, |s| s.url = nothing_listens()).await;
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["failure"]["kind"], "refused", "{report}");
}

#[tokio::test]
async fn a_name_that_does_not_exist_is_a_dns_failure() {
    let h = configured().await;
    configure(&h, |s| {
        s.url = "https://flowgrid-no-such-host.invalid:9200".into()
    })
    .await;
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["failure"]["kind"], "dns", "{report}");
}

#[tokio::test]
async fn a_private_ca_is_trusted_only_when_pasted_and_the_wrong_one_is_not() {
    let ca = TestCa::new(&["127.0.0.1"]).unwrap();
    let other = TestCa::new(&["127.0.0.1"]).unwrap();
    let h = harness().await;
    let fake = Fake::start_tls(&ca).await;
    configure(&h, |s| s.url = fake.url.clone()).await;
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["failure"]["kind"], "tls", "{report}");
    assert!(report["failure"]["hint"].as_str().unwrap().contains("CA"));
    assert_eq!(report["tls"], "failed");
    // The wrong CA: still not trusted.
    let (code, _) = post(&h, "/api/v1/shipping/settings", json!({"ca_pem": other.ca})).await;
    assert_eq!(code, 200);
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["failure"]["kind"], "tls");
    // The right one.
    let (code, _) = post(&h, "/api/v1/shipping/settings", json!({"ca_pem": ca.ca})).await;
    assert_eq!(code, 200);
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["tls"], "certificate trusted");
    // And a private key pasted by mistake is refused and kept nowhere.
    let (code, body) = post(&h, "/api/v1/shipping/settings", json!({"ca_pem": ca.key})).await;
    assert_eq!(code, 400, "{body}");
    assert!(!db_bytes(&h).windows(11).any(|w| w == b"PRIVATE KEY"));
}

/// An address of this host that is not loopback, which no proxy rule skips.
fn host_address() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback()).then_some(ip)
}

/// A proxy that tunnels `CONNECT` and writes down where to.
async fn proxy() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                return;
            };
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = client.read(&mut buf).await?;
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let mut words = head.split_whitespace();
                let (method, target) = (words.next(), words.next().unwrap_or_default());
                log.lock().unwrap().push(target.to_owned());
                if method != Some("CONNECT") {
                    return anyhow::Ok(());
                }
                let mut server = tokio::net::TcpStream::connect(target).await?;
                client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
                tokio::io::copy_bidirectional(&mut client, &mut server).await?;
                Ok(())
            });
        }
    });
    (url, seen)
}

#[tokio::test]
async fn the_proxy_variables_are_honoured_except_for_loopback() {
    // The child process: connect to the address it was given, with the proxy in its environment.
    if let Ok(url) = std::env::var("FLOWGRID_PROXY_CHILD") {
        let ca = std::env::var("FLOWGRID_PROXY_CA")
            .map(|p| std::fs::read_to_string(p).unwrap())
            .unwrap_or_default();
        let conn =
            super::client::Conn::new(&url, &ca, &super::config::Auth::None, &fast()).unwrap();
        let reply = conn
            .call(reqwest::Method::GET, &[], &[], None)
            .await
            .unwrap();
        assert_eq!(reply.status, 200);
        return;
    }
    let Some(ip) = host_address() else {
        eprintln!("no non-loopback address on this host: proxy test skipped");
        return;
    };
    let ca = TestCa::new(&[&ip.to_string(), "127.0.0.1"]).unwrap();
    let fake = Fake::start_on(
        "0.0.0.0:0".parse().unwrap(),
        Some((ca.cert.clone(), ca.key.clone())),
    )
    .await;
    let port = fake.addr.port();
    let (proxy_url, seen) = proxy().await;
    let ca_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(format!("proxy-ca-{}.pem", std::process::id()));
    std::fs::create_dir_all(ca_path.parent().unwrap()).unwrap();
    std::fs::write(&ca_path, &ca.ca).unwrap();
    let run = |url: String| {
        let proxy_url = proxy_url.clone();
        let ca_path = ca_path.clone();
        async move {
            tokio::task::spawn_blocking(move || {
                // nosemgrep: rust.lang.security.current-exe.current-exe -- a test runs its own binary again as the child; no security decision rests on the path
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "server::shipper::tests_setup::the_proxy_variables_are_honoured_except_for_loopback"])
                    .env("FLOWGRID_PROXY_CHILD", url)
                    .env("FLOWGRID_PROXY_CA", ca_path)
                    .env("HTTPS_PROXY", &proxy_url)
                    .env("https_proxy", &proxy_url)
                    .env("NO_PROXY", "")
                    .env("no_proxy", "")
                    .output()
                    .unwrap()
            })
            .await
            .unwrap()
        }
    };
    let out = run(format!("https://{ip}:{port}")).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [format!("{ip}:{port}")],
        "the proxy was not used"
    );
    seen.lock().unwrap().clear();
    let out = run(format!("https://127.0.0.1:{port}")).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "a loopback cluster was sent through the proxy"
    );
    std::fs::remove_file(ca_path).unwrap();
}

// ---------------------------------------------------------------------------------------
// Settings

#[tokio::test]
async fn settings_are_checked_and_a_refused_form_changes_nothing() {
    let h = harness().await;
    let (code, view) = get(&h, "/api/v1/shipping").await;
    assert_eq!(code, 200);
    assert_eq!(view["settings"]["enabled"], false);
    assert_eq!(view["settings"]["rotation"], "daily");
    assert_eq!(view["settings"]["ship_step_logs"], false, "off by default");
    assert_eq!(view["status"]["state"], "off");
    for bad in [
        json!({"url": "http://example.com"}),
        json!({"url": "https://u:p@example.com"}),
        json!({"url": "https://example.com/a/../b"}),
        json!({"url": "https://example.com?x=1"}),
        json!({"index_prefix": "Bad Prefix"}),
        json!({"index_prefix": "a/b"}),
        json!({"index_prefix": "-x"}),
        json!({"index_prefix": "x".repeat(101)}),
        json!({"rotation": "hourly"}),
        json!({"instance": "has space"}),
        json!({"batch_documents": 0}),
        json!({"batch_documents": 5001}),
        json!({"batch_bytes": 10}),
        json!({"flush_seconds": 0}),
        json!({"index_shards": 21}),
        json!({"index_replicas": 6}),
        json!({"retention_days": 0}),
        json!({"dashboards_url": "http://dash.example"}),
        json!({"auth_kind": "kerberos"}),
        json!({"secret": "x\r\ny"}),
        json!({"unknown_field": 1}),
        // One bad field spoils the whole form.
        json!({"instance": "fine", "index_prefix": "NOT FINE"}),
    ] {
        let (code, _) = post(&h, "/api/v1/shipping/settings", bad.clone()).await;
        assert!(code == 400 || code == 422, "{bad}: {code}");
    }
    let (_, after) = get(&h, "/api/v1/shipping").await;
    assert_eq!(after["settings"], view["settings"]);
    let (code, saved) = post(&h, "/api/v1/shipping/settings", json!({"url": "https://os.example:9200/base/", "rotation": "monthly", "index_prefix": "acme-ci", "instance": "ci-1", "ship_audit_events": true})).await;
    assert_eq!(code, 200);
    assert_eq!(saved["settings"]["url"], "https://os.example:9200/base");
    assert_eq!(
        (
            saved["settings"]["rotation"].as_str(),
            saved["settings"]["ship_audit_events"].as_bool()
        ),
        (Some("monthly"), Some(true))
    );
    // The example index name follows the setting.
    let name = saved["samples"]["audit"]["index"].as_str().unwrap();
    assert_eq!(name, index_name("acme-ci", Rotation::Monthly, now()));
}

#[tokio::test]
async fn a_secret_is_sealed_never_shown_and_never_written_anywhere_readable() {
    let h = harness().await;
    let secret = "S3cr3t-Passw0rd!-xyz";
    let (_sink, _guard) = capture();
    let (code, view) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "basic", "username": "writer", "secret": secret}),
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(view["settings"]["secret_set"], true);
    assert_eq!(
        view["settings"]["secret_hint"], "",
        "no part of a password is shown"
    );
    let (_, again) = get(&h, "/api/v1/shipping").await;
    let (_, audit) = get(&h, "/api/v1/audit").await;
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT actor_name || action || note FROM audit_entries")
            .fetch_all(&h.app.db)
            .await
            .unwrap();
    for text in [
        view.to_string(),
        again.to_string(),
        audit.to_string(),
        rows.join("\n"),
    ] {
        assert!(!text.contains(secret) && !text.contains("S3cr3t"), "{text}");
    }
    assert!(
        rows.iter()
            .any(|r| r.contains("log_shipping.settings_changed") && r.contains("password or key"))
    );
    // Sealed in the database: no plaintext in the file, and it opens only with the key.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&h.app.db)
        .await
        .unwrap();
    assert!(!contains(&db_bytes(&h), secret));
    let s = shipping::load(&h.app.store, &Access::system())
        .await
        .unwrap();
    let sealed = s.sealed_secret.unwrap();
    assert_eq!(
        h.app.key.open(super::SECRET_PURPOSE, &sealed).unwrap(),
        secret.as_bytes()
    );
    assert!(h.app.key.open("another purpose", &sealed).is_err());
    // An API key shows its last two characters, at most.
    let (_, view) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "api_key", "secret": "key-0123456789ab"}),
    )
    .await;
    assert_eq!(view["settings"]["secret_hint"], "ab");
    assert!(!view.to_string().contains("key-0123456789"));
    // Another way of signing in does not inherit the old secret, and "none" drops it.
    let (_, view) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "basic", "username": "w"}),
    )
    .await;
    assert_eq!(view["settings"]["secret_set"], false);
    let (_, view) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "api_key", "secret": "k-abcdef"}),
    )
    .await;
    let (_, view2) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "none"}),
    )
    .await;
    assert_eq!(
        (
            view["settings"]["secret_set"].as_bool(),
            view2["settings"]["secret_set"].as_bool()
        ),
        (Some(true), Some(false))
    );
}

#[tokio::test]
async fn errors_shown_never_hold_a_password_a_header_or_a_request_body() {
    let h = configured().await;
    let password = "Wr0ng-Passw0rd!-123";
    let (_, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"auth_kind": "basic", "username": "writer", "secret": password}),
    )
    .await;
    h.fake.with(|s| {
        s.basic = Some(("writer".into(), "the-real-one".into()));
        s.echo_in_errors = true;
    });
    let (_sink, _guard) = capture();
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    let shown = report.to_string();
    assert_eq!(report["failure"]["kind"], "unauthorized", "{shown}");
    use base64::Engine;
    let token = base64::engine::general_purpose::STANDARD.encode(format!("writer:{password}"));
    for leak in [password, token.as_str()] {
        assert!(!shown.contains(leak), "{leak} in {shown}");
    }
    // A bulk error never quotes the log lines it carried.
    h.fake.with(|s| s.basic = None);
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, b"SENSITIVE-BUILD-OUTPUT token=abc123\n");
    turn_on(&h, true).await;
    h.fake.inject("/_bulk", usize::MAX, Effect::Status(400));
    let stuck = tokio::time::timeout(Duration::from_millis(400), drain(&h.app)).await;
    assert!(stuck.is_err());
    let error = serde_json::to_string(&h.app.shipping.stats().last_error).unwrap();
    assert!(error.contains("bad_request"), "{error}");
    assert!(
        !error.contains("SENSITIVE") && !error.contains("abc123"),
        "{error}"
    );
    let (_, view) = get(&h, "/api/v1/shipping").await;
    assert!(!view.to_string().contains("SENSITIVE"));
}

#[tokio::test]
async fn credentials_for_one_step_are_used_once_and_kept_nowhere() {
    let h = configured().await;
    let once = "Once-Passw0rd!-qwerty";
    h.fake
        .with(|s| s.basic = Some(("setup-admin".into(), once.into())));
    let (sink, _guard) = capture();
    // Without them the step is refused, with them it works.
    let (_, none) = post(&h, "/api/v1/shipping/template", json!({})).await;
    assert_eq!(none["outcome"], "failed");
    assert_eq!(none["failure"]["kind"], "unauthorized");
    let (_, done) = post(&h, "/api/v1/shipping/template", basic("setup-admin", once)).await;
    assert_eq!(done["outcome"], "created", "{done}");
    // A wrong password is a failure that does not say what was typed.
    let (_, wrong) = post(
        &h,
        "/api/v1/shipping/template",
        basic("setup-admin", "typed-wrong-one"),
    )
    .await;
    assert!(!wrong.to_string().contains("typed-wrong-one"));
    // Nowhere afterwards.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&h.app.db)
        .await
        .unwrap();
    let s = shipping::load(&h.app.store, &Access::system())
        .await
        .unwrap();
    assert!(s.sealed_secret.is_none() && s.username.is_empty());
    use base64::Engine;
    let token = base64::engine::general_purpose::STANDARD.encode(format!("setup-admin:{once}"));
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT actor_name || action || note FROM audit_entries")
            .fetch_all(&h.app.db)
            .await
            .unwrap();
    let all = [
        db_bytes(&h),
        rows.join("\n").into_bytes(),
        sink.text().into_bytes(),
    ]
    .concat();
    for leak in [once, "setup-admin", token.as_str()] {
        assert!(!contains(&all, leak), "{leak} was written down");
    }
    assert!(
        rows.iter()
            .any(|r| r.contains("credentials for this step only"))
    );
    // The cluster did get them, once per request.
    assert!(h.fake.requests("PUT", "/_index_template").iter().all(|r| {
        r.authorization
            .as_deref()
            .is_some_and(|a| a.starts_with("Basic "))
    }));
    // Not valid credentials at all.
    let (code, _) = post(
        &h,
        "/api/v1/shipping/template",
        json!({"credentials": {"kind": "basic", "username": "a:b", "password": "x"}}),
    )
    .await;
    assert_eq!(code, 400);
}

// ---------------------------------------------------------------------------------------
// The template

#[tokio::test]
async fn the_previewed_template_is_the_one_that_is_sent_byte_for_byte() {
    let h = configured().await;
    let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
    assert_eq!(seen["reachable"], true);
    assert_eq!(seen["template"]["state"], "missing");
    let body = seen["template"]["plan"]["body"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, done) = post(&h, "/api/v1/shipping/template", json!({})).await;
    assert_eq!(done["outcome"], "created");
    let puts = h.fake.requests("PUT", "/_index_template/flowgrid");
    assert_eq!(puts.len(), 1);
    assert_eq!(puts[0].body, body.as_bytes());
    // What it says.
    let t: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(t["index_patterns"], json!(["flowgrid-2*"]));
    assert_eq!(t["_meta"], json!({"managed_by": "flowgrid", "version": 1}));
    let p = &t["template"]["mappings"]["properties"];
    assert_eq!(p["@timestamp"]["type"], "date");
    for long in [
        "run_id",
        "run_number",
        "step_index",
        "project_id",
        "line_offset",
    ] {
        assert_eq!(p[long]["type"], "long", "{long}");
    }
    for keyword in [
        "event_type",
        "instance",
        "project_name",
        "actor",
        "action",
        "state",
        "branch",
        "commit_sha",
        "runner_name",
    ] {
        assert_eq!(p[keyword]["type"], "keyword", "{keyword}");
    }
    assert_eq!(p["line"]["type"], "text");
    assert_eq!(p["line"]["fields"]["keyword"]["ignore_above"], 512);
    assert_eq!(
        t["template"]["settings"]["index"],
        json!({"number_of_shards": "1", "number_of_replicas": "1", "refresh_interval": "5s"})
    );
    // With no cluster to read, the same call still shows what would be sent for a new one.
    configure(&h, |s| s.url = nothing_listens()).await;
    let (_, offline) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
    assert_eq!(
        (
            offline["reachable"].as_bool(),
            offline["template"]["state"].as_str()
        ),
        (Some(false), Some("unknown"))
    );
    assert_eq!(offline["template"]["plan"]["body"].as_str().unwrap(), body);
    assert_eq!(offline["failure"]["kind"], "refused");
}

#[tokio::test]
async fn creating_and_updating_the_template_is_idempotent_and_the_version_moves_only_on_change() {
    let h = configured().await;
    h.fake.with(|s| {
        s.indices.insert(
            "flowgrid-2020.01.01".into(),
            [("keep".to_owned(), json!({"a": 1}))].into(),
        );
    });
    let puts = || h.fake.requests("PUT", "/_index_template").len();
    let (_, a) = post(&h, "/api/v1/shipping/template", json!({})).await;
    assert_eq!(
        (a["outcome"].as_str(), a["plan"]["version"].as_i64()),
        (Some("created"), Some(1))
    );
    // Pressed again: nothing sent.
    let (_, b) = post(&h, "/api/v1/shipping/template", json!({})).await;
    assert_eq!(b["outcome"], "unchanged");
    assert_eq!(puts(), 1);
    // The cluster's own normalisation of what was sent does not look like a change.
    let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
    assert_eq!(seen["template"]["state"], "up_to_date");
    // A setting changes: it is reported, and not applied until it is asked for.
    configure(&h, |s| s.replicas = 2).await;
    let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
    assert_eq!(seen["template"]["state"], "outdated");
    let paths: Vec<_> = seen["template"]["plan"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        paths.iter().any(|p| p.ends_with("number_of_replicas")),
        "{paths:?}"
    );
    assert!(paths.iter().any(|p| p.ends_with("version")), "{paths:?}");
    let (_, c) = post(&h, "/api/v1/shipping/template", json!({})).await;
    assert_eq!(c["outcome"], "needs_update");
    assert_eq!(puts(), 1);
    let (_, d) = post(&h, "/api/v1/shipping/template", json!({"update": true})).await;
    assert_eq!(
        (d["outcome"].as_str(), d["plan"]["version"].as_i64()),
        (Some("updated"), Some(2))
    );
    let (_, e) = post(&h, "/api/v1/shipping/template", json!({"update": true})).await;
    assert_eq!(e["outcome"], "unchanged");
    assert_eq!(puts(), 2);
    let stored = h.fake.with(|s| s.templates["flowgrid"].clone());
    assert_eq!(stored["_meta"]["version"], 2);
    assert_eq!(
        stored["template"]["settings"]["index"]["number_of_replicas"],
        "2"
    );
    // No index was touched.
    assert_eq!(h.fake.with(|s| s.indices.len()), 1);
    assert_eq!(h.fake.doc_count(), 1);
}

#[tokio::test]
async fn a_template_someone_else_made_is_reported_and_not_overwritten_without_update() {
    let h = configured().await;
    let theirs = json!({"index_patterns": ["flowgrid-*"], "priority": 5, "template": {"settings": {"index": {"number_of_shards": "9"}}}, "composed_of": []});
    h.fake.with(|s| {
        s.templates.insert("flowgrid".into(), theirs.clone());
    });
    let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
    assert_eq!(seen["template"]["state"], "foreign");
    let (_, done) = post(&h, "/api/v1/shipping/template", json!({})).await;
    assert_eq!(
        (done["outcome"].as_str(), done["plan"]["foreign"].as_bool()),
        (Some("needs_update"), Some(true))
    );
    assert_eq!(h.fake.with(|s| s.templates["flowgrid"].clone()), theirs);
    assert!(h.fake.requests("PUT", "/_index_template").is_empty());
    let (_, done) = post(&h, "/api/v1/shipping/template", json!({"update": true})).await;
    assert_eq!(done["outcome"], "updated");
    assert_eq!(
        h.fake
            .with(|s| s.templates["flowgrid"]["_meta"]["managed_by"].clone()),
        "flowgrid"
    );
}

#[tokio::test]
async fn a_template_that_needs_a_permission_the_user_lacks_says_which() {
    let h = configured().await;
    h.fake.with(|s| {
        s.deny.insert("template_put".into());
    });
    let (_, done) = post(&h, "/api/v1/shipping/template", json!({})).await;
    assert_eq!(done["outcome"], "failed");
    assert_eq!(done["failure"]["kind"], "forbidden");
    assert!(
        done["failure"]["hint"]
            .as_str()
            .unwrap()
            .contains("indices:admin/index_template/put")
    );
}

// ---------------------------------------------------------------------------------------
// Retention

#[tokio::test]
async fn the_retention_policy_needs_a_confirmation_and_counts_from_the_index_creation() {
    for (rotation, period) in [
        (Rotation::Daily, 1),
        (Rotation::Monthly, 31),
        (Rotation::Yearly, 366),
    ] {
        let h = configured().await;
        configure(&h, |s| {
            s.rotation = rotation;
            s.retention_days = 30;
        })
        .await;
        let (code, _) = post(&h, "/api/v1/shipping/retention", json!({})).await;
        assert_eq!(code, 400, "no confirmation");
        assert!(h.fake.requests("PUT", "/_plugins").is_empty());
        let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
        let plan = &seen["retention"]["plan"];
        assert_eq!(
            (
                plan["keep_min_days"].as_i64(),
                plan["keep_max_days"].as_i64()
            ),
            (Some(30), Some(30 + period))
        );
        let (_, done) = post(&h, "/api/v1/shipping/retention", json!({"confirm": true})).await;
        assert_eq!(done["outcome"], "created", "{done}");
        let puts = h
            .fake
            .requests("PUT", "/_plugins/_ism/policies/flowgrid-retention");
        assert_eq!(puts.len(), 1);
        assert_eq!(
            puts[0].body,
            plan["body"].as_str().unwrap().as_bytes(),
            "the preview is the body"
        );
        let body: Value = serde_json::from_slice(&puts[0].body).unwrap();
        let age = format!("{}d", 30 + period);
        assert_eq!(
            body["policy"]["states"][0]["transitions"][0]["conditions"]["min_index_age"],
            age.as_str()
        );
        assert_eq!(
            body["policy"]["states"][1]["actions"][0],
            json!({"delete": {}})
        );
        assert_eq!(
            body["policy"]["ism_template"][0]["index_patterns"],
            json!(["flowgrid-2*"])
        );
        assert!(
            body["policy"]["description"]
                .as_str()
                .unwrap()
                .contains(&format!(
                    "at least 30 days and at most {} days",
                    30 + period
                ))
        );
        // Again: nothing.
        let (_, again) = post(&h, "/api/v1/shipping/retention", json!({"confirm": true})).await;
        assert_eq!(again["outcome"], "unchanged");
        // The rotation changes: the policy is offered an update, with the new range.
        let other = if rotation == Rotation::Yearly {
            Rotation::Daily
        } else {
            Rotation::Yearly
        };
        configure(&h, |s| s.rotation = other).await;
        let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
        assert_eq!(seen["retention"]["state"], "outdated");
        let (_, held) = post(&h, "/api/v1/shipping/retention", json!({"confirm": true})).await;
        assert_eq!(held["outcome"], "needs_update");
        let (_, updated) = post(
            &h,
            "/api/v1/shipping/retention",
            json!({"confirm": true, "update": true}),
        )
        .await;
        assert_eq!(updated["outcome"], "updated", "{updated}");
        let puts = h
            .fake
            .requests("PUT", "/_plugins/_ism/policies/flowgrid-retention");
        assert!(
            puts[1].query.contains("if_seq_no=") && puts[1].query.contains("if_primary_term="),
            "{}",
            puts[1].query
        );
        let want = 30 + other.period_days();
        assert!(
            String::from_utf8_lossy(&puts[1].body)
                .contains(&format!("\"min_index_age\": \"{want}d\""))
        );
    }
}

#[tokio::test]
async fn a_cluster_without_index_state_management_says_so() {
    let h = configured().await;
    h.fake.with(|s| s.ism = false);
    let (_, done) = post(&h, "/api/v1/shipping/retention", json!({"confirm": true})).await;
    assert_eq!(done["outcome"], "failed");
    assert_eq!(done["failure"]["kind"], "plugin_missing");
    let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
    assert_eq!(seen["retention"]["state"], "unknown");
}

#[test]
fn the_retention_range_is_the_asked_age_plus_one_period() {
    let mut s = super::tests::settings_for("p");
    for (rotation, add) in [
        (Rotation::Daily, 1),
        (Rotation::Monthly, 31),
        (Rotation::Yearly, 366),
    ] {
        s.rotation = rotation;
        for days in [1, 30, 90, 3650] {
            s.retention_days = days;
            assert_eq!(setup::policy_age_days(&s), days + add);
            let body = setup::policy_body(&s);
            assert_eq!(
                body["policy"]["states"][0]["transitions"][0]["conditions"]["min_index_age"],
                format!("{}d", days + add)
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// The first index and the test event

#[tokio::test]
async fn the_first_index_is_made_once_under_the_chosen_rotation() {
    for rotation in [Rotation::Daily, Rotation::Monthly, Rotation::Yearly] {
        let h = configured().await;
        configure(&h, |s| s.rotation = rotation).await;
        let name = index_name("flowgrid", rotation, now());
        let (_, a) = post(&h, "/api/v1/shipping/index", json!({})).await;
        assert_eq!(
            (a["outcome"].as_str(), a["index"].as_str()),
            (Some("created"), Some(name.as_str()))
        );
        let (_, b) = post(&h, "/api/v1/shipping/index", json!({})).await;
        assert_eq!(b["outcome"], "exists");
        assert_eq!(
            h.fake
                .with(|s| s.indices.keys().cloned().collect::<Vec<_>>()),
            std::slice::from_ref(&name)
        );
        let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
        assert_eq!(
            (
                seen["index"]["name"].as_str(),
                seen["index"]["exists"].as_bool()
            ),
            (Some(name.as_str()), Some(true))
        );
    }
}

#[tokio::test]
async fn a_test_event_is_found_and_removing_it_deletes_only_that_document() {
    let h = configured().await;
    let index = index_name("flowgrid", Rotation::Daily, now());
    h.fake.with(|s| {
        s.indices
            .entry(index.clone())
            .or_default()
            .insert("somebody-elses".into(), json!({"keep": true}));
    });
    let (_, sent) = post(&h, "/api/v1/shipping/test-event", json!({})).await;
    assert_eq!(sent["outcome"], "found", "{sent}");
    let id = sent["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("flowgrid-test-") && id.len() > 30);
    assert!(sent["found_after"].as_f64().unwrap() < 5.0);
    let doc = h.fake.with(|s| s.indices[&index][&id].clone());
    assert!(doc["line"].as_str().unwrap().contains("test event"));
    assert_eq!(doc["event_type"], "test_event");
    // The wrong id deletes nothing.
    let (_, wrong) = post(
        &h,
        "/api/v1/shipping/test-event/remove",
        json!({"id": "somebody-elses"}),
    )
    .await;
    assert_eq!(wrong["outcome"], "unknown");
    assert_eq!(h.fake.doc_count(), 2);
    let (_, gone) = post(&h, "/api/v1/shipping/test-event/remove", json!({"id": id})).await;
    assert_eq!(gone["outcome"], "removed");
    assert_eq!(
        h.fake.docs().into_iter().map(|d| d.1).collect::<Vec<_>>(),
        ["somebody-elses"]
    );
    let (_, twice) = post(&h, "/api/v1/shipping/test-event/remove", json!({"id": id})).await;
    assert_eq!(twice["outcome"], "unknown");
    // A writer that cannot search still gets its event written, and is told it was not verified.
    h.fake.with(|s| {
        s.deny.insert("search".into());
    });
    let (_, sent) = post(&h, "/api/v1/shipping/test-event", json!({})).await;
    assert_eq!(sent["outcome"], "sent_not_verified");
    assert_eq!(sent["failure"]["kind"], "forbidden");
}

#[tokio::test]
async fn the_cluster_asking_for_smaller_batches_is_obeyed() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(
        &h.app,
        r,
        1,
        &(0..300)
            .flat_map(|i| format!("a line of text, number {i}\n").into_bytes())
            .collect::<Vec<_>>(),
    );
    turn_on(&h, true).await;
    h.fake.with(|s| s.max_body = Some(20_000));
    drain(&h.app).await;
    assert_eq!(of_type(&h.fake, "step_log").len(), 300);
    assert_eq!(
        shipping::load(&h.app.store, &Access::system())
            .await
            .unwrap()
            .documents_skipped,
        0
    );
}

// ---------------------------------------------------------------------------------------
// Switches, audit and the view

#[tokio::test]
async fn shipping_is_turned_on_only_when_it_can_work_and_every_change_is_audited() {
    let h = harness().await;
    let (code, _) = post(&h, "/api/v1/shipping/switch", json!({"enabled": true})).await;
    assert_eq!(code, 400, "no address");
    post(&h, "/api/v1/shipping/settings", json!({"url": h.fake.url})).await;
    let (code, _) = post(&h, "/api/v1/shipping/switch", json!({"enabled": true})).await;
    assert_eq!(code, 400, "nothing chosen");
    let (code, _) = post(&h, "/api/v1/shipping/settings", json!({"ship_run_events": true, "ship_audit_events": true, "ship_step_logs": true, "batch_documents": 100, "gzip": true, "ship_existing": true, "dashboards_url": "https://dash.example/app/discover"})).await;
    assert_eq!(code, 200);
    let (code, view) = post(&h, "/api/v1/shipping/switch", json!({"enabled": true})).await;
    assert_eq!((code, view["status"]["state"].as_str()), (200, Some("on")));
    let (_, view) = post(&h, "/api/v1/shipping/switch", json!({"paused": true})).await;
    assert_eq!(view["status"]["state"], "paused");
    let (_, view) = post(&h, "/api/v1/shipping/switch", json!({"paused": false})).await;
    assert_eq!(view["status"]["state"], "on");
    let (_, view) = post(&h, "/api/v1/shipping/switch", json!({"enabled": false})).await;
    assert_eq!(view["status"]["state"], "off");
    // Every button, once.
    post(&h, "/api/v1/shipping/test", json!({})).await;
    post(&h, "/api/v1/shipping/template", json!({})).await;
    post(&h, "/api/v1/shipping/retention", json!({"confirm": true})).await;
    post(&h, "/api/v1/shipping/index", json!({})).await;
    let (_, sent) = post(&h, "/api/v1/shipping/test-event", json!({})).await;
    post(
        &h,
        "/api/v1/shipping/test-event/remove",
        json!({"id": sent["id"]}),
    )
    .await;
    post(&h, "/api/v1/shipping/reset", json!({"confirm": true})).await;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT action, note FROM audit_entries WHERE action LIKE 'log_shipping.%' ORDER BY id",
    )
    .fetch_all(&h.app.db)
    .await
    .unwrap();
    let actions: std::collections::BTreeSet<_> = rows.iter().map(|r| r.0.as_str()).collect();
    for want in [
        "log_shipping.settings_changed",
        "log_shipping.switched",
        "log_shipping.tested",
        "log_shipping.template_installed",
        "log_shipping.retention_set",
        "log_shipping.index_created",
        "log_shipping.test_event_sent",
        "log_shipping.test_event_removed",
        "log_shipping.reset",
    ] {
        assert!(actions.contains(want), "{want} in {actions:?}");
    }
    let switches: Vec<&str> = rows
        .iter()
        .filter(|r| r.0 == "log_shipping.switched")
        .map(|r| r.1.as_str())
        .collect();
    assert_eq!(switches, ["on", "paused", "resumed", "off"]);
    let actor: String = sqlx::query_scalar(
        "SELECT actor_name FROM audit_entries WHERE action = 'log_shipping.reset'",
    )
    .fetch_one(&h.app.db)
    .await
    .unwrap();
    assert_eq!(actor, "admin");
}

#[tokio::test]
async fn the_view_shows_progress_lag_and_a_sample_of_each_kind() {
    let h = harness().await;
    let p = project(&h.app).await;
    let r = run(&h.app, p, now(), "running", 2).await;
    log(&h.app, r, 1, b"a line\nanother line\n");
    turn_on(&h, true).await;
    let (_, before) = get(&h, "/api/v1/shipping").await;
    assert_eq!(before["status"]["state"], "on");
    assert_eq!(before["status"]["pending_log_bytes"], 20);
    assert!(before["status"]["pending_events"].as_i64().unwrap() >= 1);
    drain(&h.app).await;
    let (_, after) = get(&h, "/api/v1/shipping").await;
    assert_eq!(after["status"]["pending_log_bytes"], 0);
    assert_eq!(after["status"]["pending_events"], 0);
    // The shipper asks the cluster who it is, once, for the status page.
    assert_eq!(after["status"]["cluster"], "fake-cluster 2.19.1");
    assert_eq!(after["status"]["documents_shipped"], 3);
    assert!(after["status"]["last_success_at"].is_i64());
    assert_eq!(
        after["status"]["current_index"],
        index_name("flowgrid", Rotation::Daily, now())
    );
    for kind in ["step_log", "audit", "run_event"] {
        let sample = &after["samples"][kind];
        assert!(
            sample["id"].as_str().unwrap().starts_with("flowgrid-"),
            "{kind}"
        );
        assert!(sample["document"]["@timestamp"].is_string());
    }
    // The sample is made by the code that makes the real documents: same fields.
    let real = &of_type(&h.fake, "step_log")[0].2;
    let keys = |v: &Value| {
        v.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(keys(real), keys(&after["samples"]["step_log"]["document"]));
}

#[tokio::test]
async fn the_page_routes_serve_the_ui_to_anyone_and_the_api_to_admins_only() {
    let h = harness().await;
    for path in ["/mgmt/logs/shipping", "/mgmt/logs/shipping/setup"] {
        let response = router(h.app.clone())
            .oneshot(page(path, "").unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "{path}");
    }
    let response = router(h.app.clone())
        .oneshot(page("/api/v1/shipping", "").unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
}
