//! Bitbucket Cloud, webhooks, and what polling does about them, against local fakes of both
//! forges. A webhook is an accelerator: these tests try to make one do more than that.

use super::db::Access;
use super::fixtures;
use super::poll_tests::{
    CONDITIONAL, all_run, body_of, connected, cycle, docs_left_out, edit, fake as gh, left_out,
    run, runs, sha,
};
use super::tests::{Logs, captured_logs, form, log_in, page, test_app, test_app_with};
use super::*;
use anyhow::Context;
use aws_lc_rs::hmac;
use axum::body::Body;
use serde_json::{Value, json};
use std::path::Path;

#[path = "../../tests/fake_bitbucket/mod.rs"]
pub(super) mod bb;

const FILE: &str = super::poll_tests::FILE;

fn edit_bb(fake: &bb::Fake, change: impl FnOnce(&mut bb::Data)) {
    change(&mut fake.data.lock().unwrap());
}

/// Bitbucket connected through the API as an admin does it, with `repos` repositories picked.
/// Hooks are registered, because the test server has an https address.
async fn bitbucket(repos: u32) -> anyhow::Result<(App, PathBuf, bb::Fake, String)> {
    let fake = bb::start().await?;
    edit_bb(&fake, |d| {
        d.branches = [("main".to_owned(), sha('1'))].into();
        d.tags = [("v1".to_owned(), sha('1'))].into();
        d.pulls = [(1, (sha('2'), "topic".into(), "old".into(), false))].into();
        d.repos = (1..=repos)
            .map(|n| (bb::uuid(n), format!("acme/r{n}")))
            .collect();
        for c in '1'..='9' {
            d.files.insert(sha(c), FILE.into());
        }
    });
    let (app, dir) = test_app_with(crate::forge::github::API, &fake.url).await?;
    let cookie = log_in(&app, "").await?;
    let connect = json!({"workspace": bb::WORKSPACE, "token": bb::TOKEN});
    let (status, _, answer) = body_of(
        &app,
        form("/api/v1/bitbucket/connect", &cookie, connect.to_string())?,
    )
    .await?;
    anyhow::ensure!(status == StatusCode::OK, "{status} {answer}");
    for n in 1..=repos {
        let body = json!({"repo": bb::uuid(n), "labels": ""}).to_string();
        let (status, _, answer) =
            body_of(&app, form("/api/v1/bitbucket/projects", &cookie, body)?).await?;
        anyhow::ensure!(status == StatusCode::OK, "{status} {answer}");
    }
    Ok((app, dir, fake, cookie))
}

/// The address key and the secret a forge was given for one hook.
struct Hook {
    key: String,
    secret: String,
}

fn bitbucket_hook(fake: &bb::Fake, n: usize) -> Hook {
    let body = fake.data.lock().unwrap().hooks[n].1.clone();
    Hook {
        key: body["url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned(),
        secret: body["secret"].as_str().unwrap().to_owned(),
    }
}

fn github_hook(fake: &gh::Fake, n: usize) -> Hook {
    let body = fake.data.lock().unwrap().hooks[n].1.clone();
    Hook {
        key: body["config"]["url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned(),
        secret: body["config"]["secret"].as_str().unwrap().to_owned(),
    }
}

fn signature(secret: &str, body: &[u8]) -> String {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()), body);
    let hex: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

/// What a forge sends: no cookie, no origin, and a signature in a header of its own.
async fn deliver(
    app: &App,
    key: &str,
    header: Option<(&str, &str)>,
    body: &[u8],
) -> anyhow::Result<(StatusCode, String)> {
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/hooks/{key}"))
        .header("user-agent", "Bitbucket-Webhooks/2.0")
        .header("content-type", "application/json");
    if let Some((name, value)) = header {
        request = request.header(name, header::HeaderValue::from_bytes(value.as_bytes())?);
    }
    let (status, _, text) = body_of(app, request.body(Body::from(body.to_vec()))?).await?;
    Ok((status, text))
}

/// Everything a refused delivery must leave alone, as one text.
async fn snapshot(app: &App) -> anyhow::Result<String> {
    let projects: String = sqlx::query_scalar(
        "SELECT ifnull(group_concat(p.project_id || '|' || ifnull(h.last_delivery_at, 0) || '|' ||
           ifnull(h.forge_hook_id, '') || '|' || ifnull(h.hook_key, '') || '|' ||
           hex(ifnull(h.hook_secret, '')) || '|' || p.baselined || '|' || p.poll_error, ';'), '')
         FROM project_polls p LEFT JOIN project_hooks h USING (project_id)",
    )
    .fetch_one(&app.db)
    .await?;
    let counts: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM runs), (SELECT COUNT(*) FROM project_refs),
                (SELECT COUNT(*) FROM audit_entries), (SELECT COUNT(*) FROM steps)",
    )
    .fetch_one(&app.db)
    .await?;
    let asked = app.clock.lock().unwrap().asked.len();
    Ok(format!("{projects} {counts:?} asked {asked}"))
}

/// Time passes for the poller: everything polled so far was polled `secs` earlier.
fn age(app: &App, secs: i64) {
    let mut clock = app.clock.lock().unwrap();
    clock.polled.values_mut().for_each(|t| *t -= secs);
    clock.hook_polled.values_mut().for_each(|t| *t -= secs);
}

/// A poll of what is due, as the poller's loop makes it.
async fn round(app: &App) -> anyhow::Result<()> {
    poll::poll_all(app, Some(30)).await?;
    poll::statuses(app).await
}

async fn post(
    app: &App,
    cookie: &str,
    answers: &mut Vec<String>,
    uri: &str,
    body: Value,
) -> anyhow::Result<(StatusCode, String)> {
    let (status, _, text) = body_of(app, form(uri, cookie, body.to_string())?).await?;
    answers.push(text.clone());
    Ok((status, text))
}

async fn runs_of(app: &App, project: i64) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE project_id = ?")
            .bind(project)
            .fetch_one(&app.db)
            .await?,
    )
}

fn bb_requests(fake: &bb::Fake) -> Vec<String> {
    fake.data.lock().unwrap().requests.clone()
}

fn asked_about(requests: &[String], n: u32) -> usize {
    requests.iter().filter(|r| r.contains(&bb::uuid(n))).count()
}

#[tokio::test]
async fn bitbucket_changes_make_runs_statuses_and_clones() -> anyhow::Result<()> {
    let (app, dir, fake, cookie) = bitbucket(1).await?;
    cycle(&app).await?;
    cycle(&app).await?;
    assert_eq!(runs(&app).await?, []);

    // Pages of two: every page is read. Pull requests name their head by 12 characters.
    edit_bb(&fake, |d| {
        d.page_size = Some(2);
        d.branches.insert("feature".into(), sha('4'));
        d.branches.insert("main".into(), sha('3'));
        d.tags.insert("v2".into(), sha('1'));
        d.pulls
            .insert(1, (sha('5'), "topic".into(), "new".into(), false));
        d.pulls
            .insert(2, (sha('6'), "evil".into(), "from a fork".into(), true));
        d.requests.clear();
    });
    cycle(&app).await?;
    assert_eq!(
        runs(&app).await?,
        [
            run("branch", "feature", '4', "queued"),
            run("branch", "main", '3', "queued"),
            run("tag", "v2", '1', "queued"),
            run("pr", "1", '5', "queued"),
            run("pr", "2", '6', "skipped"),
        ]
    );
    let head: String =
        sqlx::query_scalar("SELECT sha FROM runs WHERE kind = 'pr' AND ref_name = '1'")
            .fetch_one(&app.db)
            .await?;
    assert_eq!(head, sha('5'));
    let requests = bb_requests(&fake);
    // Nothing of the fork was fetched, parsed or reported.
    assert!(
        !requests.iter().any(|r| r.contains("666666666666")),
        "{requests:?}"
    );
    let sent = fake.data.lock().unwrap().statuses.clone();
    let key = |s: &str| format!("flowgrid/{s}");
    assert_eq!(
        sent,
        [
            (sha('4'), "INPROGRESS".to_owned(), key("branch")),
            (sha('3'), "INPROGRESS".to_owned(), key("branch")),
            (sha('1'), "INPROGRESS".to_owned(), key("tag")),
            (sha('5'), "INPROGRESS".to_owned(), key("pr")),
        ]
    );

    // Success and failure follow, once each. The same change seen again makes no run.
    sqlx::query("UPDATE runs SET state = 'success' WHERE ref_name = 'main'")
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE runs SET state = 'failure' WHERE kind = 'tag'")
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE runs SET state = 'timed_out' WHERE kind = 'pr' AND state = 'queued'")
        .execute(&app.db)
        .await?;
    cycle(&app).await?;
    cycle(&app).await?;
    let sent = fake.data.lock().unwrap().statuses.clone();
    let states: Vec<_> = sent[4..]
        .iter()
        .map(|s| (s.0.clone(), s.1.as_str()))
        .collect();
    assert_eq!(
        states,
        [
            (sha('3'), "SUCCESSFUL"),
            (sha('1'), "FAILED"),
            (sha('5'), "FAILED")
        ]
    );
    assert_eq!(runs(&app).await?.len(), 5);

    // The clone gets the token that only reads, for the repository as it is named now.
    let body = json!({"token": bb::CLONE_TOKEN}).to_string();
    let (status, _, text) =
        body_of(&app, form("/api/v1/bitbucket/clone-token", &cookie, body)?).await?;
    assert_eq!(status, StatusCode::OK, "{text}");
    fixtures::runner(&app.db, "r", "", 1, "h").await?;
    edit_bb(&fake, |d| {
        d.repos.insert(bb::uuid(1), "acme/moved".into());
    });
    let claimed = queue::claim(&app, 1).await?.context("no job")?;
    let repo = claimed.repo.context("not a forge project")?;
    assert_eq!(
        repo::clone_for(&app, &repo).await?,
        (
            bb::CLONE_TOKEN.to_owned(),
            "https://bitbucket.org/acme/moved.git".to_owned()
        )
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn bitbucket_names_the_newer_commit_first() -> anyhow::Result<()> {
    let (app, dir, fake, _) = bitbucket(1).await?;
    edit_bb(&fake, |d| {
        for c in '1'..='9' {
            d.files.insert(sha(c), CONDITIONAL.into());
        }
    });
    cycle(&app).await?;
    edit_bb(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
    });
    cycle(&app).await?;
    sqlx::query("UPDATE runs SET state = 'success'")
        .execute(&app.db)
        .await?;
    edit_bb(&fake, |d| {
        d.branches.insert("main".into(), sha('4'));
        // Two trees for a push; for a pull request, what its head did since it left the base.
        let push = format!("{}..{}?topic=false", sha('4'), sha('3'));
        d.diffs.insert(push, vec!["src/a.rs".into()]);
    });
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, docs_left_out());
    edit_bb(&fake, |d| {
        d.page_size = Some(1);
        d.pull_base = sha('3');
        d.pulls
            .insert(1, (sha('5'), "topic".into(), "new".into(), false));
        let pull = format!("{}..{}?topic=true", sha('5'), &sha('3')[..12]);
        // Every page is read: the change that counts is on the second.
        d.diffs
            .insert(pull, vec!["src/a.rs".into(), "docs/a.md".into()]);
    });
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, all_run());
    // Which branch is the default one is asked of the repository. Into any other, no path
    // filters, though the same list would leave a step out.
    for (into, c, expected) in [
        ("main", '6', docs_left_out()),
        ("release-1", '7', all_run()),
    ] {
        edit_bb(&fake, |d| {
            d.pull_into = into.into();
            d.pulls
                .insert(1, (sha(c), "topic".into(), "new".into(), false));
            let pull = format!("{}..{}?topic=true", sha(c), &sha('3')[..12]);
            d.diffs.insert(pull, vec!["src/a.rs".into()]);
        });
        cycle(&app).await?;
        assert_eq!(left_out(&app).await?, expected, "into {into}");
    }
    assert_eq!(runs(&app).await?.len(), 5);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_bitbucket_rate_limit_waits_and_loses_nothing() -> anyhow::Result<()> {
    let (app, dir, fake, cookie) = bitbucket(1).await?;
    cycle(&app).await?;
    edit_bb(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
        d.limited = Some(2);
        d.requests.clear();
    });
    cycle(&app).await?;
    assert!(app.bitbucket.blocked_until().is_some());
    cycle(&app).await?;
    assert_eq!(bb_requests(&fake).len(), 1, "nothing is sent while waiting");
    let (_, _, project) = body_of(&app, page("/api/v1/projects/1", &cookie)?).await?;
    assert!(project.contains("Bitbucket rate limit"), "{project}");
    assert_eq!(runs(&app).await?, []);
    edit_bb(&fake, |d| d.limited = None);
    tokio::time::sleep(Duration::from_millis(2100)).await;
    cycle(&app).await?;
    assert_eq!(runs(&app).await?.len(), 1);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_default_branch_that_cannot_be_read_stops_no_build() -> anyhow::Result<()> {
    let (app, dir, fake, _) = bitbucket(1).await?;
    cycle(&app).await?;
    // The hour for which the answer is kept is over.
    app.clock
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .default_branches
        .clear();
    // The repository's own record is refused; its lists and files still answer.
    edit_bb(&fake, |d| {
        d.repos.clear();
        d.branches.insert("main".into(), sha('3'));
    });
    cycle(&app).await?;
    assert_eq!(runs(&app).await?, [run("branch", "main", '3', "queued")]);
    // The stored name is kept, and the poll did not fail.
    let kept: (String, String) = sqlx::query_as(
        "SELECT default_branch, poll_error FROM projects JOIN project_polls ON project_id = id",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!(kept, ("main".to_owned(), String::new()));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[tokio::test]
async fn connecting_bitbucket_and_disconnecting_keeps_every_secret() -> anyhow::Result<()> {
    // Every log line, of every test, whatever its level.
    let logs = captured_logs();
    let fake = bb::start().await?;
    edit_bb(&fake, |d| {
        d.repos = [(bb::uuid(1), "acme/r1".to_owned())].into();
        d.scopes = "repository:write, webhook".into();
    });
    let (app, dir) = test_app_with(crate::forge::github::API, &fake.url).await?;
    let cookie = log_in(&app, "").await?;
    let mut answers = Vec::new();
    let connect = |token: &str, workspace: &str| json!({"workspace": workspace, "token": token});

    // A wrong token, a wrong workspace and a made-up one are refused and keep nothing.
    for body in [
        connect("not-the-token", bb::WORKSPACE),
        connect(bb::TOKEN, "elsewhere"),
        connect(bb::TOKEN, "../x"),
    ] {
        let (status, _) = post(
            &app,
            &cookie,
            &mut answers,
            "/api/v1/bitbucket/connect",
            body,
        )
        .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bitbucket_workspace")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(rows, 0);

    // A token that can administer is accepted with a warning, one that writes is not a worry
    // here: it stays on the server. Pasting another replaces it.
    edit_bb(&fake, |d| d.scopes = "repository:write, webhook".into());
    let (_, text) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/bitbucket/connect",
        connect(bb::TOKEN, bb::WORKSPACE),
    )
    .await?;
    assert_eq!(text, r#"{"warning":""}"#);
    edit_bb(&fake, |d| d.scopes = "repository:admin, webhook".into());
    let (status, text) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/bitbucket/connect",
        connect(bb::TOKEN, bb::WORKSPACE),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("repository:admin"), "{text}");
    edit_bb(&fake, |d| d.scopes.clear());
    let (_, text) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/bitbucket/connect",
        connect(bb::TOKEN, bb::WORKSPACE),
    )
    .await?;
    assert_eq!(text, r#"{"warning":""}"#);

    let (_, _, listed) = body_of(&app, page("/api/v1/bitbucket", &cookie)?).await?;
    assert!(
        listed.contains("acme/r1") && listed.contains(r#""workspace":"acme""#),
        "{listed}"
    );
    let (status, text) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/bitbucket/projects",
        json!({"repo": bb::uuid(1), "labels": "linux"}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{text}");

    // The hook was registered at connect, with a secret of its own for this repository.
    let hook = bitbucket_hook(&fake, 0);
    let made = fake.data.lock().unwrap().hooks.clone();
    assert_eq!(made.len(), 1);
    let body = &made[0].1;
    assert_eq!(made[0].0, bb::uuid(1));
    assert_eq!(
        body["url"].as_str(),
        Some(format!("https://ci.example/api/v1/hooks/{}", hook.key).as_str())
    );
    assert_eq!(body["active"], true);
    let events: Vec<_> = body["events"]
        .as_array()
        .context("events")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        events,
        ["repo:push", "pullrequest:created", "pullrequest:updated"]
    );
    assert!(hook.secret.len() > 40 && hook.key.starts_with("fghook_"));
    let stored: (String, Vec<u8>) =
        sqlx::query_as("SELECT forge_hook_id, hook_secret FROM project_hooks WHERE project_id = 1")
            .fetch_one(&app.db)
            .await?;
    assert_eq!(stored.0, "{bbbbbbbb-0000-0000-0000-000000000001}");
    assert!(!contains(&stored.1, &hook.secret));

    // The token runners clone with is kept the same way.
    edit_bb(&fake, |d| d.clone_scopes = "repository".into());
    let (status, text) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/bitbucket/clone-token",
        json!({"token": bb::CLONE_TOKEN}),
    )
    .await?;
    assert_eq!(
        (status, text.as_str()),
        (StatusCode::OK, r#"{"warning":""}"#)
    );

    // What the page of the project says, and what nobody is told.
    let (_, _, project) = body_of(&app, page("/api/v1/projects/1", &cookie)?).await?;
    let project: Value = serde_json::from_str(&project)?;
    assert_eq!(
        (project["forge"].as_str(), project["hook"].as_str()),
        (Some("bitbucket"), Some("waiting"))
    );
    for uri in [
        "/api/v1/projects",
        "/api/v1/audit",
        "/api/v1/runners",
        "/api/v1/projects/1",
    ] {
        answers.push(body_of(&app, page(uri, &cookie)?).await?.2);
    }
    answers.push(listed);
    let audit: String =
        sqlx::query_scalar("SELECT group_concat(action || ':' || note) FROM audit_entries")
            .fetch_one(&app.db)
            .await?;
    assert!(
        audit.contains("bitbucket.connected:acme") && audit.contains("project.created:acme/r1"),
        "{audit}"
    );

    // Disconnecting removes the hook at Bitbucket, and what was seen of the repository.
    let (status, text) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/projects/1/disconnect",
        json!({}),
    )
    .await?;
    assert_eq!((status, text.as_str()), (StatusCode::OK, r#"{"note":""}"#));
    assert_eq!(
        fake.data.lock().unwrap().removed,
        [(
            bb::uuid(1),
            "{bbbbbbbb-0000-0000-0000-000000000001}".to_owned()
        )]
    );
    // What is left is a project by URL, at the address it had, with nothing of the forge: no
    // source row, poll, hook or ref. Its runs stay.
    let after: (String, String, i64, i64) = sqlx::query_as(
        "SELECT p.source_kind, r.repo_url,
                (SELECT COUNT(*) FROM project_hooks) + (SELECT COUNT(*) FROM project_polls)
                  + (SELECT COUNT(*) FROM project_refs),
                (SELECT COUNT(*) FROM project_bitbucket_sources)
         FROM projects p JOIN project_repo_urls r ON r.project_id = p.id WHERE p.id = 1",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!(
        after,
        ("url".into(), "https://bitbucket.org/acme/r1".into(), 0, 0)
    );
    let source: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_url_sources")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(source, 1);
    // Not twice, and not a project that follows nothing.
    let (status, _) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/projects/1/disconnect",
        json!({}),
    )
    .await?;
    assert_eq!(status, StatusCode::CONFLICT);

    // Neither the tokens nor a secret is in any answer, the log or the database file.
    nothing_leaks(
        &dir,
        &logs,
        &[bb::TOKEN, bb::CLONE_TOKEN, &hook.secret],
        &answers,
    )?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

fn nothing_leaks(
    dir: &Path,
    logs: &Logs,
    secrets: &[&str],
    answers: &[String],
) -> anyhow::Result<()> {
    let mut stored = std::fs::read(dir.join("flowgrid.db"))?;
    stored.extend(std::fs::read(dir.join("flowgrid.db-wal")).unwrap_or_default());
    let logged = logs.0.lock().unwrap().clone();
    assert!(logged.len() > 100, "the log was not captured");
    for secret in secrets {
        for answer in answers {
            assert!(!answer.contains(secret), "{secret} in {answer}");
        }
        assert!(!contains(&stored, secret), "{secret} in the database file");
        assert!(!contains(&logged, secret), "{secret} in the log");
    }
    Ok(())
}

/// What every refused delivery gets, whatever was wrong with it.
const REFUSED: (StatusCode, &str) = (
    StatusCode::UNAUTHORIZED,
    r#"{"error":{"code":"unauthorized","message":"not a delivery we asked for"}}"#,
);

#[tokio::test]
async fn a_signed_bitbucket_hook_makes_a_run_and_forgeries_make_none() -> anyhow::Result<()> {
    let (app, dir, fake, cookie) = bitbucket(2).await?;
    let (one, two) = (bitbucket_hook(&fake, 0), bitbucket_hook(&fake, 1));
    round(&app).await?;
    assert_eq!(runs(&app).await?, []);
    // A change is on Bitbucket. Nothing has told us.
    edit_bb(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
        d.requests.clear();
    });
    let body: &[u8] = br#"{"push":{"changes":[{"new":{"type":"branch","name":"main"}}]}}"#;
    let good = signature(&one.secret, body);
    let before = snapshot(&app).await?;

    // Forged: no signature, a wrong one, another repository's secret, a changed body, the
    // other forge's header, an old one, malformed ones, and a key nobody has.
    let sha1 = format!("sha1={}", "0".repeat(40));
    let unknown = format!("fghook_{}", "0".repeat(64));
    let changed: &[u8] = br#"{"push":{"changes":[]}}"#;
    let (key, other) = (one.key.as_str(), two.secret.as_str());
    /// A key, a header and its value, a body.
    type Forgery<'a> = (&'a str, Option<(&'a str, String)>, &'a [u8]);
    let forged: Vec<Forgery> = vec![
        (key, None, body),
        (
            key,
            Some(("x-hub-signature", signature("not the secret", body))),
            body,
        ),
        (key, Some(("x-hub-signature", signature(other, body))), body),
        (key, Some(("x-hub-signature", good.clone())), changed),
        (key, Some(("x-hub-signature-256", good.clone())), body),
        (key, Some(("x-hub-signature", sha1)), body),
        (key, Some(("x-hub-signature", good.to_uppercase())), body),
        (
            key,
            Some(("x-hub-signature", good.replace("sha256=", ""))),
            body,
        ),
        (
            key,
            Some(("x-hub-signature", format!("sha256={}", "é".repeat(32)))),
            body,
        ),
        (key, Some(("x-hub-signature", "sha256=".to_owned())), body),
        (
            unknown.as_str(),
            Some(("x-hub-signature", good.clone())),
            body,
        ),
        ("short", Some(("x-hub-signature", good.clone())), body),
    ];
    for (key, header, body) in forged {
        let header = header.as_ref().map(|(n, v)| (*n, v.as_str()));
        let answer = deliver(&app, key, header, body).await?;
        assert_eq!((answer.0, answer.1.as_str()), REFUSED, "{key} {header:?}");
    }
    // Too large, even if signed right.
    let big = vec![b'a'; hooks::MAX_BODY + 1];
    let (status, _) = deliver(
        &app,
        &one.key,
        Some(("x-hub-signature", &signature(&one.secret, &big))),
        &big,
    )
    .await?;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    // Nothing changed, nothing was asked of Bitbucket, and no timer run makes up for it.
    assert_eq!(snapshot(&app).await?, before);
    round(&app).await?;
    assert!(bb_requests(&fake).is_empty());
    assert_eq!(runs(&app).await?, []);

    // Signed by the repository's own secret: the repository is fetched, and nothing else.
    let (status, _) = deliver(&app, &one.key, Some(("x-hub-signature", &good)), body).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    round(&app).await?;
    let requests = bb_requests(&fake);
    assert!(
        asked_about(&requests, 1) > 0 && asked_about(&requests, 2) == 0,
        "{requests:?}"
    );
    assert_eq!(runs_of(&app, 1).await?, 1);
    assert_eq!(runs(&app).await?, [run("branch", "main", '3', "queued")]);
    let proven: i64 =
        sqlx::query_scalar("SELECT last_delivery_at FROM project_hooks WHERE project_id = 1")
            .fetch_one(&app.db)
            .await?;
    assert!(proven > 0);

    // Another delivery, signed right, a moment after the last poll: it waits its turn.
    let other = br#"{"push":{"changes":[]}}"#;
    let signed = signature(&one.secret, other);
    let (status, _) = deliver(&app, &one.key, Some(("x-hub-signature", &signed)), other).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    let seen = asked_about(&bb_requests(&fake), 1);
    round(&app).await?;
    assert_eq!(
        asked_about(&bb_requests(&fake), 1),
        seen,
        "not made to wait"
    );
    age(&app, 100);
    round(&app).await?;
    assert!(asked_about(&bb_requests(&fake), 1) > seen);
    assert_eq!(runs_of(&app, 1).await?, 1);

    // The first delivery again, at once and later: accepted, and nothing at all happens.
    let kept = snapshot(&app).await?;
    let (status, _) = deliver(&app, &one.key, Some(("x-hub-signature", &good)), body).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(snapshot(&app).await?, kept, "a replay changed something");
    age(&app, 100);
    let seen = asked_about(&bb_requests(&fake), 1);
    round(&app).await?;
    assert_eq!(
        asked_about(&bb_requests(&fake), 1),
        seen,
        "a replay was fetched for"
    );
    assert_eq!(runs_of(&app, 1).await?, 1);

    // A signed delivery that names a commit Bitbucket does not have: the repository is
    // fetched, the commit is never asked for, no run is made.
    let invented = br#"{"push":{"changes":[{"new":{"type":"branch","name":"evil","target":{"hash":"deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"}}}]}}"#;
    let signed = signature(&one.secret, invented);
    let (status, _) = deliver(&app, &one.key, Some(("x-hub-signature", &signed)), invented).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    age(&app, 100);
    let seen = bb_requests(&fake).len();
    round(&app).await?;
    let requests = bb_requests(&fake);
    assert!(requests.len() > seen);
    assert!(
        !requests
            .iter()
            .any(|r| r.contains("deadbeef") || r.contains("evil")),
        "{requests:?}"
    );
    assert_eq!(runs_of(&app, 1).await?, 1);
    let refs: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM project_refs WHERE sha LIKE 'deadbeef%'")
            .fetch_one(&app.db)
            .await?;
    assert_eq!(refs, 0);

    // With a hook that has delivered, the repository is polled once an hour, the other one
    // as before.
    edit_bb(&fake, |d| d.requests.clear());
    age(&app, 100);
    round(&app).await?;
    let requests = bb_requests(&fake);
    assert_eq!(
        (asked_about(&requests, 1), asked_about(&requests, 2) > 0),
        (0, true),
        "{requests:?}"
    );

    // Disconnected: the hook is removed, and a delivery that was good a minute ago is
    // refused like one for a repository nobody ever had.
    let (status, _, _) =
        body_of(&app, form("/api/v1/projects/1/disconnect", &cookie, "{}")?).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fake.data.lock().unwrap().removed.len(), 1);
    // The project stays with its runs, as a project by URL.
    assert_eq!(runs_of(&app, 1).await?, 1);
    let after = deliver(&app, &one.key, Some(("x-hub-signature", &good)), body).await?;
    assert_eq!((after.0, after.1.as_str()), REFUSED);
    // The other repository's hook still works.
    let again = signature(&two.secret, body);
    let (status, _) = deliver(&app, &two.key, Some(("x-hub-signature", &again)), body).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The wiring end to end: with a poll interval of an hour, a signed delivery still gets its
/// run, because it wakes the poller.
#[tokio::test]
async fn a_signed_hook_wakes_the_poller_without_waiting_for_the_timer() -> anyhow::Result<()> {
    let (app, dir, fake, _) = bitbucket(1).await?;
    let hook = bitbucket_hook(&fake, 0);
    poll::start(app.clone(), Duration::from_secs(3600));
    let first = async || -> anyhow::Result<Option<()>> {
        let done: i64 =
            sqlx::query_scalar("SELECT baselined FROM project_polls WHERE project_id = 1")
                .fetch_one(&app.db)
                .await?;
        Ok((done == 1).then_some(()))
    };
    for _ in 0..100 {
        if first().await?.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(runs(&app).await?, []);
    edit_bb(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
    });
    let body: &[u8] = br#"{"push":{}}"#;
    let started = std::time::Instant::now();
    let (status, _) = deliver(
        &app,
        &hook.key,
        Some(("x-hub-signature", &signature(&hook.secret, body))),
        body,
    )
    .await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    loop {
        if runs(&app).await?.len() == 1 {
            break;
        }
        anyhow::ensure!(
            started.elapsed() < Duration::from_secs(10),
            "no run after a signed hook"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    println!(
        "signed hook to run: {:?}, poll interval 3600 s",
        started.elapsed()
    );
    assert_eq!(runs(&app).await?, [run("branch", "main", '3', "queued")]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_github_repository_gets_its_hook_and_only_its_own_header_counts() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(2).await?;
    for p in poll::load(&app, &Access::system(), None).await? {
        hooks::register(&app, &Access::system(), &p).await?;
    }
    // One hook for each repository, with its own secret, made with a token that may only
    // manage hooks of that repository.
    let made = fake.data.lock().unwrap().hooks.clone();
    assert_eq!(
        made.iter().map(|h| h.0.as_str()).collect::<Vec<_>>(),
        ["o/r1", "o/r2"]
    );
    let (one, two) = (github_hook(&fake, 0), github_hook(&fake, 1));
    assert_ne!((&one.key, &one.secret), (&two.key, &two.secret));
    let config = &made[0].1["config"];
    assert_eq!(
        (
            config["content_type"].as_str(),
            config["insecure_ssl"].as_str()
        ),
        (Some("json"), Some("0"))
    );
    assert_eq!(made[0].1["events"], json!(["push", "pull_request"]));
    let asked = fake.data.lock().unwrap().tokens.clone();
    assert_eq!(
        asked[0],
        json!({"repository_ids": [1], "permissions": {"repository_hooks": "write"}})
    );
    let stored: Vec<u8> =
        sqlx::query_scalar("SELECT hook_secret FROM project_hooks WHERE project_id = 1")
            .fetch_one(&app.db)
            .await?;
    assert!(!contains(&stored, &one.secret));

    cycle(&app).await?;
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
        d.requests.clear();
    });
    let body: &[u8] = br#"{"zen":"anything"}"#;
    let good = signature(&one.secret, body);
    let before = snapshot(&app).await?;
    // Bitbucket's header is not GitHub's, and the SHA-1 one GitHub still sends is no proof.
    for header in [
        ("x-hub-signature", good.clone()),
        ("x-hub-signature", format!("sha1={}", "0".repeat(40))),
        ("x-hub-signature-256", signature(&two.secret, body)),
        ("x-hub-signature-256", signature("wrong", body)),
    ] {
        let answer = deliver(&app, &one.key, Some((header.0, &header.1)), body).await?;
        assert_eq!((answer.0, answer.1.as_str()), REFUSED, "{header:?}");
    }
    let answer = deliver(&app, &one.key, None, body).await?;
    assert_eq!((answer.0, answer.1.as_str()), REFUSED);
    assert_eq!(snapshot(&app).await?, before);
    round(&app).await?;
    assert!(fake.data.lock().unwrap().requests.is_empty());

    let (status, _) = deliver(&app, &one.key, Some(("x-hub-signature-256", &good)), body).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    round(&app).await?;
    assert_eq!(runs(&app).await?, [run("branch", "main", '3', "queued")]);
    let requests = fake.data.lock().unwrap().requests.clone();
    assert!(
        !requests.iter().any(|r| r.contains("/o/r2/")),
        "{requests:?}"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn hooks_need_an_https_address_and_a_refusal_changes_nothing_else() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    let project = poll::load(&app, &Access::system(), None).await?.remove(0);
    // Plain http: the forge is not asked, and polling is all there is.
    let plain = Arc::new(Inner {
        external_url: Some("http://ci.example".into()),
        ..Arc::into_inner(app).context("one owner")?
    });
    hooks::register(&plain, &Access::system(), &project).await?;
    hooks::ensure(&plain).await;
    assert!(fake.data.lock().unwrap().hooks.is_empty());
    let (hooks_made, error): (i64, String) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM project_hooks), hook_error FROM project_polls",
    )
    .fetch_one(&plain.db)
    .await?;
    assert_eq!((hooks_made, error.as_str()), (0, ""));

    // https, but the forge says no: the reason is kept, and nothing else is affected.
    let app = Arc::new(Inner {
        external_url: Some("https://ci.example".into()),
        ..Arc::into_inner(plain).context("one owner")?
    });
    edit(&fake, |d| d.no_hooks = true);
    hooks::register(&app, &Access::system(), &project).await?;
    let (hooks_made, error): (i64, String) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM project_hooks), hook_error FROM project_polls",
    )
    .fetch_one(&app.db)
    .await?;
    assert!(hooks_made == 0 && error.contains("Webhooks"), "{error}");
    cycle(&app).await?;
    assert!(!poll::load(&app, &Access::system(), None).await?[0].hooked);

    // Tried again within the hour: not. After it, and with the permission: yes.
    edit(&fake, |d| d.no_hooks = false);
    hooks::ensure(&app).await;
    assert!(fake.data.lock().unwrap().hooks.is_empty());
    app.clock.lock().unwrap().hook_tried.insert(1, now() - 3601);
    hooks::ensure(&app).await;
    assert_eq!(fake.data.lock().unwrap().hooks.len(), 1);
    let error: String = sqlx::query_scalar("SELECT hook_error FROM project_polls")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(error, "");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A hook the forge made for project 1, as the database holds it, and when it last delivered.
async fn set_hook(app: &App, forge_hook_id: &str, last_delivery_at: i64) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO project_hooks (project_id, hook_key, hook_secret, forge_hook_id, last_delivery_at)
         VALUES (1, 'fghook_test', x'00', ?1, ?2)
         ON CONFLICT (project_id) DO UPDATE SET forge_hook_id = ?1, last_delivery_at = ?2",
    )
    .bind(forge_hook_id)
    .bind(last_delivery_at)
    .execute(&app.db)
    .await?;
    Ok(())
}

#[tokio::test]
async fn polling_slows_for_a_proven_hook_and_recovers_when_it_is_gone() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(2).await?;
    let polled = |fake: &gh::Fake, n: u32| {
        let requests = fake.data.lock().unwrap().requests.clone();
        requests
            .iter()
            .filter(|r| r.contains(&format!("/repos/o/r{n}/")))
            .count()
            > 0
    };
    let clear = |fake: &gh::Fake| edit(fake, |d| d.requests.clear());
    round(&app).await?;
    assert!(polled(&fake, 1) && polled(&fake, 2));

    // Not due yet.
    clear(&fake);
    round(&app).await?;
    assert!(fake.data.lock().unwrap().requests.is_empty());

    // A hook that is registered but has not delivered proves nothing.
    set_hook(&app, "7", 0).await?;
    age(&app, 100);
    round(&app).await?;
    assert!(polled(&fake, 1) && polled(&fake, 2));

    // One that has delivered: every 15 minutes. The other repository goes on as before.
    set_hook(&app, "7", now()).await?;
    clear(&fake);
    age(&app, 100);
    round(&app).await?;
    assert!(!polled(&fake, 1) && polled(&fake, 2));
    clear(&fake);
    age(&app, 800);
    round(&app).await?;
    assert!(
        polled(&fake, 1),
        "the safety poll did not come after 15 minutes"
    );

    // The hook is gone: back to the usual rate at once.
    sqlx::query("DELETE FROM project_hooks WHERE project_id = 1")
        .execute(&app.db)
        .await?;
    clear(&fake);
    age(&app, 100);
    round(&app).await?;
    assert!(polled(&fake, 1) && polled(&fake, 2));

    // A change that no delivery announced: the hook is not trusted any more.
    set_hook(&app, "7", now()).await?;
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
    });
    age(&app, 1000);
    round(&app).await?;
    let seen: i64 =
        sqlx::query_scalar("SELECT last_delivery_at FROM project_hooks WHERE project_id = 1")
            .fetch_one(&app.db)
            .await?;
    assert_eq!(seen, 0);
    assert_eq!(runs(&app).await?.len(), 2);

    // One that was announced does not.
    set_hook(&app, "7", now()).await?;
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('4'));
    });
    poll::ask(&app, 1);
    round(&app).await?;
    let seen: i64 =
        sqlx::query_scalar("SELECT last_delivery_at FROM project_hooks WHERE project_id = 1")
            .fetch_one(&app.db)
            .await?;
    assert!(seen > 0);
    assert_eq!(runs(&app).await?.len(), 3);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_hook_that_cannot_be_removed_is_still_ignored() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    let p = poll::load(&app, &Access::system(), None).await?.remove(0);
    hooks::register(&app, &Access::system(), &p).await?;
    let hook = github_hook(&fake, 0);
    // The app lost the repository: the forge cannot be told, and the note says so.
    edit(&fake, |d| d.repos.clear());
    let cookie = log_in(&app, "").await?;
    let (status, _, text) =
        body_of(&app, form("/api/v1/projects/1/disconnect", &cookie, "{}")?).await?;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("could not be removed"), "{text}");
    let body: &[u8] = b"{}";
    let answer = deliver(
        &app,
        &hook.key,
        Some(("x-hub-signature-256", &signature(&hook.secret, body))),
        body,
    )
    .await?;
    assert_eq!((answer.0, answer.1.as_str()), REFUSED);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// `^[a-z][a-z0-9]*(_[a-z0-9]+)*$`
fn snake(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('_')
        && !name.contains("__")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[tokio::test]
async fn every_name_in_the_schema_is_snake_case() -> anyhow::Result<()> {
    for ok in [
        "users",
        "runner_projects",
        "last_delivery_at",
        "a1",
        "project_hooks",
    ] {
        assert!(snake(ok), "{ok}");
    }
    for bad in [
        "Users",
        "runnerProjects",
        "runner-projects",
        "_x",
        "x_",
        "a__b",
        "1a",
        "\"a\"",
        "",
    ] {
        assert!(!snake(bad), "{bad}");
    }
    // All migrations have been applied by the test server.
    let (app, dir) = test_app().await?;
    let names: Vec<(String, String)> = sqlx::query_as(
        "SELECT type, name FROM sqlite_master
           WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name != '_sqlx_migrations'
         UNION ALL
         SELECT 'column of ' || m.name, p.name
           FROM sqlite_master m, pragma_table_xinfo(m.name) p
           WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
             AND m.name != '_sqlx_migrations'",
    )
    .fetch_all(&app.db)
    .await?;
    assert!(
        names.len() > 80,
        "only {} names were looked at",
        names.len()
    );
    let wrong: Vec<_> = names.iter().filter(|(_, name)| !snake(name)).collect();
    assert!(wrong.is_empty(), "not snake_case: {wrong:?}");
    // Those of the Bitbucket and hook migration are among them.
    for name in [
        "bitbucket_workspace",
        "bitbucket_repo_uuid",
        "last_delivery_at",
        "project_hooks",
    ] {
        assert!(names.iter().any(|(_, n)| n == name), "{name}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The clone token, its scopes and the acceptance of the admin token belong to one workspace.
#[tokio::test]
async fn another_workspace_starts_without_the_clone_token_of_the_first() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    db::bitbucket::save_workspace(&app.store, &Access::system(), "acme", b"admin-1").await?;
    sqlx::query("UPDATE bitbucket_workspace SET clone_token = x'01', clone_fallback_at = 5")
        .execute(&app.db)
        .await?;
    for (position, scope) in [(0, "repository"), (1, "pullrequest")] {
        sqlx::query("INSERT INTO bitbucket_clone_scopes VALUES (1, ?, ?)")
            .bind(position)
            .bind(scope)
            .execute(&app.db)
            .await?;
    }
    let kept = || async {
        sqlx::query_as::<_, (String, bool, i64, i64)>(
            "SELECT slug, clone_token IS NOT NULL, clone_fallback_at,
                    (SELECT COUNT(*) FROM bitbucket_clone_scopes)
             FROM bitbucket_workspace",
        )
        .fetch_one(&app.db)
        .await
    };
    // Pasting the admin token again, for the same workspace, keeps all of it.
    db::bitbucket::save_workspace(&app.store, &Access::system(), "acme", b"admin-2").await?;
    assert_eq!(kept().await?, ("acme".into(), true, 5, 2));
    db::bitbucket::save_workspace(&app.store, &Access::system(), "other", b"admin-3").await?;
    assert_eq!(kept().await?, ("other".into(), false, 0, 0));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

async fn get(app: &App, cookie: &str, uri: &str) -> anyhow::Result<String> {
    Ok(body_of(app, page(uri, cookie)?).await?.2)
}

#[tokio::test]
async fn runners_clone_with_a_read_only_token_and_never_with_the_admin_one() -> anyhow::Result<()> {
    let logs = captured_logs();
    let (app, dir, fake, cookie) = bitbucket(1).await?;
    cycle(&app).await?;
    edit_bb(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
    });
    cycle(&app).await?;
    // Statuses are the admin's to set: the read-only token is refused anything but a read.
    assert_eq!(fake.data.lock().unwrap().statuses.len(), 1);
    fixtures::runner(&app.db, "r", "", 1, "h").await?;
    let repo = queue::claim(&app, 1)
        .await?
        .and_then(|c| c.repo)
        .context("no job")?;
    let mut answers = Vec::new();
    let url = "https://bitbucket.org/acme/r1.git".to_owned();
    let token = |t: &str| json!({ "token": t });

    // Nothing was set: the run waits, and the project says why.
    let error = repo::clone_for(&app, &repo).await.err().context("cloned")?;
    assert!(format!("{error:#}").contains("no clone token"), "{error:#}");
    assert!(
        get(&app, &cookie, "/api/v1/projects/1")
            .await?
            .contains("No clone token")
    );

    // Accepting the admin token is a decision: recorded, audited, and said on every page.
    let accept = |accept: bool| {
        form(
            "/api/v1/bitbucket/clone-fallback",
            &cookie,
            json!({"accept": accept}).to_string(),
        )
    };
    assert_eq!(
        body_of(&app, accept(true)?).await?.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        repo::clone_for(&app, &repo).await?,
        (bb::TOKEN.to_owned(), url.clone())
    );
    for uri in ["/api/v1/projects/1", "/api/v1/bitbucket"] {
        let text = get(&app, &cookie, uri).await?;
        assert!(
            text.contains("can change repositories and webhooks"),
            "{text}"
        );
        answers.push(text);
    }
    assert!(
        get(&app, &cookie, "/api/v1/bitbucket")
            .await?
            .contains(r#""clone_with":"admin""#)
    );
    assert_eq!(
        body_of(&app, accept(false)?).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(repo::clone_for(&app, &repo).await.is_err());
    body_of(&app, accept(true)?).await?;

    // A clone token that can write, administer or manage webhooks, the admin token itself,
    // and one Bitbucket does not know: none is kept.
    for scopes in [
        "repository:write",
        "repository, webhook",
        "repository:admin",
        "account, admin",
    ] {
        edit_bb(&fake, |d| d.clone_scopes = scopes.into());
        let (status, text) = post(
            &app,
            &cookie,
            &mut answers,
            "/api/v1/bitbucket/clone-token",
            token(bb::CLONE_TOKEN),
        )
        .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{scopes}: {text}");
    }
    for refused in [bb::TOKEN, "not-a-token"] {
        let (status, _) = post(
            &app,
            &cookie,
            &mut answers,
            "/api/v1/bitbucket/clone-token",
            token(refused),
        )
        .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    }
    let kept: Option<Vec<u8>> = sqlx::query_scalar("SELECT clone_token FROM bitbucket_workspace")
        .fetch_one(&app.db)
        .await?;
    assert!(kept.is_none());
    // Still the admin token, by acceptance, until there is a better one.
    assert_eq!(repo::clone_for(&app, &repo).await?.0, bb::TOKEN);

    // Bitbucket says nothing of the scopes: kept, and the admin is told it could not be checked.
    edit_bb(&fake, |d| d.clone_scopes.clear());
    let (status, text) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/bitbucket/clone-token",
        token(bb::CLONE_TOKEN),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("Could not verify the scopes"), "{text}");
    // A token that only reads is kept and the acceptance of the admin token is over.
    edit_bb(&fake, |d| d.clone_scopes = "repository, pullrequest".into());
    let (_, text) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/bitbucket/clone-token",
        token(bb::CLONE_TOKEN),
    )
    .await?;
    assert_eq!(text, r#"{"warning":""}"#);
    let stored: (String, i64) = sqlx::query_as(
        "SELECT COALESCE((SELECT group_concat(scope, ', ' ORDER BY position)
                              FROM bitbucket_clone_scopes), ''), clone_fallback_at
             FROM bitbucket_workspace",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!(stored, ("repository, pullrequest".to_owned(), 0));
    // The runner gets that one, and the admin token stays here.
    assert_eq!(
        repo::clone_for(&app, &repo).await?,
        (bb::CLONE_TOKEN.to_owned(), url)
    );
    let text = get(&app, &cookie, "/api/v1/bitbucket").await?;
    assert!(
        text.contains(r#""clone_with":"token""#) && text.contains(r#""clone_note":"""#),
        "{text}"
    );
    assert!(
        !get(&app, &cookie, "/api/v1/projects/1")
            .await?
            .contains(r#""clone_warning":"No"#)
    );
    let (status, _) = post(
        &app,
        &cookie,
        &mut answers,
        "/api/v1/bitbucket/clone-fallback",
        json!({"accept": true}),
    )
    .await?;
    assert_eq!(status, StatusCode::CONFLICT);
    let audited: String = sqlx::query_scalar("SELECT group_concat(action || ':' || note, '|') FROM audit_entries WHERE action LIKE 'bitbucket.clone%'")
        .fetch_one(&app.db)
        .await?;
    assert!(
        audited
            .contains("bitbucket.clone_fallback_accepted:runners receive a token that can change"),
        "{audited}"
    );
    assert!(
        audited.contains("bitbucket.clone_fallback_withdrawn")
            && audited.contains("bitbucket.clone_token_set:scopes repository"),
        "{audited}"
    );
    nothing_leaks(&dir, &logs, &[bb::TOKEN, bb::CLONE_TOKEN], &answers)?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn deliveries_cannot_spend_more_than_bitbucket_allows() -> anyhow::Result<()> {
    let (app, dir, fake, _) = bitbucket(1).await?;
    let one = bitbucket_hook(&fake, 0);
    round(&app).await?;
    edit_bb(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
        d.requests.clear();
    });
    // Nothing left in the bucket: valid deliveries are taken, and polls wait for the budget.
    app.clock.lock().unwrap().bitbucket.tokens = 0.0;
    let body = br#"{"n":0}"#;
    let (status, _) = deliver(
        &app,
        &one.key,
        Some(("x-hub-signature", &signature(&one.secret, body))),
        body,
    )
    .await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (_, wait) = poll::poll_all(&app, Some(30)).await?;
    assert!(wait.is_some_and(|w| w.as_secs() >= 1), "{wait:?}");
    assert!(bb_requests(&fake).is_empty());
    assert_eq!(runs_of(&app, 1).await?, 0);
    // Time passes and it fills: the poll goes ahead.
    app.clock.lock().unwrap().bitbucket.at -= 100;
    round(&app).await?;
    assert_eq!(runs_of(&app, 1).await?, 1);

    // A flood of different deliveries, each past the gap between polls: as many polls as the
    // bucket holds, then none.
    let polls = |fake: &bb::Fake| {
        bb_requests(fake)
            .iter()
            .filter(|r| r.ends_with("/refs/branches"))
            .count()
    };
    // Start from a full bucket: 60 requests, which is twenty polls.
    app.clock.lock().unwrap().bitbucket = poll::Bucket {
        tokens: 60.0,
        at: now(),
    };
    let before = polls(&fake);
    for n in 1..=40 {
        let body = format!(r#"{{"n":{n}}}"#);
        let signed = signature(&one.secret, body.as_bytes());
        deliver(
            &app,
            &one.key,
            Some(("x-hub-signature", &signed)),
            body.as_bytes(),
        )
        .await?;
        age(&app, 100);
        poll::poll_all(&app, Some(30)).await?;
    }
    let made = polls(&fake) - before;
    assert!(
        (19..=21).contains(&made),
        "{made} polls from a flood of 40 deliveries"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_disconnect_that_comes_first_leaves_no_hook() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    let cookie = log_in(&app, "").await?;
    let p = poll::load(&app, &Access::system(), None).await?.remove(0);
    // Disconnected after the project was loaded and before the hook was registered.
    let (status, _, _) =
        body_of(&app, form("/api/v1/projects/1/disconnect", &cookie, "{}")?).await?;
    assert_eq!(status, StatusCode::OK);
    hooks::register(&app, &Access::system(), &p).await?;
    assert!(fake.data.lock().unwrap().hooks.is_empty());
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_hooks")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(kept, 0);

    // Disconnected while the forge is making the hook: it is taken down again.
    let (app, dir2, fake) = connected(1).await?;
    let cookie = log_in(&app, "").await?;
    edit(&fake, |d| d.hook_delay_ms = 400);
    let p = poll::load(&app, &Access::system(), None).await?.remove(0);
    let system = Access::system();
    let (registered, disconnected) = tokio::join!(hooks::register(&app, &system, &p), async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        body_of(&app, form("/api/v1/projects/1/disconnect", &cookie, "{}")?).await
    });
    registered?;
    assert_eq!(disconnected?.0, StatusCode::OK);
    let data = fake.data.lock().unwrap().clone();
    assert_eq!(
        (data.hooks.len(), data.removed.len(), data.live.len()),
        (1, 1, 0)
    );
    std::fs::remove_dir_all(dir)?;
    std::fs::remove_dir_all(dir2)?;
    Ok(())
}

#[tokio::test]
async fn a_hook_left_on_a_project_that_follows_nothing_is_refused() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    // What a registration that raced a disconnect used to leave behind: a key and a secret on a
    // project without a repository.
    fixtures::project_with_id(&app.db, 1, "p", "https://h/r", "", "").await?;
    let key = format!("fghook_{}", "ab".repeat(32));
    let sealed = app.key.seal(&hooks::purpose(1), b"fgsec_secret")?;
    sqlx::query(
        "INSERT INTO project_hooks (project_id, hook_key, hook_secret, forge_hook_id)
         VALUES (1, ?, ?, '1')",
    )
    .bind(&key)
    .bind(sealed)
    .execute(&app.db)
    .await?;
    let body = b"{}";
    let signed = signature("fgsec_secret", body);
    for header in ["x-hub-signature", "x-hub-signature-256"] {
        let answer = deliver(&app, &key, Some((header, &signed)), body).await?;
        assert_eq!((answer.0, answer.1.as_str()), REFUSED, "{header}");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_hook_the_forge_made_without_our_knowing_is_replaced_not_doubled() -> anyhow::Result<()> {
    let ours = "https://ci.example/api/v1/hooks/";
    // GitHub. A request timed out after the forge had made the hook, and the retry follows.
    let (app, dir, fake) = connected(1).await?;
    edit(&fake, |d| {
        d.live
            .push(("o/r1".into(), "50".into(), format!("{ours}fghook_old")));
        d.live.push((
            "o/r1".into(),
            "51".into(),
            "https://other.example/hook".into(),
        ));
    });
    let p = poll::load(&app, &Access::system(), None).await?.remove(0);
    hooks::register(&app, &Access::system(), &p).await?;
    let data = fake.data.lock().unwrap().clone();
    assert_eq!(data.removed, [("o/r1".to_owned(), "50".to_owned())]);
    let live: Vec<_> = data.live.iter().map(|h| h.2.as_str()).collect();
    assert_eq!(live.len(), 2, "{live:?}");
    assert!(live.contains(&"https://other.example/hook"));
    assert_eq!(live.iter().filter(|u| u.starts_with(ours)).count(), 1);
    assert!(!live.iter().any(|u| u.ends_with("fghook_old")));
    std::fs::remove_dir_all(dir)?;

    // Bitbucket: the same, from a project whose database says it has no hook.
    let (app, dir, fake, _) = bitbucket(1).await?;
    let first = fake.data.lock().unwrap().live[0].clone();
    sqlx::query("DELETE FROM project_hooks")
        .execute(&app.db)
        .await?;
    edit_bb(&fake, |d| {
        d.live.push((
            bb::uuid(1),
            "{cccccccc-0000-0000-0000-000000000001}".into(),
            "https://other.example/hook".into(),
        ))
    });
    let p = poll::load(&app, &Access::system(), None).await?.remove(0);
    hooks::register(&app, &Access::system(), &p).await?;
    let data = fake.data.lock().unwrap().clone();
    assert_eq!(data.removed, [(bb::uuid(1), first.1.clone())]);
    let live: Vec<_> = data.live.iter().map(|h| h.2.as_str()).collect();
    assert_eq!(live.len(), 2, "{live:?}");
    assert_eq!(
        live.iter()
            .filter(|u| u.starts_with(ours) && **u != first.2)
            .count(),
        1
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn keys_that_cannot_be_ours_cost_no_query_and_big_bodies_meet_the_routes_own_limit()
-> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let body = b"{}";
    let signed = signature("x", body);
    let junk = [
        "short".to_owned(),
        format!("fghook_{}", "g".repeat(64)),
        format!("fghook_{}", "a".repeat(63)),
        format!("fghook_{}", "a".repeat(65)),
        format!("fghoox_{}", "a".repeat(64)),
        "a".repeat(71),
    ];
    // The database cannot be asked any more. A key of the right shape then fails, which shows
    // that the junk ones never got that far.
    app.db.close().await;
    for key in &junk {
        let answer = deliver(&app, key, Some(("x-hub-signature", &signed)), body).await?;
        assert_eq!((answer.0, answer.1.as_str()), REFUSED, "{key}");
    }
    let shaped = format!("fghook_{}", "a".repeat(64));
    let (status, _) = deliver(&app, &shaped, Some(("x-hub-signature", &signed)), body).await?;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    std::fs::remove_dir_all(dir)?;

    // The route has its own limit, well above the router's 64 KiB: 200 KiB is taken, 1.5 MiB is
    // not, signed or not.
    let (app, dir, fake, _) = bitbucket(1).await?;
    let one = bitbucket_hook(&fake, 0);
    let (big, huge) = (vec![b'a'; 200 * 1024], vec![b'a'; 1536 * 1024]);
    let signed = signature(&one.secret, &big);
    assert_eq!(
        deliver(&app, &one.key, Some(("x-hub-signature", &signed)), &big)
            .await?
            .0,
        StatusCode::ACCEPTED
    );
    let signed = signature(&one.secret, &huge);
    assert_eq!(
        deliver(&app, &one.key, Some(("x-hub-signature", &signed)), &huge)
            .await?
            .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_pull_request_head_the_forge_does_not_confirm_is_not_built() -> anyhow::Result<()> {
    let (app, dir, fake, _) = bitbucket(1).await?;
    cycle(&app).await?;
    edit_bb(&fake, |d| {
        d.pulls
            .insert(1, (sha('5'), "topic".into(), "new".into(), false));
        // Asked for 555555555555, the forge names another commit.
        d.commit_override = Some(sha('7'));
    });
    cycle(&app).await?;
    assert_eq!(runs(&app).await?, []);
    let error: String = sqlx::query_scalar("SELECT poll_error FROM project_polls")
        .fetch_one(&app.db)
        .await?;
    assert!(error.contains("another commit"), "{error}");
    // Not recorded as seen: the next poll, with the forge right, builds it.
    edit_bb(&fake, |d| d.commit_override = None);
    cycle(&app).await?;
    assert_eq!(runs(&app).await?, [run("pr", "1", '5', "queued")]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_rate_limit_lasts_as_long_as_the_forge_said() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    cycle(&app).await?;
    edit(&fake, |d| d.limited = Some(1));
    // Wait for the last 50 milliseconds of a second, where counting whole seconds would end a
    // wait of one second almost at once.
    let phase = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .subsec_millis();
    tokio::time::sleep(Duration::from_millis(u64::from((1950 - phase) % 1000))).await;
    cycle(&app).await?;
    assert!(app.github.blocked_until().is_some());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(app.github.blocked_until().is_some(), "the wait ended early");
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(app.github.blocked_until().is_none());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
