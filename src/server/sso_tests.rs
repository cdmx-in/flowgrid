//! Single sign-on, against a fake provider on loopback. Each test asserts the safe behaviour:
//! delete the check it names in `oidc/mod.rs` or `sso.rs` and it fails.

use super::tests::{form, log_in, page, test_app};
use super::*;
use axum::extract::ConnectInfo;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tower::ServiceExt;

#[path = "../../tests/fake_oidc/mod.rs"]
mod fake;

use fake::{CLIENT_ID, Fake, Key, LEAK, Mode, SECRET, Signer, User};

struct Env {
    app: App,
    dir: PathBuf,
    fake: Fake,
    admin: String,
}

impl Env {
    async fn new() -> anyhow::Result<Self> {
        let (app, dir) = test_app().await?;
        let admin = log_in(&app, "").await?;
        // The audit log lists only a few failures of an address. The tests that read reasons
        // out of it make many, and the ones about that limit set it back to five.
        app.sso.set_audited(1000);
        Ok(Env {
            app,
            dir,
            fake: fake::start().await?,
            admin,
        })
    }

    /// Admin API, as the admin.
    async fn admin(&self, uri: &str, body: Value) -> anyhow::Result<(StatusCode, String)> {
        let request = if body.is_null() {
            page(uri, &self.admin)?
        } else {
            form(uri, &self.admin, body.to_string())?
        };
        reply(&self.app, request).await
    }

    fn body(&self, kind: &str) -> Value {
        json!({
            "name": format!("{kind} sso"), "kind": kind, "issuer": self.fake.url,
            "client_id": CLIENT_ID, "client_secret": SECRET, "scopes": "openid email profile",
            "domains": "", "create_users": true, "link_by_email": false, "enabled": true,
            "allowed_groups": "", "admin_groups": "",
        })
    }

    /// A provider that makes users, from a body the test may change first.
    async fn provider(&self, kind: &str, change: impl FnOnce(&mut Value)) -> anyhow::Result<i64> {
        let mut body = self.body(kind);
        change(&mut body);
        let (code, text) = self.admin("/api/v1/sso/providers", body).await?;
        anyhow::ensure!(code == StatusCode::OK, "{code} {text}");
        let id = serde_json::from_str::<Value>(&text)?["id"]
            .as_i64()
            .unwrap_or_default();
        self.fake.edit(|d| {
            d.redirect_uri = format!("https://ci.example/api/auth/oidc/{id}/callback");
            d.post_logout_uri = "https://ci.example/login".into();
        });
        Ok(id)
    }

    /// The provider the fake takes the redirect of, for the sign-in that follows.
    fn register(&self, id: i64) {
        self.fake.edit(|d| {
            d.redirect_uri = format!("https://ci.example/api/auth/oidc/{id}/callback");
        });
    }

    async fn n(&self, sql: &str) -> anyhow::Result<i64> {
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(&self.app.db)
            .await?)
    }

    /// The audit log, oldest first, as `action detail`.
    async fn audit(&self) -> anyhow::Result<Vec<String>> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT action, note FROM audit_entries ORDER BY id")
                .fetch_all(&self.app.db)
                .await?;
        Ok(rows.into_iter().map(|(a, d)| format!("{a} {d}")).collect())
    }

    async fn audited(&self, action: &str) -> anyhow::Result<Vec<String>> {
        Ok(self
            .audit()
            .await?
            .into_iter()
            .filter(|l| l.starts_with(&format!("{action} ")))
            .collect())
    }

    fn done(self) {
        std::fs::remove_dir_all(self.dir).ok();
    }
}

async fn reply(app: &App, request: Request) -> anyhow::Result<(StatusCode, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok((code, String::from_utf8_lossy(&body).into_owned()))
}

struct Reply {
    code: StatusCode,
    location: String,
    body: String,
    cookies: Vec<String>,
}

/// A browser: a cookie jar and an address.
struct Browser {
    jar: BTreeMap<String, String>,
    address: std::net::SocketAddr,
}

impl Browser {
    fn at(ip: &str) -> Self {
        Browser {
            jar: BTreeMap::new(),
            address: format!("{ip}:5000").parse().unwrap(),
        }
    }

    fn cookie(&self) -> String {
        self.jar
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    async fn get(&mut self, app: &App, uri: &str) -> anyhow::Result<Reply> {
        self.get_with(app, uri, &[]).await
    }

    async fn get_with(
        &mut self,
        app: &App,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> anyhow::Result<Reply> {
        let mut request = page(uri, &self.cookie())?;
        for (name, value) in headers {
            request.headers_mut().insert(
                axum::http::HeaderName::from_bytes(name.as_bytes())?,
                value.parse()?,
            );
        }
        request.extensions_mut().insert(ConnectInfo(self.address));
        let response = router(app.clone()).oneshot(request).await?;
        let mut cookies = Vec::new();
        for value in response.headers().get_all("set-cookie") {
            let text = value.to_str()?.to_owned();
            let (pair, rest) = text.split_once(';').unwrap_or((&text, ""));
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            if value.is_empty() || rest.contains("Max-Age=0") {
                self.jar.remove(name);
            } else {
                self.jar.insert(name.to_owned(), value.to_owned());
            }
            cookies.push(text);
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let code = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
        Ok(Reply {
            code,
            location,
            body: String::from_utf8_lossy(&body).into_owned(),
            cookies,
        })
    }

    async fn start(&mut self, app: &App, id: i64, query: &str) -> anyhow::Result<Reply> {
        self.get(app, &format!("/api/auth/oidc/{id}/start{query}"))
            .await
    }

    /// The provider's login and consent, in one request. `None` is its error page.
    async fn at_provider(url: &str) -> anyhow::Result<Option<String>> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()?;
        let answer = client.get(url).send().await?;
        Ok(answer
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned))
    }

    async fn back(&mut self, app: &App, callback: &str) -> anyhow::Result<Reply> {
        self.get(
            app,
            callback
                .strip_prefix("https://ci.example")
                .unwrap_or(callback),
        )
        .await
    }

    /// The whole round trip. Returns the answer to the callback.
    async fn sign_in(&mut self, app: &App, id: i64) -> anyhow::Result<Reply> {
        let done = self.sign_in_(app, id).await?;
        if std::env::var("SSO_DEBUG").is_ok() && done.location.starts_with("/login") {
            let rows: Vec<String> = sqlx::query_scalar("SELECT note FROM audit_entries WHERE action = 'auth.sso_login_failed' ORDER BY id DESC LIMIT 1").fetch_all(&app.db).await?;
            eprintln!("DEBUG sign-in refused: {rows:?}");
        }
        Ok(done)
    }

    async fn sign_in_(&mut self, app: &App, id: i64) -> anyhow::Result<Reply> {
        let started = self.start(app, id, "").await?;
        anyhow::ensure!(
            started.code == StatusCode::SEE_OTHER,
            "start answered {}",
            started.code
        );
        if started.location.starts_with("/login") {
            return Ok(started);
        }
        let callback = Self::at_provider(&started.location)
            .await?
            .ok_or_else(|| anyhow::anyhow!("the provider refused: {}", started.location))?;
        self.back(app, &callback).await
    }

    fn signed_in(&self) -> bool {
        self.jar.contains_key("flowgrid_session")
    }
}

/// The page a failed sign-in ends on, and its reference.
fn failed(reply: &Reply) -> Option<String> {
    let rest = reply.location.strip_prefix("/login?sso_error=")?;
    Some(rest.split('&').next().unwrap_or_default().to_owned())
}

/// The kind of refusal the sign-in page is told of: `""` for none.
fn why(reply: &Reply) -> &str {
    assert!(failed(reply).is_some(), "{}", reply.location);
    reply
        .location
        .split_once("&why=")
        .map_or("", |(_, why)| why)
}

async fn reasons(env: &Env) -> anyhow::Result<String> {
    Ok(env.audited("auth.sso_login_failed").await?.join("\n"))
}

#[tokio::test]
async fn a_google_shaped_sign_in_creates_a_user_with_nothing() -> anyhow::Result<()> {
    let env = Env::new().await?;
    env.fake.edit(|d| {
        d.user = User::new("1177", "dana@example.com");
        d.user.hd = Some("example.com".into());
        d.iss_param = true;
        d.end_session = false;
        d.methods = vec!["client_secret_post", "client_secret_basic"];
    });
    let id = env
        .provider("google", |b| b["domains"] = json!("example.com"))
        .await?;
    let mut me = Browser::at("198.51.100.1");
    let end = me.sign_in(&env.app, id).await?;
    assert_eq!(
        (end.code, end.location.as_str()),
        (StatusCode::SEE_OTHER, "/")
    );
    assert!(me.signed_in());
    // The secret went the way discovery put first, once, and the verifier with it.
    let sent = env.fake.last_token_request();
    assert_eq!(sent.basic, Some((CLIENT_ID.into(), SECRET.into())));
    assert_eq!(sent.form["code_verifier"].len(), 43);
    assert!(!sent.form.contains_key("client_secret"));

    let (_, who) = reply(&env.app, page("/api/v1/session", &me.cookie())?).await?;
    let who: Value = serde_json::from_str(&who)?;
    assert_eq!(who["user"]["email"], "dana@example.com");
    assert_eq!(
        (
            who["user"]["admin"].clone(),
            who["user"]["password"].clone()
        ),
        (json!(false), json!(false))
    );
    // Lowest role, no project, no password.
    assert_eq!(env.n("SELECT COUNT(*) FROM members").await?, 0);
    let (_, projects) = reply(&env.app, page("/api/v1/projects", &me.cookie())?).await?;
    assert_eq!(projects, "[]");
    let hash: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE email = 'dana@example.com'")
            .fetch_one(&env.app.db)
            .await?;
    assert_eq!(hash, auth::NO_PASSWORD);
    let on_sign_in: String = sqlx::query_scalar("SELECT email FROM user_identities")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(on_sign_in, "dana@example.com");
    assert_eq!(
        env.n("SELECT is_admin FROM users WHERE email = 'dana@example.com'")
            .await?,
        0
    );
    // Audited: who was made, who was linked, who signed in.
    for action in ["user.sso_created", "user.sso_linked", "auth.sso_login"] {
        assert_eq!(env.audited(action).await?.len(), 1, "{action}");
    }
    // The next time is the same user, not another.
    let mut again = Browser::at("198.51.100.1");
    assert_eq!(again.sign_in(&env.app, id).await?.location, "/");
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);
    assert_eq!(env.n("SELECT COUNT(*) FROM user_identities").await?, 1);
    env.done();
    Ok(())
}

#[tokio::test]
async fn an_authbridge_shaped_sign_in_works_with_either_algorithm_and_grants_no_role()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let mut user = User::new("0197c1c2-6b6a-7d52-9a10-aaaaaaaaaaaa", "erin@corp.example");
    // What a provider may put in a token. None of it is ours to believe.
    user.extra.insert("groups".into(), json!(["admins"]));
    user.extra.insert("is_admin".into(), json!(true));
    user.extra.insert("role".into(), json!("admin"));
    user.extra.insert("amr".into(), json!(["pwd"]));
    env.fake.edit(|d| d.user = user);
    let id = env
        .provider("authbridge", |b| b["domains"] = json!("corp.example"))
        .await?;
    for signer in [Signer::rs256(), Signer::es256()] {
        env.fake.edit(|d| d.signer = signer);
        let mut browser = Browser::at("198.51.100.2");
        let end = browser.sign_in(&env.app, id).await?;
        assert_eq!(end.location, "/", "{}", reasons(&env).await?);
        assert!(browser.signed_in());
    }
    assert_eq!(
        env.n("SELECT COUNT(*) FROM users WHERE is_admin = 1")
            .await?,
        1
    );
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);
    env.done();
    Ok(())
}

#[tokio::test]
async fn client_authentication_follows_discovery() -> anyhow::Result<()> {
    let env = Env::new().await?;
    env.fake
        .edit(|d| d.methods = vec!["client_secret_post", "none"]);
    let id = env.provider("generic", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.3");
    assert_eq!(browser.sign_in(&env.app, id).await?.location, "/");
    let sent = env.fake.last_token_request();
    assert!(sent.basic.is_none());
    assert_eq!(sent.form["client_secret"], SECRET);
    // A client with no secret is a public one: it names itself and sends nothing else.
    let public = env
        .provider("generic", |b| {
            b["name"] = json!("public");
            b.as_object_mut().map(|o| o.remove("client_secret"));
        })
        .await?;
    // Another person: the address of the first has an account by now.
    env.fake
        .edit(|d| d.user = User::new("sub-2", "other@example.com"));
    assert_eq!(
        Browser::at("198.51.100.3")
            .sign_in(&env.app, public)
            .await?
            .location,
        "/"
    );
    let sent = env.fake.last_token_request();
    assert!(sent.basic.is_none() && !sent.form.contains_key("client_secret"));
    assert_eq!(sent.form["client_id"], CLIENT_ID);
    // A provider that offers neither way for a secret cannot be used with one.
    env.fake.edit(|d| d.methods = vec!["private_key_jwt"]);
    env.app.sso.forget(1);
    env.app.sso.forget(public);
    let end = Browser::at("198.51.100.3").sign_in(&env.app, 1).await;
    assert!(end.is_err() || failed(&end?).is_some());
    env.done();
    Ok(())
}

#[tokio::test]
async fn the_state_is_ours_once_and_for_the_browser_that_asked() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let callback = |from: &str| format!("/api/auth/oidc/{id}/callback{from}");

    // Missing and wrong.
    let mut a = Browser::at("198.51.100.4");
    for query in [
        "",
        "?code=x",
        "?code=x&state=nope",
        "?state=nope",
        "?code=x&code=y&state=z",
    ] {
        let r = a.get(&env.app, &callback(query)).await?;
        assert!(failed(&r).is_some(), "{query}");
    }

    // Replayed: the same callback again, with the cookie it was first sent with.
    let started = a.start(&env.app, id, "").await?;
    let url = Browser::at_provider(&started.location).await?.unwrap();
    let stolen = a.jar.clone();
    assert!(a.back(&env.app, &url).await?.location == "/");
    let mut replay = Browser::at("198.51.100.4");
    replay.jar = stolen;
    let r = replay.back(&env.app, &url).await?;
    assert!(failed(&r).is_some() && !replay.signed_in());

    // From another browser: no cookie, or its own.
    let mut a = Browser::at("198.51.100.4");
    let started = a.start(&env.app, id, "").await?;
    let url = Browser::at_provider(&started.location).await?.unwrap();
    let mut b = Browser::at("198.51.100.5");
    let other = b.start(&env.app, id, "").await?;
    assert!(other.code == StatusCode::SEE_OTHER);
    let r = b.back(&env.app, &url).await?;
    assert!(
        failed(&r).is_some() && !b.signed_in(),
        "a state used with another browser's cookie"
    );
    let mut nobody = Browser::at("198.51.100.6");
    let started = a.start(&env.app, id, "").await?;
    let url = Browser::at_provider(&started.location).await?.unwrap();
    assert!(failed(&nobody.back(&env.app, &url).await?).is_some() && !nobody.signed_in());

    // Expired.
    let started = a.start(&env.app, id, "").await?;
    let url = Browser::at_provider(&started.location).await?.unwrap();
    env.app.sso.expire_flows();
    assert!(failed(&a.back(&env.app, &url).await?).is_some() && !a.signed_in());

    // Another provider's callback does not take this provider's state.
    let second = env
        .provider("generic", |b| b["name"] = json!("second"))
        .await?;
    env.fake
        .edit(|d| d.redirect_uri = format!("https://ci.example/api/auth/oidc/{id}/callback"));
    let started = a.start(&env.app, id, "").await?;
    let url = Browser::at_provider(&started.location).await?.unwrap();
    let swapped = url.replace(&format!("oidc/{id}/"), &format!("oidc/{second}/"));
    assert!(failed(&a.back(&env.app, &swapped).await?).is_some() && !a.signed_in());

    let why = reasons(&env).await?;
    for reason in [
        "the state is unknown, expired or already used",
        "the sign-in was not started in this browser",
        "repeated or too long",
        "the state belongs to another provider",
    ] {
        assert!(why.contains(reason), "{reason} not in\n{why}");
    }
    env.done();
    Ok(())
}

#[tokio::test]
async fn pkce_is_sent_and_checked_by_the_provider() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.7");
    let started = browser.start(&env.app, id, "").await?;
    // The request we made carries S256, a state, a nonce, the scopes and the exact redirect.
    let url = reqwest::Url::parse(&started.location)?;
    let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["scope"], "openid email profile");
    assert_eq!(
        query["redirect_uri"],
        format!("https://ci.example/api/auth/oidc/{id}/callback")
    );
    assert!(
        query["state"].len() >= 32
            && query["nonce"].len() >= 32
            && query["state"] != query["nonce"]
    );
    let cookie = started.cookies.join(";");
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax") && cookie.contains("Secure")
    );
    assert!(cookie.contains("Max-Age=600") && cookie.contains("Path=/api/auth/oidc"));
    // The provider takes the code only with the verifier that matches the challenge.
    let callback = Browser::at_provider(&started.location).await?.unwrap();
    let code = reqwest::Url::parse(&callback)?
        .query_pairs()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    let post = |verifier: &str| {
        let redirect = format!("https://ci.example/api/auth/oidc/{id}/callback");
        let body = reqwest::Url::parse_with_params(
            "http://x/",
            [
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", redirect.as_str()),
                ("code_verifier", verifier),
                ("client_id", CLIENT_ID),
                ("client_secret", SECRET),
            ],
        )
        .map(|u| u.query().unwrap_or_default().to_owned());
        let client = reqwest::Client::builder().no_proxy().build();
        let url = format!("{}/token", env.fake.url);
        async move {
            Ok::<_, anyhow::Error>(
                client?
                    .post(url)
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(body?)
                    .send()
                    .await?,
            )
        }
    };
    assert_eq!(post(&"x".repeat(43)).await?.status(), 400);
    assert_eq!(
        env.fake.last_token_request().reason,
        "PKCE verifier does not match"
    );
    env.done();
    Ok(())
}

/// Claim changes that the provider's signature does not hide. Each ends in a refusal.
#[tokio::test]
async fn a_token_with_a_wrong_claim_is_refused() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let now = now();
    type Bend = Box<dyn Fn(&mut serde_json::Map<String, Value>) + Send + Sync>;
    let cases: Vec<(&str, &str, Bend)> = vec![
        (
            "wrong iss",
            "iss is not the issuer",
            Box::new(|c| {
                c.insert("iss".into(), json!("https://evil.example"));
            }),
        ),
        (
            "iss with a slash",
            "iss is not the issuer",
            Box::new(|c| {
                let i = c["iss"].as_str().unwrap().to_owned();
                c.insert("iss".into(), json!(format!("{i}/")));
            }),
        ),
        (
            "wrong aud",
            "aud does not name",
            Box::new(|c| {
                c.insert("aud".into(), json!("another-client"));
            }),
        ),
        (
            "several aud, no azp",
            "azp",
            Box::new(|c| {
                c.insert("aud".into(), json!([CLIENT_ID, "other"]));
            }),
        ),
        (
            "several aud, wrong azp",
            "azp",
            Box::new(|c| {
                c.insert("aud".into(), json!([CLIENT_ID, "other"]));
                c.insert("azp".into(), json!("other"));
            }),
        ),
        (
            "expired",
            "expired",
            Box::new(move |c| {
                c.insert("exp".into(), json!(now - 3600));
            }),
        ),
        (
            "not yet valid",
            "not valid yet",
            Box::new(move |c| {
                c.insert("nbf".into(), json!(now + 3600));
            }),
        ),
        (
            "issued in the future",
            "future",
            Box::new(move |c| {
                c.insert("iat".into(), json!(now + 3600));
            }),
        ),
        (
            "no exp",
            "no exp",
            Box::new(|c| {
                c.remove("exp");
            }),
        ),
        (
            "no iat",
            "no iat",
            Box::new(|c| {
                c.remove("iat");
            }),
        ),
        (
            "nonce",
            "nonce",
            Box::new(|c| {
                c.insert("nonce".into(), json!("another"));
            }),
        ),
        (
            "no nonce",
            "nonce",
            Box::new(|c| {
                c.remove("nonce");
            }),
        ),
        (
            "at_hash",
            "at_hash",
            Box::new(|c| {
                c.insert("at_hash".into(), json!("AAAAAAAAAAAAAAAAAAAAAA"));
            }),
        ),
        (
            "no sub",
            "sub",
            Box::new(|c| {
                c.remove("sub");
            }),
        ),
        (
            "aud of the wrong type",
            "the ID token",
            Box::new(|c| {
                c.insert("aud".into(), json!(7));
            }),
        ),
    ];
    for (name, reason, bend) in cases {
        env.fake
            .edit(|d| d.tweak = Some(std::sync::Arc::from(bend)));
        let mut browser = Browser::at("198.51.100.8");
        let end = browser.sign_in(&env.app, id).await?;
        assert!(
            failed(&end).is_some() && !browser.signed_in(),
            "{name}: {}",
            end.location
        );
        let log = reasons(&env).await?;
        assert!(
            log.lines().last().unwrap_or_default().contains(reason),
            "{name}: {log}"
        );
    }
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 1);

    // Within the skew all is well, past it not.
    for (offset, ok) in [(30, true), (120, false)] {
        env.fake.bend(move |c| {
            c.insert("exp".into(), json!(now - offset));
        });
        let mut browser = Browser::at("198.51.100.8");
        assert_eq!(
            browser.sign_in(&env.app, id).await?.location == "/",
            ok,
            "{offset}"
        );
    }
    env.done();
    Ok(())
}

#[tokio::test]
async fn the_signature_is_checked_with_the_providers_key_and_an_allowed_algorithm()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let attempts = [
        (
            "alg none",
            Signer {
                alg: "none",
                key: Key::RsaA,
                kid: Some("rsa-a".into()),
            },
            "algorithm we do not accept",
        ),
        (
            "alg none, no kid",
            Signer {
                alg: "none",
                key: Key::RsaA,
                kid: None,
            },
            "algorithm we do not accept",
        ),
        // The classic: the public key as an HMAC secret.
        (
            "HS256 with the public key",
            Signer {
                alg: "HS256",
                key: Key::RsaA,
                kid: Some("rsa-a".into()),
            },
            "algorithm we do not accept",
        ),
        (
            "another key under the same kid",
            Signer {
                alg: "RS256",
                key: Key::Rogue,
                kid: Some("rsa-a".into()),
            },
            "signature does not verify",
        ),
        (
            "an RSA key named as the EC key",
            Signer {
                alg: "ES256",
                key: Key::RsaA,
                kid: Some("rsa-a".into()),
            },
            "no signing key of the type",
        ),
        (
            "an EC alg for the RSA kid",
            Signer {
                alg: "RS256",
                key: Key::Ec,
                kid: Some("ec-1".into()),
            },
            "no signing key of the type",
        ),
    ];
    for (name, signer, reason) in attempts {
        env.fake.edit(|d| d.signer = signer);
        let mut browser = Browser::at("198.51.100.9");
        let end = browser.sign_in(&env.app, id).await?;
        assert!(failed(&end).is_some() && !browser.signed_in(), "{name}");
        let log = reasons(&env).await?;
        assert!(
            log.lines().last().unwrap_or_default().contains(reason),
            "{name}: {log}"
        );
    }
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 1);
    env.done();
    Ok(())
}

#[tokio::test]
async fn unknown_keys_cost_one_refetch_then_wait_and_rotation_works() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.10");
    assert_eq!(browser.sign_in(&env.app, id).await?.location, "/");
    assert_eq!(env.fake.hits().jwks, 1);

    // A token that names a key nobody publishes. Straight after the fetch: no new fetch.
    env.fake.edit(|d| {
        d.signer = Signer {
            alg: "RS256",
            key: Key::RsaB,
            kid: Some("rsa-b".into()),
        }
    });
    let mut other = Browser::at("198.51.100.10");
    assert!(failed(&other.sign_in(&env.app, id).await?).is_some());
    assert_eq!(
        env.fake.hits().jwks,
        1,
        "refetched a moment after the last fetch"
    );

    // Some time later: exactly one more fetch, and not another straight after.
    env.app.sso.age_keys(id, 31);
    assert!(failed(&other.sign_in(&env.app, id).await?).is_some());
    assert_eq!(env.fake.hits().jwks, 2);
    for _ in 0..3 {
        assert!(failed(&other.sign_in(&env.app, id).await?).is_some());
    }
    assert_eq!(
        env.fake.hits().jwks,
        2,
        "a hostile token made us fetch again"
    );
    assert!(reasons(&env).await?.contains("fetched a moment ago"));

    // The provider rotates: it publishes the new key and signs with it.
    env.fake
        .edit(|d| d.published.push((Key::RsaB, "rsa-b".into())));
    env.app.sso.age_keys(id, 31);
    assert_eq!(other.sign_in(&env.app, id).await?.location, "/");
    assert_eq!(env.fake.hits().jwks, 3);
    // The old key still verifies what it signed: it is still published.
    env.fake.edit(|d| d.signer = Signer::rs256());
    assert_eq!(
        Browser::at("198.51.100.11")
            .sign_in(&env.app, id)
            .await?
            .location,
        "/"
    );
    assert_eq!(env.fake.hits().jwks, 3);
    env.done();
    Ok(())
}

#[tokio::test]
async fn discovery_must_agree_with_the_configuration_and_use_https() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    // The document names another issuer than the one configured.
    env.fake
        .edit(|d| d.issuer_says = Some("https://evil.example".into()));
    let mut browser = Browser::at("198.51.100.12");
    let started = browser.start(&env.app, id, "").await?;
    assert!(failed(&started).is_some());
    assert!(
        reasons(&env)
            .await?
            .contains("issuer in the discovery document is not the configured one")
    );
    assert_eq!(env.fake.hits().authorize, 0);
    // The admin's check says so, in our words.
    let (_, text) = env
        .admin(&format!("/api/v1/sso/providers/{id}/check"), json!({}))
        .await?;
    assert!(
        text.contains("\"ok\":false") && !text.contains(LEAK),
        "{text}"
    );

    // http is refused on save unless it is loopback; credentials in the URL always.
    for issuer in [
        "http://idp.example.com",
        "https://u:p@idp.example.com",
        "https://idp.example.com/?x=1",
        "ftp://idp.example.com",
        "idp.example.com",
    ] {
        let mut body = env.body("generic");
        body["issuer"] = json!(issuer);
        body["name"] = json!("bad");
        let (code, _) = env.admin("/api/v1/sso/providers", body).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{issuer}");
    }
    // And a provider that got into the database some other way is refused at the start.
    sqlx::query("UPDATE sso_providers SET issuer_url = 'http://idp.example.com'")
        .execute(&env.app.db)
        .await?;
    env.app.sso.forget(id);
    assert!(failed(&Browser::at("198.51.100.12").start(&env.app, id, "").await?).is_some());
    env.done();
    Ok(())
}

#[tokio::test]
async fn the_redirect_uri_is_ours_exact_and_never_from_the_request() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.13");
    // A forged Host or forwarding header changes nothing in what we send.
    let mut request = page(&format!("/api/auth/oidc/{id}/start"), "")?;
    request
        .headers_mut()
        .insert("host", "evil.example".parse()?);
    request
        .headers_mut()
        .insert("x-forwarded-host", "evil.example".parse()?);
    request
        .headers_mut()
        .insert("x-forwarded-proto", "http".parse()?);
    let (code, _) = reply(&env.app, request).await?;
    assert_eq!(code, StatusCode::SEE_OTHER);
    let started = browser.start(&env.app, id, "").await?;
    let sent = reqwest::Url::parse(&started.location)?
        .query_pairs()
        .find(|(k, _)| k == "redirect_uri")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    assert_eq!(
        sent,
        format!("https://ci.example/api/auth/oidc/{id}/callback")
    );
    // The provider takes only that, to the byte.
    let base = reqwest::Url::parse(&started.location)?;
    for variant in [
        format!("{sent}?x=1"),
        format!("{sent}/"),
        sent.to_uppercase(),
        sent.replace("https", "http"),
        sent.replace("ci.example", "ci.example:443"),
        format!("{sent}#f"),
        sent.replace("/callback", "/Callback"),
    ] {
        let mut url = base.clone();
        let pairs: Vec<_> = base
            .query_pairs()
            .map(|(k, v)| {
                let swap = k == "redirect_uri";
                (
                    k.into_owned(),
                    if swap {
                        variant.clone()
                    } else {
                        v.into_owned()
                    },
                )
            })
            .collect();
        url.query_pairs_mut().clear().extend_pairs(pairs);
        assert_eq!(Browser::at_provider(url.as_str()).await?, None, "{variant}");
    }
    env.done();
    Ok(())
}

#[tokio::test]
async fn email_counts_only_when_verified_and_on_the_list() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env
        .provider("generic", |b| b["domains"] = json!("example.com"))
        .await?;
    type Change = Box<dyn Fn(&mut User)>;
    let try_with = |mut user: User, change: Change| {
        change(&mut user);
        env.fake.edit(|d| d.user = user);
        async { Browser::at("198.51.100.14").sign_in(&env.app, id).await }
    };
    let cases: Vec<(&str, Change, &str)> = vec![
        (
            "not verified",
            Box::new(|u| u.email_verified = Some(false)),
            "no verified email",
        ),
        (
            "verified claim missing",
            Box::new(|u| u.email_verified = None),
            "no verified email",
        ),
        (
            "no email",
            Box::new(|u| u.email = None),
            "no verified email",
        ),
        (
            "another domain",
            Box::new(|u| u.email = Some("eve@evil.example".into())),
            "not on the allowed list",
        ),
        (
            "a lookalike",
            Box::new(|u| u.email = Some("eve@example.com.evil.example".into())),
            "not on the allowed list",
        ),
        (
            "a subdomain",
            Box::new(|u| u.email = Some("eve@sub.example.com".into())),
            "not on the allowed list",
        ),
    ];
    for (name, change, reason) in cases {
        let end = try_with(User::new("s-1", "x@example.com"), change).await?;
        assert!(failed(&end).is_some(), "{name}");
        assert!(
            reasons(&env)
                .await?
                .lines()
                .last()
                .unwrap_or_default()
                .contains(reason),
            "{name}"
        );
    }
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 1);
    // Upper case is the same domain.
    let end = try_with(User::new("s-1", "Ann@EXAMPLE.com"), Box::new(|_| {})).await?;
    assert_eq!(end.location, "/");
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_google_domain_list_needs_the_hosted_domain_claim_too() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env
        .provider("google", |b| b["domains"] = json!("example.com"))
        .await?;
    for (hd, ok) in [
        (None, false),
        (Some("evil.example"), false),
        (Some("example.com"), true),
    ] {
        let mut user = User::new("g-1", "ann@example.com");
        user.hd = hd.map(str::to_owned);
        env.fake.edit(|d| d.user = user);
        let end = Browser::at("198.51.100.15").sign_in(&env.app, id).await?;
        assert_eq!(end.location == "/", ok, "{hd:?}");
    }
    assert!(reasons(&env).await?.contains("hosted domain (hd)"));
    env.done();
    Ok(())
}

#[tokio::test]
async fn nobody_is_made_unless_the_admin_said_so_and_the_browser_learns_nothing()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    env.fake
        .edit(|d| d.user = User::new("new-1", "new@example.com"));
    let id = env
        .provider("generic", |b| b["create_users"] = json!(false))
        .await?;
    let mut browser = Browser::at("198.51.100.16");
    let end = browser.sign_in(&env.app, id).await?;
    let reference = failed(&end).unwrap();
    assert!(!browser.signed_in());
    assert_eq!(reference.len(), 8);
    assert!(!end.body.contains("example.com") && !end.body.contains("no matching"));
    // The reason, the address that tried, and the same reference are in the audit log.
    let log = reasons(&env).await?;
    assert!(
        log.contains("no matching user")
            && log.contains("new@example.com")
            && log.contains(&reference),
        "{log}"
    );
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 1);
    assert_eq!(env.n("SELECT COUNT(*) FROM user_identities").await?, 0);
    // The admin turns it on.
    let mut body = env.body("generic");
    body["create_users"] = json!(true);
    let (code, _) = env
        .admin(&format!("/api/v1/sso/providers/{id}"), body)
        .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(browser.sign_in(&env.app, id).await?.location, "/");
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_first_sign_in_makes_no_user_without_a_verified_address() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    for verified in [Some(false), None] {
        env.fake.edit(|d| d.user.email_verified = verified);
        let mut browser = Browser::at("198.51.100.85");
        assert!(failed(&browser.sign_in(&env.app, id).await?).is_some() && !browser.signed_in());
        assert!(
            reasons(&env)
                .await?
                .contains("the provider sent no verified email address"),
            "{verified:?}"
        );
    }
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 1);
    assert_eq!(env.n("SELECT COUNT(*) FROM user_identities").await?, 0);
    env.done();
    Ok(())
}

/// A user the admin made, with an address, who has never signed in through SSO.
async fn bob(env: &Env, email: &str) -> anyhow::Result<i64> {
    let (code, text) = env
        .admin(
            "/api/v1/users",
            json!({"email": email, "password": "bob's long password"}),
        )
        .await?;
    anyhow::ensure!(code == StatusCode::OK, "{text}");
    Ok(serde_json::from_str::<Value>(&text)?["id"]
        .as_i64()
        .unwrap_or_default())
}

#[tokio::test]
async fn linking_by_email_is_off_unless_asked_and_never_on_an_unverified_address()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let bob = bob(&env, "Bob@Example.com").await?;
    env.fake
        .edit(|d| d.user = User::new("p-bob", "bob@example.com"));

    // Off: no link. With create off, a refusal; Bob stays unlinked.
    let off = env
        .provider("generic", |b| {
            b["create_users"] = json!(false);
            b["name"] = json!("off");
        })
        .await?;
    assert!(failed(&Browser::at("198.51.100.17").sign_in(&env.app, off).await?).is_some());
    // The same address at a provider that does not link, but creates: refused. No second
    // account for an address, and no way into the first.
    let creates = env
        .provider("generic", |b| b["name"] = json!("creates"))
        .await?;
    let mut other = Browser::at("198.51.100.17");
    assert!(failed(&other.sign_in(&env.app, creates).await?).is_some() && !other.signed_in());
    assert!(
        reasons(&env)
            .await?
            .contains("an account with that address already exists")
    );
    assert_eq!(
        env.n(&format!(
            "SELECT COUNT(*) FROM user_identities WHERE user_id = {bob}"
        ))
        .await?,
        0
    );
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);

    // On, but the provider does not say the address is verified, or does not say at all.
    let on = env
        .provider("generic", |b| {
            b["create_users"] = json!(false);
            b["link_by_email"] = json!(true);
            b["name"] = json!("links");
        })
        .await?;
    for verified in [Some(false), None] {
        env.fake.edit(|d| d.user.email_verified = verified);
        assert!(
            failed(&Browser::at("198.51.100.17").sign_in(&env.app, on).await?).is_some(),
            "{verified:?}"
        );
    }
    assert_eq!(
        env.n(&format!(
            "SELECT COUNT(*) FROM user_identities WHERE user_id = {bob}"
        ))
        .await?,
        0
    );

    // On and verified: Bob, whatever the case of the address. Bob keeps his password.
    env.fake
        .edit(|d| d.user = User::new("p-bob", "BOB@example.com"));
    let mut browser = Browser::at("198.51.100.17");
    assert_eq!(browser.sign_in(&env.app, on).await?.location, "/");
    let (_, who) = reply(&env.app, page("/api/v1/session", &browser.cookie())?).await?;
    assert!(
        who.contains("\"email\":\"bob@example.com\"") && who.contains("\"password\":true"),
        "{who}"
    );
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);
    assert_eq!(
        env.audited("user.sso_linked")
            .await?
            .iter()
            .filter(|l| l.contains("by email"))
            .count(),
        1
    );

    // Another provider with the same address does not take Bob's account over by a second
    // account: he has a sign-in at this provider already.
    env.fake
        .edit(|d| d.user = User::new("p-mallory", "bob@example.com"));
    assert!(failed(&Browser::at("198.51.100.18").sign_in(&env.app, on).await?).is_some());
    assert_eq!(
        env.n(&format!(
            "SELECT COUNT(*) FROM user_identities WHERE user_id = {bob}"
        ))
        .await?,
        1
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn the_subject_is_the_key_and_the_issuer_is_part_of_it() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    env.fake
        .edit(|d| d.user = User::new("same-sub", "one@example.com"));
    assert_eq!(
        Browser::at("198.51.100.19")
            .sign_in(&env.app, id)
            .await?
            .location,
        "/"
    );
    // The person changes their address at the provider. Same subject, same user.
    env.fake
        .edit(|d| d.user = User::new("same-sub", "renamed@example.com"));
    assert_eq!(
        Browser::at("198.51.100.19")
            .sign_in(&env.app, id)
            .await?
            .location,
        "/"
    );
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);
    let email: String = sqlx::query_scalar("SELECT email FROM user_identities")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(email, "renamed@example.com");
    // Another subject with the old address is not that user, and gets no second account for it.
    env.fake
        .edit(|d| d.user = User::new("other-sub", "one@example.com"));
    let mut stranger = Browser::at("198.51.100.19");
    assert!(failed(&stranger.sign_in(&env.app, id).await?).is_some() && !stranger.signed_in());
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);
    // With an address of its own it is a new user.
    env.fake
        .edit(|d| d.user = User::new("other-sub", "two@example.com"));
    assert_eq!(
        Browser::at("198.51.100.19")
            .sign_in(&env.app, id)
            .await?
            .location,
        "/"
    );
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 3);
    // The same subject at another issuer is not the same person. The admin changes the
    // provider's address to another issuer, and the old identities no longer match.
    let other = fake::start().await?;
    other.edit(|d| {
        d.user = User::new("same-sub", "three@example.com");
        d.redirect_uri = format!("https://ci.example/api/auth/oidc/{id}/callback");
    });
    let mut body = env.body("generic");
    body["issuer"] = json!(other.url);
    let (code, _) = env
        .admin(&format!("/api/v1/sso/providers/{id}"), body)
        .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        Browser::at("198.51.100.19")
            .sign_in(&env.app, id)
            .await?
            .location,
        "/"
    );
    assert_eq!(
        env.n("SELECT COUNT(*) FROM users").await?,
        4,
        "the same subject at a new issuer was taken for the old user"
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_disabled_user_is_refused_and_a_session_dies_with_the_disable() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.20");
    assert_eq!(browser.sign_in(&env.app, id).await?.location, "/");
    let user: i64 = env
        .n("SELECT id FROM users WHERE email = 'alice@example.com'")
        .await?;
    let (_, up) = reply(&env.app, page("/api/v1/projects", &browser.cookie())?).await?;
    assert_eq!(up, "[]");
    let (code, _) = env
        .admin(&format!("/api/v1/users/{user}"), json!({"disabled": true}))
        .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    let (code, _) = reply(&env.app, page("/api/v1/projects", &browser.cookie())?).await?;
    assert_eq!(code, StatusCode::UNAUTHORIZED);
    let mut again = Browser::at("198.51.100.20");
    assert!(failed(&again.sign_in(&env.app, id).await?).is_some() && !again.signed_in());
    assert!(reasons(&env).await?.contains("the user is disabled"));
    env.done();
    Ok(())
}

#[tokio::test]
async fn an_sso_user_cannot_use_a_password_not_even_an_empty_one() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    assert_eq!(
        Browser::at("198.51.100.21")
            .sign_in(&env.app, id)
            .await?
            .location,
        "/"
    );
    let login = |name: &str, password: &str| {
        form(
            "/api/v1/login",
            "",
            json!({"email": name, "password": password}).to_string(),
        )
    };
    let nobody = reply(&env.app, login("nobody", "x")?).await?;
    for password in [
        "",
        "!",
        "x",
        "alice",
        "correct horse battery",
        "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        // The answer is the one for a name nobody has: it does not say the account exists.
        assert_eq!(
            reply(&env.app, login("alice@example.com", password)?).await?,
            nobody,
            "{password:?}"
        );
    }
    assert_eq!(
        env.n("SELECT COUNT(*) FROM sessions WHERE user_id = 2")
            .await?,
        1
    );
    // Nor does the account's own password change work without one.
    let mut me = Browser::at("198.51.100.21");
    me.sign_in(&env.app, id).await?;
    let request = form(
        "/api/v1/password",
        &me.cookie(),
        json!({"current": "", "new": "a new long password"}).to_string(),
    )?;
    assert_eq!(reply(&env.app, request).await?.0, StatusCode::FORBIDDEN);
    env.done();
    Ok(())
}

#[tokio::test]
async fn failed_callbacks_count_against_the_address_and_a_real_user_still_gets_in()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    env.app.sso.set_audited(5);
    let id = env.provider("generic", |_| {}).await?;
    let mut spray = Browser::at("198.51.100.30");
    let url = format!("/api/auth/oidc/{id}/callback?code=x&state=");
    for n in 0..40 {
        assert!(failed(&spray.get(&env.app, &format!("{url}guess{n}")).await?).is_some());
    }
    // Forty failures is not the limit, and a real sign-in from the same address works. It
    // costs nothing: only a failure counts.
    assert_eq!(spray.sign_in(&env.app, id).await?.location, "/");
    for n in 0..10 {
        spray.get(&env.app, &format!("{url}more{n}")).await?;
    }
    // At fifty the address is held, a sign-in that would have worked included, and so is the
    // password login from there: it is one budget.
    let mut held = Browser::at("198.51.100.30");
    assert!(failed(&held.sign_in(&env.app, id).await?).is_some() && !held.signed_in());
    let mut request = form(
        "/api/v1/login",
        "",
        r#"{"email":"admin@example.com","password":"correct horse battery"}"#,
    )?;
    request.extensions_mut().insert(ConnectInfo(held.address));
    assert_eq!(
        router(env.app.clone()).oneshot(request).await?.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    // Someone else is not held, with the password or with their provider.
    let mut other = Browser::at("198.51.100.31");
    assert_eq!(other.sign_in(&env.app, id).await?.location, "/");
    let mut request = form(
        "/api/v1/login",
        "",
        r#"{"email":"admin@example.com","password":"correct horse battery"}"#,
    )?;
    request.extensions_mut().insert(ConnectInfo(other.address));
    assert_eq!(
        router(env.app.clone()).oneshot(request).await?.status(),
        StatusCode::NO_CONTENT
    );
    // Fifty failures from one address are five rows. The rest are in the server log.
    assert_eq!(env.audited("auth.sso_login_failed").await?.len(), 5);
    // And signing in is free: fifty-five sign-ins from one address do not hold it.
    let mut busy = Browser::at("198.51.100.32");
    for _ in 0..55 {
        assert_eq!(busy.sign_in(&env.app, id).await?.location, "/");
    }
    let mut request = form(
        "/api/v1/login",
        "",
        r#"{"email":"admin@example.com","password":"correct horse battery"}"#,
    )?;
    request.extensions_mut().insert(ConnectInfo(busy.address));
    assert_eq!(
        router(env.app.clone()).oneshot(request).await?.status(),
        StatusCode::NO_CONTENT
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn next_is_a_path_on_this_origin_or_nothing() -> anyhow::Result<()> {
    assert_eq!(sso::safe_next("/runs/5?x=1#a"), "/runs/5?x=1#a");
    for bad in [
        "//evil.example",
        "/\\evil.example",
        "https://evil.example",
        "http://evil.example/",
        "javascript:alert(1)",
        "evil.example",
        "",
        " /x",
        "/ x",
        "/\t/evil.example",
        "/\n/evil.example",
        "/\r\n/evil",
        "/x\\y",
        "\\\\evil.example",
        "/%0d%0aSet-Cookie: x=1x\u{0}",
    ] {
        assert_eq!(sso::safe_next(bad), "/", "{bad:?}");
    }
    assert_eq!(sso::safe_next(&"/a".repeat(200)), "/");
    // And through the whole flow: the one we are sent to is what we asked for, if it is ours.
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    for (next, expect) in [
        ("/runs/7", "/runs/7"),
        ("//evil.example", "/"),
        ("https://evil.example", "/"),
        ("/%2F/ok", "/%2F/ok"),
    ] {
        let mut browser = Browser::at("198.51.100.22");
        let enc = reqwest::Url::parse_with_params("http://x/", [("next", next)])?
            .query()
            .unwrap_or_default()
            .to_owned();
        let started = browser.start(&env.app, id, &format!("?{enc}")).await?;
        let callback = Browser::at_provider(&started.location).await?.unwrap();
        assert_eq!(
            browser.back(&env.app, &callback).await?.location,
            expect,
            "{next}"
        );
    }
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_misbehaving_token_endpoint_ends_the_sign_in_without_hanging_or_leaking()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    env.app.sso.http.set_timeout(Duration::from_millis(800));
    let capture = logs();
    let modes = [
        ("a 500", Mode::Status(500), "answered 500"),
        ("a 400 with an error", Mode::Status(400), "answered 400"),
        ("a redirect", Mode::Redirect, "answered 302"),
        ("a hang", Mode::Hang, "timed out"),
        ("two megabytes", Mode::Giant, "larger than"),
        ("a body that never ends", Mode::Drip, "cut off or too slow"),
        ("not JSON", Mode::Garbage, "not JSON"),
    ];
    for (name, mode, reason) in modes {
        env.fake.edit(|d| d.mode = mode);
        let mut browser = Browser::at("198.51.100.23");
        let began = std::time::Instant::now();
        let end = browser.sign_in(&env.app, id).await?;
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{name} took {:?}",
            began.elapsed()
        );
        assert!(failed(&end).is_some() && !browser.signed_in(), "{name}");
        assert!(!end.body.contains(LEAK));
        let log = reasons(&env).await?;
        assert!(
            log.lines().last().unwrap_or_default().contains(reason),
            "{name}: {log}"
        );
    }
    // The redirect was not followed.
    assert_eq!(env.fake.hits().elsewhere, 0);
    let log = String::from_utf8(capture.0.lock().unwrap().clone())?;
    assert!(!log.contains(LEAK) && !log.contains(SECRET));
    assert!(!reasons(&env).await?.contains(LEAK));
    env.done();
    Ok(())
}

fn logs() -> super::tests::Logs {
    super::tests::captured_logs()
}

#[tokio::test]
async fn secrets_and_tokens_are_in_no_response_no_log_no_audit_row_and_not_in_the_file()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let capture = logs();
    let id = env.provider("authbridge", |_| {}).await?;
    // The access token also goes to userinfo, and the picture is fetched.
    let picture = format!("{}/picture", env.fake.url);
    env.fake
        .edit(|d| d.userinfo = Some(json!({"sub": "sub-1", "picture": picture})));
    let mut browser = Browser::at("198.51.100.24");
    let started = browser.start(&env.app, id, "").await?;
    let callback = Browser::at_provider(&started.location).await?.unwrap();
    let end = browser.back(&env.app, &callback).await?;
    assert_eq!(end.location, "/");
    assert_eq!((env.fake.hits().userinfo, env.fake.hits().picture), (1, 1));
    let (id_token, access, code) = env.fake.edit(|d| {
        let code = reqwest::Url::parse(&callback).ok().and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "code")
                .map(|(_, v)| v.into_owned())
        });
        (
            d.issued_id_token.clone(),
            d.access_token.clone(),
            code.unwrap_or_default(),
        )
    });
    let session = browser.jar["flowgrid_session"].clone();
    let verifier = env.fake.last_token_request().form["code_verifier"].clone();
    let secrets = [
        SECRET,
        id_token.as_str(),
        access.as_str(),
        code.as_str(),
        verifier.as_str(),
    ];
    assert!(secrets.iter().all(|s| s.len() > 20));

    // Every API answer an admin can get.
    for uri in [
        "/api/v1/sso/providers",
        "/api/v1/sso/identities",
        "/api/v1/audit",
        "/api/v1/users",
        "/api/v1/session",
    ] {
        let (_, text) = reply(&env.app, page(uri, &env.admin)?).await?;
        for secret in secrets {
            assert!(!text.contains(secret), "{uri} holds a secret");
        }
    }
    let (_, text) = env.admin("/api/v1/sso/providers", Value::Null).await?;
    assert!(text.contains("\"has_secret\":true"));
    // The log, and the audit rows.
    let log = String::from_utf8(capture.0.lock().unwrap().clone())?;
    assert!(log.contains("auth.sso_login"), "no log at all");
    let rows = env.audit().await?.join("\n");
    for secret in secrets.iter().chain([&session.as_str()]) {
        assert!(!log.contains(secret), "a log line holds a secret");
        assert!(!rows.contains(secret), "an audit row holds a secret");
    }
    // The file: a `strings` over the database and its journal.
    sqlx::query("PRAGMA wal_checkpoint(FULL)")
        .execute(&env.app.db)
        .await?;
    for name in ["flowgrid.db", "flowgrid.db-wal"] {
        let bytes = std::fs::read(env.dir.join(name)).unwrap_or_default();
        for secret in secrets.iter().chain([&session.as_str()]) {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "{name} holds {secret}"
            );
        }
    }
    // What is stored is what the master key opens.
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT client_secret FROM sso_providers")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(
        env.app.key.open(&sso::secret_purpose(id), &sealed)?,
        SECRET.as_bytes()
    );
    assert!(
        env.app
            .key
            .open(&sso::secret_purpose(id + 1), &sealed)
            .is_err()
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn two_callbacks_with_one_state_make_one_session() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.25");
    let started = browser.start(&env.app, id, "").await?;
    let callback = Browser::at_provider(&started.location).await?.unwrap();
    let path = callback
        .strip_prefix("https://ci.example")
        .unwrap_or(&callback)
        .to_owned();
    let cookie = browser.cookie();
    let go = || {
        let mut one = Browser::at("198.51.100.25");
        one.jar = browser.jar.clone();
        let (app, path) = (env.app.clone(), path.clone());
        async move {
            one.get(&app, &path)
                .await
                .map(|r| (r.location, one.jar.contains_key("flowgrid_session")))
        }
    };
    let (a, b) = tokio::join!(go(), go());
    let (a, b) = (a?, b?);
    assert_eq!(
        [a.1, b.1].iter().filter(|s| **s).count(),
        1,
        "{a:?} {b:?} {cookie}"
    );
    assert_eq!(
        env.n("SELECT COUNT(*) FROM sessions WHERE user_id = 2")
            .await?,
        1
    );
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);
    // And the provider was asked once.
    assert_eq!(env.fake.hits().token, 1);
    env.done();
    Ok(())
}

#[tokio::test]
async fn signing_in_replaces_the_session_the_browser_had() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.26");
    browser.jar.insert(
        "flowgrid_session".into(),
        env.admin.trim_start_matches("flowgrid_session=").into(),
    );
    let (code, _) = reply(&env.app, page("/api/v1/projects", &browser.cookie())?).await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(browser.sign_in(&env.app, id).await?.location, "/");
    // The admin's old session is over: nothing fixed in advance survives the sign-in.
    let (code, _) = reply(&env.app, page("/api/v1/projects", &env.admin)?).await?;
    assert_eq!(code, StatusCode::UNAUTHORIZED);
    env.done();
    Ok(())
}

#[tokio::test]
async fn logging_out_goes_to_the_provider_with_a_hint_when_it_has_a_logout() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("authbridge", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.27");
    browser.sign_in(&env.app, id).await?;
    let id_token = env.fake.edit(|d| d.issued_id_token.clone());
    // The hint is sealed, so it is not in the file as sent.
    let sealed: Vec<u8> =
        sqlx::query_scalar("SELECT id_token FROM sessions WHERE sso_provider_id IS NOT NULL")
            .fetch_one(&env.app.db)
            .await?;
    assert!(
        !sealed
            .windows(20)
            .any(|w| id_token.as_bytes().windows(20).any(|t| t == w))
    );
    let mut request = form("/api/v1/logout", &browser.cookie(), "")?;
    request
        .extensions_mut()
        .insert(ConnectInfo(browser.address));
    let response = router(env.app.clone()).oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 1 << 16).await?;
    let redirect = serde_json::from_slice::<Value>(&body)?["redirect"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let url = reqwest::Url::parse(&redirect)?;
    let q: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(url.path(), "/end-session");
    assert_eq!(q["id_token_hint"], id_token);
    assert_eq!(q["client_id"], CLIENT_ID);
    // Built from the external URL alone, and it is what the provider has registered.
    assert_eq!(q["post_logout_redirect_uri"], "https://ci.example/login");
    assert!(q["state"].len() >= 16);
    assert!(Browser::at_provider(&redirect).await?.is_some());
    // Locally the session is over.
    let (code, _) = reply(&env.app, page("/api/v1/projects", &browser.cookie())?).await?;
    assert_eq!(code, StatusCode::UNAUTHORIZED);

    // A provider with no logout of its own: plain logout. So is a password session.
    env.fake.edit(|d| d.end_session = false);
    env.app.sso.forget(id);
    let mut again = Browser::at("198.51.100.27");
    again.sign_in(&env.app, id).await?;
    assert_eq!(
        reply(&env.app, form("/api/v1/logout", &again.cookie(), "")?)
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        reply(&env.app, form("/api/v1/logout", &env.admin, "")?)
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn sso_is_unavailable_without_a_secure_external_url_and_says_why() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let (_, text) = env.admin("/api/v1/sso/providers", Value::Null).await?;
    let listing: Value = serde_json::from_str(&text)?;
    assert!(listing["unavailable"].is_null());
    assert_eq!(
        listing["providers"][0]["redirect_uri"],
        format!("https://ci.example/api/auth/oidc/{id}/callback")
    );
    assert_eq!(listing["post_logout_uri"], "https://ci.example/login");
    // The sign-in page asks, with no session, and gets the enabled ones.
    let (_, session) = reply(&env.app, page("/api/v1/session", "")?).await?;
    let session: Value = serde_json::from_str(&session)?;
    assert_eq!(session["sso"][0]["name"], "generic sso");
    assert!(!session.to_string().contains(SECRET) && !session.to_string().contains(&env.fake.url));
    // Once signed in, the list is not sent again.
    let (_, session) = reply(&env.app, page("/api/v1/session", &env.admin)?).await?;
    assert_eq!(serde_json::from_str::<Value>(&session)?["sso"], json!([]));

    env.done();
    // No external URL, a plain http one, and loopback http for development.
    let cases = [
        (None, "--external-url"),
        (Some("http://ci.example"), "must be https"),
        (Some("http://localhost:5177"), ""),
        (Some("http://127.0.0.1:8080"), ""),
        (Some("http://localhost.evil.example"), "must be https"),
        (Some("https://ci.example"), ""),
    ];
    for (url, why) in cases {
        let (app, dir) = test_app().await?;
        let inner = std::sync::Arc::try_unwrap(app)
            .ok()
            .ok_or_else(|| anyhow::anyhow!("shared"))?;
        let app: App = std::sync::Arc::new(Inner {
            external_url: url.map(str::to_owned),
            ..inner
        });
        let reason = sso::unavailable(&app);
        assert_eq!(reason.is_none(), why.is_empty(), "{url:?}");
        if !why.is_empty() {
            assert!(reason.unwrap_or_default().contains(why), "{url:?}");
            assert!(sso::buttons(&app).await?.is_empty());
            // And a start is refused whatever the provider table says.
            let started = Browser::at("198.51.100.29").start(&app, 1, "").await?;
            assert!(failed(&started).is_some());
        }
        std::fs::remove_dir_all(dir).ok();
    }
    Ok(())
}

#[tokio::test]
async fn providers_are_validated_audited_and_never_give_their_secret_back() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env
        .provider("authbridge", |b| {
            b["domains"] = json!("Example.com, corp.example")
        })
        .await?;
    let (_, text) = env.admin("/api/v1/sso/providers", Value::Null).await?;
    assert!(text.contains("\"domains\":\"example.com corp.example\"") && !text.contains(SECRET));
    // Bad input.
    for (field, value) in [
        ("name", json!("")),
        ("name", json!("x".repeat(41))),
        ("kind", json!("saml")),
        ("client_id", json!("a b")),
        ("scopes", json!("email profile")),
        ("scopes", json!("openid <script>")),
        ("domains", json!("not a domain!")),
        ("client_secret", json!("x".repeat(513))),
    ] {
        let mut body = env.body("generic");
        body["name"] = json!("fresh");
        body[field] = value.clone();
        let (code, _) = env.admin("/api/v1/sso/providers", body).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{field} {value}");
    }
    let mut extra = env.body("generic");
    extra["admin"] = json!(true);
    assert_eq!(
        env.admin("/api/v1/sso/providers", extra).await?.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // A name is taken, whatever its case.
    let mut dup = env.body("generic");
    dup["name"] = json!("AUTHBRIDGE sso");
    assert_eq!(
        env.admin("/api/v1/sso/providers", dup).await?.0,
        StatusCode::CONFLICT
    );

    // Without a secret in the body the stored one stays. With one, it is replaced.
    let mut body = env.body("authbridge");
    body.as_object_mut().map(|o| o.remove("client_secret"));
    body["enabled"] = json!(false);
    assert_eq!(
        env.admin(&format!("/api/v1/sso/providers/{id}"), body.clone())
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT client_secret FROM sso_providers")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(
        env.app.key.open(&sso::secret_purpose(id), &sealed)?,
        SECRET.as_bytes()
    );
    body["client_secret"] = json!("a different secret value");
    env.admin(&format!("/api/v1/sso/providers/{id}"), body)
        .await?;
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT client_secret FROM sso_providers")
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(
        env.app.key.open(&sso::secret_purpose(id), &sealed)?,
        b"a different secret value"
    );
    // A disabled provider is not offered and cannot be started.
    let (_, session) = reply(&env.app, page("/api/v1/session", "")?).await?;
    assert_eq!(serde_json::from_str::<Value>(&session)?["sso"], json!([]));
    assert!(failed(&Browser::at("198.51.100.28").start(&env.app, id, "").await?).is_some());
    assert_eq!(env.fake.hits().authorize, 0);

    // Unlink, set an email, delete: each one a row. Nothing in them is a secret.
    env.admin(
        &format!("/api/v1/sso/providers/{id}"),
        env.body("authbridge"),
    )
    .await?;
    Browser::at("198.51.100.28").sign_in(&env.app, id).await?;
    let identity = env.n("SELECT id FROM user_identities").await?;
    let user = env.n("SELECT user_id FROM user_identities").await?;
    assert_eq!(
        env.admin(
            &format!("/api/v1/users/{user}"),
            json!({"email": "not an address"})
        )
        .await?
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        env.admin(
            &format!("/api/v1/users/{user}"),
            json!({"email": "a@example.com"})
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        env.admin("/api/v1/users/1", json!({"email": "A@example.com"}))
            .await?
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        env.admin(
            &format!("/api/v1/sso/identities/{identity}/unlink"),
            json!({})
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        env.n("SELECT COUNT(*) FROM sessions WHERE sso_provider_id IS NOT NULL")
            .await?,
        0
    );
    assert_eq!(
        env.admin(
            &format!("/api/v1/sso/identities/{identity}/unlink"),
            json!({})
        )
        .await?
        .0,
        StatusCode::NOT_FOUND
    );
    Browser::at("198.51.100.28").sign_in(&env.app, id).await?;
    assert_eq!(
        env.n("SELECT COUNT(*) FROM sessions WHERE sso_provider_id IS NOT NULL")
            .await?,
        1
    );
    assert_eq!(
        env.admin(&format!("/api/v1/sso/providers/{id}/delete"), json!({}))
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(env.n("SELECT COUNT(*) FROM user_identities").await?, 0);
    assert_eq!(
        env.n("SELECT COUNT(*) FROM sessions WHERE sso_provider_id IS NOT NULL")
            .await?,
        0
    );
    assert_eq!(
        env.admin(&format!("/api/v1/sso/providers/{id}/delete"), json!({}))
            .await?
            .0,
        StatusCode::NOT_FOUND
    );
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_entries WHERE action LIKE '%sso%' OR action = 'user.email_changed' ORDER BY id")
        .fetch_all(&env.app.db)
        .await?;
    for want in [
        "sso.provider_created",
        "sso.provider_updated",
        "user.sso_created",
        "auth.sso_login",
        "user.email_changed",
        "user.sso_unlinked",
        "sso.provider_deleted",
    ] {
        assert!(actions.iter().any(|a| a == want), "{want} in {actions:?}");
    }
    let log = env.audit().await?.join("\n");
    assert!(
        log.contains("client secret")
            && !log.contains("a different secret value")
            && !log.contains(SECRET)
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn the_check_says_what_it_found_in_our_words() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let (_, text) = env
        .admin(&format!("/api/v1/sso/providers/{id}/check"), json!({}))
        .await?;
    assert!(
        text.contains("\"ok\":true") && text.contains("Reached the provider, issuer matches"),
        "{text}"
    );
    env.fake.edit(|d| d.discovery_status = 503);
    let (_, text) = env
        .admin(&format!("/api/v1/sso/providers/{id}/check"), json!({}))
        .await?;
    assert!(
        text.contains("\"ok\":false") && text.contains("answered 503") && !text.contains(LEAK),
        "{text}"
    );
    env.done();
    Ok(())
}

/// Every name in the schema is lower snake case, existing ones and the new ones alike.
#[tokio::test]
async fn every_table_column_index_and_trigger_is_snake_case() -> anyhow::Result<()> {
    let db = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::migrate!().run(&db).await?;
    let snake = |name: &str| {
        !name.is_empty()
            && name.split('_').all(|part| {
                part.chars().next().is_some_and(|c| {
                    c.is_ascii_lowercase() || (c.is_ascii_digit() && !part.is_empty())
                }) && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
            && name.starts_with(|c: char| c.is_ascii_lowercase())
    };
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT type, name FROM sqlite_master
         WHERE type IN ('table', 'index', 'trigger') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
           AND name != '_sqlx_migrations'",
    )
    .fetch_all(&db)
    .await?;
    assert!(objects.len() > 20);
    let mut bad = Vec::new();
    for (kind, name) in &objects {
        if !snake(name) {
            bad.push(format!("{kind} {name}"));
        }
        if kind == "table" {
            let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
                .bind(name)
                .fetch_all(&db)
                .await?;
            bad.extend(
                columns
                    .iter()
                    .filter(|c| !snake(c))
                    .map(|c| format!("column {name}.{c}")),
            );
        }
    }
    assert!(bad.is_empty(), "not snake_case: {bad:?}");
    // The checker itself.
    for no in ["userId", "User", "a-b", "a__b", "_a", "a_", "1a", "a b", ""] {
        assert!(!snake(no), "{no}");
    }
    for yes in ["users", "last_login_at", "sso_providers", "ip6", "a_1"] {
        assert!(snake(yes), "{yes}");
    }
    Ok(())
}

/// A request to the login route, from one address, with the admin's right password.
async fn password_login_from(
    env: &Env,
    address: std::net::SocketAddr,
) -> anyhow::Result<StatusCode> {
    let mut request = form(
        "/api/v1/login",
        "",
        r#"{"email":"admin@example.com","password":"correct horse battery"}"#,
    )?;
    request.extensions_mut().insert(ConnectInfo(address));
    Ok(router(env.app.clone()).oneshot(request).await?.status())
}

#[tokio::test]
async fn an_address_the_provider_made_up_is_never_what_links_someone_else() -> anyhow::Result<()> {
    let env = Env::new().await?;
    // One provider makes users. Another links by email. They do not trust the same people.
    let makes = env
        .provider("generic", |b| b["name"] = json!("makes"))
        .await?;
    let links = env
        .provider("generic", |b| {
            b["name"] = json!("links");
            b["create_users"] = json!(false);
            b["link_by_email"] = json!(true);
        })
        .await?;

    // Mallory signs in at the first, with the address of the CEO, which it calls verified.
    env.register(makes);
    env.fake
        .edit(|d| d.user = User::new("mallory-sub", "ceo@corp.example"));
    assert_eq!(
        Browser::at("198.51.100.60")
            .sign_in(&env.app, makes)
            .await?
            .location,
        "/"
    );
    let mallory: i64 = env
        .n("SELECT id FROM users WHERE email = 'ceo@corp.example'")
        .await?;

    // The real CEO signs in at the second. They must not land in Mallory's account.
    env.register(links);
    env.fake
        .edit(|d| d.user = User::new("ceo-sub", "ceo@corp.example"));
    let mut ceo = Browser::at("198.51.100.61");
    assert!(failed(&ceo.sign_in(&env.app, links).await?).is_some() && !ceo.signed_in());
    assert_eq!(
        env.n(&format!(
            "SELECT COUNT(*) FROM user_identities WHERE user_id = {mallory}"
        ))
        .await?,
        1
    );
    assert_eq!(
        env.n("SELECT COUNT(*) FROM user_identities WHERE sso_provider_id = 2")
            .await?,
        0
    );
    assert!(reasons(&env).await?.contains("no matching user"));

    // Not even when an admin sets that address on someone else afterwards: the one the admin
    // set is the one that counts, and Mallory has a sign-in already.
    let bob = bob(&env, "bob@corp.example").await?;
    env.fake
        .edit(|d| d.user = User::new("bob-1", "bob@corp.example"));
    assert_eq!(
        Browser::at("198.51.100.62")
            .sign_in(&env.app, links)
            .await?
            .location,
        "/"
    );
    assert_eq!(
        env.n(&format!(
            "SELECT COUNT(*) FROM user_identities WHERE user_id = {bob}"
        ))
        .await?,
        1
    );
    // A user with a sign-in at one provider is not linked at a second, even by an address an
    // admin set.
    let more = env
        .provider("generic", |b| {
            b["name"] = json!("links too");
            b["create_users"] = json!(false);
            b["link_by_email"] = json!(true);
        })
        .await?;
    env.register(more);
    env.fake
        .edit(|d| d.user = User::new("bob-2", "bob@corp.example"));
    assert!(failed(&Browser::at("198.51.100.62").sign_in(&env.app, more).await?).is_some());
    assert_eq!(
        env.n(&format!(
            "SELECT COUNT(*) FROM user_identities WHERE user_id = {bob}"
        ))
        .await?,
        1
    );

    // And never an admin: the way in for one is a user who was made one.
    let (code, _) = env
        .admin("/api/v1/users/1", json!({"email": "boss@corp.example"}))
        .await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    env.register(links);
    env.fake
        .edit(|d| d.user = User::new("boss-sub", "boss@corp.example"));
    let mut boss = Browser::at("198.51.100.63");
    assert!(failed(&boss.sign_in(&env.app, links).await?).is_some() && !boss.signed_in());
    assert!(
        reasons(&env)
            .await?
            .contains("linked by email only from an admin group")
    );
    assert_eq!(
        env.n("SELECT COUNT(*) FROM user_identities WHERE user_id = 1")
            .await?,
        0
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn starting_costs_nothing_a_stranger_site_cannot_start_and_flows_are_capped()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let start = format!("/api/auth/oidc/{id}/start");

    // A hundred requests from an image tag on another site: refused, nothing made.
    let mut victim = Browser::at("198.51.100.70");
    for _ in 0..100 {
        let r = victim
            .get_with(&env.app, &start, &[("sec-fetch-site", "cross-site")])
            .await?;
        assert_eq!(r.code, StatusCode::FORBIDDEN);
    }
    assert_eq!(env.app.sso.flows_of("198.51.100.70"), 0);
    assert!(
        victim.jar.is_empty(),
        "a cookie was set for a stranger site"
    );
    // The address can still sign in with a password.
    assert_eq!(
        password_login_from(&env, victim.address).await?,
        StatusCode::NO_CONTENT
    );
    // From our own pages, from a bookmark, from an old browser: all fine.
    for site in [Some("same-origin"), Some("same-site"), Some("none"), None] {
        let headers: Vec<(&str, &str)> = site.map(|s| ("sec-fetch-site", s)).into_iter().collect();
        let r = victim.get_with(&env.app, &start, &headers).await?;
        assert_eq!(r.code, StatusCode::SEE_OTHER, "{site:?}");
        assert!(!r.location.starts_with("/login"), "{site:?}");
    }

    // A flood from one address is not counted against it, and is capped, and does not push
    // another address's sign-in out.
    let mut other = Browser::at("198.51.100.71");
    let started = other.start(&env.app, id, "").await?;
    let back = Browser::at_provider(&started.location).await?.unwrap();
    let mut flood = Browser::at("198.51.100.72");
    for _ in 0..300 {
        assert_eq!(
            flood.start(&env.app, id, "").await?.code,
            StatusCode::SEE_OTHER
        );
    }
    assert!(env.app.sso.flows_of("198.51.100.72") <= 10);
    assert_eq!(
        password_login_from(&env, flood.address).await?,
        StatusCode::NO_CONTENT
    );
    assert_eq!(other.back(&env.app, &back).await?.location, "/");
    env.done();
    Ok(())
}

#[tokio::test]
async fn several_tabs_can_sign_in_at_once_and_a_stray_callback_leaves_the_cookie_alone()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let mut browser = Browser::at("198.51.100.73");
    let mut urls = Vec::new();
    for _ in 0..3 {
        let started = browser.start(&env.app, id, "").await?;
        urls.push(Browser::at_provider(&started.location).await?.unwrap());
    }
    // A page that makes our callback fail does not take the cookie of the sign-ins away.
    let before = browser.cookie();
    let stray = browser
        .get(
            &env.app,
            &format!("/api/auth/oidc/{id}/callback?code=x&state=nope"),
        )
        .await?;
    assert!(failed(&stray).is_some());
    assert_eq!(browser.cookie(), before);
    // The last tab first, then the first: each gets in, and keeps the others' secrets.
    for url in [&urls[2], &urls[0], &urls[1]] {
        assert_eq!(browser.back(&env.app, url).await?.location, "/");
    }
    assert!(
        !browser.jar.contains_key("flowgrid_sso"),
        "spent secrets are still in the cookie"
    );

    // A fourth tab pushes out the oldest of four, and no more.
    let mut busy = Browser::at("198.51.100.74");
    let mut urls = Vec::new();
    for _ in 0..4 {
        let started = busy.start(&env.app, id, "").await?;
        urls.push(Browser::at_provider(&started.location).await?.unwrap());
    }
    assert!(failed(&busy.back(&env.app, &urls[0]).await?).is_some());
    for url in &urls[1..] {
        assert_eq!(busy.back(&env.app, url).await?.location, "/");
    }
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_provider_that_is_down_is_not_asked_again_at_once_and_one_without_pkce_is_refused()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    env.fake.edit(|d| d.discovery_status = 503);
    for _ in 0..10 {
        assert!(failed(&Browser::at("198.51.100.75").start(&env.app, id, "").await?).is_some());
    }
    assert_eq!(
        env.fake.hits().discovery,
        1,
        "every start asked the provider again"
    );
    env.fake.edit(|d| d.discovery_status = 200);
    // The admin's check asks at once.
    let (_, text) = env
        .admin(&format!("/api/v1/sso/providers/{id}/check"), json!({}))
        .await?;
    assert!(text.contains("\"ok\":true"), "{text}");

    // The provider does not say it does PKCE: no sign-in, however well it would do it.
    env.fake.edit(|d| d.pkce_advertised = false);
    env.app.sso.forget(id);
    assert!(failed(&Browser::at("198.51.100.75").start(&env.app, id, "").await?).is_some());
    assert!(reasons(&env).await?.contains("PKCE with S256"));
    assert_eq!(env.fake.hits().authorize, 0);
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_flood_of_failures_is_five_audit_rows_and_a_count() -> anyhow::Result<()> {
    let env = Env::new().await?;
    env.app.sso.set_audited(5);
    let id = env.provider("generic", |_| {}).await?;
    let mut spray = Browser::at("198.51.100.76");
    for n in 0..30 {
        let r = spray
            .get(
                &env.app,
                &format!("/api/auth/oidc/{id}/callback?code=x&state=guess{n}"),
            )
            .await?;
        assert!(failed(&r).is_some());
    }
    assert_eq!(env.audited("auth.sso_login_failed").await?.len(), 5);
    // Another address has its own five.
    let mut other = Browser::at("198.51.100.77");
    for n in 0..8 {
        other
            .get(
                &env.app,
                &format!("/api/auth/oidc/{id}/callback?code=x&state=other{n}"),
            )
            .await?;
    }
    assert_eq!(env.audited("auth.sso_login_failed").await?.len(), 10);
    // A window later the first failure says how many were left out, then has its own row.
    env.app.sso.age_noise(601);
    spray
        .get(
            &env.app,
            &format!("/api/auth/oidc/{id}/callback?code=x&state=again"),
        )
        .await?;
    let rows = env.audited("auth.sso_login_failed").await?;
    assert_eq!(rows.len(), 12);
    assert!(
        rows[10].contains("25 more failed sign-in(s)"),
        "{}",
        rows[10]
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_stored_client_secret_does_not_follow_a_new_issuer_unless_it_is_typed_again()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let other = fake::start().await?;
    let uri = format!("/api/v1/sso/providers/{id}");
    let mut body = env.body("generic");
    body.as_object_mut().map(|o| o.remove("client_secret"));
    // Pointed at another issuer with no secret typed: refused, and nothing changes.
    let mut moved = body.clone();
    moved["issuer"] = json!(other.url.clone());
    let (code, text) = env.admin(&uri, moved.clone()).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("type it again"), "{text}");
    let issuer: String = sqlx::query_scalar("SELECT issuer_url FROM sso_providers WHERE id = ?")
        .bind(id)
        .fetch_one(&env.app.db)
        .await?;
    assert_eq!(issuer, env.fake.url);
    // Every other change keeps the stored secret without asking.
    let mut renamed = body.clone();
    renamed["name"] = json!("renamed");
    assert_eq!(env.admin(&uri, renamed).await?.0, StatusCode::NO_CONTENT);
    // Typed again, the new issuer is taken, with the new secret and not the old one.
    moved["name"] = json!("renamed");
    moved["client_secret"] = json!("typed for the new issuer");
    assert_eq!(env.admin(&uri, moved).await?.0, StatusCode::NO_CONTENT);
    let sealed: Vec<u8> =
        sqlx::query_scalar("SELECT client_secret FROM sso_providers WHERE id = ?")
            .bind(id)
            .fetch_one(&env.app.db)
            .await?;
    assert_eq!(
        env.app.key.open(&sso::secret_purpose(id), &sealed)?,
        b"typed for the new issuer"
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn switching_off_repointing_or_deleting_a_provider_ends_what_it_signed_in()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let alive = |browser: &Browser| {
        let cookie = browser.cookie();
        let app = env.app.clone();
        async move {
            let (code, _) = reply(&app, page("/api/v1/projects", &cookie)?).await?;
            anyhow::Ok(code == StatusCode::OK)
        }
    };
    let put = async |change: Box<dyn Fn(&mut Value)>| {
        let mut body = env.body("generic");
        change(&mut body);
        env.admin(&format!("/api/v1/sso/providers/{id}"), body)
            .await
    };

    let mut a = Browser::at("198.51.100.78");
    assert_eq!(a.sign_in(&env.app, id).await?.location, "/");
    assert!(alive(&a).await?);
    // The admin's own password session is not one of them.
    let (code, _) = reply(&env.app, page("/api/v1/projects", &env.admin)?).await?;
    assert_eq!(code, StatusCode::OK);

    // A rename leaves it.
    assert_eq!(
        put(Box::new(|b| b["name"] = json!("renamed"))).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(alive(&a).await?);
    // Switched off, it ends.
    assert_eq!(
        put(Box::new(|b| {
            b["name"] = json!("renamed");
            b["enabled"] = json!(false);
        }))
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(!alive(&a).await?);
    assert!(
        env.audited("sso.provider_updated")
            .await?
            .last()
            .is_some_and(|l| l.contains("1 session(s) ended"))
    );
    let (code, _) = reply(&env.app, page("/api/v1/projects", &env.admin)?).await?;
    assert_eq!(code, StatusCode::OK);

    // On again, signed in again, and a new issuer ends it.
    assert_eq!(
        put(Box::new(|b| b["name"] = json!("renamed"))).await?.0,
        StatusCode::NO_CONTENT
    );
    let mut b = Browser::at("198.51.100.78");
    assert_eq!(b.sign_in(&env.app, id).await?.location, "/");
    assert!(alive(&b).await?);
    let other = fake::start().await?;
    let there = other.url.clone();
    assert_eq!(
        put(Box::new(move |x| {
            x["name"] = json!("renamed");
            x["issuer"] = json!(there.clone());
        }))
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(!alive(&b).await?);
    assert!(
        env.audited("sso.provider_updated")
            .await?
            .last()
            .is_some_and(|l| l.contains("1 session(s) ended"))
    );

    // Back where it was, signed in once more, and deleting it ends that too.
    assert_eq!(
        put(Box::new(|x| x["name"] = json!("renamed"))).await?.0,
        StatusCode::NO_CONTENT
    );
    let mut c = Browser::at("198.51.100.78");
    assert_eq!(c.sign_in(&env.app, id).await?.location, "/");
    assert!(alive(&c).await?);
    assert_eq!(
        env.admin(&format!("/api/v1/sso/providers/{id}/delete"), json!({}))
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    assert!(!alive(&c).await?);
    assert!(
        env.audited("sso.provider_deleted")
            .await?
            .last()
            .is_some_and(|l| l.contains("1 session(s) ended"))
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn an_account_with_no_password_costs_the_work_of_an_unknown_name() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    assert_eq!(
        Browser::at("198.51.100.79")
            .sign_in(&env.app, id)
            .await?
            .location,
        "/"
    );
    let login = |name: &'static str| {
        let app = env.app.clone();
        async move {
            auth::VERIFIED.with(|v| v.borrow_mut().clear());
            let out = auth::login(
                &app,
                name,
                "any password at all".into(),
                &Default::default(),
            )
            .await
            .map_err(|_| anyhow::anyhow!("login failed inside"))?;
            anyhow::ensure!(out.is_none());
            anyhow::Ok(auth::VERIFIED.with(|v| v.borrow().clone()))
        }
    };
    // What is checked for a name nobody has is the decoy, once. The account with no password
    // is checked against the same decoy: the answer comes after the same Argon2, not before.
    let unknown = login("nobody").await?;
    let decoy = env.app.decoy_hash.get().cloned().unwrap_or_default();
    assert!(decoy.starts_with("$argon2"));
    assert_eq!(unknown, vec![decoy.clone()]);
    assert_eq!(login("alice@example.com").await?, vec![decoy]);
    env.done();
    Ok(())
}

/// Scopes and domains are rows with a position: what an admin types in is what comes back, the
/// authorize address asks for the scopes in that order, and the provider takes them, its sign-ins
/// and its sessions with it when it goes.
#[tokio::test]
async fn scopes_and_domains_keep_the_typed_order_and_go_with_their_provider() -> anyhow::Result<()>
{
    let env = Env::new().await?;
    let id = env
        .provider("generic", |b| {
            b["scopes"] = json!("profile openid email");
            b["domains"] = json!("zeta.example Example.com alpha.example");
        })
        .await?;
    let listed = async || -> anyhow::Result<(String, String)> {
        let (_, text) = env.admin("/api/v1/sso/providers", Value::Null).await?;
        let list: Value = serde_json::from_str(&text)?;
        let me = list["providers"]
            .as_array()
            .and_then(|all| all.iter().find(|p| p["id"] == id))
            .ok_or_else(|| anyhow::anyhow!("not listed: {text}"))?;
        Ok((
            me["scopes"].as_str().unwrap_or_default().to_owned(),
            me["domains"].as_str().unwrap_or_default().to_owned(),
        ))
    };
    let rows = async |table: &str| {
        env.n(&format!(
            "SELECT COUNT(*) FROM {table} WHERE sso_provider_id = {id}"
        ))
        .await
    };
    assert_eq!(
        listed().await?,
        (
            "profile openid email".to_owned(),
            "zeta.example example.com alpha.example".to_owned()
        )
    );
    assert_eq!(
        (
            rows("sso_provider_scopes").await?,
            rows("sso_provider_domains").await?
        ),
        (3, 3)
    );

    // The provider is asked for the scopes as typed.
    let mut browser = Browser::at("198.51.100.90");
    let started = browser.start(&env.app, id, "").await?;
    let query: BTreeMap<_, _> = reqwest::Url::parse(&started.location)?
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(query["scope"], "profile openid email");

    // An edit replaces both lists, in the new order, once each.
    let put = async |scopes: &str, domains: &str| {
        let mut body = env.body("generic");
        body["name"] = json!("generic sso");
        body["scopes"] = json!(scopes);
        body["domains"] = json!(domains);
        env.admin(&format!("/api/v1/sso/providers/{id}"), body)
            .await
    };
    assert_eq!(
        put(
            "email openid email offline_access",
            "example.com, zeta.example example.com"
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        listed().await?,
        (
            "email openid offline_access".to_owned(),
            "example.com zeta.example".to_owned()
        )
    );
    assert_eq!(
        (
            rows("sso_provider_scopes").await?,
            rows("sso_provider_domains").await?
        ),
        (3, 2)
    );
    assert!(
        env.audited("sso.provider_updated")
            .await?
            .last()
            .is_some_and(|l| l.contains("scopes") && l.contains("domains"))
    );
    // No domains: no rows, and anybody may sign in.
    assert_eq!(put("openid", "").await?.0, StatusCode::NO_CONTENT);
    assert_eq!(listed().await?, ("openid".to_owned(), String::new()));
    assert_eq!(rows("sso_provider_domains").await?, 0);
    // A scope the table would refuse is refused first, and the rows stay as they were.
    assert_eq!(
        put(&format!("openid {}", "s".repeat(129)), "").await?.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(listed().await?, ("openid".to_owned(), String::new()));

    // A sign-in leaves an identity and a session behind. Deleting the provider takes all of it.
    assert_eq!(browser.sign_in(&env.app, id).await?.location, "/");
    assert_eq!(rows("user_identities").await?, 1);
    assert_eq!(rows("sessions").await?, 1);
    assert_eq!(
        env.admin(&format!("/api/v1/sso/providers/{id}/delete"), json!({}))
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    for table in [
        "sso_provider_scopes",
        "sso_provider_domains",
        "user_identities",
        "sessions",
    ] {
        assert_eq!(rows(table).await?, 0, "{table}");
    }
    // The user the provider made stays, and so does the admin's own session.
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 2);
    assert_eq!(env.n("SELECT COUNT(*) FROM sessions").await?, 1);
    env.done();
    Ok(())
}

#[tokio::test]
async fn domains_match_in_ascii_and_names_outside_it_are_not_folded_into_ones_that_are()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env
        .provider("generic", |b| b["domains"] = json!("kite.example"))
        .await?;
    // U+212A KELVIN SIGN lower-cases to `k` in Unicode, and must not turn into the listed domain.
    env.fake
        .edit(|d| d.user = User::new("k-1", "eve@\u{212A}ite.example"));
    let mut eve = Browser::at("198.51.100.80");
    assert!(failed(&eve.sign_in(&env.app, id).await?).is_some() && !eve.signed_in());
    assert!(reasons(&env).await?.contains("not on the allowed list"));
    env.fake
        .edit(|d| d.user = User::new("k-2", "ann@KITE.example"));
    assert_eq!(
        Browser::at("198.51.100.80")
            .sign_in(&env.app, id)
            .await?
            .location,
        "/"
    );
    // An address outside ASCII makes no user, and the Kelvin sign is not one.
    let free = env
        .provider("generic", |b| b["name"] = json!("open"))
        .await?;
    env.fake
        .edit(|d| d.user = User::new("k-3", "\u{212A}ev@example.com"));
    let before = env.n("SELECT COUNT(*) FROM users").await?;
    let mut kelvin = Browser::at("198.51.100.80");
    assert!(failed(&kelvin.sign_in(&env.app, free).await?).is_some() && !kelvin.signed_in());
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, before);
    // An admin cannot set an address that is not ASCII either.
    let (code, _) = env
        .admin(
            "/api/v1/users/1",
            json!({"email": "\u{212A}ev@example.com"}),
        )
        .await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    env.done();
    Ok(())
}

#[tokio::test]
async fn the_id_token_kept_for_logout_is_bound_to_its_session_and_the_token_type_is_checked()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("authbridge", |_| {}).await?;
    // Two sessions, two people. Their sealed tokens are swapped in the table.
    let mut first = Browser::at("198.51.100.81");
    env.fake
        .edit(|d| d.user = User::new("s-1", "one@example.com"));
    first.sign_in(&env.app, id).await?;
    let mut second = Browser::at("198.51.100.82");
    env.fake
        .edit(|d| d.user = User::new("s-2", "two@example.com"));
    second.sign_in(&env.app, id).await?;
    let rows: Vec<(String, Vec<u8>)> =
        sqlx::query_as("SELECT token_hash, id_token FROM sessions WHERE sso_provider_id IS NOT NULL ORDER BY rowid")
            .fetch_all(&env.app.db)
            .await?;
    assert_eq!(rows.len(), 2);
    for (mine, theirs) in [(&rows[0], &rows[1]), (&rows[1], &rows[0])] {
        sqlx::query("UPDATE sessions SET id_token = ? WHERE token_hash = ?")
            .bind(&theirs.1)
            .bind(&mine.0)
            .execute(&env.app.db)
            .await?;
    }
    let mut request = form("/api/v1/logout", &first.cookie(), "")?;
    request.extensions_mut().insert(ConnectInfo(first.address));
    let response = router(env.app.clone()).oneshot(request).await?;
    let body = axum::body::to_bytes(response.into_body(), 1 << 16).await?;
    let redirect = serde_json::from_slice::<Value>(&body)?["redirect"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        redirect.contains("/end-session") && !redirect.contains("id_token_hint"),
        "{redirect}"
    );
    assert!(redirect.contains("client_id="));

    // What the token endpoint calls the token must be a bearer token, in any case.
    for (kind, ok) in [
        (Some("Bearer"), true),
        (Some("bearer"), true),
        (Some("BEARER"), true),
        (Some("mac"), false),
        (Some(""), false),
        (None, false),
    ] {
        env.fake.edit(|d| d.token_type = kind);
        let mut browser = Browser::at("198.51.100.83");
        let end = browser.sign_in(&env.app, id).await?;
        assert_eq!(end.location == "/", ok, "{kind:?}");
    }
    assert!(reasons(&env).await?.contains("not of type Bearer"));
    env.done();
    Ok(())
}

/// For looking at the pages by hand, not a test: a provider on loopback that signs anyone in,
/// registered for provider 1 behind `--external-url http://localhost:5177`. It prints its
/// address and runs until it is stopped.
/// `cargo test --bin flowgrid preview_provider -- --ignored --nocapture`
#[tokio::test]
#[ignore = "runs until it is killed"]
async fn preview_provider() -> anyhow::Result<()> {
    let fake = fake::start().await?;
    fake.edit(|d| {
        d.redirect_uri = "http://localhost:5177/api/auth/oidc/1/callback".into();
        d.post_logout_uri = "http://localhost:5177/login".into();
        d.user = User::new("preview-1", "pat@example.com");
    });
    println!("PREVIEW_ISSUER={}", fake.url);
    tokio::time::sleep(Duration::from_secs(4 * 3600)).await;
    Ok(())
}

// --- What the sign-in page is told ---------------------------------------------------------

/// Signs a new browser in and says what kind of refusal the sign-in page was told of.
async fn refused(env: &Env, id: i64, ip: &str) -> anyhow::Result<String> {
    let mut browser = Browser::at(ip);
    let end = browser.sign_in(&env.app, id).await?;
    assert!(!browser.signed_in(), "{}", end.location);
    // The reference, the kind, and nothing else: no reason, address or detail.
    let reference = failed(&end).unwrap_or_default();
    let kind = why(&end).to_owned();
    let tail = if kind.is_empty() {
        String::new()
    } else {
        format!("&why={kind}")
    };
    assert_eq!(reference.len(), 8, "{}", end.location);
    assert_eq!(end.location, format!("/login?sso_error={reference}{tail}"));
    Ok(kind)
}

#[tokio::test]
async fn a_refusal_that_is_about_the_person_says_so_and_a_set_up_fault_does_not()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let strict = env
        .provider("google", |b| {
            b["domains"] = json!("example.com");
            b["link_by_email"] = json!(true);
        })
        .await?;
    let shut = env
        .provider("generic", |b| {
            b["name"] = json!("shut");
            b["create_users"] = json!(false);
        })
        .await?;
    let taking = env
        .provider("generic", |b| b["name"] = json!("taking"))
        .await?;
    let person = |email: &str, hd: Option<&str>| {
        let mut user = User::new(email, email);
        user.hd = hd.map(str::to_owned);
        env.fake.edit(|d| d.user = user);
    };

    env.register(strict);
    person("out@elsewhere.org", Some("elsewhere.org"));
    assert_eq!(refused(&env, strict, "198.51.100.101").await?, "access");
    person("no-hd@example.com", None);
    assert_eq!(refused(&env, strict, "198.51.100.102").await?, "access");
    env.fake.edit(|d| d.user.email_verified = Some(false));
    assert_eq!(refused(&env, strict, "198.51.100.103").await?, "email");
    // The admin's address is never linked.
    sqlx::query("UPDATE users SET email = 'boss@example.com' WHERE is_admin = 1")
        .execute(&env.app.db)
        .await?;
    person("boss@example.com", Some("example.com"));
    assert_eq!(refused(&env, strict, "198.51.100.104").await?, "access");

    env.register(shut);
    person("nobody@example.com", None);
    assert_eq!(refused(&env, shut, "198.51.100.105").await?, "access");

    env.register(taking);
    bob(&env, "bob@example.com").await?;
    person("bob@example.com", None);
    assert_eq!(refused(&env, taking, "198.51.100.106").await?, "access");
    person("new@example.com", None);
    env.fake.edit(|d| d.user.email_verified = None);
    assert_eq!(refused(&env, taking, "198.51.100.107").await?, "email");
    // A disabled user, after one good sign-in.
    person("carol@example.com", None);
    let mut carol = Browser::at("198.51.100.108");
    assert_eq!(carol.sign_in(&env.app, taking).await?.location, "/");
    sqlx::query("UPDATE users SET disabled = 1 WHERE email = 'carol@example.com'")
        .execute(&env.app.db)
        .await?;
    assert_eq!(refused(&env, taking, "198.51.100.109").await?, "access");

    // Set-up faults: a signature that does not verify, a code that cannot be traded, a
    // provider that is switched off.
    env.fake.edit(|d| d.signer.key = Key::Rogue);
    assert_eq!(refused(&env, taking, "198.51.100.110").await?, "");
    env.fake.edit(|d| {
        d.signer.key = Key::RsaA;
        d.mode = Mode::Status(500);
    });
    assert_eq!(refused(&env, taking, "198.51.100.111").await?, "");
    env.fake.edit(|d| d.mode = Mode::Normal);
    let mut body = env.body("generic");
    body["name"] = json!("taking");
    body["enabled"] = json!(false);
    env.admin(&format!("/api/v1/sso/providers/{taking}"), body)
        .await?;
    assert_eq!(refused(&env, taking, "198.51.100.112").await?, "");
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_sign_in_that_another_try_would_fix_says_so() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let callback =
        |id: i64, query: &str| format!("/api/auth/oidc/{id}/callback?code=x&state={query}");
    let state_of = |url: &str| -> String {
        reqwest::Url::parse(url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    };
    let mut me = Browser::at("198.51.100.120");
    assert_eq!(
        why(&me.get(&env.app, &callback(id, "nope")).await?),
        "retry"
    );
    // Another provider's state.
    let state = state_of(&me.start(&env.app, id, "").await?.location);
    let r = me.get(&env.app, &callback(id + 1, &state)).await?;
    assert_eq!(why(&r), "retry");
    // Another browser.
    let state = state_of(&me.start(&env.app, id, "").await?.location);
    let mut thief = Browser::at("198.51.100.121");
    assert_eq!(
        why(&thief.get(&env.app, &callback(id, &state)).await?),
        "retry"
    );
    // Expired.
    let state = state_of(&me.start(&env.app, id, "").await?.location);
    env.app.sso.expire_flows();
    assert_eq!(
        why(&me.get(&env.app, &callback(id, &state)).await?),
        "retry"
    );
    // The provider saying no is about the person. Any other error code is not.
    for (error, kind) in [("access_denied", "access"), ("invalid_scope", "")] {
        let state = state_of(&me.start(&env.app, id, "").await?.location);
        let r = me
            .get(
                &env.app,
                &format!("/api/auth/oidc/{id}/callback?error={error}&state={state}"),
            )
            .await?;
        assert_eq!(why(&r), kind, "{error}");
    }
    // Held after too many.
    let mut held = Browser::at("198.51.100.122");
    for _ in 0..50 {
        let _ = env
            .app
            .limiter
            .strike_address("198.51.100.122", super::now());
    }
    assert_eq!(why(&held.get(&env.app, &callback(id, "x")).await?), "retry");
    env.done();
    Ok(())
}

// --- Name and picture ----------------------------------------------------------------------

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake";

/// The signed-in person's `name` and `avatar`, as the session says them.
async fn shown(env: &Env, browser: &Browser) -> anyhow::Result<(String, Value)> {
    let (_, body) = reply(&env.app, page("/api/v1/session", &browser.cookie())?).await?;
    let who: Value = serde_json::from_str(&body)?;
    let name = who["user"]["name"].as_str().unwrap_or("?").to_owned();
    Ok((name, who["user"]["avatar"].clone()))
}

/// The picture route's status, type and bytes.
async fn picture(app: &App, uri: &str, cookie: &str) -> anyhow::Result<(u16, String, Vec<u8>)> {
    let response = router(app.clone()).oneshot(page(uri, cookie)?).await?;
    let code = response.status().as_u16();
    let kind = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = axum::body::to_bytes(response.into_body(), 2 << 20).await?;
    Ok((code, kind, body.to_vec()))
}

async fn sign_in(env: &Env, id: i64) -> anyhow::Result<Browser> {
    let mut browser = Browser::at("198.51.100.130");
    let end = browser.sign_in(&env.app, id).await?;
    assert_eq!(end.location, "/");
    Ok(browser)
}

#[tokio::test]
async fn a_name_and_picture_in_the_id_token_are_kept_and_served() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("authbridge", |_| {}).await?;
    let address = format!("{}/picture", env.fake.url);
    env.fake.edit(|d| {
        d.user.name = "  Ada\u{7}\nLovelace ".into();
        d.user.extra.insert("picture".into(), json!(address));
        // There is a userinfo endpoint, and nothing is missing, so it is not asked.
        d.userinfo = Some(json!({"sub": "sub-1", "name": "Not asked"}));
    });
    let browser = sign_in(&env, id).await?;
    assert_eq!(env.fake.hits().userinfo, 0);
    let (name, avatar) = shown(&env, &browser).await?;
    assert_eq!(name, "AdaLovelace");
    let hash = crate::hash::sha256_hex(PNG);
    let avatar = avatar.as_str().unwrap_or_default().to_owned();
    let user = env.n("SELECT user_id FROM user_avatars").await?;
    assert_eq!(
        avatar,
        format!("/api/v1/users/{user}/avatar?v={}", &hash[..12])
    );
    // The stored type is the bytes', not the `text/html` the server claimed.
    let (code, kind, bytes) = picture(&env.app, &avatar, &browser.cookie()).await?;
    assert_eq!(
        (code, kind.as_str(), bytes.as_slice()),
        (200, "image/png", PNG)
    );
    // Anyone signed in may see it, nobody else, and a user without one has none.
    assert_eq!(picture(&env.app, &avatar, &env.admin).await?.0, 200);
    assert_eq!(picture(&env.app, &avatar, "").await?.0, 401);
    let none = picture(&env.app, "/api/v1/users/1/avatar", &env.admin).await?;
    assert_eq!(none.0, 404);
    // The admin's list has both.
    let (_, list) = env.admin("/api/v1/users", Value::Null).await?;
    let list: Value = serde_json::from_str(&list)?;
    let listed = list
        .as_array()
        .and_then(|l| l.iter().find(|u| u["id"] == user))
        .cloned()
        .unwrap_or_default();
    assert_eq!(listed["name"], "AdaLovelace");
    assert_eq!(listed["avatar"], avatar.as_str());

    // A provider that sends neither, or a picture that cannot be had, changes nothing.
    env.fake.bend(|claims| {
        claims.remove("name");
        claims.remove("picture");
    });
    env.fake.edit(|d| d.userinfo = None);
    let browser = sign_in(&env, id).await?;
    assert_eq!(
        shown(&env, &browser).await?,
        ("AdaLovelace".into(), json!(avatar))
    );
    env.fake.edit(|d| {
        d.tweak = None;
        d.user.name = "x".repeat(300);
        d.picture = b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec();
    });
    let browser = sign_in(&env, id).await?;
    let (name, kept) = shown(&env, &browser).await?;
    assert_eq!((name.len(), kept), (100, json!(avatar)));
    // A new name and picture replace the old ones.
    env.fake.edit(|d| {
        d.user.name = "Ada".into();
        d.picture = b"GIF89a-new".to_vec();
    });
    let browser = sign_in(&env, id).await?;
    let (name, new) = shown(&env, &browser).await?;
    assert_eq!(name, "Ada");
    assert_ne!(new, json!(avatar));
    let new = new.as_str().unwrap_or_default();
    assert_eq!(
        picture(&env.app, new, &browser.cookie()).await?.1,
        "image/gif"
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn what_the_id_token_lacks_comes_from_userinfo_about_the_same_subject() -> anyhow::Result<()>
{
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let address = format!("{}/picture", env.fake.url);
    env.fake.bend(|claims| {
        claims.remove("name");
    });
    // Somebody else's answer is not used, not a part of it.
    env.fake.edit(|d| {
        d.userinfo = Some(json!({"sub": "sub-2", "name": "Mallory", "picture": address}));
    });
    let browser = sign_in(&env, id).await?;
    assert_eq!(shown(&env, &browser).await?, (String::new(), Value::Null));
    assert_eq!((env.fake.hits().userinfo, env.fake.hits().picture), (1, 0));
    env.fake.edit(|d| {
        d.userinfo = Some(json!({"sub": "sub-1", "name": "Alice", "picture": address}));
    });
    let browser = sign_in(&env, id).await?;
    let (name, avatar) = shown(&env, &browser).await?;
    assert_eq!(name, "Alice");
    assert!(avatar.is_string(), "{avatar}");
    env.done();
    Ok(())
}

#[tokio::test]
async fn a_picture_that_is_too_big_not_an_image_or_near_us_is_refused_and_the_sign_in_is_not()
-> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env.provider("generic", |_| {}).await?;
    let own = format!("{}/picture", env.fake.url);
    // `localhost` is not the issuer's host (`127.0.0.1`), so it is held to the public rule.
    let other = own.replace("127.0.0.1", "localhost");
    let mut too_big = PNG.to_vec();
    too_big.resize((1 << 20) + 1, 0);
    let cases = [
        (own.as_str(), too_big, 1),
        (own.as_str(), b"<svg/>".to_vec(), 1),
        (other.as_str(), PNG.to_vec(), 0),
        ("https://10.1.2.3/p.png", PNG.to_vec(), 0),
    ];
    for (address, bytes, called) in cases {
        let claim = address.to_owned();
        env.fake.bend(move |claims| {
            claims.insert("picture".into(), json!(claim));
        });
        env.fake.edit(|d| d.picture = bytes);
        let before = env.fake.hits().picture;
        let browser = sign_in(&env, id).await?;
        assert_eq!(shown(&env, &browser).await?.1, Value::Null, "{address}");
        assert_eq!(env.fake.hits().picture - before, called, "{address}");
    }
    assert_eq!(env.n("SELECT COUNT(*) FROM user_avatars").await?, 0);
    // Exactly the limit is kept.
    let mut full = PNG.to_vec();
    full.resize(1 << 20, 0);
    env.fake.edit(|d| {
        d.picture = full;
        d.tweak = None;
        d.user.extra.insert("picture".into(), json!(own));
    });
    sign_in(&env, id).await?;
    assert_eq!(
        env.n("SELECT length(image) FROM user_avatars").await?,
        1 << 20
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn an_admin_sets_and_clears_a_name_and_the_log_has_it() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let add = |name: &str| json!({"email": "bob@example.com", "password": "bob's long password", "name": name});
    for bad in ["x".repeat(101), "a\u{0}b".into(), "two\nlines".into()] {
        let (code, text) = env.admin("/api/v1/users", add(&bad)).await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{bad:?}");
        assert!(text.contains("Name: at most 100 characters."), "{text}");
    }
    let long = "é".repeat(100);
    let (code, text) = env
        .admin("/api/v1/users", add(&format!(" {long} ")))
        .await?;
    assert_eq!(code, StatusCode::OK, "{text}");
    let id = serde_json::from_str::<Value>(&text)?["id"]
        .as_i64()
        .unwrap_or_default();
    let uri = format!("/api/v1/users/{id}");
    let name = || async {
        let row: String = sqlx::query_scalar("SELECT name FROM users WHERE id = ?")
            .bind(id)
            .fetch_one(&env.app.db)
            .await?;
        anyhow::Ok(row)
    };
    assert_eq!(name().await?, long);
    let (code, _) = env.admin(&uri, json!({"name": "x".repeat(101)})).await?;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    for (sent, stored) in [("  Bob  ", "Bob"), ("Bob", "Bob"), ("", "")] {
        let (code, _) = env.admin(&uri, json!({"name": sent})).await?;
        assert_eq!(code, StatusCode::NO_CONTENT);
        assert_eq!(name().await?, stored);
    }
    // Another change leaves the name alone.
    env.admin(&uri, json!({"name": "Bob"})).await?;
    env.admin(&uri, json!({"admin": false})).await?;
    assert_eq!(name().await?, "Bob");
    // Once for each real change.
    assert_eq!(env.audited("user.name_changed").await?.len(), 3);
    let changes = env
        .n("SELECT COUNT(*) FROM audit_changes WHERE field = 'name'")
        .await?;
    assert_eq!(changes, 4);
    env.done();
    Ok(())
}

// --- Group rules -----------------------------------------------------------------------------

/// The person at the provider, with this `groups` claim in the ID token (`null`: no claim).
fn person(env: &Env, sub: &str, email: &str, groups: Value) {
    env.fake.edit(|d| {
        d.user = User::new(sub, email);
        if !groups.is_null() {
            d.user.extra.insert("groups".into(), groups);
        }
    });
}

async fn is_admin(env: &Env, email: &str) -> anyhow::Result<i64> {
    env.n(&format!(
        "SELECT is_admin FROM users WHERE email = '{email}'"
    ))
    .await
}

/// Whether a new browser gets in. A refusal here is always one about the person.
async fn gets_in(env: &Env, provider: i64) -> anyhow::Result<bool> {
    env.register(provider);
    let mut browser = Browser::at("198.51.100.60");
    let end = browser.sign_in(&env.app, provider).await?;
    if !browser.signed_in() {
        assert_eq!(why(&end), "access", "{}", reasons(env).await?);
    }
    Ok(browser.signed_in())
}

#[tokio::test]
async fn group_lists_are_cleaned_bounded_and_refused_for_google() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env
        .provider("generic", |b| {
            b["allowed_groups"] = json!("Engineering, CI admins\r\n CI admins ,,\n\n");
            b["admin_groups"] = json!("Platform Admins");
        })
        .await?;
    let (_, text) = env.admin("/api/v1/sso/providers", Value::Null).await?;
    let listed = &serde_json::from_str::<Value>(&text)?["providers"][0];
    assert_eq!(listed["allowed_groups"], "Engineering, CI admins");
    assert_eq!(listed["admin_groups"], "Platform Admins");

    // At most 20 names of 128 characters, with no control character.
    let many = |n: usize| {
        (0..n)
            .map(|i| format!("g{i}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut n = 0;
    for field in ["allowed_groups", "admin_groups"] {
        for (value, code) in [
            (many(20), StatusCode::OK),
            ("é".repeat(128), StatusCode::OK),
            (many(21), StatusCode::BAD_REQUEST),
            ("x".repeat(129), StatusCode::BAD_REQUEST),
            ("a\u{1}b".into(), StatusCode::BAD_REQUEST),
            ("a\tb".into(), StatusCode::BAD_REQUEST),
        ] {
            n += 1;
            let mut body = env.body("generic");
            body["name"] = json!(format!("bounds {n}"));
            body[field] = json!(value);
            let (got, text) = env.admin("/api/v1/sso/providers", body).await?;
            assert_eq!(got, code, "{field} {value:?} {text}");
        }
        // Google sends no groups, so a rule there would shut everybody out, or do nothing.
        let mut body = env.body("google");
        body[field] = json!("staff");
        let (got, _) = env.admin("/api/v1/sso/providers", body).await?;
        assert_eq!(got, StatusCode::BAD_REQUEST, "google {field}");
        // A change that leaves a list out is refused, not read as "no rule".
        let mut body = env.body("generic");
        body.as_object_mut().map(|o| o.remove(field));
        let (got, _) = env
            .admin(&format!("/api/v1/sso/providers/{id}"), body)
            .await?;
        assert_eq!(got, StatusCode::UNPROCESSABLE_ENTITY, "{field} left out");
    }
    let mut body = env.body("generic");
    body["allowed_groups"] = json!("Engineering");
    let (got, _) = env
        .admin(&format!("/api/v1/sso/providers/{id}"), body)
        .await?;
    assert_eq!(got, StatusCode::NO_CONTENT);
    let changed = env.audited("sso.provider_updated").await?.join("\n");
    assert!(
        changed.contains("allowed groups") && changed.contains("admin groups"),
        "{changed}"
    );
    env.done();
    Ok(())
}

#[tokio::test]
async fn an_allowed_group_is_needed_at_every_sign_in() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env
        .provider("generic", |b| {
            b["allowed_groups"] = json!("Engineering, Ops Team");
            b["admin_groups"] = json!("CI admins");
        })
        .await?;
    // Nobody is made for a person who is in none of them, or whose claim cannot be read.
    for groups in [
        json!(null),
        json!([]),
        json!(["Sales"]),
        json!("engineering"),
        json!(["Engineering", 7]),
        json!({"Engineering": true}),
        json!(true),
    ] {
        person(&env, "p-1", "one@example.com", groups.clone());
        assert!(!gets_in(&env, id).await?, "{groups}");
    }
    assert_eq!(env.n("SELECT COUNT(*) FROM users").await?, 1);
    assert!(
        reasons(&env)
            .await?
            .contains("not in a group that may sign in")
    );
    // One name, a list, a name with a space, and an admin group by itself.
    for (sub, groups) in [
        ("p-1", json!("Engineering")),
        ("p-2", json!(["Sales", "Ops Team"])),
        ("p-3", json!(["CI admins"])),
    ] {
        person(&env, sub, &format!("{sub}@example.com"), groups.clone());
        assert!(gets_in(&env, id).await?, "{groups}");
    }
    // A known identity is asked again every time.
    person(&env, "p-1", "p-1@example.com", json!(["Sales"]));
    assert!(!gets_in(&env, id).await?);
    // An admin who has left every group is refused, and is no longer an admin.
    assert_eq!(is_admin(&env, "p-3@example.com").await?, 1);
    person(&env, "p-3", "p-3@example.com", json!(["Sales"]));
    assert!(!gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "p-3@example.com").await?, 0);
    env.done();
    Ok(())
}

#[tokio::test]
async fn groups_come_from_userinfo_when_the_id_token_has_no_claim() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let id = env
        .provider("generic", |b| b["admin_groups"] = json!("CI admins"))
        .await?;
    let says = |sub: &str, groups: Value| {
        env.fake
            .edit(|d| d.userinfo = Some(json!({"sub": sub, "groups": groups})));
    };
    person(&env, "p-1", "one@example.com", json!(null));
    says("p-1", json!(["CI admins"]));
    assert!(gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "one@example.com").await?, 1);

    // A claim in the token is the answer, whatever userinfo says.
    person(&env, "p-2", "two@example.com", json!(["Sales"]));
    says("p-2", json!(["CI admins"]));
    assert!(gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "two@example.com").await?, 0);

    // A userinfo that cannot be believed ends the sign-in and takes nothing from anybody.
    person(&env, "p-1", "one@example.com", json!(null));
    says("somebody-else", json!([]));
    env.register(id);
    let mut browser = Browser::at("198.51.100.61");
    assert!(failed(&browser.sign_in(&env.app, id).await?).is_some() && !browser.signed_in());
    assert_eq!(is_admin(&env, "one@example.com").await?, 1);
    assert!(
        reasons(&env)
            .await?
            .contains("userinfo is about another subject")
    );

    // No userinfo endpoint at all: no group.
    env.fake.edit(|d| d.userinfo = None);
    env.app.sso.forget(id);
    assert!(gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "one@example.com").await?, 0);
    env.done();
    Ok(())
}

#[tokio::test]
async fn the_admin_role_follows_the_admin_groups_of_accounts_with_no_password() -> anyhow::Result<()>
{
    let env = Env::new().await?;
    bob(&env, "bob@example.com").await?;
    let id = env
        .provider("generic", |b| {
            b["admin_groups"] = json!("CI admins");
            b["link_by_email"] = json!(true);
        })
        .await?;
    let dana = |groups: Value| person(&env, "p-dana", "dana@example.com", groups);

    dana(json!(["CI admins"]));
    assert!(gets_in(&env, id).await?);
    assert!(gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "dana@example.com").await?, 1);
    let granted = env.audited("user.admin_granted").await?;
    assert_eq!(
        granted,
        ["user.admin_granted by the admin groups of generic sso"]
    );

    dana(json!(["Sales"]));
    assert!(gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "dana@example.com").await?, 0);
    assert_eq!(env.audited("user.admin_revoked").await?.len(), 1);

    // An account with a password is an admin, or not, as an admin of Flowgrid said.
    person(&env, "p-bob", "bob@example.com", json!(["CI admins"]));
    assert!(gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "bob@example.com").await?, 0);
    sqlx::query("UPDATE users SET is_admin = 1 WHERE email = 'bob@example.com'")
        .execute(&env.app.db)
        .await?;
    person(&env, "p-bob", "bob@example.com", json!([]));
    assert!(gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "bob@example.com").await?, 1);

    // The last enabled admin stays one.
    dana(json!(["CI admins"]));
    assert!(gets_in(&env, id).await?);
    sqlx::query("UPDATE users SET disabled = 1 WHERE email != 'dana@example.com'")
        .execute(&env.app.db)
        .await?;
    dana(json!([]));
    assert!(gets_in(&env, id).await?);
    assert_eq!(is_admin(&env, "dana@example.com").await?, 1);
    assert_eq!(env.audited("user.admin_revoked").await?.len(), 1);
    env.done();
    Ok(())
}

#[tokio::test]
async fn an_admin_is_linked_by_email_only_from_an_admin_group() -> anyhow::Result<()> {
    let env = Env::new().await?;
    let provider = async |name: &str, link: bool, admin_groups: &str| {
        env.provider("generic", |b| {
            b["name"] = json!(name);
            b["create_users"] = json!(false);
            b["link_by_email"] = json!(link);
            b["admin_groups"] = json!(admin_groups);
        })
        .await
    };
    let links = provider("links", true, "CI admins").await?;
    let no_rule = provider("no rule", true, "").await?;
    let no_link = provider("no link", false, "CI admins").await?;
    let identities = "SELECT COUNT(*) FROM user_identities";

    let admins = json!(["CI admins"]);
    for (id, groups) in [
        (links, json!(["Engineering"])),
        (no_rule, admins.clone()),
        (no_link, admins.clone()),
    ] {
        person(&env, "p-root", "admin@example.com", groups);
        assert!(!gets_in(&env, id).await?, "provider {id}");
    }
    assert_eq!(env.n(identities).await?, 0);
    assert!(
        reasons(&env)
            .await?
            .contains("linked by email only from an admin group")
    );

    person(&env, "p-root", "admin@example.com", admins.clone());
    assert!(gets_in(&env, links).await?);
    assert_eq!(env.n(identities).await?, 1);
    assert_eq!(is_admin(&env, "admin@example.com").await?, 1);
    // Another subject with the address is not let in beside the first.
    person(&env, "p-other", "admin@example.com", admins);
    assert!(!gets_in(&env, links).await?);
    assert_eq!(env.n(identities).await?, 1);
    env.done();
    Ok(())
}

// --- Turning password sign-in off ----------------------------------------------------------

#[tokio::test]
async fn password_sign_in_goes_off_only_from_sso_and_comes_back_without_a_provider()
-> anyhow::Result<()> {
    let mut env = Env::new().await?;
    const SETTING: &str = "/api/v1/settings/signin";
    let off = json!({"password_login": false});
    let on = json!({"password_login": true});
    async fn setting(env: &Env, cookie: &str) -> anyhow::Result<Value> {
        let (code, text) = reply(&env.app, page(SETTING, cookie)?).await?;
        anyhow::ensure!(code == StatusCode::OK, "{code} {text}");
        Ok(serde_json::from_str(&text)?)
    }
    async fn offered(env: &Env) -> anyhow::Result<Value> {
        let (_, text) = reply(&env.app, page("/api/v1/session", "")?).await?;
        Ok(serde_json::from_str::<Value>(&text)?["password"].clone())
    }
    async fn log_in_by_password(env: &Env) -> anyhow::Result<(StatusCode, String)> {
        let body = r#"{"email":"admin@example.com","password":"correct horse battery"}"#;
        reply(&env.app, form("/api/v1/login", "", body)?).await
    }

    assert_eq!(offered(&env).await?, true);
    assert_eq!(
        setting(&env, &env.admin).await?,
        json!({"password_login": true, "forced_on": false,
               "sso_available": false, "can_turn_off": false})
    );
    let id = env
        .provider("generic", |b| b["admin_groups"] = json!("CI admins"))
        .await?;
    // A session made by a password cannot take passwords away.
    let (code, text) = env.admin(SETTING, off.clone()).await?;
    assert_eq!(code, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("single sign-on first"), "{text}");
    assert_eq!(offered(&env).await?, true);

    person(&env, "p-root", "root@example.com", json!(["CI admins"]));
    let mut root = Browser::at("198.51.100.62");
    assert_eq!(root.sign_in(&env.app, id).await?.location, "/");
    let seen = setting(&env, &root.cookie()).await?;
    assert_eq!(seen["can_turn_off"], true);
    assert_eq!(seen["sso_available"], true);
    for _ in 0..2 {
        let request = form(SETTING, &root.cookie(), off.to_string())?;
        assert_eq!(reply(&env.app, request).await?.0, StatusCode::NO_CONTENT);
    }
    // Once, with what was and what is. The second request changed nothing.
    assert_eq!(env.audited("settings.signin_changed").await?.len(), 1);
    let changed: (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT c.field, c.before_value, c.after_value FROM audit_changes c
           JOIN audit_entries e ON e.id = c.audit_entry_id
         WHERE e.action = 'settings.signin_changed'",
    )
    .fetch_one(&env.app.db)
    .await?;
    let expected = ("local_signin", Some("true"), Some("false"));
    assert_eq!(
        (
            changed.0.as_str(),
            changed.1.as_deref(),
            changed.2.as_deref()
        ),
        expected
    );

    // Off: refused without a look at the password, right or wrong.
    assert_eq!(offered(&env).await?, false);
    auth::VERIFIED.with(|v| v.borrow_mut().clear());
    let (code, text) = log_in_by_password(&env).await?;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert!(text.contains("Password sign-in is turned off."), "{text}");
    assert_eq!(auth::VERIFIED.with(|v| v.borrow().len()), 0);

    // The server's option brings it back, whatever is stored.
    Arc::get_mut(&mut env.app)
        .context("shared")?
        .force_password_login = true;
    assert_eq!(offered(&env).await?, true);
    assert_eq!(log_in_by_password(&env).await?.0, StatusCode::NO_CONTENT);
    let seen = setting(&env, &env.admin).await?;
    assert_eq!(seen["forced_on"], true);
    assert_eq!(seen["password_login"], false);
    Arc::get_mut(&mut env.app)
        .context("shared")?
        .force_password_login = false;
    assert_eq!(offered(&env).await?, false);

    // So does disabling the last provider, and deleting it. The stored choice stays.
    let provider = format!("/api/v1/sso/providers/{id}");
    for (enabled, password) in [(false, true), (true, false)] {
        let mut body = env.body("generic");
        body["enabled"] = json!(enabled);
        assert_eq!(env.admin(&provider, body).await?.0, StatusCode::NO_CONTENT);
        assert_eq!(offered(&env).await?, password, "enabled: {enabled}");
    }
    let (code, _) = env.admin(&format!("{provider}/delete"), json!({})).await?;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(offered(&env).await?, true);
    assert_eq!(log_in_by_password(&env).await?.0, StatusCode::NO_CONTENT);

    // A provider added after the last one went has proved nothing: the stored choice is on again.
    env.provider("generic", |_| {}).await?;
    assert_eq!(offered(&env).await?, true);
    assert_eq!(setting(&env, &env.admin).await?["password_login"], true);
    assert_eq!(env.audited("settings.signin_changed").await?.len(), 2);

    // Anyone who is an admin may turn it on again, and a missing row is made rather than ignored.
    sqlx::query("DELETE FROM signin_settings")
        .execute(&env.app.db)
        .await?;
    assert_eq!(env.admin(SETTING, on).await?.0, StatusCode::NO_CONTENT);
    env.done();
    Ok(())
}

/// Behind a reverse proxy the session of a single sign-on records the client, not the proxy,
/// and the list of sessions names the provider it came through.
#[tokio::test]
async fn a_session_behind_a_proxy_records_the_client_and_the_provider() -> anyhow::Result<()> {
    let mut env = Env::new().await?;
    std::sync::Arc::get_mut(&mut env.app)
        .ok_or_else(|| anyhow::anyhow!("shared"))?
        .trusted_proxies = vec!["10.0.0.0/8".parse().map_err(|_| anyhow::anyhow!("cidr"))?];
    let id = env.provider("google", |_| {}).await?;
    let mut me = Browser::at("10.0.0.2");
    let started = me.start(&env.app, id, "").await?;
    let callback = Browser::at_provider(&started.location)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the provider refused"))?;
    let callback = callback
        .strip_prefix("https://ci.example")
        .unwrap_or(&callback);
    me.get_with(&env.app, callback, &[("x-forwarded-for", "203.0.113.40")])
        .await?;
    assert!(me.signed_in());
    let (code, text) = reply(&env.app, page("/api/v1/account/sessions", &me.cookie())?).await?;
    assert_eq!(code, StatusCode::OK, "{text}");
    let rows: Value = serde_json::from_str(&text)?;
    assert_eq!(rows[0]["address"], "203.0.113.40");
    assert_eq!(rows[0]["provider"], "google sso");
    // The sign-in event too, under the person, so that their activity lists it.
    let seen: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT client_address FROM events WHERE action = 'auth.signed_in'
         AND actor_id = (SELECT user_id FROM user_identities)",
    )
    .fetch_all(&env.app.db)
    .await?;
    assert_eq!(seen, [Some("203.0.113.40".to_owned())]);
    env.done();
    Ok(())
}
