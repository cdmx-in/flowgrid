//! What is worked out as a page is read and never stored: the name an account has given itself,
//! and where an address is.

use super::*;
use crate::server::audit::events::{self, Event};
use crate::server::audit::{Actor, Subject};
use crate::server::geoip::{GeoIp, tests::database};
use anyhow::Context;
use std::sync::Arc;

#[tokio::test]
async fn names_and_places_are_looked_up_when_a_page_is_read() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    let file = dir.join("city.mmdb");
    std::fs::write(&file, database(Some("Mumbai")))?;
    Arc::get_mut(&mut app).context("shared")?.geoip = GeoIp::open(file.to_str());
    let (boss, cookie) = user(&app, "boss@example.com", true).await?;
    let (raj, _) = user(&app, "raj@example.com", false).await?;
    sqlx::query("UPDATE users SET name = 'Priya Rao' WHERE id = ?")
        .bind(boss)
        .execute(&app.db)
        .await?;

    // An entry about a session keeps the address it was done from.
    let at = format!("/api/v1/users/{raj}/sessions/revoke_all");
    call(&app, from("1.1.1.1", post(&at, &cookie, &json!({})))).await?;
    let revoked = "/api/v1/audit?action=session.all_revoked";
    let (_, list, _) = call(&app, get(revoked, &cookie)).await?;
    let id = list["entries"][0]["id"].as_i64().context("an entry")?;
    let (_, one, _) = call(&app, get(&format!("/api/v1/audit/{id}"), &cookie)).await?;
    for e in [&list["entries"][0], &one["entry"]] {
        // The recorded address of the account stays, and a name is not a rename.
        assert_eq!(e["actor"]["name"], "boss@example.com");
        assert_eq!(e["actor"]["display"], "Priya Rao");
        assert_eq!(e["actor"]["current"], Value::Null);
        // An account without a name is its address.
        assert_eq!(e["target"]["name"], "raj@example.com");
        assert_eq!(e["target"]["display"], Value::Null);
        let message = e["message"].as_str().context("a message")?;
        assert!(message.contains("Priya Rao"), "{message}");
        assert!(message.contains("raj@example.com"), "{message}");
        assert_eq!(e["client_address"], "1.1.1.1");
        assert_eq!(e["location"], "Mumbai, India");
    }
    // Neither is stored, or part of what the chain covers.
    assert_eq!(one["raw"]["entry"]["actor_name"], "boss@example.com");
    assert!(!one["raw"].to_string().contains("Mumbai"));

    // The event log, and a user as the target.
    sqlx::query("UPDATE users SET name = 'Raj Shah' WHERE id = ?")
        .bind(raj)
        .execute(&app.db)
        .await?;
    let ev = Event::new("auth.sessions_ended")
        .actor(Actor::signed_in(boss, "boss@example.com", true))
        .target(Subject::user(raj, "raj@example.com"))
        .address(Some("10.0.0.1"));
    events::emit(&app, ev).await;
    let (_, body, _) = call(&app, get("/api/v1/events", &cookie)).await?;
    let e = body["entries"]
        .as_array()
        .context("events")?
        .iter()
        .find(|e| e["client_address"] == "10.0.0.1")
        .context("the event")?;
    assert_eq!(e["actor"]["display"], "Priya Rao");
    assert_eq!(e["target"]["display"], "Raj Shah");
    assert_eq!(e["location"], Value::Null, "a private address is nowhere");

    // The actor filter.
    let (_, facets, _) = call(&app, get("/api/v1/audit/facets", &cookie)).await?;
    let actor = &facets["actors"][0];
    assert_eq!(
        (&actor["name"], &actor["display"]),
        (&json!("boss@example.com"), &json!("Priya Rao"))
    );

    // Sessions, one's own and another's, and where an API token was last used.
    sqlx::query("UPDATE sessions SET client_address = '8.8.8.8'")
        .execute(&app.db)
        .await?;
    session(&app, raj).await?;
    let (_, own, _) = call(&app, get("/api/v1/account/sessions", &cookie)).await?;
    assert_eq!(own[0]["location"], "Mumbai, India");
    let theirs = format!("/api/v1/users/{raj}/sessions");
    let (_, theirs, _) = call(&app, get(&theirs, &cookie)).await?;
    assert_eq!(theirs[0]["address"], "");
    assert_eq!(theirs[0]["location"], Value::Null);
    sqlx::query(
        "INSERT INTO api_tokens (user_id, name, public_id, secret_hash, scope, all_projects,
           created_at, last_used_at, last_used_address)
         VALUES (?, 'ci', 'abcdefghijkl', ?, 'read', 1, 1, 2, '1.1.1.1')",
    )
    .bind(boss)
    .bind("0".repeat(64))
    .execute(&app.db)
    .await?;
    let (_, tokens, _) = call(&app, get("/api/v1/tokens", &cookie)).await?;
    assert_eq!(tokens["tokens"][0]["last_used_location"], "Mumbai, India");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
