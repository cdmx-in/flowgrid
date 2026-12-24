//! The user pages' API: the home dashboard, a user's own sessions, and the database's names.

use super::fixtures;
use super::home::{self, STRIP, STUCK_SECS, WEEK_SECS};
use super::sessions_list::{Client, clip_agent};
use super::tests::{form, page, test_app};
use super::*;
use axum::body::Body;
use serde_json::Value;
use tower::ServiceExt;

const PW: &str = "correct horse battery";

struct Reply {
    code: StatusCode,
    body: String,
    cookie: Option<String>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

async fn call(app: &App, request: Request) -> anyhow::Result<Reply> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let cookie = response
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok(Reply {
        code,
        body: String::from_utf8_lossy(&body).into_owned(),
        cookie,
    })
}

async fn get(app: &App, uri: &str, cookie: &str) -> anyhow::Result<Reply> {
    call(app, page(uri, cookie)?).await
}

async fn post(app: &App, uri: &str, cookie: &str) -> anyhow::Result<Reply> {
    call(app, form(uri, cookie, "{}")?).await
}

/// A user made directly, without hashing a password. Its password hash is empty.
async fn person(app: &App, name: &str, admin: bool) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_admin) VALUES (?, '', ?) RETURNING id",
    )
    .bind(name)
    .bind(admin)
    .fetch_one(&app.db)
    .await?)
}

/// A session for `user`, as a login would make it. The cookie, and the token's hash.
async fn sign_in(
    app: &App,
    user: i64,
    agent: &str,
    address: &str,
) -> anyhow::Result<(String, String)> {
    let client = Client {
        user_agent: clip_agent(agent.as_bytes()),
        address: address.to_owned(),
    };
    let set = auth::new_session(app, user, "", &client)
        .await
        .map_err(|_| anyhow::anyhow!("no session"))?
        .context("no session")?;
    let cookie = set.split(';').next().unwrap_or_default().to_owned();
    let token = cookie.split_once('=').map_or("", |c| c.1);
    Ok((cookie.clone(), auth::hash_token(token)))
}

async fn member(app: &App, user: i64, project: i64, role: &str) -> anyhow::Result<()> {
    sqlx::query("INSERT INTO members (user_id, project_id, role) VALUES (?, ?, ?)")
        .bind(user)
        .bind(project)
        .bind(role)
        .execute(&app.db)
        .await?;
    Ok(())
}

async fn project(app: &App, name: &str, github: bool) -> anyhow::Result<i64> {
    if github {
        // A repository number of its own: the next project's id is not taken by another.
        let next: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) + 1 FROM projects")
            .fetch_one(&app.db)
            .await?;
        return Ok(fixtures::github_project(&app.db, name, next, 1).await?);
    }
    Ok(fixtures::project(
        &app.db,
        name,
        &format!("https://example.com/{name}"),
        "",
        "steps: [{name: a, image: alpine, run: a}]",
    )
    .await?)
}

/// A runner that was last heard of at `seen`, speaking protocol `protocol`.
async fn runner_seen(
    app: &App,
    (name, labels, capacity): (&str, &str, i64),
    protocol: i64,
    seen: i64,
) -> anyhow::Result<i64> {
    let id = fixtures::runner(&app.db, name, labels, capacity, "h").await?;
    sqlx::query("UPDATE runners SET protocol_version = ?, last_seen_at = ? WHERE id = ?")
        .bind(protocol)
        .bind(seen)
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok(id)
}

/// A run with the times given. `span` is the seconds between its start and its end.
async fn run(
    app: &App,
    project: i64,
    state: &str,
    created: i64,
    span: Option<i64>,
) -> anyhow::Result<i64> {
    let number: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = ?")
            .bind(project)
            .fetch_one(&app.db)
            .await?;
    Ok(sqlx::query_scalar(
        "INSERT INTO runs (project_id, state, created_at, number, started_at, finished_at)
         VALUES (?1, ?2, ?3, ?4, CASE WHEN ?5 IS NULL THEN NULL ELSE ?3 + 1 END,
                 CASE WHEN ?5 IS NULL THEN NULL ELSE ?3 + 1 + ?5 END) RETURNING id",
    )
    .bind(project)
    .bind(state)
    .bind(created)
    .bind(number)
    .bind(span)
    .fetch_one(&app.db)
    .await?)
}

/// The dashboard of `user` as of `now`, as the client gets it.
async fn built(app: &App, user: &auth::Caller, now: i64) -> anyhow::Result<Value> {
    let home = home::build(app, user, now)
        .await
        .map_err(|_| anyhow::anyhow!("the dashboard failed"))?;
    Ok(serde_json::to_value(home)?)
}

/// Every number under `key`, anywhere in the document.
fn numbers(value: &Value, key: &str, out: &mut Vec<i64>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                match (k == key, v.as_i64()) {
                    (true, Some(n)) => out.push(n),
                    _ => numbers(v, key, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| numbers(v, key, out)),
        _ => {}
    }
}

fn all(value: &Value, key: &str) -> Vec<i64> {
    let mut out = Vec::new();
    numbers(value, key, &mut out);
    out.sort_unstable();
    out.dedup();
    out
}

fn names(home: &Value) -> Vec<String> {
    home["projects"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Three projects with a history each: bob has the first, carol the second, only an admin the
/// third. The cookies of the admin, bob and carol, and an empty one for no session.
async fn two_sides() -> anyhow::Result<(App, PathBuf, [String; 4])> {
    let (app, dir) = test_app().await?;
    let now = now();
    let mine = project(&app, "alpha-visible", false).await?;
    let theirs = project(&app, "bravo-hidden-secret", false).await?;
    let nobodys = project(&app, "charlie-secret", false).await?;
    run(&app, mine, "success", now - 5000, Some(40)).await?;
    run(&app, mine, "failure", now - 4000, Some(50)).await?;
    run(&app, theirs, "success", now - 5000, Some(70)).await?;
    run(&app, theirs, "failure", now - 4000, Some(80)).await?;
    // Waiting for longer than a runner should take, and one that runs now.
    run(&app, theirs, "queued", now - 3 * STUCK_SECS, None).await?;
    run(&app, theirs, "running", now - 60, None).await?;
    // Nobody but an admin has this one, and its latest run failed.
    let failed = run(&app, nobodys, "failure", now - 3000, Some(9)).await?;
    sqlx::query("UPDATE runs SET error = 'boom-secret-error' WHERE id = ?")
        .bind(failed)
        .execute(&app.db)
        .await?;
    let admin = person(&app, "admin", true).await?;
    let bob = person(&app, "bob", false).await?;
    let carol = person(&app, "carol", false).await?;
    member(&app, bob, mine, "viewer").await?;
    member(&app, carol, theirs, "operator").await?;
    let cookies = [
        sign_in(&app, admin, "", "").await?.0,
        sign_in(&app, bob, "", "").await?.0,
        sign_in(&app, carol, "", "").await?.0,
        String::new(),
    ];
    Ok((app, dir, cookies))
}

#[tokio::test]
async fn home_shows_a_member_only_their_projects() -> anyhow::Result<()> {
    let (app, dir, [admin, bob, carol, _]) = two_sides().await?;
    let reply = get(&app, "/api/v1/home", &bob).await?;
    assert_eq!(reply.code, StatusCode::OK, "{}", reply.body);
    let home = reply.json();
    // Nothing of the other project: not its name, error text, ids or counts.
    for secret in ["bravo-hidden-secret", "charlie-secret", "boom-secret-error"] {
        assert!(!reply.body.contains(secret), "{secret} in {}", reply.body);
    }
    assert_eq!(names(&home), ["alpha-visible"]);
    assert_eq!(all(&home, "project_id"), [1]);
    // The other projects' failed and stuck runs are not listed. Only his own failure is.
    assert_eq!(all(&home["attention"], "run_id"), [2]);
    assert!(home["active"].as_array().is_some_and(Vec::is_empty));
    assert_eq!(home["active_total"], 0);
    assert_eq!(home["projects"][0]["role"], "viewer");
    // Tiles count the two runs of the one project.
    assert_eq!(home["tiles"]["runs"], 2);
    assert_eq!(home["tiles"]["finished"], 2);
    assert_eq!(home["tiles"]["failed"], 1);
    assert_eq!(home["tiles"]["median_secs"], 45);
    // Strips hold runs of that project only.
    let strip = all(&home["projects"][0]["strip"], "run_id");
    assert_eq!(strip, [1, 2]);

    let theirs = get(&app, "/api/v1/home", &carol).await?.json();
    assert_eq!(names(&theirs), ["bravo-hidden-secret"]);
    assert_eq!(theirs["tiles"]["runs"], 4);
    assert_eq!(theirs["active_total"], 2);
    // Her project's latest run is not a failure, but one run has waited too long.
    assert_eq!(all(&theirs["attention"], "run_id"), [5]);

    // An admin sees everything, and it is in the counts.
    let everything = get(&app, "/api/v1/home", &admin).await?.json();
    assert_eq!(
        names(&everything),
        ["alpha-visible", "bravo-hidden-secret", "charlie-secret"]
    );
    assert_eq!(everything["tiles"]["runs"], 7);
    assert_eq!(all(&everything["attention"], "run_id"), [2, 5, 7]);
    assert_eq!(everything["projects"][0]["role"], "admin");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn home_follows_a_change_of_access_at_once() -> anyhow::Result<()> {
    let (app, dir, [admin, bob, _, _]) = two_sides().await?;
    assert_eq!(
        names(&get(&app, "/api/v1/home", &bob).await?.json()),
        ["alpha-visible"]
    );
    let user = r#"{"project_id":2,"role":"viewer"}"#;
    call(&app, form("/api/v1/users/2/access", &admin, user)?).await?;
    let both = get(&app, "/api/v1/home", &bob).await?.json();
    assert_eq!(names(&both), ["alpha-visible", "bravo-hidden-secret"]);
    assert_eq!(both["tiles"]["runs"], 6);
    // Taken away again: gone from every list in the next answer.
    for body in [r#"{"project_id":1}"#, r#"{"project_id":2}"#] {
        call(&app, form("/api/v1/users/2/access", &admin, body)?).await?;
    }
    let none = get(&app, "/api/v1/home", &bob).await?;
    assert!(
        none.json()["projects"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
    assert_eq!(none.json()["tiles"]["runs"], 0);
    assert!(!none.body.contains("alpha-visible"), "{}", none.body);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn home_and_sessions_refuse_what_is_not_a_signed_in_user() -> anyhow::Result<()> {
    let (app, dir, [_, _, _, none]) = two_sides().await?;
    let off = person(&app, "off", false).await?;
    let (gone, _) = sign_in(&app, off, "", "").await?;
    sqlx::query("UPDATE users SET disabled = 1 WHERE id = ?")
        .bind(off)
        .execute(&app.db)
        .await?;
    fixtures::runner(&app.db, "r", "", 1, &auth::hash_token("fgr_test")).await?;
    for uri in ["/api/v1/home", "/api/v1/account/sessions"] {
        for cookie in [none.as_str(), gone.as_str()] {
            assert_eq!(
                get(&app, uri, cookie).await?.code,
                StatusCode::UNAUTHORIZED,
                "{uri}"
            );
        }
        let runner = Request::builder()
            .uri(uri)
            .header("authorization", "Bearer fgr_test")
            .body(Body::empty())?;
        assert_eq!(
            call(&app, runner).await?.code,
            StatusCode::UNAUTHORIZED,
            "{uri}"
        );
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The flag that shows "Run now" is what the run route does, for every role.
#[tokio::test]
async fn run_now_is_offered_exactly_when_the_route_accepts() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let url = project(&app, "by-url", false).await?;
    let hub = project(&app, "from-github", true).await?;
    // A forge is a forge: the route builds neither a GitHub nor a Bitbucket project by hand.
    let bucket = fixtures::bitbucket_project(&app.db, "from-bitbucket", "{uuid-1}").await?;
    for (name, role) in [
        ("viewer", "viewer"),
        ("operator", "operator"),
        ("maintainer", "maintainer"),
    ] {
        let id = person(&app, name, false).await?;
        member(&app, id, url, role).await?;
        member(&app, id, hub, role).await?;
        member(&app, id, bucket, role).await?;
    }
    person(&app, "root", true).await?;
    for name in ["viewer", "operator", "maintainer", "root"] {
        let id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
            .bind(name)
            .fetch_one(&app.db)
            .await?;
        let (cookie, _) = sign_in(&app, id, "", "").await?;
        let home = get(&app, "/api/v1/home", &cookie).await?.json();
        let cards = home["projects"].as_array().context("no cards")?;
        assert_eq!(
            cards.len(),
            3,
            "{name}: every kind of project is on the page"
        );
        for card in cards {
            let id = card["id"].as_i64().context("no id")?;
            let offered = card["can_run"].as_bool().context("no flag")?;
            // The route itself: 200 starts a run, 403 is the role, 409 is a project of a forge.
            let reply = post(&app, &format!("/api/v1/projects/{id}/runs"), &cookie).await?;
            assert_eq!(
                offered,
                reply.code == StatusCode::OK,
                "{name} on {card}: {}",
                reply.code
            );
            if !offered {
                assert!(
                    [StatusCode::FORBIDDEN, StatusCode::CONFLICT].contains(&reply.code),
                    "{name}: {}",
                    reply.code
                );
            }
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A week of runs with known answers.
async fn week(app: &App, now: i64) -> anyhow::Result<auth::Caller> {
    let since = now - WEEK_SECS;
    let main = project(app, "main", false).await?;
    let manual = project(app, "manual-only", false).await?;
    project(app, "no-history", false).await?;
    // In the week: three successes, a failure that took very long, a time-out, a loss,
    // a cancelled run, a run waiting, a skipped one, which nothing counts.
    for (state, created, span) in [
        ("success", now - 100, Some(30)),
        ("success", now - 200, Some(60)),
        ("success", now - 300, Some(90)),
        ("failure", now - 400, Some(1000)),
        ("timed_out", now - 500, Some(5)),
        ("lost", now - 600, Some(7)),
        ("cancelled", now - 700, Some(3)),
        ("queued", now - 20, None),
        ("skipped", now - 900, None),
        // On the boundary, which belongs to the week, and a second before it, which does not.
        ("success", since, Some(70)),
        ("success", since - 1, Some(99_999)),
    ] {
        run(app, main, state, created, span).await?;
    }
    // Only runs started by hand. And one made after `now`, which is not counted yet.
    run(app, manual, "success", now - 50, Some(10)).await?;
    run(app, manual, "success", now + 1, Some(10)).await?;
    Ok(auth::Caller {
        id: 0,
        email: "admin".into(),
        admin: true,
        password: true,
        sso_provider: None,
        session_hash: String::new(),
        via: super::tokens::Via::Session,
    })
}

#[tokio::test]
async fn the_weeks_numbers_are_right() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let now = 2_000_000_000;
    let admin = week(&app, now).await?;
    let home = built(&app, &admin, now).await?;
    let tiles = &home["tiles"];
    // main: 4 successes (one on the boundary), failure, timed out, lost, cancelled, queued: 9.
    // manual-only: 1. Skipped, too old and not yet made are left out.
    assert_eq!(tiles["runs"], 10);
    assert_eq!(tiles["finished"], 8);
    assert_eq!(tiles["succeeded"], 5);
    assert_eq!(tiles["failed"], 3);
    assert_eq!(tiles["success_rate"], 5.0 / 8.0);
    // Success, failure and time-out durations: 5 10 30 60 70 90 1000. Their median is 60.
    assert_eq!(tiles["median_secs"], 60);
    assert_eq!(tiles["since"], now - WEEK_SECS);

    // Without the manual project the list is even, and the median is of the middle two.
    sqlx::query("DELETE FROM runs WHERE project_id = 2")
        .execute(&app.db)
        .await?;
    let home = built(&app, &admin, now).await?;
    assert_eq!(home["tiles"]["median_secs"], 65);

    // A project with no history says so, and one with only manual runs has them.
    let cards = home["projects"].as_array().context("no cards")?;
    let card = |name: &str| {
        cards
            .iter()
            .find(|c| c["name"] == name)
            .cloned()
            .unwrap_or_default()
    };
    assert!(card("no-history")["last"].is_null());
    assert_eq!(
        card("no-history")["strip"].as_array().map(Vec::len),
        Some(0)
    );
    assert_eq!(
        card("manual-only")["strip"].as_array().map(Vec::len),
        Some(0)
    );
    // Eleven runs were made. The strip has the newest ten, the skipped one among them, the
    // newest last. The card's last run is that newest one that was not skipped.
    let strip: Vec<_> = card("main")["strip"]
        .as_array()
        .context("no strip")?
        .clone();
    assert_eq!(strip.len() as i64, STRIP);
    assert!(strip.iter().any(|m| m["state"] == "skipped"));
    assert_eq!(strip[strip.len() - 1]["state"], "success");
    assert_eq!(
        card("main")["last"]["run_id"],
        strip[strip.len() - 1]["run_id"]
    );

    // An empty week has no rate and no median, not zeros.
    sqlx::query("DELETE FROM runs").execute(&app.db).await?;
    let home = built(&app, &admin, now).await?;
    assert_eq!(home["tiles"]["runs"], 0);
    assert!(home["tiles"]["success_rate"].is_null());
    assert!(home["tiles"]["median_secs"].is_null());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// Seven days are 604,800 seconds wherever the reader lives: the week moves with the clock
/// only, hour by hour, and never at a local midnight.
#[tokio::test]
async fn the_week_does_not_depend_on_a_time_zone() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let base = 2_000_000_000;
    let admin = week(&app, base).await?;
    let created: Vec<i64> =
        sqlx::query_scalar("SELECT created_at FROM runs WHERE state != 'skipped'")
            .fetch_all(&app.db)
            .await?;
    for hour in -30..60 {
        let now = base + hour * 3600 + 17 * 60;
        let home = built(&app, &admin, now).await?;
        let expected = created
            .iter()
            .filter(|&&c| c >= now - WEEK_SECS && c <= now)
            .count();
        assert_eq!(home["tiles"]["runs"], expected, "at {now}");
    }
    // No clock or calendar function is used anywhere in the page's SQL.
    let source = include_str!("home.rs");
    for word in ["localtime", "strftime", "'now'", "date(", "datetime(", "TZ"] {
        assert!(!source.contains(word), "home.rs uses {word}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn home_is_bounded() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let now = now();
    for n in 0..60 {
        let id = project(&app, &format!("p{n:02}"), false).await?;
        for _ in 0..15 {
            run(&app, id, "success", now - 10, Some(1)).await?;
        }
    }
    let admin = auth::Caller {
        id: 0,
        email: "a".into(),
        admin: true,
        password: true,
        sso_provider: None,
        session_hash: String::new(),
        via: super::tokens::Via::Session,
    };
    let home = built(&app, &admin, now).await?;
    assert_eq!(home["projects"].as_array().map(Vec::len), Some(48));
    assert_eq!(home["projects_total"], 60);
    for card in home["projects"].as_array().context("no cards")? {
        let strip = card["strip"].as_array().context("no strip")?;
        assert_eq!(strip.len() as i64, STRIP);
        // Oldest first, the newest run last.
        let ids = all(&card["strip"], "run_id");
        assert_eq!(
            strip.last().map(|m| m["run_id"].as_i64()),
            Some(ids.last().copied())
        );
        assert_eq!(card["last"]["run_id"], strip[strip.len() - 1]["run_id"]);
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_run_that_waits_says_why() -> anyhow::Result<()> {
    let (app, dir, [admin, _, carol, _]) = two_sides().await?;
    let reasons = |home: &Value| -> Vec<String> {
        home["attention"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|r| r["kind"] == "stuck")
                    .filter_map(|r| r["reason"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let home = get(&app, "/api/v1/home", &carol).await?.json();
    assert_eq!(reasons(&home), ["no runner is registered"]);
    // The same words the run page uses.
    assert_eq!(
        queue::waiting_reason(&app, 2, "build", "").await?,
        "no runner is registered"
    );
    runner_seen(
        &app,
        ("r", "linux", 1),
        i64::from(crate::protocol::VERSION),
        now(),
    )
    .await?;
    let home = get(&app, "/api/v1/home", &carol).await?.json();
    assert_eq!(reasons(&home), ["every matching runner is busy"]);
    // The queued run is in the running list with the same reason. The running one has none.
    let active = home["active"].as_array().context("no list")?;
    assert_eq!(active.len(), 2);
    assert_eq!(active[0]["state"], "running");
    assert_eq!(active[0]["reason"], "");
    assert_eq!(active[1]["reason"], "every matching runner is busy");
    // A runner dedicated to another project does not serve this one.
    sqlx::query("UPDATE runners SET restricted = 1")
        .execute(&app.db)
        .await?;
    let home = get(&app, "/api/v1/home", &admin).await?.json();
    assert_eq!(reasons(&home), ["no runner serves this project"]);
    // A run that has waited little is not stuck.
    sqlx::query("UPDATE runs SET created_at = ? WHERE state = 'queued'")
        .bind(now())
        .execute(&app.db)
        .await?;
    let home = get(&app, "/api/v1/home", &admin).await?.json();
    assert!(reasons(&home).is_empty());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The badge must count what there is, not what fits in the list.
#[tokio::test]
async fn attention_counts_past_its_cap() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let now = now();
    for n in 0..25 {
        let id = project(&app, &format!("failing-{n:02}"), false).await?;
        run(&app, id, "failure", now - 100 - n, Some(5)).await?;
    }
    // And ten runs waiting too long, in ten more projects.
    for n in 0..10 {
        let id = project(&app, &format!("waiting-{n:02}"), false).await?;
        run(&app, id, "queued", now - 10 * STUCK_SECS, None).await?;
    }
    let admin = auth::Caller {
        id: 0,
        email: "a".into(),
        admin: true,
        password: true,
        sso_provider: None,
        session_hash: String::new(),
        via: super::tokens::Via::Session,
    };
    let home = built(&app, &admin, now).await?;
    assert_eq!(
        home["attention"].as_array().map(Vec::len),
        Some(30),
        "20 failed and 10 waiting"
    );
    assert_eq!(home["attention_total"], 35);
    // A member of three of them: the total is theirs.
    let bob = person(&app, "bob", false).await?;
    for project in [1, 2, 26] {
        member(&app, bob, project, "viewer").await?;
    }
    let user = auth::Caller {
        id: bob,
        email: "bob".into(),
        admin: false,
        password: true,
        sso_provider: None,
        session_hash: String::new(),
        via: super::tokens::Via::Session,
    };
    let home = built(&app, &user, now).await?;
    assert_eq!(home["attention_total"], 3);
    assert_eq!(home["attention"].as_array().map(Vec::len), Some(3));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A run given back is not running any more, so it has not started, until it is taken again.
#[tokio::test]
async fn giving_a_run_back_forgets_when_it_started() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    project(&app, "p", false).await?;
    let (run_id, _) = queue::create(&app, 1).await?.context("no run")?;
    runner_seen(
        &app,
        ("r", "", 1),
        i64::from(crate::protocol::VERSION),
        now(),
    )
    .await?;
    let times = async || -> anyhow::Result<(Option<i64>, Option<i64>)> {
        Ok(
            sqlx::query_as("SELECT started_at, finished_at FROM runs WHERE id = ?")
                .bind(run_id)
                .fetch_one(&app.db)
                .await?,
        )
    };
    assert_eq!(times().await?, (None, None), "queued: not started");
    assert!(queue::claim(&app, 1).await?.is_some());
    let (started, finished) = times().await?;
    assert!(started.is_some_and(|t| t >= now() - 5), "taken: started");
    assert_eq!(finished, None);

    queue::give_back(&app, run_id, "the clone failed").await?;
    let state: String = sqlx::query_scalar("SELECT state FROM runs WHERE id = ?")
        .bind(run_id)
        .fetch_one(&app.db)
        .await?;
    assert_eq!(state, "queued");
    assert_eq!(
        times().await?,
        (None, None),
        "given back: not started again"
    );

    // Taken again, it starts afresh, and ending it sets the end.
    sqlx::query("UPDATE runs SET available_at = 0")
        .execute(&app.db)
        .await?;
    assert!(queue::claim(&app, 1).await?.is_some());
    assert!(times().await?.0.is_some());
    assert!(queue::end(&app, run_id, "success", "").await?);
    let (started, finished) = times().await?;
    assert!(started.is_some() && finished.is_some_and(|f| f >= started.unwrap_or(0)));
    // A run cancelled while it waited has an end and never a start.
    let (waiting, _) = queue::create(&app, 1).await?.context("no run")?;
    assert!(queue::end(&app, waiting, "cancelled", "").await?);
    let both: (Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT started_at, finished_at FROM runs WHERE id = ?")
            .bind(waiting)
            .fetch_one(&app.db)
            .await?;
    assert!(both.0.is_none() && both.1.is_some());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---- sessions ----

#[tokio::test]
async fn sessions_list_shows_only_mine_and_marks_this_one() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let alice = person(&app, "alice", false).await?;
    let bob = person(&app, "bob", false).await?;
    let ua = "Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0";
    let (here, here_hash) = sign_in(&app, alice, ua, "203.0.113.7").await?;
    let (there, there_hash) = sign_in(&app, alice, "curl/8.5.0", "198.51.100.2").await?;
    let (his, his_hash) = sign_in(&app, bob, "Bobs-Browser", "192.0.2.9").await?;

    let reply = get(&app, "/api/v1/account/sessions", &here).await?;
    assert_eq!(reply.code, StatusCode::OK, "{}", reply.body);
    let rows = reply.json();
    let rows = rows.as_array().context("no list")?;
    assert_eq!(rows.len(), 2);
    // This one first, and the only one marked.
    assert_eq!(rows[0]["current"], true);
    assert_eq!(rows[1]["current"], false);
    assert_eq!(rows[0]["user_agent"], ua);
    assert_eq!(rows[0]["address"], "203.0.113.7");
    assert_eq!(rows[1]["user_agent"], "curl/8.5.0");
    assert!(rows[0]["created_at"].as_i64().is_some_and(|t| t > 0));
    assert!(rows[0]["last_seen_at"].as_i64().is_some_and(|t| t > 0));
    assert!(rows[0]["expires_at"].as_i64().is_some_and(|t| t > now()));

    // Nothing of anyone else's, and no token material of anybody's.
    assert!(!reply.body.contains("Bobs-Browser"));
    for secret in [&here, &there, &his, &here_hash, &there_hash, &his_hash] {
        let secret = secret.split_once('=').map_or(secret.as_str(), |c| c.1);
        assert!(!reply.body.contains(secret), "{secret} in {}", reply.body);
    }
    let mine: Vec<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
    let hashes: Vec<String> =
        sqlx::query_scalar("SELECT token_hash FROM sessions WHERE user_id = ?")
            .bind(alice)
            .fetch_all(&app.db)
            .await?;
    for id in mine {
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
        // Random: it is no part of a token hash, and no token hash is part of it.
        for hash in &hashes {
            assert!(
                !hash.contains(id) && !id.contains(hash.as_str()),
                "{id} and {hash}"
            );
            assert!(
                hash[..32] != *id && hash[32..] != *id,
                "{id} is half of {hash}"
            );
        }
    }
    let theirs = get(&app, "/api/v1/account/sessions", &his).await?.json();
    assert_eq!(theirs.as_array().map(Vec::len), Some(1));
    assert_eq!(theirs[0]["user_agent"], "Bobs-Browser");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// What a person could read out of the database file: the token is not there, its hash is.
#[tokio::test]
async fn the_database_holds_no_token() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let alice = person(&app, "alice", false).await?;
    let (cookie, hash) = sign_in(&app, alice, "x", "y").await?;
    let token = cookie.split_once('=').map_or("", |c| c.1);
    let public: String = sqlx::query_scalar("SELECT public_id FROM sessions WHERE user_id = ?")
        .bind(alice)
        .fetch_one(&app.db)
        .await?;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&app.db)
        .await?;
    let bytes = std::fs::read(dir.join("flowgrid.db"))?;
    let has = |needle: &str| bytes.windows(needle.len()).any(|w| w == needle.as_bytes());
    assert!(!has(token), "the token is in the database file");
    assert!(has(&hash) && has(&public));
    assert_ne!(public, hash[..32]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn another_users_session_id_is_as_good_as_none() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let alice = person(&app, "alice", false).await?;
    let bob = person(&app, "bob", false).await?;
    let (hers, _) = sign_in(&app, alice, "", "").await?;
    let (his, _) = sign_in(&app, bob, "", "").await?;
    let hers_id: String = sqlx::query_scalar("SELECT public_id FROM sessions WHERE user_id = ?")
        .bind(alice)
        .fetch_one(&app.db)
        .await?;
    let missing = "0".repeat(32);
    let asks = [
        format!("/api/v1/account/sessions/{hers_id}/revoke"),
        format!("/api/v1/account/sessions/{missing}/revoke"),
        "/api/v1/account/sessions/not-an-id/revoke".to_owned(),
        format!("/api/v1/account/sessions/{}/revoke", "f".repeat(5000)),
        format!("/api/v1/account/sessions/{}/revoke", hers_id.to_uppercase()),
    ];
    let mut answers = Vec::new();
    for uri in &asks {
        let reply = post(&app, uri, &his).await?;
        answers.push((reply.code, reply.body.clone(), reply.cookie.is_some()));
    }
    assert_eq!(answers[0].0, StatusCode::NOT_FOUND);
    assert!(answers.iter().all(|a| *a == answers[0]), "{answers:?}");
    // Nothing changed: her session is still there and works.
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(count, 2);
    assert_eq!(
        get(&app, "/api/v1/projects", &hers).await?.code,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/api/v1/projects", &his).await?.code,
        StatusCode::OK
    );
    let audited: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_entries WHERE action LIKE 'session.%'")
            .fetch_one(&app.db)
            .await?;
    assert_eq!(audited, 0);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn ending_a_session_kills_it_at_its_next_request() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let alice = person(&app, "alice", false).await?;
    let (here, _) = sign_in(&app, alice, "", "").await?;
    let (there, _) = sign_in(&app, alice, "Safari", "").await?;
    let rows = get(&app, "/api/v1/account/sessions", &here).await?.json();
    let other = rows[1]["id"].as_str().context("no id")?.to_owned();
    let reply = post(
        &app,
        &format!("/api/v1/account/sessions/{other}/revoke"),
        &here,
    )
    .await?;
    assert_eq!(reply.code, StatusCode::NO_CONTENT);
    // The other device is signed out on its very next request, this one is not.
    assert_eq!(
        get(&app, "/api/v1/projects", &there).await?.code,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&app, "/api/v1/projects", &here).await?.code,
        StatusCode::OK
    );
    // Again: it is gone now.
    let again = post(
        &app,
        &format!("/api/v1/account/sessions/{other}/revoke"),
        &here,
    )
    .await?;
    assert_eq!(again.code, StatusCode::NOT_FOUND);

    // Ending this one is logging out: the cookie is cleared, and the session is dead.
    let rows = get(&app, "/api/v1/account/sessions", &here).await?.json();
    let this = rows[0]["id"].as_str().context("no id")?.to_owned();
    let reply = post(
        &app,
        &format!("/api/v1/account/sessions/{this}/revoke"),
        &here,
    )
    .await?;
    assert_eq!(reply.code, StatusCode::NO_CONTENT);
    assert!(reply.cookie.is_some_and(|c| c.contains("Max-Age=0")));
    assert_eq!(
        get(&app, "/api/v1/projects", &here).await?.code,
        StatusCode::UNAUTHORIZED
    );

    // Both are in the audit log, by whom and about whom, with no token in them.
    let entries: Vec<(String, String, Option<i64>, i64)> = sqlx::query_as(
        "SELECT action, actor_name, target_id, actor_id FROM audit_entries ORDER BY id",
    )
    .fetch_all(&app.db)
    .await?;
    assert_eq!(
        entries,
        vec![
            (
                "session.revoked".to_owned(),
                "alice".to_owned(),
                Some(alice),
                alice
            ),
            (
                "session.revoked".to_owned(),
                "alice".to_owned(),
                Some(alice),
                alice
            ),
        ]
    );
    let details: Vec<String> = sqlx::query_scalar("SELECT note FROM audit_entries")
        .fetch_all(&app.db)
        .await?;
    assert!(details[1].starts_with("this session "), "{details:?}");
    assert!(details.iter().all(|d| d.len() < 30), "{details:?}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn signing_out_the_others_keeps_this_one() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let alice = person(&app, "alice", false).await?;
    let bob = person(&app, "bob", false).await?;
    let (here, _) = sign_in(&app, alice, "", "").await?;
    let (two, _) = sign_in(&app, alice, "", "").await?;
    let (three, _) = sign_in(&app, alice, "", "").await?;
    let (his, _) = sign_in(&app, bob, "", "").await?;
    let reply = post(&app, "/api/v1/account/sessions/revoke_others", &here).await?;
    assert_eq!(reply.code, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.json()["revoked"], 2);
    assert_eq!(
        get(&app, "/api/v1/projects", &here).await?.code,
        StatusCode::OK
    );
    for dead in [&two, &three] {
        assert_eq!(
            get(&app, "/api/v1/projects", dead).await?.code,
            StatusCode::UNAUTHORIZED
        );
    }
    // Somebody else's sessions are not touched.
    assert_eq!(
        get(&app, "/api/v1/projects", &his).await?.code,
        StatusCode::OK
    );
    let rows = get(&app, "/api/v1/account/sessions", &here).await?.json();
    assert_eq!(rows.as_array().map(Vec::len), Some(1));
    // Once more has nothing to end, and writes no entry.
    let reply = post(&app, "/api/v1/account/sessions/revoke_others", &here).await?;
    assert_eq!(reply.json()["revoked"], 0);
    let entries: Vec<(String, String)> = sqlx::query_as("SELECT action, note FROM audit_entries")
        .fetch_all(&app.db)
        .await?;
    assert_eq!(
        entries,
        [("session.others_revoked".to_owned(), "2 sessions".to_owned())]
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn last_seen_is_written_once_a_minute() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let alice = person(&app, "alice", false).await?;
    let (cookie, hash) = sign_in(&app, alice, "", "").await?;
    let seen = async || -> anyhow::Result<i64> {
        Ok(
            sqlx::query_scalar("SELECT last_seen_at FROM sessions WHERE token_hash = ?")
                .bind(&hash)
                .fetch_one(&app.db)
                .await?,
        )
    };
    // Used a few seconds ago: thirty requests change nothing.
    let recent = now() - 10;
    sqlx::query("UPDATE sessions SET last_seen_at = ?")
        .bind(recent)
        .execute(&app.db)
        .await?;
    for _ in 0..30 {
        assert_eq!(
            get(&app, "/api/v1/projects", &cookie).await?.code,
            StatusCode::OK
        );
    }
    assert_eq!(seen().await?, recent);
    // A minute old: the next request writes, and the thirty after it do not.
    let early = now() - TOUCH + 2;
    sqlx::query("UPDATE sessions SET last_seen_at = ?")
        .bind(early)
        .execute(&app.db)
        .await?;
    assert_eq!(
        get(&app, "/api/v1/projects", &cookie).await?.code,
        StatusCode::OK
    );
    assert_eq!(seen().await?, early, "written a few seconds early");
    sqlx::query("UPDATE sessions SET last_seen_at = ?")
        .bind(now() - TOUCH - 5)
        .execute(&app.db)
        .await?;
    assert_eq!(
        get(&app, "/api/v1/projects", &cookie).await?.code,
        StatusCode::OK
    );
    let written = seen().await?;
    assert!(written >= now() - 2, "not written");
    for _ in 0..30 {
        get(&app, "/api/v1/projects", &cookie).await?;
    }
    assert_eq!(seen().await?, written);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

const TOUCH: i64 = super::sessions_list::TOUCH_SECS;

#[test]
fn what_a_client_sends_is_cut_and_cleaned() {
    // At most 200 bytes, and never half a character.
    let long = "é".repeat(300);
    let cut = clip_agent(long.as_bytes());
    assert_eq!(cut.len(), 200);
    assert!(cut.chars().all(|c| c == 'é'));
    let odd = format!("a{}", "é".repeat(300));
    assert_eq!(clip_agent(odd.as_bytes()).len(), 199);
    assert_eq!(clip_agent("x".repeat(500).as_bytes()).len(), 200);
    // Markup stays as text for the page to show as text. Control characters are dropped,
    // and bytes that are no text become a replacement character.
    assert_eq!(
        clip_agent(b"<script>alert(1)</script>\x00\x1b[31m\r\n"),
        "<script>alert(1)</script>[31m"
    );
    assert_eq!(clip_agent(&[0xff, b'a']), "\u{fffd}a");
    assert_eq!(clip_agent(b""), "");
}

#[tokio::test]
async fn a_login_records_what_the_client_sends() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let hash = auth::hash_password(&app, PW.into())
        .await
        .map_err(|_| anyhow::anyhow!("hash"))?;
    sqlx::query("INSERT INTO users (email, password_hash) VALUES ('alice', ?)")
        .bind(hash)
        .execute(&app.db)
        .await?;
    let body = format!(r#"{{"email":"alice","password":"{PW}"}}"#);
    let mut request = form("/api/v1/login", "", body)?;
    request
        .headers_mut()
        .insert("user-agent", "<img src=x onerror=alert(1)>".parse()?);
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo::<SocketAddr>(
            "203.0.113.7:5555".parse()?,
        ));
    let reply = call(&app, request).await?;
    assert_eq!(reply.code, StatusCode::NO_CONTENT);
    let cookie = reply.cookie.context("no cookie")?;
    let cookie = cookie.split(';').next().unwrap_or_default().to_owned();
    let list = get(&app, "/api/v1/account/sessions", &cookie).await?;
    // JSON, which the page shows as text, and which a browser must not sniff as anything else.
    let response = router(app.clone())
        .oneshot(page("/api/v1/account/sessions", &cookie)?)
        .await?;
    assert_eq!(response.headers()["content-type"], "application/json");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    let rows = list.json();
    assert_eq!(rows[0]["user_agent"], "<img src=x onerror=alert(1)>");
    assert_eq!(rows[0]["address"], "203.0.113.7");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// Whoever inserts a session with only the columns it needs, as other tools do, gets an id and
/// the times from the column defaults.
#[tokio::test]
async fn a_session_without_an_id_or_times_gets_them_from_the_defaults() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let user = person(&app, "a", false).await?;
    for hash in ["h1", "h2"] {
        sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, 1)")
            .bind(hash)
            .bind(user)
            .execute(&app.db)
            .await?;
    }
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT public_id, created_at, last_seen_at FROM sessions ORDER BY token_hash",
    )
    .fetch_all(&app.db)
    .await?;
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].0, rows[1].0);
    assert!(
        rows.iter()
            .all(|r| r.0.len() == 32 && r.1 > 1_700_000_000 && r.2 == r.1)
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ---- the database's names ----

fn snake_case(name: &str) -> bool {
    let mut parts = name.split('_');
    parts.all(|p| {
        p.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && !p.is_empty()
    }) && name.starts_with(|c: char| c.is_ascii_lowercase())
}

#[test]
fn the_name_check_itself_is_right() {
    for good in ["runs", "runs_project", "a1", "last_seen_at", "step1_x2"] {
        assert!(snake_case(good), "{good}");
    }
    for bad in [
        "Runs", "_runs", "runs_", "runs__x", "runsId", "1runs", "run-s", "", "runs x",
    ] {
        assert!(!snake_case(bad), "{bad}");
    }
}

/// `^[a-z][a-z0-9]*(_[a-z0-9]+)*$` for every table, column, index, trigger and view, and an
/// index that starts with each foreign key. A name that breaks it fails here, with its name.
#[tokio::test]
async fn every_name_in_the_database_is_snake_case_and_every_foreign_key_is_indexed()
-> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    // sqlx keeps its own table, and SQLite its own indexes.
    let objects: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT type, name, tbl_name FROM sqlite_master
         WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name != '_sqlx_migrations'
           AND tbl_name != '_sqlx_migrations'",
    )
    .fetch_all(&app.db)
    .await?;
    let mut bad = Vec::new();
    let mut tables = Vec::new();
    for (kind, name, table) in &objects {
        if !snake_case(name) {
            bad.push(format!("{kind} {name}"));
        }
        if kind == "table" {
            tables.push(table.clone());
        }
    }
    for table in &tables {
        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
            .bind(table)
            .fetch_all(&app.db)
            .await?;
        bad.extend(
            columns
                .into_iter()
                .filter(|c| !snake_case(c))
                .map(|c| format!("column {table}.{c}")),
        );
    }
    assert!(bad.is_empty(), "names that are not snake_case: {bad:?}");

    let mut unindexed = Vec::new();
    for table in &tables {
        // One group of columns for each foreign key: a key of two columns is one key.
        let rows: Vec<(i64, String)> =
            sqlx::query_as(r#"SELECT id, "from" FROM pragma_foreign_key_list(?) ORDER BY id, seq"#)
                .bind(table)
                .fetch_all(&app.db)
                .await?;
        let mut keys: std::collections::BTreeMap<i64, Vec<String>> = Default::default();
        for (id, column) in rows {
            keys.entry(id).or_default().push(column);
        }
        let indexed: Vec<(String, String)> = sqlx::query_as(
            "SELECT l.name, i.name FROM pragma_index_list(?1) l, pragma_index_info(l.name) i
             ORDER BY l.name, i.seqno",
        )
        .bind(table)
        .fetch_all(&app.db)
        .await?;
        let mut indexes: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for (index, column) in indexed {
            indexes.entry(index).or_default().push(column);
        }
        // A table's own INTEGER PRIMARY KEY is its rowid: found without an index of its own.
        let rowid: Option<String> = sqlx::query_scalar(
            "SELECT name FROM pragma_table_info(?1) WHERE pk = 1 AND type = 'INTEGER'
               AND (SELECT COUNT(*) FROM pragma_table_info(?1) WHERE pk > 0) = 1",
        )
        .bind(table)
        .fetch_optional(&app.db)
        .await?;
        for key in keys.into_values() {
            // Covered if an index starts with exactly these columns, or the key is the rowid.
            let covered = rowid.as_ref().is_some_and(|r| key == [r.clone()])
                || indexes.values().any(|columns| {
                    columns.len() >= key.len() && {
                        let mut lead = columns[..key.len()].to_vec();
                        let mut want = key.clone();
                        lead.sort();
                        want.sort();
                        lead == want
                    }
                });
            if !covered {
                unindexed.push(format!("{table}.{}", key.join("+")));
            }
        }
    }
    assert!(
        unindexed.is_empty(),
        "foreign keys without an index: {unindexed:?}"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_user_list_and_the_runner_list_carry_what_their_pages_show() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    // Set up and signed in through the real routes, so that the audit log knows who and when.
    let cookie = super::tests::log_in(&app, "").await?;
    let users = get(&app, "/api/v1/users", &cookie).await?.json();
    let admin = &users[0];
    assert_eq!(admin["email"], "admin@example.com");
    assert!(admin["created_at"].as_i64().unwrap_or(0) > 0, "{admin}");
    assert!(admin["last_login_at"].as_i64().unwrap_or(0) > 0, "{admin}");
    assert_eq!(admin["sessions"], 1);
    assert_eq!(admin["providers"], serde_json::json!([]));
    // A runner holding a run is in use, and says when it was last heard of.
    runner_seen(&app, ("build-01", "", 2), 2, 1234).await?;
    fixtures::project(&app.db, "p", "https://x/y", "linux", "").await?;
    sqlx::query(
        "INSERT INTO runs (project_id, state, runner_id, created_at) VALUES (1, 'running', 1, 1)",
    )
    .execute(&app.db)
    .await?;
    let runners = get(&app, "/api/v1/runners", &cookie).await?.json();
    assert_eq!(
        (
            runners[0]["in_use"].as_i64(),
            runners[0]["last_seen"].as_i64(),
            runners[0]["protocol"].as_i64()
        ),
        (Some(1), Some(1234), Some(2))
    );
    let projects = get(&app, "/api/v1/projects", &cookie).await?.json();
    assert_eq!(projects[0]["labels"], "linux");
    let session = get(&app, "/api/v1/session", &cookie).await?.json();
    assert_eq!(session["version"], env!("CARGO_PKG_VERSION"));
    // Nothing is linked to this account, and the list is its own.
    assert_eq!(
        get(&app, "/api/v1/account/sign-ins", &cookie).await?.json(),
        serde_json::json!([])
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// --- An admin and a user's sessions ----------------------------------------------------------

async fn ids_of(app: &App, user: i64) -> anyhow::Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("SELECT public_id FROM sessions WHERE user_id = ? ORDER BY rowid")
            .bind(user)
            .fetch_all(&app.db)
            .await?,
    )
}

async fn session_audit(app: &App) -> anyhow::Result<Vec<(String, i64, i64, String)>> {
    Ok(sqlx::query_as(
        "SELECT action, actor_id, target_id, note FROM audit_entries
         WHERE action LIKE 'session.%' ORDER BY id",
    )
    .fetch_all(&app.db)
    .await?)
}

#[tokio::test]
async fn a_member_is_refused_the_sessions_of_users() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let alice = person(&app, "alice", false).await?;
    let bob = person(&app, "bob", false).await?;
    let (hers, _) = sign_in(&app, alice, "", "").await?;
    sign_in(&app, bob, "", "").await?;
    let bobs = ids_of(&app, bob).await?.remove(0);
    // Her own through the admin's address is refused too: that is what the account page is for.
    for user in [alice, bob] {
        let list = get(&app, &format!("/api/v1/users/{user}/sessions"), &hers).await?;
        assert_eq!(list.code, StatusCode::FORBIDDEN, "{}", list.body);
        for uri in [
            format!("/api/v1/users/{user}/sessions/revoke_all"),
            format!("/api/v1/users/{user}/sessions/{bobs}/revoke"),
        ] {
            assert_eq!(post(&app, &uri, &hers).await?.code, StatusCode::FORBIDDEN);
        }
    }
    assert_eq!(ids_of(&app, alice).await?.len(), 1);
    assert_eq!(ids_of(&app, bob).await?.len(), 1);
    assert!(session_audit(&app).await?.is_empty());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn an_admin_lists_and_ends_the_sessions_of_a_user() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let boss = person(&app, "boss", true).await?;
    let alice = person(&app, "alice", false).await?;
    let bob = person(&app, "bob", false).await?;
    let (admin, _) = sign_in(&app, boss, "", "").await?;
    let (one, one_hash) = sign_in(&app, alice, "curl/8.5.0", "203.0.113.7").await?;
    let (two, two_hash) = sign_in(&app, alice, "Other/1.0", "203.0.113.8").await?;
    let (his, _) = sign_in(&app, bob, "Bobs-Browser", "192.0.2.9").await?;
    let base = format!("/api/v1/users/{alice}/sessions");

    let reply = get(&app, &base, &admin).await?;
    assert_eq!(reply.code, StatusCode::OK, "{}", reply.body);
    let rows = reply.json();
    let rows = rows.as_array().context("no list")?;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["current"] == false), "{}", reply.body);
    assert!(
        rows.iter().all(|r| r["provider"].is_null()),
        "{}",
        reply.body
    );
    assert!(!reply.body.contains("Bobs-Browser"));
    for secret in [&one, &two, &one_hash, &two_hash] {
        let secret = secret.split_once('=').map_or(secret.as_str(), |c| c.1);
        assert!(!reply.body.contains(secret), "{secret} in {}", reply.body);
    }

    // Bob's session, through Alice's address, is as missing as none, and stays.
    let bobs = ids_of(&app, bob).await?.remove(0);
    let other = post(&app, &format!("{base}/{bobs}/revoke"), &admin).await?;
    assert_eq!(other.code, StatusCode::NOT_FOUND, "{}", other.body);
    assert_eq!(
        get(&app, "/api/v1/projects", &his).await?.code,
        StatusCode::OK
    );
    for bad in [
        "not-an-id".to_owned(),
        "0".repeat(32),
        "f".repeat(5000),
        bobs.to_uppercase(),
    ] {
        let reply = post(&app, &format!("{base}/{bad}/revoke"), &admin).await?;
        assert_eq!(reply.code, StatusCode::NOT_FOUND);
    }
    assert!(session_audit(&app).await?.is_empty());

    // One of hers: it stops working, the other goes on.
    let first = ids_of(&app, alice).await?.remove(0);
    let ended = post(&app, &format!("{base}/{first}/revoke"), &admin).await?;
    assert_eq!(ended.code, StatusCode::NO_CONTENT, "{}", ended.body);
    assert!(ended.cookie.is_none(), "the admin was not signed out");
    assert_eq!(
        get(&app, "/api/v1/projects", &one).await?.code,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&app, "/api/v1/projects", &two).await?.code,
        StatusCode::OK
    );

    // All of hers.
    let all = post(&app, &format!("{base}/revoke_all"), &admin).await?;
    assert_eq!(all.code, StatusCode::OK, "{}", all.body);
    assert_eq!(all.json()["revoked"], 1);
    assert!(all.cookie.is_none());
    assert!(ids_of(&app, alice).await?.is_empty());
    assert_eq!(ids_of(&app, bob).await?.len(), 1);
    assert_eq!(
        get(&app, "/api/v1/projects", &two).await?.code,
        StatusCode::UNAUTHORIZED
    );
    // Nothing left to end writes nothing.
    let again = post(&app, &format!("{base}/revoke_all"), &admin).await?;
    assert_eq!(again.json()["revoked"], 0);

    assert_eq!(
        session_audit(&app).await?,
        [
            (
                "session.revoked".to_owned(),
                boss,
                alice,
                format!("session {}", &first[..8])
            ),
            (
                "session.all_revoked".to_owned(),
                boss,
                alice,
                "1 sessions".to_owned()
            ),
        ]
    );

    // Nobody: not found.
    for reply in [
        get(&app, "/api/v1/users/999/sessions", &admin).await?,
        post(&app, "/api/v1/users/999/sessions/revoke_all", &admin).await?,
    ] {
        assert_eq!(reply.code, StatusCode::NOT_FOUND, "{}", reply.body);
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The same as on the account page: ending the session you are asking with is logging out.
#[tokio::test]
async fn an_admin_ending_their_own_current_session_is_logged_out() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let boss = person(&app, "boss", true).await?;
    let base = format!("/api/v1/users/{boss}/sessions");
    let cleared = |cookie: &Option<String>| {
        cookie
            .as_deref()
            .is_some_and(|c| c.contains("flowgrid_session=;") && c.contains("Max-Age=0"))
    };

    let (here, _) = sign_in(&app, boss, "", "").await?;
    let rows = get(&app, &base, &here).await?.json();
    assert_eq!(rows[0]["current"], true);
    let id = rows[0]["id"].as_str().context("no id")?;
    let reply = post(&app, &format!("{base}/{id}/revoke"), &here).await?;
    assert_eq!(reply.code, StatusCode::NO_CONTENT, "{}", reply.body);
    assert!(cleared(&reply.cookie), "{:?}", reply.cookie);
    assert_eq!(
        get(&app, &base, &here).await?.code,
        StatusCode::UNAUTHORIZED
    );

    let (here, _) = sign_in(&app, boss, "", "").await?;
    sign_in(&app, boss, "", "").await?;
    let reply = post(&app, &format!("{base}/revoke_all"), &here).await?;
    assert_eq!(reply.json()["revoked"], 2, "{}", reply.body);
    assert!(cleared(&reply.cookie), "{:?}", reply.cookie);
    assert_eq!(
        get(&app, &base, &here).await?.code,
        StatusCode::UNAUTHORIZED
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// Behind a reverse proxy a session records the client, not the proxy: on a password sign-in,
/// and on the session a password change makes. Single sign-on: sso_tests.rs.
#[tokio::test]
async fn behind_a_trusted_proxy_a_session_records_the_client() -> anyhow::Result<()> {
    let (mut app, dir) = test_app().await?;
    std::sync::Arc::get_mut(&mut app)
        .context("shared")?
        .trusted_proxies = vec!["10.0.0.0/8".parse().map_err(|_| anyhow::anyhow!("cidr"))?];
    let through =
        |uri: &str, cookie: &str, body: String, client: &str| -> anyhow::Result<Request> {
            let mut request = form(uri, cookie, body)?;
            request
                .headers_mut()
                .insert("x-forwarded-for", client.parse()?);
            let peer: std::net::SocketAddr = "10.0.0.2:4000".parse()?;
            request
                .extensions_mut()
                .insert(axum::extract::ConnectInfo(peer));
            Ok(request)
        };
    let who = format!(r#""email":"admin@example.com","password":"{PW}""#);
    let setup = through(
        "/api/v1/setup",
        "",
        format!(r#"{{"token":"t",{who}}}"#),
        "203.0.113.1",
    )?;
    assert_eq!(call(&app, setup).await?.code, StatusCode::NO_CONTENT);
    let login = through("/api/v1/login", "", format!("{{{who}}}"), "203.0.113.20")?;
    let reply = call(&app, login).await?;
    assert_eq!(reply.code, StatusCode::NO_CONTENT, "{}", reply.body);
    let cookie = reply.cookie.context("no cookie")?;
    let cookie = cookie.split(';').next().unwrap_or_default().to_owned();
    let rows = get(&app, "/api/v1/account/sessions", &cookie).await?.json();
    assert_eq!(rows[0]["address"], "203.0.113.20");

    // The sign-in event keeps it too: the row, and the detail that a click on the row opens.
    let list = get(&app, "/api/v1/events", &cookie).await?.json();
    let event = list["entries"]
        .as_array()
        .and_then(|all| all.iter().find(|e| e["action"] == "auth.signed_in"))
        .context("no sign-in event")?;
    assert_eq!(event["client_address"], "203.0.113.20");
    let id = event["id"].as_i64().context("no id")?;
    let detail = get(&app, &format!("/api/v1/events/{id}"), &cookie).await?;
    assert_eq!(detail.json()["client_address"], "203.0.113.20");

    let change = through(
        "/api/v1/password",
        &cookie,
        format!(r#"{{"current":"{PW}","new":"another long password"}}"#),
        "203.0.113.30",
    )?;
    let reply = call(&app, change).await?;
    assert_eq!(reply.code, StatusCode::NO_CONTENT, "{}", reply.body);
    let cookie = reply.cookie.context("no cookie")?;
    let cookie = cookie.split(';').next().unwrap_or_default().to_owned();
    let rows = get(&app, "/api/v1/account/sessions", &cookie).await?.json();
    assert_eq!(rows.as_array().map(Vec::len), Some(1));
    assert_eq!(rows[0]["address"], "203.0.113.30");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
