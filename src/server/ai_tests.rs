//! The AI assistant against a fake endpoint: nothing is sent while it is off, the key goes only
//! where it was typed for and is written down nowhere, and what the endpoint says is not repeated.

use super::access_tests::user;
use super::fake_openai::{self, Fake};
use super::tests::{captured_logs, form, page, test_app};
use super::*;
use anyhow::{Context, ensure};
use serde_json::{Value, json};
use std::path::Path;
use tower::ServiceExt;

const KEY: &str = "sk-planted-key-0123456789";

pub(super) async fn send(app: &App, request: Request) -> anyhow::Result<(StatusCode, Value)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok((code, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

/// The form of the admin's page, for this fake.
fn settings(url: &str) -> Value {
    json!({"enabled": true, "base_url": url, "allow_plain_http": true, "key": KEY, "model": "small"})
}

pub(super) async fn switch_on(app: &App, admin: &str, fake: &Fake) -> anyhow::Result<()> {
    let body = settings(&fake.url).to_string();
    let (code, answer) = send(app, form("/api/v1/ai/settings", admin, body)?).await?;
    ensure!(code == StatusCode::OK, "{code} {answer}");
    Ok(())
}

/// Whether the text is in the database, in any of its files.
pub(super) fn stored(dir: &Path, text: &str) -> bool {
    ["flowgrid.db", "flowgrid.db-wal"].iter().any(|name| {
        let bytes = std::fs::read(dir.join(name)).unwrap_or_default();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    })
}

#[tokio::test]
async fn off_until_an_admin_saves_it_and_the_key_is_written_down_nowhere() -> anyhow::Result<()> {
    let logs = captured_logs();
    let fake = fake_openai::start().await?;
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (code, view) = send(&app, page("/api/v1/ai/settings", &admin)?).await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(view["enabled"], false);
    assert_eq!(view["key_set"], false);
    assert!(ai::endpoint(&app).await?.is_none());

    // A test sends the key to the address it was typed with, and stores nothing.
    let body = settings(&fake.url).to_string();
    let (code, tested) = send(&app, form("/api/v1/ai/test", &admin, body)?).await?;
    assert_eq!(code, StatusCode::OK, "{tested}");
    assert_eq!(tested["ok"], true);
    assert_eq!(tested["models"], json!(["big", "small"]));
    assert!(ai::endpoint(&app).await?.is_none());
    {
        let state = fake.state.lock().unwrap();
        let bearer = format!("Bearer {KEY}");
        assert!(
            state
                .requests
                .iter()
                .all(|r| r.authorization.as_ref() == Some(&bearer))
        );
        // Only what every proxy passes on.
        let chat = state.requests.last().context("no request")?;
        let fields: Vec<_> = chat.body.as_object().context("no body")?.keys().collect();
        assert_eq!(
            fields,
            ["max_completion_tokens", "messages", "model", "stream"]
        );
    }

    switch_on(&app, &admin, &fake).await?;
    let (_, view) = send(&app, page("/api/v1/ai/settings", &admin)?).await?;
    assert_eq!(view["key_set"], true);
    assert!(!view.to_string().contains(KEY));
    assert!(ai::endpoint(&app).await?.is_some());
    let (_, audit) = send(&app, page("/api/v1/audit", &admin)?).await?;
    let audit = audit.to_string();
    assert!(
        audit.contains("ai.settings_changed") && audit.contains("ai.tested"),
        "{audit}"
    );
    assert!(!audit.contains(KEY));
    assert!(
        !stored(&dir, KEY),
        "the key is in the database as it was typed"
    );
    let logged = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(!logged.contains(KEY));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_stored_key_never_follows_a_changed_address() -> anyhow::Result<()> {
    let fake = fake_openai::start().await?;
    let other = fake_openai::start().await?;
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    switch_on(&app, &admin, &fake).await?;

    let mut moved = settings(&other.url);
    moved["key"] = json!("");
    // A test of the new address goes without the key.
    let (code, _) = send(&app, form("/api/v1/ai/test", &admin, moved.to_string())?).await?;
    assert_eq!(code, StatusCode::OK);
    assert!(
        other
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .all(|r| r.authorization.is_none())
    );
    // And saving it asks for the key again.
    let (code, answer) = send(
        &app,
        form("/api/v1/ai/settings", &admin, moved.to_string())?,
    )
    .await?;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{answer}");
    moved["remove_key"] = json!(true);
    let (code, view) = send(
        &app,
        form("/api/v1/ai/settings", &admin, moved.to_string())?,
    )
    .await?;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["key_set"], false);

    // Plain http is a choice, and a model is needed to switch it on.
    let mut plain = settings(&fake.url);
    plain["allow_plain_http"] = json!(false);
    let mut nameless = settings(&fake.url);
    nameless["model"] = json!("");
    for wrong in [plain, nameless] {
        let (code, _) = send(
            &app,
            form("/api/v1/ai/settings", &admin, wrong.to_string())?,
        )
        .await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{wrong}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_redirect_is_not_followed_and_an_error_is_not_repeated() -> anyhow::Result<()> {
    let logs = captured_logs();
    let fake = fake_openai::start().await?;
    let elsewhere = fake_openai::start().await?;
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let test = settings(&fake.url).to_string();

    fake.state.lock().unwrap().redirect = Some(format!("{}/chat/completions", elsewhere.url));
    let (code, tested) = send(&app, form("/api/v1/ai/test", &admin, test.clone())?).await?;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(tested["ok"], false);
    assert_eq!(
        tested["error"],
        "The endpoint redirects, which is not followed"
    );
    assert_eq!(elsewhere.seen(), 0);

    {
        let mut state = fake.state.lock().unwrap();
        state.redirect = None;
        state.status = Some(500);
    }
    let (_, tested) = send(&app, form("/api/v1/ai/test", &admin, test)?).await?;
    assert_eq!(tested["error"], "The endpoint reported an error");
    // The fake echoes the prompt and the key in its error.
    let shown = tested.to_string();
    assert!(
        !shown.contains(KEY) && !shown.contains("connection test"),
        "{shown}"
    );
    let logged = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(!logged.contains(KEY));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
