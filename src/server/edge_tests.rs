//! The edge of the server: the client behind a proxy, the deadline of a body, the room for
//! requests and streams, and the header that pins a browser to https.

use super::tests::{form, page, test_app};
use super::*;
use axum::body::Body;
use axum::extract::ConnectInfo;
use tower::ServiceExt;

/// A request body that sends one byte and then nothing, as a slow client does.
fn stalled() -> Body {
    Body::from_stream(futures_util::stream::unfold(0, |n| async move {
        if n == 0 {
            Some((Ok::<_, std::io::Error>(axum::body::Bytes::from("{")), 1))
        } else {
            std::future::pending().await
        }
    }))
}

fn only(app: &mut App) -> &mut Inner {
    Arc::get_mut(app).expect("the test holds the only reference")
}

async fn within(secs: u64, work: impl std::future::Future<Output = Response>) -> Response {
    tokio::time::timeout(Duration::from_secs(secs), work)
        .await
        .expect("the server did not answer in time")
}

#[tokio::test]
async fn a_body_that_is_too_slow_is_let_go_on_every_kind_of_route() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    only(&mut app).limits.body = Duration::from_millis(300);
    // A route that reads its body before it knows who calls (nobody is signed in here),
    // a public one, a webhook and a runner's.
    for (uri, want) in [
        ("/api/v1/logout", Some(StatusCode::REQUEST_TIMEOUT)),
        ("/api/v1/login", None),
        ("/api/v1/hooks/abc", None),
        ("/api/v1/runner/register", None),
    ] {
        let began = std::time::Instant::now();
        let response = within(10, async {
            let request = form(uri, "", stalled()).unwrap();
            router(app.clone()).oneshot(request).await.unwrap()
        })
        .await;
        let code = response.status();
        assert!(began.elapsed() < Duration::from_secs(5), "{uri}");
        match want {
            Some(want) => assert_eq!(code, want, "{uri}"),
            // The handler's own extractor gives up with its own answer: never a success.
            None => assert!(code.is_client_error(), "{uri}: {code}"),
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_body_that_never_comes_is_let_go_whatever_the_method() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    only(&mut app).limits.body = Duration::from_millis(300);
    // Nobody is signed in, and the route reads the body before it asks who calls.
    let mut request = page("/api/v1/me", "")?;
    *request.body_mut() = stalled();
    let answer = within(5, async {
        router(app.clone()).oneshot(request).await.unwrap()
    })
    .await;
    assert_eq!(answer.status(), StatusCode::REQUEST_TIMEOUT);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn callers_not_yet_known_cannot_take_every_place() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    only(&mut app).limits.in_flight = Arc::new(Semaphore::new(3));
    only(&mut app).limits.arriving = Arc::new(Semaphore::new(1));
    let (_, cookie) = access_tests::user(&app, "boss", true).await?;
    let held = tokio::spawn({
        let app = app.clone();
        async move {
            let request = form("/api/v1/login", "", stalled()).unwrap();
            router(app).oneshot(request).await
        }
    });
    while app.limits.in_flight.available_permits() > 2 {
        tokio::task::yield_now().await;
    }
    let ask = async |request| {
        within(5, async {
            router(app.clone()).oneshot(request).await.unwrap()
        })
        .await
        .status()
    };
    // The next one is turned away at once, and takes no place.
    for uri in ["/api/v1/login", "/api/v1/hooks/abc", "/api/v1/logout"] {
        let code = ask(form(uri, "", stalled())?).await;
        assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE, "{uri}");
    }
    // A read is served, and the runner API, which refuses a stranger without waiting for it.
    let code = ask(page("/api/v1/session", &cookie)?).await;
    assert_eq!(code, StatusCode::OK);
    let code = ask(form("/api/v1/runner/claim", "", stalled())?).await;
    assert_ne!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert!(code.is_client_error(), "{code}");
    // When it is done the place is free again.
    held.abort();
    let _ = held.await;
    let login = r#"{"email":"a","password":"b"}"#;
    assert_eq!(
        ask(form("/api/v1/login", "", login)?).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(app.limits.arriving.available_permits(), 1);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_body_in_time_is_not_touched() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let body = r#"{"email":"a","password":"b"}"#;
    let code = router(app.clone())
        .oneshot(form("/api/v1/login", "", body)?)
        .await?
        .status();
    assert_eq!(code, StatusCode::UNAUTHORIZED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_server_answers_busy_at_once_when_it_is_full_and_keeps_its_probes() -> anyhow::Result<()>
{
    let (mut app, dir) = test_app().await?;
    only(&mut app).limits.in_flight = Arc::new(Semaphore::new(1));
    // One request that never finishes its body holds the only place.
    let held = tokio::spawn({
        let app = app.clone();
        async move {
            let request = form("/api/v1/login", "", stalled()).unwrap();
            router(app).oneshot(request).await
        }
    });
    while app.limits.in_flight.available_permits() > 0 {
        tokio::task::yield_now().await;
    }
    let answer = within(5, async {
        router(app.clone())
            .oneshot(page("/api/v1/session", "").unwrap())
            .await
            .unwrap()
    })
    .await;
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.headers()["retry-after"], "1");
    // Liveness is for the load balancer, and it must not be what the flood turns away.
    for probe in ["/healthz", "/readyz"] {
        let answer = router(app.clone())
            .oneshot(page(probe, "").unwrap())
            .await?;
        assert_eq!(answer.status(), StatusCode::OK, "{probe}");
    }
    // When it is done the place is free again.
    held.abort();
    let _ = held.await;
    let answer = router(app.clone())
        .oneshot(page("/api/v1/session", "")?)
        .await?;
    assert_eq!(answer.status(), StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn only_so_many_log_streams_are_open_at_once() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    only(&mut app).limits.streams = Arc::new(Semaphore::new(1));
    let (_, cookie) = access_tests::user(&app, "boss", true).await?;
    fixtures::project_with_id(&app.db, 1, "p", "https://h/r", "", "").await?;
    sqlx::query("INSERT INTO runs (id, project_id, state, created_at) VALUES (1, 1, 'queued', 0)")
        .execute(&app.db)
        .await?;
    let uri = "/api/v1/runs/1/events?signature=queued0&offsets=0";
    let first = router(app.clone()).oneshot(page(uri, &cookie)?).await?;
    assert_eq!(first.status(), StatusCode::OK);
    let second = router(app.clone()).oneshot(page(uri, &cookie)?).await?;
    assert_eq!(second.status(), StatusCode::SERVICE_UNAVAILABLE);
    // The place comes back when the first stream is closed.
    drop(first);
    let third = router(app.clone()).oneshot(page(uri, &cookie)?).await?;
    assert_eq!(third.status(), StatusCode::OK);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A request that comes from `peer`, with the forwarded address a proxy (or a client) wrote.
fn from(peer: &str, forwarded: Option<&str>, email: &str) -> Request {
    // Longer than a password may be: it is counted against the address and never hashed.
    let body = serde_json::json!({"email": email, "password": "x".repeat(300)});
    let mut request = form("/api/v1/login", "", body.to_string()).unwrap();
    if let Some(forwarded) = forwarded {
        request
            .headers_mut()
            .insert("x-forwarded-for", forwarded.parse().unwrap());
    }
    let peer: SocketAddr = format!("{peer}:4000").parse().unwrap();
    request.extensions_mut().insert(ConnectInfo(peer));
    request
}

async fn login_code(app: &App, request: Request) -> anyhow::Result<StatusCode> {
    Ok(router(app.clone()).oneshot(request).await?.status())
}

/// The case of the review: behind a reverse proxy one client's failed logins locked out everyone.
#[tokio::test]
async fn behind_a_trusted_proxy_each_client_has_its_own_failed_logins() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    only(&mut app).trusted_proxies = vec!["10.0.0.0/8".parse().unwrap()];
    let attacker = Some("203.0.113.9");
    for n in 0..50 {
        let code = login_code(&app, from("10.0.0.2", attacker, &format!("u{n}"))).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
    }
    let held = login_code(&app, from("10.0.0.2", attacker, "u51")).await?;
    assert_eq!(held, StatusCode::TOO_MANY_REQUESTS);
    // Another client of the same proxy is not held.
    let other = login_code(&app, from("10.0.0.2", Some("203.0.113.10"), "v1")).await?;
    assert_eq!(other, StatusCode::UNAUTHORIZED);
    // The address is the right-most that is not a proxy: a client that writes its own header
    // gets the one its proxy added after it, and cannot pick a bucket by forging the left.
    let forged = login_code(
        &app,
        from(
            "10.0.0.2",
            Some("203.0.113.10, 203.0.113.9, 10.0.0.7"),
            "w1",
        ),
    )
    .await?;
    assert_eq!(forged, StatusCode::TOO_MANY_REQUESTS);
    // The header from a peer that is not a proxy is not read, so it cannot borrow another
    // client's bucket, or escape its own.
    let spoof = login_code(&app, from("198.51.100.4", attacker, "x1")).await?;
    assert_eq!(spoof, StatusCode::UNAUTHORIZED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// With no proxy trusted, which is how it was, the header is never read: the connection is the
/// client, and a client cannot pick its own address.
#[tokio::test]
async fn without_a_trusted_proxy_the_forwarded_header_is_ignored() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    for n in 0..50 {
        // A different forwarded address every time: still one client.
        let address = format!("203.0.113.{n}");
        let code = login_code(&app, from("198.51.100.4", Some(&address), &format!("u{n}"))).await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
    }
    let held = login_code(&app, from("198.51.100.4", Some("203.0.113.200"), "u51")).await?;
    assert_eq!(held, StatusCode::TOO_MANY_REQUESTS);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_audit_log_names_the_client_not_the_proxy() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    only(&mut app).trusted_proxies = vec!["10.0.0.0/8".parse().unwrap()];
    let body = r#"{"email":"a","password":"b"}"#;
    let mut request = form("/api/v1/login", "", body)?;
    request
        .headers_mut()
        .insert("x-forwarded-for", "203.0.113.9".parse()?);
    request
        .extensions_mut()
        .insert(ConnectInfo("10.0.0.2:4000".parse::<SocketAddr>()?));
    assert_eq!(login_code(&app, request).await?, StatusCode::UNAUTHORIZED);
    let addresses: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT client_address FROM audit_entries WHERE client_address IS NOT NULL",
    )
    .fetch_all(&app.db)
    .await?;
    assert_eq!(addresses, ["203.0.113.9"]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn hsts_is_for_an_instance_reached_over_https() {
    assert!(wants_hsts(true, None));
    assert!(wants_hsts(false, Some("https://ci.example")));
    assert!(wants_hsts(true, Some("http://ci.example")));
    // A plain-http trial, on loopback or not, must not pin a browser to https for a year.
    assert!(!wants_hsts(false, Some("http://127.0.0.1:8080")));
    assert!(!wants_hsts(false, None));
}

#[tokio::test]
async fn the_header_is_sent_when_wanted_and_only_then() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    let header = |app: &App| {
        let app = app.clone();
        async move {
            let response = router(app)
                .oneshot(page("/healthz", "").unwrap())
                .await
                .unwrap();
            response.headers().get("strict-transport-security").cloned()
        }
    };
    assert!(header(&app).await.is_none());
    only(&mut app).hsts = true;
    assert_eq!(
        header(&app).await.as_ref().map(|v| v.as_bytes()),
        Some(&b"max-age=31536000"[..])
    );
    // An answer that is a refusal carries it too: it is for the browser, whatever the answer.
    let refused = router(app.clone())
        .oneshot(page("/api/v1/projects", "")?)
        .await?;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert!(refused.headers().contains_key("strict-transport-security"));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
