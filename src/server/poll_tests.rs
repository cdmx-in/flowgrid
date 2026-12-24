//! Polling, statuses and the GitHub connection, against a local fake API.

use super::fixtures;
use super::tests::{form, log_in, page, test_app_at};
use super::*;
use anyhow::Context;
use std::collections::BTreeMap;
use tower::ServiceExt;

#[path = "../../tests/fake_github/mod.rs"]
pub(super) mod fake;

use fake::Fake;

pub(super) const FILE: &str = "steps:\n  - name: test\n    image: alpine\n    run: 'true'\n";

pub(super) fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

pub(super) fn edit(fake: &Fake, change: impl FnOnce(&mut fake::Data)) {
    change(&mut fake.data.lock().unwrap());
}

/// An app connected to the fake, with `repos` projects.
pub(super) async fn connected(repos: i64) -> anyhow::Result<(App, PathBuf, Fake)> {
    let fake = fake::start().await?;
    edit(&fake, |d| {
        d.token = "ghs_installation_sekrit".into();
        d.branches = BTreeMap::from([("main".into(), sha('1'))]);
        d.tags = BTreeMap::from([("v1".into(), sha('1'))]);
        d.pulls = BTreeMap::from([(1, (sha('2'), "topic".into(), "old".into(), false))]);
        d.repos = (1..=repos).map(|id| (id, format!("o/r{id}"))).collect();
        for c in '1'..='9' {
            d.files.insert(sha(c), FILE.into());
        }
    });
    let (app, dir) = test_app_at(&fake.url).await?;
    let sealed = app.key.seal(poll::KEY_PURPOSE, fake.pem.as_bytes())?;
    sqlx::query("INSERT INTO github_app VALUES (1, 7, 'flowgrid-fake', ?, ?)")
        .bind(fake::CLIENT_ID)
        .bind(sealed)
        .execute(&app.db)
        .await?;
    for id in 1..=repos {
        fixtures::github_project(&app.db, &format!("o/r{id}"), id, 9).await?;
    }
    Ok((app, dir, fake))
}

/// Kind, name, commit first letter and state of every run.
pub(super) async fn runs(app: &App) -> anyhow::Result<Vec<(String, String, String, String)>> {
    Ok(
        sqlx::query_as("SELECT kind, ref_name, substr(sha, 1, 1), state FROM runs ORDER BY id")
            .fetch_all(&app.db)
            .await?,
    )
}

pub(super) async fn cycle(app: &App) -> anyhow::Result<()> {
    poll::cycle(app).await?;
    poll::statuses(app).await
}

pub(super) fn run(
    kind: &str,
    name: &str,
    c: char,
    state: &str,
) -> (String, String, String, String) {
    (kind.into(), name.into(), c.into(), state.into())
}

#[tokio::test]
async fn each_change_makes_one_run() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    // Connecting builds nothing of what is already there.
    cycle(&app).await?;
    cycle(&app).await?;
    assert_eq!(runs(&app).await?, []);
    // Whose kept files no other ref may push out.
    let default: String = sqlx::query_scalar("SELECT default_branch FROM projects")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(default, "main");

    // Two pushes between two polls: the newest commit only.
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
        d.branches.insert("main".into(), sha('4'));
    });
    cycle(&app).await?;
    assert_eq!(runs(&app).await?, [run("branch", "main", '4', "queued")]);
    assert_eq!(
        fake.data.lock().unwrap().statuses,
        [(sha('4'), "pending".to_owned(), "flowgrid/branch".to_owned())]
    );

    // Seen again: next cycle, after a restart with an empty cache, and after a crash
    // that lost the record of having seen it.
    cycle(&app).await?;
    let fresh = test_app_at(&fake.url).await?;
    let restarted = Arc::new(Inner {
        db: app.db.clone(),
        key: crate::secrets::Key::load(&dir, None)?,
        github: crate::forge::github::Client::new(&fake.url)?,
        ..Arc::into_inner(fresh.0).context("one owner")?
    });
    cycle(&restarted).await?;
    assert_eq!(runs(&app).await?.len(), 1);
    std::fs::remove_dir_all(fresh.1)?;
    sqlx::query("UPDATE project_refs SET sha = ? WHERE kind = 'branch'")
        .bind(sha('1'))
        .execute(&app.db)
        .await?;
    cycle(&app).await?;
    assert_eq!(runs(&app).await?.len(), 1);

    // A new tag, on an old commit too, and a moved pull request.
    edit(&fake, |d| {
        d.tags.insert("v2".into(), sha('1'));
        d.pulls
            .insert(1, (sha('5'), "topic".into(), "new".into(), false));
    });
    cycle(&app).await?;
    assert_eq!(
        runs(&app).await?[1..],
        [
            run("tag", "v2", '1', "queued"),
            run("pr", "1", '5', "queued")
        ]
    );

    // The run finishes, and the status follows, once.
    sqlx::query("UPDATE runs SET state = 'success' WHERE kind = 'branch'")
        .execute(&app.db)
        .await?;
    sqlx::query("UPDATE runs SET state = 'timed_out' WHERE kind = 'tag'")
        .execute(&app.db)
        .await?;
    cycle(&app).await?;
    cycle(&app).await?;
    let statuses = fake.data.lock().unwrap().statuses.clone();
    let last: Vec<_> = statuses[3..].iter().map(|s| s.1.as_str()).collect();
    assert_eq!(last, ["success", "failure"]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A step that always runs, and one that runs when something under `docs/` changed.
pub(super) const CONDITIONAL: &str = "steps:\n  - name: test\n    image: alpine\n    run: 'true'\n  \
    - name: docs\n    image: alpine\n    run: 'true'\n    when: {paths: docs/**}\n";

/// Of the newest run, each step of the pipeline: its name and why it is left out.
pub(super) async fn left_out(app: &App) -> anyhow::Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT name, skip_reason FROM steps \
         WHERE run_id = (SELECT MAX(id) FROM runs) AND step_index > 0 ORDER BY step_index",
    )
    .fetch_all(&app.db)
    .await?)
}

pub(super) fn all_run() -> Vec<(String, String)> {
    vec![
        ("test".into(), String::new()),
        ("docs".into(), String::new()),
    ]
}

pub(super) fn docs_left_out() -> Vec<(String, String)> {
    let why = "no changed file matches docs/**";
    vec![("test".into(), String::new()), ("docs".into(), why.into())]
}

#[tokio::test]
async fn paths_are_compared_with_the_last_run_that_passed() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    edit(&fake, |d| {
        for c in '1'..='9' {
            d.files.insert(sha(c), CONDITIONAL.into());
        }
    });
    cycle(&app).await?;
    let push = |c: char| {
        edit(&fake, |d| {
            d.branches.insert("main".into(), sha(c));
        });
    };
    let answer = |base: char, head: char, status: &str, file: &str| {
        let body = serde_json::json!({"status": status, "files": [{"filename": file}]});
        edit(&fake, |d| {
            d.compares
                .insert(format!("{}...{}", sha(base), sha(head)), body);
        });
    };
    let compared = || {
        let data = fake.data.lock().unwrap();
        data.requests
            .iter()
            .filter(|r| r.contains("/compare/"))
            .count()
    };
    let end = |c: char, state: &'static str| {
        let app = app.clone();
        async move {
            sqlx::query("UPDATE runs SET state = ? WHERE sha = ?")
                .bind(state)
                .bind(sha(c))
                .execute(&app.db)
                .await
        }
    };

    // Nothing has passed yet, so what changed is not known: every step runs, nothing is asked.
    push('3');
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, all_run());
    assert_eq!(compared(), 0);
    end('3', "success").await?;

    answer('3', '4', "ahead", "src/a.rs");
    push('4');
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, docs_left_out());
    // That one fails. The next push is compared with the last that passed, not with it.
    end('4', "failure").await?;
    answer('3', '5', "ahead", "docs/a.md");
    push('5');
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, all_run());

    // A rewritten branch: the list would miss what was undone.
    answer('3', '6', "diverged", "src/a.rs");
    push('6');
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, all_run());
    // The forge cannot compare the two: the step runs, and the run is made all the same.
    push('7');
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, all_run());
    assert_eq!(compared(), 4);
    assert_eq!(runs(&app).await?.len(), 5);

    // A pull request is compared with the branch it is to be merged into.
    answer('3', '8', "diverged", "src/a.rs");
    edit(&fake, |d| {
        d.pull_base = sha('3');
        d.pulls
            .insert(1, (sha('8'), "topic".into(), "new".into(), false));
    });
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, docs_left_out());
    // Only into the default branch. Another may hold a change of its own that has not reached
    // it, and retargeting makes no new run.
    let asked = compared();
    answer('3', '9', "diverged", "src/a.rs");
    edit(&fake, |d| {
        d.pull_into = "release-1".into();
        d.pulls
            .insert(1, (sha('9'), "topic".into(), "newer".into(), false));
    });
    cycle(&app).await?;
    assert_eq!(left_out(&app).await?, all_run());
    assert_eq!(compared(), asked);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A forge keeps one status per kind and commit, and two refs can hold one commit: a run that
/// passed must not turn the commit green while the other has not.
#[tokio::test]
async fn one_ref_cannot_turn_a_commit_green_for_another() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    cycle(&app).await?;
    // Two branches, one commit: two runs.
    let push = async |c: char| {
        edit(&fake, |d| {
            for name in ["main", "release-1"] {
                d.branches.insert(name.into(), sha(c));
            }
        });
        cycle(&app).await
    };
    let end = async |name: &str, c: char, state: &str| {
        sqlx::query("UPDATE runs SET state = ? WHERE ref_name = ? AND sha = ?")
            .bind(state)
            .bind(name)
            .bind(sha(c))
            .execute(&app.db)
            .await?;
        cycle(&app).await
    };
    let shown = |c: char| {
        let data = fake.data.lock().unwrap();
        let last = data.statuses.iter().rfind(|s| s.0 == sha(c));
        last.map(|s| s.1.clone()).unwrap_or_default()
    };

    // The other is still running, then fails.
    push('3').await?;
    end("release-1", '3', "success").await?;
    assert_eq!(shown('3'), "pending");
    end("main", '3', "failure").await?;
    assert_eq!(shown('3'), "failure");

    // It failed first.
    push('4').await?;
    end("main", '4', "failure").await?;
    end("release-1", '4', "success").await?;
    assert_eq!(shown('4'), "failure");
    // What is recorded is the run's own status, so nothing is sent over and over.
    let sent: String =
        sqlx::query_scalar("SELECT status_sent FROM runs WHERE ref_name = ? AND sha = ?")
            .bind("release-1")
            .bind(sha('4'))
            .fetch_one(&app.db)
            .await?;
    assert_eq!(sent, "success");
    let before = fake.data.lock().unwrap().statuses.len();
    cycle(&app).await?;
    assert_eq!(fake.data.lock().unwrap().statuses.len(), before);

    // Both pass, whichever is first: the green goes out once nothing holds it back.
    push('5').await?;
    end("release-1", '5', "success").await?;
    assert_eq!(shown('5'), "pending");
    end("main", '5', "success").await?;
    assert_eq!(shown('5'), "success");
    push('6').await?;
    end("main", '6', "success").await?;
    assert_eq!(shown('6'), "pending");
    end("release-1", '6', "success").await?;
    assert_eq!(shown('6'), "success");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn skip_ci_builds_nothing_and_reports_nothing() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    cycle(&app).await?;
    edit(&fake, |d| {
        d.messages
            .insert(sha('3'), "docs: a typo\n\n[skip ci]".into());
        d.branches.insert("main".into(), sha('3'));
    });
    cycle(&app).await?;
    cycle(&app).await?;
    assert_eq!(runs(&app).await?, [run("branch", "main", '3', "skipped")]);
    let error: String = sqlx::query_scalar("SELECT error FROM runs")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(error, "[skip ci] in the commit message: nothing is built");
    assert_eq!(left_out(&app).await?, []);
    // No status at all: a check that is required stays unmet.
    assert_eq!(fake.data.lock().unwrap().statuses, []);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn forks_bad_files_and_missing_files() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    cycle(&app).await?;
    edit(&fake, |d| {
        d.pulls
            .insert(2, (sha('6'), "evil".into(), "from a fork".into(), true));
        d.files
            .insert(sha('7'), format!("{FILE}privileged: true\n"));
        d.files.remove(&sha('8'));
        d.branches.insert("bad".into(), sha('7'));
        d.branches.insert("none".into(), sha('8'));
        d.requests.clear();
    });
    cycle(&app).await?;
    assert_eq!(
        runs(&app).await?,
        [
            run("branch", "bad", '7', "failure"),
            run("pr", "2", '6', "skipped")
        ]
    );
    let error: String = sqlx::query_scalar("SELECT error FROM runs WHERE kind = 'branch'")
        .fetch_one(&app.db)
        .await?;
    assert!(error.starts_with(".flowgrid.yml:5: "), "{error}");
    let data = fake.data.lock().unwrap().clone();
    // Nothing of the fork was asked for, and it has no status.
    assert!(!data.requests.iter().any(|r| r.contains(&sha('6'))));
    assert_eq!(
        data.statuses,
        [(sha('7'), "failure".to_owned(), "flowgrid/branch".to_owned())]
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_rate_limit_waits_and_loses_nothing() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(2).await?;
    cycle(&app).await?;
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
        d.limited = Some(2);
        d.requests.clear();
    });
    cycle(&app).await?;
    assert!(app.github.blocked_until().is_some());
    cycle(&app).await?;
    // One request found out, and nothing was sent while waiting.
    assert_eq!(fake.data.lock().unwrap().requests.len(), 1);
    assert!(api::paused_note(&app).contains("paused for"));
    let cookie = log_in(&app, "").await?;
    let response = router(app.clone())
        .oneshot(page("/api/v1/projects/1", &cookie)?)
        .await?;
    let html = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    assert!(String::from_utf8_lossy(&html).contains("GitHub rate limit"));
    assert_eq!(runs(&app).await?, []);

    edit(&fake, |d| d.limited = None);
    tokio::time::sleep(Duration::from_millis(2100)).await;
    cycle(&app).await?;
    assert_eq!(runs(&app).await?.len(), 2);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_short_budget_starves_no_repository() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(3).await?;
    cycle(&app).await?;
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
    });
    // Enough for one changed repository a round, not for two.
    for _ in 0..3 {
        edit(&fake, |d| d.budget = Some(10));
        poll::cycle(&app).await?;
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }
    let built: Vec<i64> = sqlx::query_scalar("SELECT project_id FROM runs ORDER BY project_id")
        .fetch_all(&app.db)
        .await?;
    assert_eq!(built, [1, 2, 3]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn unchanged_repositories_cost_no_budget() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(50).await?;
    cycle(&app).await?;
    edit(&fake, |d| {
        d.requests.clear();
        d.billed = 0;
    });
    cycle(&app).await?;
    let data = fake.data.lock().unwrap().clone();
    // The name, branches, tags and pull requests of each, all answered `304`.
    println!(
        "50 repositories, idle: {} requests, {} counted",
        data.requests.len(),
        data.billed
    );
    assert_eq!((data.requests.len(), data.billed), (200, 0));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn tokens_are_narrow_and_secrets_stay_out_of_the_database() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    cycle(&app).await?;
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
    });
    cycle(&app).await?;
    assert_eq!(
        poll::clone_access(&app, fake::INSTALLATION, 1).await?,
        (
            "ghs_installation_sekrit".to_owned(),
            "https://github.com/o/r1".to_owned()
        )
    );
    let asked = fake.data.lock().unwrap().tokens.clone();
    assert_eq!(
        asked.last().context("no token asked")?,
        &serde_json::json!({"repository_ids": [1], "permissions": {"contents": "read"}})
    );
    let mut stored = std::fs::read(dir.join("flowgrid.db"))?;
    stored.extend(std::fs::read(dir.join("flowgrid.db-wal")).unwrap_or_default());
    let stored = String::from_utf8_lossy(&stored);
    let key_line = fake.pem.lines().nth(1).context("pem")?;
    assert!(!stored.contains("ghs_installation_sekrit"));
    assert!(!stored.contains(&key_line[..40]) && !stored.contains("PRIVATE KEY"));
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(dir.join("master.key"))?.permissions(),
    );
    assert_eq!(mode & 0o777, 0o600);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn hostile_names_stay_values() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    cycle(&app).await?;
    let branch = "x$(id);'\"<script>";
    edit(&fake, |d| {
        d.pulls.insert(
            3,
            (sha('3'), branch.into(), "<img src=x>\n`id`".into(), false),
        );
    });
    cycle(&app).await?;
    fixtures::runner(&app.db, "r", "", 1, "h").await?;
    let job = queue::claim(&app, 1).await?.context("no job")?.job;
    let env: BTreeMap<_, _> = job.env.into_iter().collect();
    assert_eq!(env["FLOWGRID_BRANCH"], branch);
    assert_eq!(env["FLOWGRID_PR_NUMBER"], "3");
    assert_eq!(env["FLOWGRID_COMMIT"], sha('3'));
    assert_eq!(env["FLOWGRID_RUN_NUMBER"], "1");
    assert_eq!(env["FLOWGRID_RUN_URL"], "https://ci.example/runs/1");
    // The scripts are what the file says.
    assert_eq!(job.steps[0].script, "true");
    let cookie = log_in(&app, "").await?;
    // Forge text travels as JSON data, never as a document a browser would render.
    for uri in ["/api/v1/runs/1", "/api/v1/projects/1"] {
        let (status, headers, body) = body_of(&app, page(uri, &cookie)?).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert!(serde_json::from_str::<serde_json::Value>(&body).is_ok());
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

pub(super) async fn body_of(
    app: &App,
    request: Request,
) -> anyhow::Result<(StatusCode, header::HeaderMap, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let (status, headers) = (response.status(), response.headers().clone());
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
    Ok((status, headers, String::from_utf8_lossy(&body).into_owned()))
}

#[tokio::test]
async fn connecting_github_through_the_browser() -> anyhow::Result<()> {
    let fake = fake::start().await?;
    edit(&fake, |d| {
        d.repos.insert(1, "o/r1".into());
    });
    let (app, dir) = test_app_at(&fake.url).await?;
    let cookie = log_in(&app, "").await?;
    let (status, _, answer) = body_of(
        &app,
        form(
            "/api/v1/github/connect",
            &cookie,
            r#"{"organization":"acme"}"#,
        )?,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    // Only the hand-off page that submits the form to GitHub may post off this origin.
    for (uri, github) in [
        ("/github/handoff", true),
        ("/github", false),
        ("/runners", false),
        ("/", false),
    ] {
        let (_, headers, _) = body_of(&app, page(uri, "")?).await?;
        let policy = headers["content-security-policy"].to_str()?;
        assert_eq!(policy.contains("https://github.com"), github, "{policy}");
        assert!(!policy.contains("unsafe"), "{policy}");
    }
    let answer: serde_json::Value = serde_json::from_str(&answer)?;
    let action = answer["action"].as_str().context("action")?;
    let manifest = answer["manifest"].as_str().context("manifest")?;
    let base = "https://github.com/organizations/acme/settings/apps/new?state=";
    // No webhook of the app's own, so no single secret for every repository. The permission
    // to make one per repository, with a secret of its own, is there.
    assert!(manifest.contains("redirect_url") && !manifest.contains("hook_attributes"));
    assert!(manifest.contains(r#""repository_hooks":"write""#));
    assert!(manifest.contains(r#""default_events":[]"#));
    let state = action.strip_prefix(base).context("action")?.to_owned();
    assert!(state.starts_with("fgstate_"));

    let back = |state: &str| {
        page(
            &format!("/github/created?code=goodcode&state={state}"),
            &cookie,
        )
    };
    let (status, ..) = body_of(&app, back("fgstate_forged")?).await?;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, ..) = body_of(&app, back(&state)?).await?;
    assert_eq!(status, StatusCode::SEE_OTHER);
    // Single use.
    let (status, ..) = body_of(&app, back(&state)?).await?;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (_, _, listed) = body_of(&app, page("/api/v1/github", &cookie)?).await?;
    assert!(
        listed.contains("flowgrid-fake") && listed.contains("o/r1"),
        "{listed}"
    );
    let add = form(
        "/api/v1/github/projects",
        &cookie,
        r#"{"installation":9,"repo":1,"labels":"linux"}"#,
    )?;
    let (status, ..) = body_of(&app, add).await?;
    assert_eq!(status, StatusCode::OK);
    let stored: (String, String) = sqlx::query_as(
        "SELECT g.full_name, r.repo_url FROM project_github_sources g
         JOIN project_repo_urls r USING (project_id)",
    )
    .fetch_one(&app.db)
    .await?;
    assert_eq!(stored, ("o/r1".into(), "https://github.com/o/r1".into()));
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_repository_is_followed_by_id_not_by_name() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(1).await?;
    cycle(&app).await?;
    // Renamed between the check and the listing: whoever has the name now is not built.
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
        d.rename_on_list = Some("o/moved".into());
    });
    cycle(&app).await?;
    assert_eq!(runs(&app).await?, []);
    edit(&fake, |d| d.requests.clear());
    cycle(&app).await?;
    assert_eq!(runs(&app).await?.len(), 1);
    let project: (String, String, String) = sqlx::query_as(
        "SELECT p.name, g.full_name, r.repo_url FROM projects p
             JOIN project_github_sources g ON g.project_id = p.id
             JOIN project_repo_urls r ON r.project_id = p.id",
    )
    .fetch_one(&app.db)
    .await?;
    let url = "https://github.com/o/moved";
    assert_eq!(project, ("o/moved".into(), "o/moved".into(), url.into()));
    let requests = fake.data.lock().unwrap().requests.clone();
    assert!(
        !requests.iter().any(|r| r.contains("/o/r1/")),
        "{requests:?}"
    );

    // A run queued before a further rename clones from where the ID is now.
    edit(&fake, |d| {
        d.repos.insert(1, "p/again".into());
    });
    let (_, url) = poll::clone_access(&app, fake::INSTALLATION, 1).await?;
    assert_eq!(url, "https://github.com/p/again");
    // No longer visible to the app: refused.
    edit(&fake, |d| d.repos.clear());
    assert!(
        poll::clone_access(&app, fake::INSTALLATION, 1)
            .await
            .is_err()
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn an_uninstalled_app_does_not_stall_other_statuses() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(2).await?;
    cycle(&app).await?;
    edit(&fake, |d| {
        d.branches.insert("main".into(), sha('3'));
    });
    poll::cycle(&app).await?;
    // The first project's installation is gone, and so is its cached token.
    sqlx::query(
        "UPDATE project_github_sources SET github_installation_id = 8 WHERE github_repo_id = 1",
    )
    .execute(&app.db)
    .await?;
    app.github.forget_token(1);
    edit(&fake, |d| d.uninstalled = vec![8]);
    poll::statuses(&app).await?;
    assert_eq!(fake.data.lock().unwrap().statuses.len(), 1);
    let unsent: Vec<i64> = sqlx::query_scalar("SELECT project_id FROM runs WHERE status_sent = ''")
        .fetch_all(&app.db)
        .await?;
    assert_eq!(unsent, [1]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_busy_repository_does_not_starve_the_next() -> anyhow::Result<()> {
    let (app, dir, fake) = connected(2).await?;
    cycle(&app).await?;
    // Both repositories have a new head every round, and the budget covers only one.
    for head in ['3', '4', '5', '6'] {
        edit(&fake, |d| {
            d.branches.insert("main".into(), sha(head));
            d.budget = Some(10);
        });
        poll::cycle(&app).await?;
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }
    for project in [1, 2] {
        let built: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE project_id = ?")
            .bind(project)
            .fetch_one(&app.db)
            .await?;
        assert!(built > 0, "project {project} was starved");
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
