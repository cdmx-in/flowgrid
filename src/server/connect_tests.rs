//! A project added by URL, connected to a repository in place, against the fake forges.

use super::db::Access;
use super::fixtures;
use super::hook_tests::bb;
use super::poll_tests::{FILE, body_of, connected, cycle, edit, fake as gh, run, runs, sha};
use super::tests::{form, log_in, test_app_with};
use super::*;
use axum::body::Body;
use serde_json::{Value, json};

const STEPS: &str = "steps: [{name: deploy, image: alpine, run: ./deploy.sh}]";

/// GitHub connected, the app installed on `o/five` and `o/six`, and an admin signed in.
/// Project 1 is by URL, with no address, as a job imported from Jenkins is.
async fn github() -> anyhow::Result<(App, PathBuf, gh::Fake, String)> {
    let (app, dir, fake) = connected(0).await?;
    edit(&fake, |d| {
        d.repos = [(5, "o/five".into()), (6, "o/six".into())].into();
    });
    let cookie = log_in(&app, "").await?;
    fixtures::project(&app.db, "team/billing", "", "linux", STEPS).await?;
    Ok((app, dir, fake, cookie))
}

async fn post(
    app: &App,
    cookie: &str,
    uri: &str,
    body: Value,
) -> anyhow::Result<(StatusCode, String)> {
    let (status, _, text) = body_of(app, form(uri, cookie, body.to_string())?).await?;
    Ok((status, text))
}

async fn get(app: &App, cookie: &str, uri: &str) -> anyhow::Result<Value> {
    let request = axum::http::Request::builder()
        .uri(uri)
        .header("cookie", cookie)
        .body(Body::empty())?;
    let (status, _, text) = body_of(app, request).await?;
    anyhow::ensure!(status == StatusCode::OK, "{status} {text}");
    Ok(serde_json::from_str(&text)?)
}

async fn connect(app: &App, cookie: &str, id: i64, repo: i64) -> anyhow::Result<Value> {
    let body = json!({"forge": "github", "installation": 9, "repo": repo});
    let uri = format!("/api/v1/projects/{id}/connect");
    let (status, text) = post(app, cookie, &uri, body).await?;
    anyhow::ensure!(status == StatusCode::OK, "{status} {text}");
    Ok(serde_json::from_str(&text)?)
}

async fn count(app: &App, sql: &'static str) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(&app.db).await?)
}

/// Name, kind, security check and default branch.
async fn project(app: &App, id: i64) -> anyhow::Result<(String, String, bool, String)> {
    Ok(sqlx::query_as(
        "SELECT name, source_kind, security_gate, default_branch FROM projects WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&app.db)
    .await?)
}

/// Each secret with what it is limited to.
async fn secrets(app: &App) -> anyhow::Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT s.name, COALESCE(r.kind || ' ' || r.pattern, '') FROM project_secrets s
         LEFT JOIN project_secret_refs r ON r.project_secret_id = s.id ORDER BY s.name",
    )
    .fetch_all(&app.db)
    .await?)
}

async fn seed_secrets(app: &App) -> anyhow::Result<()> {
    sqlx::raw_sql(
        "INSERT INTO project_secrets (id, project_id, name, value, updated_at)
           VALUES (1, 1, 'OPEN', x'00', 0), (2, 1, 'TAGGED', x'00', 0);
         INSERT INTO project_secret_refs (project_secret_id, kind, pattern) VALUES (2, 'tag', 'v*')",
    )
    .execute(&app.db)
    .await?;
    Ok(())
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| ((*a).into(), (*b).into()))
        .collect()
}

#[tokio::test]
async fn a_project_is_connected_in_place_and_keeps_what_it_had() -> anyhow::Result<()> {
    let (app, dir, fake, cookie) = github().await?;
    seed_secrets(&app).await?;
    sqlx::raw_sql(
        "INSERT INTO users (id, email, password_hash) VALUES (50, 'dev@example.com', '');
         INSERT INTO members (user_id, project_id, role) VALUES (50, 1, 'maintainer');
         INSERT INTO registry_logins (id, registry, username, password, updated_at)
           VALUES (1, 'registry.example.com', 'u', x'00', 0);
         INSERT INTO registry_grants (project_id, registry, registry_login_id, pull)
           VALUES (1, 'registry.example.com', 1, '*');
         INSERT INTO runs (project_id, number, state, kind, created_at, finished_at)
           VALUES (1, 1, 'success', 'manual', 1, 2)",
    )
    .execute(&app.db)
    .await?;
    let runner = fixtures::runner(&app.db, "r1", "linux", 4, "hash").await?;
    sqlx::query("UPDATE runners SET restricted = 1 WHERE id = ?")
        .bind(runner)
        .execute(&app.db)
        .await?;
    sqlx::query("INSERT INTO runner_projects (runner_id, project_id) VALUES (?, 1)")
        .bind(runner)
        .execute(&app.db)
        .await?;

    let answer = connect(&app, &cookie, 1, 5).await?;
    assert_eq!(answer, json!({"limited": ["OPEN"], "branch": "main"}));
    // The name stays: people know the project by it.
    assert_eq!(
        project(&app, 1).await?,
        ("team/billing".into(), "github".into(), false, String::new())
    );
    // The open secret is the default branch's; a limit that was there stays.
    assert_eq!(
        secrets(&app).await?,
        pairs(&[("OPEN", "branch main"), ("TAGGED", "tag v*")])
    );
    for kept in [
        "SELECT COUNT(*) FROM members WHERE project_id = 1",
        "SELECT COUNT(*) FROM project_labels WHERE project_id = 1",
        "SELECT COUNT(*) FROM registry_grants WHERE project_id = 1",
        "SELECT COUNT(*) FROM runner_projects WHERE project_id = 1",
        "SELECT COUNT(*) FROM runs WHERE project_id = 1",
        "SELECT COUNT(*) FROM audit_entries WHERE action = 'project.connected' AND project_id = 1",
    ] {
        assert_eq!(count(&app, kept).await?, 1, "{kept}");
    }
    let changed: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT c.field, c.after_value FROM audit_changes c
         JOIN audit_entries e ON e.id = c.audit_entry_id
         WHERE e.action = 'project.connected' ORDER BY c.position",
    )
    .fetch_all(&app.db)
    .await?;
    assert_eq!(
        changed,
        [
            ("repo_url".into(), Some("https://github.com/o/five".into())),
            ("limited_to_default_branch".into(), Some("OPEN".into())),
        ]
    );
    let shown = get(&app, &cookie, "/api/v1/projects/1").await?;
    assert_eq!(shown["repo_url"], "https://github.com/o/five");
    assert_eq!(shown["forge"], "github");
    assert_eq!(shown["pipeline"], "");
    assert_eq!(shown["former_pipeline"], STEPS);
    let listed = get(&app, &cookie, "/api/v1/projects").await?;
    assert_eq!(listed[0]["forge"], "github");

    // The first poll records the branch, the tag and the pull request, and builds none of them.
    cycle(&app).await?;
    cycle(&app).await?;
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 1);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM project_refs").await?, 3);
    assert_eq!(count(&app, "SELECT baselined FROM project_polls").await?, 1);

    // A push builds, from the repository's file, with a cache of this repository's own.
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
        d.files.insert(sha('3'), FILE.into());
    });
    cycle(&app).await?;
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 2);
    let job = queue::claim(&app, runner).await?.expect("a job").job;
    assert_eq!(job.cache_scope, "branch main 5");
    assert_eq!(job.steps[0].script, "true");
    std::fs::remove_dir_all(dir).ok();
    Ok(())
}

#[tokio::test]
async fn disconnected_and_connected_again_starts_over() -> anyhow::Result<()> {
    let (app, dir, fake, cookie) = github().await?;
    seed_secrets(&app).await?;
    let body = json!({"forge": "github", "installation": 9, "repo": 5, "secrets": "all"});
    let (status, text) = post(&app, &cookie, "/api/v1/projects/1/connect", body).await?;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(
        secrets(&app).await?,
        pairs(&[("OPEN", ""), ("TAGGED", "tag v*")])
    );
    // The check is off until an admin switches it on, and then the default branch is checked.
    cycle(&app).await?;
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 0);
    let on = json!({"security_gate": true});
    let (status, text) = post(&app, &cookie, "/api/v1/projects/1/settings", on).await?;
    assert!(status.is_success(), "{status} {text}");
    cycle(&app).await?;
    let on_default = "SELECT COUNT(*) FROM runs WHERE on_default_at IS NOT NULL";
    assert_eq!(count(&app, on_default).await?, 1);

    let (status, text) = post(&app, &cookie, "/api/v1/projects/1/disconnect", json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{text}");
    let shown = get(&app, &cookie, "/api/v1/projects/1").await?;
    assert_eq!(shown["repo_url"], "https://github.com/o/five");
    assert_eq!(shown["pipeline"], STEPS);
    assert_eq!(shown["former_pipeline"], Value::Null);

    // Another repository, with other commits.
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('4'));
        d.branches.insert("release".into(), sha('5'));
    });
    let answer = connect(&app, &cookie, 1, 6).await?;
    // The first connection left the secret open on purpose; this one did not ask to.
    assert_eq!(answer["limited"], json!(["OPEN"]));
    assert_eq!(
        project(&app, 1).await?,
        ("team/billing".into(), "github".into(), false, String::new())
    );
    assert_eq!(count(&app, on_default).await?, 0);
    assert_eq!(count(&app, "SELECT baselined FROM project_polls").await?, 0);
    cycle(&app).await?;
    // Nothing new: the one run is the check of the first connection.
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 1);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM project_refs").await?, 4);
    edit(&fake, |d| {
        d.branches.insert("release".into(), sha('6'));
    });
    cycle(&app).await?;
    assert_eq!(
        runs(&app).await?.last(),
        Some(&run("branch", "release", '6', "queued"))
    );
    std::fs::remove_dir_all(dir).ok();
    Ok(())
}

#[tokio::test]
async fn what_cannot_be_connected_is_refused_and_left_as_it_was() -> anyhow::Result<()> {
    let (app, dir, _fake, cookie) = github().await?;
    seed_secrets(&app).await?;
    fixtures::github_project(&app.db, "o/five", 5, 9).await?;
    let to = |repo: i64| json!({"forge": "github", "installation": 9, "repo": repo});
    let one = "/api/v1/projects/1/connect";
    for (cookie, uri, body, expected) in [
        ("", one, to(6), StatusCode::UNAUTHORIZED),
        // Another project follows it.
        (cookie.as_str(), one, to(5), StatusCode::CONFLICT),
        (cookie.as_str(), one, to(77), StatusCode::BAD_REQUEST),
        (
            cookie.as_str(),
            "/api/v1/projects/2/connect",
            to(6),
            StatusCode::CONFLICT,
        ),
        (
            cookie.as_str(),
            "/api/v1/projects/99/connect",
            to(6),
            StatusCode::NOT_FOUND,
        ),
        (
            cookie.as_str(),
            one,
            json!({"forge": "bitbucket", "repo": "{not-a-uuid}"}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, text) = post(&app, cookie, uri, body.clone()).await?;
        assert_eq!(status, expected, "{uri} {body}: {text}");
    }
    assert_eq!(
        project(&app, 1).await?,
        ("team/billing".into(), "url".into(), false, String::new())
    );
    assert_eq!(
        secrets(&app).await?,
        pairs(&[("OPEN", ""), ("TAGGED", "tag v*")])
    );
    let steps: String =
        sqlx::query_scalar("SELECT pipeline FROM project_url_sources WHERE project_id = 1")
            .fetch_one(&app.db)
            .await?;
    assert_eq!(steps, STEPS);
    let connected = "SELECT COUNT(*) FROM audit_entries WHERE action = 'project.connected'";
    assert_eq!(count(&app, connected).await?, 0);
    // The repository asks for the access itself: a maintainer of the project is not enough.
    sqlx::raw_sql(
        "INSERT INTO users (id, email, password_hash) VALUES (50, 'dev@example.com', '');
         INSERT INTO members (user_id, project_id, role) VALUES (50, 1, 'maintainer')",
    )
    .execute(&app.db)
    .await?;
    let tx = app.store.begin().await?;
    let source = db::connect::Source::Github {
        installation: 9,
        repo_id: 6,
    };
    let member = Access::Member { user: 50 };
    assert!(!db::connect::connect(&tx, &member, 1, source, "o/six").await?);
    drop(tx);
    std::fs::remove_dir_all(dir).ok();
    Ok(())
}

#[tokio::test]
async fn a_project_is_connected_to_bitbucket() -> anyhow::Result<()> {
    let fake = bb::start().await?;
    {
        let mut d = fake.data.lock().unwrap();
        d.branches = [("main".to_owned(), sha('1'))].into();
        d.repos = [(bb::uuid(1), "acme/r1".to_owned())].into();
    }
    let (app, dir) = test_app_with(crate::forge::github::API, &fake.url).await?;
    let cookie = log_in(&app, "").await?;
    let workspace = json!({"workspace": bb::WORKSPACE, "token": bb::TOKEN});
    let (status, text) = post(&app, &cookie, "/api/v1/bitbucket/connect", workspace).await?;
    assert_eq!(status, StatusCode::OK, "{text}");
    let url = "https://bitbucket.org/acme/r1";
    fixtures::project(&app.db, "billing", url, "", STEPS).await?;
    let body = json!({"forge": "bitbucket", "repo": bb::uuid(1)});
    let (status, text) = post(&app, &cookie, "/api/v1/projects/1/connect", body).await?;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(project(&app, 1).await?.1, "bitbucket");
    let shown = get(&app, &cookie, "/api/v1/projects/1").await?;
    assert_eq!(shown["repo_url"], url);
    cycle(&app).await?;
    assert_eq!(count(&app, "SELECT COUNT(*) FROM runs").await?, 0);
    assert_eq!(count(&app, "SELECT baselined FROM project_polls").await?, 1);
    std::fs::remove_dir_all(dir).ok();
    Ok(())
}
