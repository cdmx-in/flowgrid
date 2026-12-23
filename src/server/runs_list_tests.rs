//! The Jobs list: who sees which runs, and that what they see is right.

use super::db::Access;
use super::db::runs_list::plans;
use super::runs_list::{DEFAULT_LIMIT, MAX_LIMIT, STATES};
use super::tests::{form, page, test_app};
use super::*;
use axum::body::Body;
use serde_json::Value;
use tower::ServiceExt;

async fn call(app: &App, request: Request) -> anyhow::Result<(StatusCode, String)> {
    let response = router(app.clone()).oneshot(request).await?;
    let code = response.status();
    let body = axum::body::to_bytes(response.into_body(), 4 << 20).await?;
    Ok((code, String::from_utf8_lossy(&body).into_owned()))
}

/// A user with a session, made directly: no password is hashed.
async fn user(app: &App, name: &str, admin: bool) -> anyhow::Result<(i64, String)> {
    sqlx::query("INSERT INTO users (username, password_hash, is_admin) VALUES (?, '', ?)")
        .bind(name)
        .bind(admin)
        .execute(&app.db)
        .await?;
    let id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE username = ?")
        .bind(name)
        .fetch_one(&app.db)
        .await?;
    Ok((id, session(app, id).await?))
}

async fn session(app: &App, user: i64) -> anyhow::Result<String> {
    let token = auth::random_token("mgs")?;
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(auth::hash_token(&token))
        .bind(user)
        .bind(now() + 3600)
        .execute(&app.db)
        .await?;
    Ok(format!("millgate_session={token}"))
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

async fn project(app: &App, name: &str) -> anyhow::Result<i64> {
    Ok(fixtures::project(&app.db, name, "https://example.com/r", "", "").await?)
}

/// A run to insert. Everything not named is empty.
#[derive(Default, Clone)]
struct R<'a> {
    project: i64,
    state: &'a str,
    kind: &'a str,
    ref_name: &'a str,
    branch: &'a str,
    sha: &'a str,
    author: &'a str,
    message: &'a str,
    error: &'a str,
    runner: Option<i64>,
    at: i64,
}

async fn add(app: &App, r: R<'_>) -> anyhow::Result<i64> {
    let kind = if r.kind.is_empty() { "manual" } else { r.kind };
    Ok(sqlx::query_scalar(
        "INSERT INTO runs (project_id, state, kind, ref_name, branch, sha, author, message, error,
                           runner_id, created_at, number)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                 (SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = ?1))
         RETURNING id",
    )
    .bind(r.project)
    .bind(r.state)
    .bind(kind)
    .bind(r.ref_name)
    .bind(r.branch)
    .bind(r.sha)
    .bind(r.author)
    .bind(r.message)
    .bind(r.error)
    .bind(r.runner)
    .bind(r.at)
    .fetch_one(&app.db)
    .await?)
}

async fn runner(app: &App, name: &str) -> anyhow::Result<i64> {
    Ok(fixtures::runner(&app.db, name, "", 1, name).await?)
}

/// `GET /api/v1/runs?query` as the holder of `cookie`.
async fn list(app: &App, cookie: &str, query: &str) -> anyhow::Result<(StatusCode, Value)> {
    let (code, body) = call(app, page(&format!("/api/v1/runs?{query}"), cookie)?).await?;
    Ok((
        code,
        serde_json::from_str(&body).unwrap_or(Value::String(body)),
    ))
}

async fn ok(app: &App, cookie: &str, query: &str) -> anyhow::Result<Value> {
    let (code, body) = list(app, cookie, query).await?;
    assert_eq!(code, StatusCode::OK, "{query}: {body}");
    Ok(body)
}

fn ids(page: &Value) -> Vec<i64> {
    page["items"]
        .as_array()
        .map(|items| items.iter().filter_map(|i| i["id"].as_i64()).collect())
        .unwrap_or_default()
}

fn counts(page: &Value) -> Vec<(String, i64)> {
    let all = page["counts"].as_object();
    let mut counts: Vec<_> = all
        .map(|c| {
            c.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_i64()?)))
                .filter(|(_, n)| *n > 0)
                .collect()
        })
        .unwrap_or_default();
    counts.sort();
    counts
}

fn item(page: &Value, id: i64) -> Option<&Value> {
    page["items"].as_array()?.iter().find(|i| i["id"] == id)
}

/// Two projects, `alpha` for the member and `bravo` that nobody but an admin may see. Bravo's
/// runs carry words that must never reach the member.
struct World {
    app: App,
    dir: PathBuf,
    admin: String,
    ann: (i64, String),
    alpha: Vec<i64>,
    bravo: Vec<i64>,
}

async fn world() -> anyhow::Result<World> {
    let (app, dir) = test_app().await?;
    let alpha = project(&app, "alpha").await?;
    let bravo = project(&app, "bravo-hidden").await?;
    let r1 = runner(&app, "runner-one").await?;
    let r2 = runner(&app, "runner-secret").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let ann = user(&app, "ann", false).await?;
    member(&app, ann.0, alpha, "viewer").await?;
    let ids = |project, tag: &'static str, runner| {
        let app = app.clone();
        async move {
            let mut ids = Vec::new();
            for (i, state) in ["success", "failure", "queued", "running", "cancelled"]
                .into_iter()
                .enumerate()
            {
                let message = format!("{tag} message {i}");
                let sha = format!("{}{i}abcdef", &tag[..1]);
                let r = R {
                    project,
                    state,
                    message: &message,
                    sha: &sha,
                    author: &format!("{tag}-author"),
                    branch: &format!("{tag}-branch"),
                    kind: "branch",
                    ref_name: &format!("{tag}-branch"),
                    runner: (state != "queued").then_some(runner),
                    at: 1_800_000_000 + i as i64,
                    ..R::default()
                };
                ids.push(add(&app, r).await?);
            }
            anyhow::Ok(ids)
        }
    };
    let alpha_ids = ids(alpha, "alpha", r1).await?;
    let bravo_ids = ids(bravo, "bravo", r2).await?;
    Ok(World {
        app,
        dir,
        admin,
        ann,
        alpha: alpha_ids,
        bravo: bravo_ids,
    })
}

impl World {
    fn done(self) -> anyhow::Result<()> {
        std::fs::remove_dir_all(self.dir)?;
        Ok(())
    }
}

#[tokio::test]
async fn a_member_never_sees_counts_or_finds_a_run_of_another_project() -> anyhow::Result<()> {
    let w = world().await?;
    let (app, ann) = (&w.app, &w.ann.1);

    let all = ok(app, ann, "").await?;
    let mut mine = w.alpha.clone();
    mine.reverse();
    assert_eq!(ids(&all), mine);
    let theirs = counts(&all);
    assert_eq!(theirs.iter().map(|(_, n)| n).sum::<i64>(), 5);
    // The admin sees both, and the counts add up the same way.
    let both = ok(app, &w.admin, "").await?;
    assert_eq!(ids(&both).len(), 10);
    assert_eq!(counts(&both).iter().map(|(_, n)| n).sum::<i64>(), 10);

    // Every way of asking for what is hidden: its words, its runner, its project, its states.
    let hidden = "bravo-hidden";
    let secrets = [
        hidden,
        "bravo-author",
        "bravo-branch",
        "bravo message",
        "runner-secret",
    ];
    let queries = [
        "q=bravo",
        "q=hidden",
        "q=bravo-author",
        "q=bravo%20message",
        "q=b0abcdef",
        "branch=bravo-branch",
        "project=2",
        "runner=2",
        "kind=branch&runner=2",
        "state=queued&project=2",
        "from=0&to=9999999999&q=bravo",
    ];
    for query in queries {
        let (code, body) = list(app, ann, query).await?;
        assert_eq!(code, StatusCode::OK, "{query}");
        assert!(ids(&body).is_empty(), "{query}: {body}");
        assert!(counts(&body).is_empty(), "{query}: counts {body}");
        let text = body.to_string();
        for secret in secrets {
            assert!(!text.contains(secret), "{query} leaked {secret}: {text}");
        }
    }
    // Her own pages never mention them either.
    let text = all.to_string();
    for secret in secrets {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    // A project she cannot see and one that does not exist: the same answer, byte for byte.
    let hidden_project = list(app, ann, "project=2").await?;
    assert_eq!(hidden_project, list(app, ann, "project=999").await?);
    assert_eq!(
        list(app, ann, "runner=2").await?,
        list(app, ann, "runner=999").await?
    );

    // Enumerating ids: the run page and the cancel route say not found, and nothing changes.
    for id in &w.bravo {
        let (code, _) = call(app, page(&format!("/api/v1/runs/{id}"), ann)?).await?;
        assert_eq!(code, StatusCode::NOT_FOUND, "run {id}");
        let cancel = form(&format!("/api/v1/runs/{id}/cancel"), ann, "")?;
        assert_eq!(
            call(app, cancel).await?.0,
            StatusCode::NOT_FOUND,
            "run {id}"
        );
    }
    let states: Vec<String> =
        sqlx::query_scalar("SELECT state FROM runs WHERE project_id = 2 ORDER BY id")
            .fetch_all(&app.db)
            .await?;
    assert_eq!(
        states,
        ["success", "failure", "queued", "running", "cancelled"]
    );
    let asked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE cancel_requested = 1")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(asked, 0);
    w.done()
}

#[tokio::test]
async fn a_user_who_loses_a_project_loses_its_runs_at_once() -> anyhow::Result<()> {
    let w = world().await?;
    let (app, (ann_id, ann)) = (&w.app, &w.ann);
    assert_eq!(ids(&ok(app, ann, "").await?).len(), 5);
    sqlx::query("DELETE FROM members WHERE user_id = ?")
        .bind(ann_id)
        .execute(&app.db)
        .await?;
    let page = ok(app, ann, "").await?;
    assert!(ids(&page).is_empty() && counts(&page).is_empty(), "{page}");
    // Added again to the other project only.
    member(app, *ann_id, 2, "viewer").await?;
    let page = ok(app, ann, "").await?;
    let mut theirs = w.bravo.clone();
    theirs.reverse();
    assert_eq!(ids(&page), theirs);
    w.done()
}

#[tokio::test]
async fn anyone_but_an_enabled_user_with_a_session_is_refused() -> anyhow::Result<()> {
    let w = world().await?;
    let app = &w.app;
    let (id, cookie) = user(app, "gone", false).await?;
    member(app, id, 1, "viewer").await?;
    assert_eq!(list(app, &cookie, "").await?.0, StatusCode::OK);
    sqlx::query("UPDATE users SET disabled = 1 WHERE id = ?")
        .bind(id)
        .execute(&app.db)
        .await?;
    fixtures::runner(&app.db, "x", "", 1, &auth::hash_token("mgr_test")).await?;
    let bearer = Request::builder()
        .uri("/api/v1/runs")
        .header("authorization", "Bearer mgr_test")
        .body(Body::empty())?;
    assert_eq!(call(app, bearer).await?.0, StatusCode::UNAUTHORIZED);
    for cookie in [cookie.as_str(), "", "millgate_session=wrong"] {
        let (code, body) = list(app, cookie, "").await?;
        assert_eq!(code, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["error"]["message"], "log in first");
    }
    w.done()
}

#[tokio::test]
async fn a_cursor_is_a_position_and_nothing_more() -> anyhow::Result<()> {
    let w = world().await?;
    let (app, ann) = (&w.app, &w.ann);
    let first = ok(app, &w.admin, "limit=3").await?;
    let cursor = first["next"].as_str().context("no next")?.to_owned();
    assert!(cursor.bytes().all(|b| b.is_ascii_digit()), "{cursor}");
    assert_eq!(cursor, ids(&first)[2].to_string());

    // It gives the next three, and a hand-typed id does the same.
    let second = ok(app, &w.admin, &format!("limit=3&before={cursor}")).await?;
    assert_eq!(ids(&second).len(), 3);
    assert!(ids(&first).iter().all(|i| !ids(&second).contains(i)));
    assert!(ids(&second).iter().all(|i| *i < ids(&first)[2]));
    assert!(second["counts"].is_null(), "counts are for the first page");
    assert!(first["counts"].is_object());

    // Not a cursor: 400, one message, whoever asks.
    for bad in [
        "garbage",
        "",
        "0",
        "-5",
        "%2B5",
        "1.",
        ".5",
        "1.2.3",
        "1.0",
        "%205",
        "0x10",
        "1e3",
        "99999999999999999999",
        "AAAA",
    ] {
        for who in [&ann.1, &w.admin] {
            let (code, body) = list(app, who, &format!("limit=3&before={bad}")).await?;
            assert_eq!(code, StatusCode::BAD_REQUEST, "{bad:?}: {body}");
            assert_eq!(body["error"]["message"], "before: not a cursor");
        }
    }

    // The member is given the admin's cursor, or an id from the project she cannot see, or one
    // beyond every run: whatever it is, only her runs come back, in order.
    let theirs = w.bravo.iter().max().copied().context("no run")?;
    for before in [
        cursor.clone(),
        theirs.to_string(),
        (theirs + 1000).to_string(),
        w.alpha[2].to_string(),
    ] {
        let page = ok(app, &ann.1, &format!("before={before}")).await?;
        let got = ids(&page);
        let before: i64 = before.parse()?;
        let want: Vec<i64> = w
            .alpha
            .iter()
            .rev()
            .copied()
            .filter(|i| *i < before)
            .collect();
        assert_eq!(got, want, "before {before}");
        assert!(!page.to_string().contains("bravo"), "{page}");
    }
    // The lowest id there is: nothing is before it.
    assert!(ids(&ok(app, &ann.1, "before=1").await?).is_empty());
    // The cursor does not belong to a view: other filters take it as a position.
    let (code, _) = list(
        app,
        &w.admin,
        &format!("limit=3&state=queued&before={cursor}"),
    )
    .await?;
    assert_eq!(code, StatusCode::OK);

    // A member's own cursor leads only through her own runs.
    let page = ok(app, &ann.1, "limit=2").await?;
    let next = page["next"].as_str().context("no next")?;
    let rest = ok(app, &ann.1, &format!("limit=2&before={next}")).await?;
    let seen: Vec<i64> = ids(&page).into_iter().chain(ids(&rest)).collect();
    assert!(seen.iter().all(|i| w.alpha.contains(i)), "{seen:?}");
    w.done()
}

#[tokio::test]
async fn counts_come_with_the_first_page_and_can_be_left_out() -> anyhow::Result<()> {
    let w = world().await?;
    let (app, admin) = (&w.app, &w.admin);
    let page = ok(app, admin, "limit=2").await?;
    assert_eq!(
        page["counts"].as_object().map(|c| c.len()),
        Some(STATES.len())
    );
    let none = ok(app, admin, "limit=2&counts=0").await?;
    assert!(none["counts"].is_null());
    assert_eq!(ids(&none), ids(&page));
    let explicit = ok(app, admin, "limit=2&counts=1").await?;
    assert_eq!(explicit["counts"], page["counts"]);
    let next = page["next"].as_str().context("no next")?;
    let later = ok(app, admin, &format!("limit=2&before={next}&counts=1")).await?;
    assert!(later["counts"].is_null(), "no counts after the first page");
    w.done()
}

/// A member of two of three projects, whose runs are interleaved in id order.
#[tokio::test]
async fn a_member_of_several_projects_gets_one_ordered_page() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (id, cookie) = user(&app, "kim", false).await?;
    let mut projects = Vec::new();
    for name in ["a", "b", "c"] {
        projects.push(project(&app, name).await?);
    }
    member(&app, id, projects[0], "operator").await?;
    member(&app, id, projects[2], "viewer").await?;
    let mut all = Vec::new();
    for i in 0..45 {
        let p = projects[i % 3];
        // Runs 42 (project a) and 44 (project c) are waiting.
        let state = if i == 42 || i == 44 {
            "queued"
        } else {
            "success"
        };
        all.push((
            add(
                &app,
                R {
                    project: p,
                    state,
                    at: i as i64,
                    ..R::default()
                },
            )
            .await?,
            p,
        ));
    }
    let mine: Vec<i64> = all
        .iter()
        .rev()
        .filter(|(_, p)| *p != projects[1])
        .map(|(i, _)| *i)
        .collect();
    let mut seen = Vec::new();
    let mut cursor = String::new();
    loop {
        let query = if cursor.is_empty() {
            "limit=4".to_owned()
        } else {
            format!("limit=4&before={cursor}")
        };
        let page = ok(&app, &cookie, &query).await?;
        assert!(ids(&page).len() <= 4);
        seen.extend(ids(&page));
        match page["next"].as_str() {
            Some(next) => cursor = next.to_owned(),
            None => break,
        }
    }
    assert_eq!(
        seen, mine,
        "every run of the two projects, newest first, once"
    );
    // The project filter narrows it, and a project she is not in gives nothing.
    let only = ok(&app, &cookie, &format!("project={}&limit=50", projects[2])).await?;
    assert_eq!(ids(&only).len(), 15);
    assert!(ids(&ok(&app, &cookie, &format!("project={}", projects[1])).await?).is_empty());
    // Roles are per project: operator in the first, viewer in the third.
    let page = ok(&app, &cookie, "limit=50&state=queued").await?;
    assert_eq!(ids(&page), [all[44].0, all[42].0]);
    assert_eq!(
        item(&page, all[42].0).context("no run")?["can_cancel"],
        true
    );
    assert_eq!(
        item(&page, all[44].0).context("no run")?["can_cancel"],
        false
    );
    assert_eq!(ids(&ok(&app, &admin, "limit=50").await?).len(), 45);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn pages_have_no_gaps_or_repeats_while_runs_arrive() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let p = project(&app, "p").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let mut first = Vec::new();
    for i in 0..40 {
        let state = if i % 3 == 0 { "failure" } else { "success" };
        first.push(
            add(
                &app,
                R {
                    project: p,
                    state,
                    at: i,
                    ..R::default()
                },
            )
            .await?,
        );
    }
    let mut seen = Vec::new();
    let mut cursor = String::new();
    let mut pages = 0;
    loop {
        let query = format!("limit=7&before={cursor}");
        let query = if cursor.is_empty() {
            "limit=7".to_owned()
        } else {
            query
        };
        let page = ok(&app, &admin, &query).await?;
        seen.extend(ids(&page));
        pages += 1;
        // New runs arrive, and an old one changes state, between two pages.
        for _ in 0..3 {
            add(
                &app,
                R {
                    project: p,
                    state: "queued",
                    at: 100,
                    ..R::default()
                },
            )
            .await?;
        }
        sqlx::query("UPDATE runs SET state = 'lost' WHERE id = ?")
            .bind(first[10])
            .execute(&app.db)
            .await?;
        match page["next"].as_str() {
            Some(next) => cursor = next.to_owned(),
            None => break,
        }
    }
    assert_eq!(pages, 6);
    first.reverse();
    assert_eq!(
        seen, first,
        "every run once, newest first, none of the new ones"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// Seven runs that differ in one way each, for the filters.
async fn filter_world() -> anyhow::Result<(App, PathBuf, String, Vec<i64>)> {
    let (app, dir) = test_app().await?;
    let a = project(&app, "alpha").await?;
    let b = project(&app, "beta").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (r1, r2) = (runner(&app, "one").await?, runner(&app, "two").await?);
    let base = R {
        project: a,
        state: "success",
        at: 1000,
        ..R::default()
    };
    let rows = [
        R {
            kind: "branch",
            ref_name: "main",
            branch: "main",
            sha: "aaaa111",
            author: "ann",
            message: "fix build",
            runner: Some(r1),
            at: 1000,
            ..base.clone()
        },
        R {
            kind: "branch",
            ref_name: "dev",
            branch: "dev",
            sha: "bbbb222",
            author: "bob",
            message: "add feature",
            state: "failure",
            error: "step 1 exited with 2",
            runner: Some(r2),
            at: 2000,
            ..base.clone()
        },
        R {
            kind: "tag",
            ref_name: "v1.0",
            sha: "cccc333",
            author: "ann",
            message: "release",
            runner: Some(r1),
            at: 3000,
            ..base.clone()
        },
        R {
            kind: "pr",
            ref_name: "42",
            branch: "feature-x",
            sha: "dddd444",
            author: "cy",
            message: "wip",
            state: "running",
            runner: Some(r2),
            at: 4000,
            ..base.clone()
        },
        R {
            project: b,
            kind: "branch",
            ref_name: "main",
            branch: "main",
            sha: "eeee555",
            author: "ann",
            message: "other project",
            state: "queued",
            at: 5000,
            ..base.clone()
        },
        R {
            project: b,
            kind: "manual",
            author: "bob",
            message: "by hand",
            state: "cancelled",
            runner: Some(r1),
            at: 6000,
            ..base.clone()
        },
        R {
            project: b,
            kind: "pr",
            ref_name: "7",
            branch: "main",
            sha: "ffff666",
            author: "dee",
            message: "tidy",
            state: "timed_out",
            runner: Some(r2),
            at: 7000,
            ..base
        },
    ];
    let mut ids = Vec::new();
    for row in rows {
        ids.push(add(&app, row).await?);
    }
    Ok((app, dir, admin, ids))
}

#[tokio::test]
async fn every_filter_works_alone_and_together() -> anyhow::Result<()> {
    let (app, dir, admin, id) = filter_world().await?;
    let [m, d, t, pr, q, h, to] = [id[0], id[1], id[2], id[3], id[4], id[5], id[6]];
    let cases: &[(&str, &[i64])] = &[
        ("", &[to, h, q, pr, t, d, m]),
        ("state=running", &[pr]),
        ("state=failure,timed_out", &[to, d]),
        ("state=queued,running,cancelled", &[h, q, pr]),
        ("project=1", &[pr, t, d, m]),
        ("project=2", &[to, h, q]),
        ("kind=branch", &[q, d, m]),
        ("kind=tag", &[t]),
        ("kind=pr", &[to, pr]),
        ("kind=manual", &[h]),
        // Branch or ref name, exact: a PR is found by its head branch, a tag by its name.
        ("branch=main", &[to, q, m]),
        ("branch=feature-x", &[pr]),
        ("branch=v1.0", &[t]),
        ("branch=mai", &[]),
        ("branch=42", &[pr]),
        ("runner=1", &[h, t, m]),
        ("runner=2", &[to, pr, d]),
        ("from=3000", &[to, h, q, pr, t]),
        ("to=3000", &[d, m]),
        ("from=2000&to=5000", &[pr, t, d]),
        ("q=ann", &[q, t, m]),
        ("q=alpha", &[pr, t, d, m]),
        ("q=BETA", &[to, h, q]),
        ("q=dddd", &[pr]),
        ("q=ddd", &[pr]),
        ("q=444", &[]),
        ("q=feature", &[pr, d]),
        // Together.
        ("project=1&kind=branch&state=failure", &[d]),
        ("state=success&runner=1&q=ann", &[t, m]),
        ("project=2&state=timed_out&kind=pr&branch=main", &[to]),
        ("project=1&state=cancelled", &[]),
    ];
    for (query, want) in cases {
        let page = ok(&app, &admin, query).await?;
        assert_eq!(&ids(&page), want, "{query}");
    }
    // The counts ignore the state filter and follow every other one.
    let page = ok(&app, &admin, "state=failure").await?;
    assert_eq!(
        counts(&page),
        [
            ("cancelled", 1),
            ("failure", 1),
            ("queued", 1),
            ("running", 1),
            ("success", 2),
            ("timed_out", 1)
        ]
        .map(|(s, n)| (s.to_owned(), n))
    );
    let page = ok(&app, &admin, "project=1&state=queued").await?;
    assert_eq!(
        counts(&page),
        [("failure", 1), ("running", 1), ("success", 2)].map(|(s, n)| (s.to_owned(), n))
    );
    assert!(ids(&page).is_empty());
    let page = ok(&app, &admin, "kind=pr").await?;
    assert_eq!(
        counts(&page),
        [("running", 1), ("timed_out", 1)].map(|(s, n)| (s.to_owned(), n))
    );
    // Every state is there, zero or not.
    assert_eq!(
        page["counts"].as_object().map(|c| c.len()),
        Some(STATES.len())
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn a_search_takes_wildcards_quotes_and_unicode_literally() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let p = project(&app, "100%_proj").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let messages = [
        "100% done",
        "a_b",
        "aXb",
        r#"it's "quoted""#,
        "Ünïcödé ✓ 日本語",
        r"back\slash",
        "plain",
    ];
    let mut id = Vec::new();
    for (i, message) in messages.iter().enumerate() {
        id.push(
            add(
                &app,
                R {
                    project: p,
                    state: "success",
                    message,
                    at: i as i64,
                    ..R::default()
                },
            )
            .await?,
        );
    }
    let by = async |q: &str| -> anyhow::Result<Vec<i64>> {
        let q: String = q.bytes().map(|b| format!("%{b:02X}")).collect();
        Ok(ids(&ok(&app, &admin, &format!("q={q}")).await?))
    };
    // The project's own name has both wildcards, so that all of its runs match "%" and "_".
    assert_eq!(by("%").await?.len(), messages.len());
    assert_eq!(by("_").await?.len(), messages.len());
    assert_eq!(by("100%_").await?.len(), messages.len());
    // Without the name, only the messages that really contain the character.
    sqlx::query("UPDATE projects SET name = 'plain'")
        .execute(&app.db)
        .await?;
    assert_eq!(by("%").await?, [id[0]]);
    assert_eq!(by("100%").await?, [id[0]]);
    assert_eq!(by("a_b").await?, [id[1]]);
    assert_eq!(by("_").await?, [id[1]]);
    assert_eq!(by("a%b").await?, Vec::<i64>::new());
    assert_eq!(by("\"quoted\"").await?, [id[3]]);
    assert_eq!(by("it's").await?, [id[3]]);
    assert_eq!(by("'; DROP TABLE runs; --").await?, Vec::<i64>::new());
    assert_eq!(by("日本").await?, [id[4]]);
    assert_eq!(
        by("ünï").await?,
        Vec::<i64>::new(),
        "case folding is for ASCII only"
    );
    assert_eq!(by("Ünï").await?, [id[4]]);
    assert_eq!(by("\\").await?, [id[5]]);
    assert_eq!(
        by("PLAIN").await?.len(),
        messages.len(),
        "the project is named plain"
    );
    let runs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs")
        .fetch_one(&app.db)
        .await?;
    assert_eq!(runs, messages.len() as i64);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn page_size_has_a_default_and_a_cap_and_bad_parameters_are_400() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let p = project(&app, "p").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    for i in 0..60 {
        add(
            &app,
            R {
                project: p,
                state: "success",
                at: i,
                ..R::default()
            },
        )
        .await?;
    }
    let default = ok(&app, &admin, "").await?;
    assert_eq!(ids(&default).len() as i64, DEFAULT_LIMIT);
    assert!(default["next"].is_string());
    assert_eq!(
        ids(&ok(&app, &admin, "limit=1000").await?).len() as i64,
        MAX_LIMIT
    );
    assert_eq!(ids(&ok(&app, &admin, "limit=1").await?).len(), 1);

    for query in [
        "limit=0",
        "limit=-1",
        "limit=abc",
        "limit=",
        "state=nope",
        "state=running,nope",
        "project=0",
        "project=x",
        "project=1.5",
        "kind=push",
        "runner=-4",
        "from=x",
        "to=-1",
        "from=10&to=5",
        "bogus=1",
        "state=running&state=queued",
        "q=a&q=b",
        "before=junk",
        &format!("q={}", "x".repeat(101)),
        &format!("branch={}", "y".repeat(101)),
        "project=99999999999999999999",
    ] {
        let response = router(app.clone())
            .oneshot(page(&format!("/api/v1/runs?{query}"), &admin)?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(
            response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("application/json"),
            "{query}"
        );
        let body = axum::body::to_bytes(response.into_body(), 1 << 16).await?;
        let body: Value = serde_json::from_slice(&body)?;
        assert!(
            body["error"]["message"].is_string() && body.as_object().map(|o| o.len()) == Some(1),
            "{query}: {body}"
        );
    }
    // Text at the limit is fine, empty text is no filter.
    assert_eq!(
        ok(&app, &admin, &format!("q={}", "x".repeat(100))).await?["items"],
        Value::Array(vec![])
    );
    assert_eq!(
        ids(&ok(&app, &admin, "q=&branch=&state=").await?).len() as i64,
        DEFAULT_LIMIT
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn long_text_is_cut_and_only_queued_runs_say_why_they_wait() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let p = project(&app, "p").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let long = format!("first line {}\nsecond line", "é".repeat(2000));
    let failed = add(
        &app,
        R {
            project: p,
            state: "failure",
            message: &long,
            error: &"e".repeat(5000),
            at: 1,
            ..R::default()
        },
    )
    .await?;
    let queued = add(
        &app,
        R {
            project: p,
            state: "queued",
            at: 2,
            ..R::default()
        },
    )
    .await?;
    let running = add(
        &app,
        R {
            project: p,
            state: "running",
            at: 3,
            ..R::default()
        },
    )
    .await?;
    let done = add(
        &app,
        R {
            project: p,
            state: "success",
            at: 4,
            ..R::default()
        },
    )
    .await?;
    let page = ok(&app, &admin, "").await?;

    let f = item(&page, failed).context("no failed run")?;
    let message = f["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with("first line ") && message.ends_with('…'),
        "{message}"
    );
    assert_eq!(message.chars().count(), 200);
    assert!(!message.contains("second"));
    let error = f["error"].as_str().unwrap_or_default();
    assert_eq!(error.chars().count(), 300);
    assert_eq!(f["waiting"], Value::Null);

    // No runner exists at all.
    let q = item(&page, queued).context("no queued run")?;
    assert_eq!(q["waiting"], "no runner is registered");
    assert_eq!(q["error"], "");
    for id in [running, done] {
        assert_eq!(item(&page, id).context("missing")?["waiting"], Value::Null);
    }
    // A runner that serves it but is offline: the reason follows the queue's own.
    runner(&app, "idle").await?;
    let page = ok(&app, &admin, "state=queued").await?;
    assert_eq!(
        item(&page, queued).context("no queued run")?["waiting"],
        "no runner is online"
    );
    // A queued run that was given back says why, as the run page does.
    sqlx::query("UPDATE runs SET error = 'the clone token could not be made' WHERE id = ?")
        .bind(queued)
        .execute(&app.db)
        .await?;
    let page = ok(&app, &admin, "state=queued").await?;
    let q = item(&page, queued).context("no queued run")?;
    assert_eq!(q["waiting"], "the clone token could not be made");
    assert_eq!(q["error"], "");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn can_cancel_follows_the_role_and_the_cancel_route_agrees() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let p = project(&app, "p").await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (v, viewer) = user(&app, "viewer", false).await?;
    let (o, operator) = user(&app, "operator", false).await?;
    let (m, maintainer) = user(&app, "maintainer", false).await?;
    member(&app, v, p, "viewer").await?;
    member(&app, o, p, "operator").await?;
    member(&app, m, p, "maintainer").await?;
    let queued = add(
        &app,
        R {
            project: p,
            state: "queued",
            at: 1,
            ..R::default()
        },
    )
    .await?;
    let running = add(
        &app,
        R {
            project: p,
            state: "running",
            at: 2,
            ..R::default()
        },
    )
    .await?;
    let finished = add(
        &app,
        R {
            project: p,
            state: "success",
            at: 3,
            ..R::default()
        },
    )
    .await?;
    let asking = add(
        &app,
        R {
            project: p,
            state: "running",
            at: 4,
            ..R::default()
        },
    )
    .await?;
    sqlx::query("UPDATE runs SET cancel_requested = 1 WHERE id = ?")
        .bind(asking)
        .execute(&app.db)
        .await?;

    for (who, cookie, may) in [
        ("viewer", &viewer, false),
        ("operator", &operator, true),
        ("maintainer", &maintainer, true),
        ("admin", &admin, true),
    ] {
        let page = ok(&app, cookie, "").await?;
        for (id, live) in [
            (queued, true),
            (running, true),
            (finished, false),
            (asking, false),
        ] {
            let flag = item(&page, id).context("missing")?["can_cancel"] == true;
            assert_eq!(flag, may && live, "{who} run {id}");
        }
        assert_eq!(item(&page, asking).context("missing")?["cancelling"], true);
        assert_eq!(
            item(&page, running).context("missing")?["cancelling"],
            false
        );
    }
    // The route says the same as the flag.
    let cancel = |id: i64, cookie: &str| form(&format!("/api/v1/runs/{id}/cancel"), cookie, "");
    assert_eq!(
        call(&app, cancel(queued, &viewer)?).await?.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, cancel(queued, &operator)?).await?.0,
        StatusCode::NO_CONTENT
    );
    let page = ok(&app, &operator, "").await?;
    let q = item(&page, queued).context("missing")?;
    assert_eq!(
        (q["state"].as_str(), q["can_cancel"].as_bool()),
        (Some("cancelled"), Some(false))
    );
    assert_eq!(
        call(&app, cancel(running, &admin)?).await?.0,
        StatusCode::NO_CONTENT
    );
    let page = ok(&app, &viewer, "").await?;
    assert_eq!(item(&page, running).context("missing")?["cancelling"], true);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn the_start_and_end_are_empty_until_the_schema_has_them() -> anyhow::Result<()> {
    let w = world().await?;
    let page = ok(&w.app, &w.admin, "limit=1").await?;
    let first = page["items"][0].clone();
    assert!(first["created_at"].is_i64());
    assert!(first["started_at"].is_null() && first["finished_at"].is_null());
    w.done()
}

/// 50,000 runs in 200 projects, a member of five of them, and an admin.
async fn big() -> anyhow::Result<(App, PathBuf, String, i64, String)> {
    let (app, dir) = test_app().await?;
    let (_, admin) = user(&app, "admin", true).await?;
    let (id, member_cookie) = user(&app, "member", false).await?;
    sqlx::raw_sql(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200)
         INSERT INTO projects (id, name) SELECT i, 'project-' || i FROM n;
         UPDATE project_url_sources SET repo_url = 'https://example.com/r';
         INSERT INTO runners (id, name, capacity, credential_hash, protocol_version)
           VALUES (1, 'one', 1, 'a', 2), (2, 'two', 1, 'b', 2);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50000)
         INSERT INTO runs (id, project_id, state, runner_id, created_at, error, number, kind,
                           ref_name, branch, sha, author, message)
           SELECT i, (i * 7919) % 200 + 1,
             CASE WHEN i > 49990 THEN 'running' WHEN i > 49950 THEN 'queued'
                  WHEN i % 11 = 0 THEN 'failure' WHEN i % 17 = 0 THEN 'cancelled' ELSE 'success' END,
             CASE WHEN i > 49950 AND i <= 49990 THEN NULL ELSE 1 + i % 2 END,
             1700000000 + i * 60, CASE WHEN i % 11 = 0 THEN 'step test failed' ELSE '' END,
             i / 200 + 1,
             CASE i % 4 WHEN 0 THEN 'manual' WHEN 1 THEN 'branch' WHEN 2 THEN 'pr' ELSE 'tag' END,
             'main', 'main', printf('%040x', i * 2654435761), 'dev' || (i % 9),
             'Commit message number ' || i || ' fix the thing'
           FROM n;",
    )
    .execute(&app.db)
    .await?;
    for p in [3, 50, 77, 120, 199] {
        member(&app, id, p, "operator").await?;
    }
    Ok((app, dir, admin, id, member_cookie))
}

/// Milliseconds of the median of `n` requests, and the slowest.
async fn timed(app: &App, cookie: &str, query: &str, n: usize) -> anyhow::Result<(f64, f64)> {
    let mut times = Vec::new();
    for _ in 0..n {
        let start = std::time::Instant::now();
        ok(app, cookie, query).await?;
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    Ok((times[n / 2], times[n - 1]))
}

/// The views planned below, and which of them have their counts read from an index alone. The
/// others filter on a column no index holds, so they read each run: linear, and named here so
/// that a new one is a decision.
const COUNTED_FROM_AN_INDEX: &[&str] = &[
    "",
    "state=running",
    "state=queued,running",
    "state=failure,timed_out,lost",
    "state=success,failure,timed_out,cancelled,lost,skipped",
    "state=lost",
    "project=3",
];
const COUNTED_BY_READING_RUNS: &[&str] = &[
    "kind=pr",
    "branch=main",
    "runner=1",
    "from=1702990000",
    "q=fix",
    "q=fix&project=3&state=failure",
];

/// Whether a plan reads a table whole, or sorts: the two things a list page must not do.
fn assert_plan_is_indexed(what: &str, plan: &str, may_sort: bool) {
    for line in plan.lines() {
        let table = line.split_whitespace().nth(1).unwrap_or_default();
        // A table is searched, or scanned through an index, never read whole.
        assert!(
            !line.starts_with("SCAN") || line.contains("USING"),
            "{what}: {line}"
        );
        assert!(
            !matches!(table, "p" | "n" | "m") || line.starts_with("SEARCH"),
            "{what}: {line}"
        );
    }
    assert!(
        may_sort || !plan.contains("TEMP B-TREE FOR ORDER BY"),
        "{what} sorts:\n{plan}"
    );
}

#[tokio::test]
async fn fifty_thousand_runs_are_read_through_indexes() -> anyhow::Result<()> {
    let (app, dir, admin, member_id, member_cookie) = big().await?;
    let scopes = [
        ("admin", Access::Admin { user: 1 }),
        ("member of 5", Access::Member { user: member_id }),
    ];
    let mut seen = String::new();
    for (who, scope) in scopes {
        for view in COUNTED_FROM_AN_INDEX.iter().chain(COUNTED_BY_READING_RUNS) {
            let f = super::runs_list::parse_query(view).filters;
            // A member's page is one query for each of her projects: plan it for one of them.
            let one = if view.contains("project=") {
                f.clone()
            } else {
                super::runs_list::parse_query(&format!("{view}&project=3")).filters
            };
            let f_page = if who == "admin" { &f } else { &one };
            let page = plans::page(&app.store, &scope, f_page, None, None, 25).await?;
            let count = plans::counts(&app.store, &scope, &f, None).await?;
            seen += &format!("--- {who} | {view:?}\n[page]\n{page}\n[counts]\n{count}\n");
            // Only a run in a state few runs are in may need sorting.
            let live = *view == "state=queued,running";
            assert_plan_is_indexed(&format!("{who} {view:?} page"), &page, live);
            assert_plan_is_indexed(&format!("{who} {view:?} counts"), &count, true);
            // Counts: from an index alone, or by reading the runs, and which is a decision.
            let covered = count.lines().any(|l| {
                (l.starts_with("SEARCH r") || l.starts_with("SCAN r"))
                    && l.contains("COVERING INDEX")
            });
            // An admin's count by runner is read from `runs_runner_state`, the index of the claim;
            // a member's joins the runs to her projects, which needs the runs.
            let from_an_index =
                COUNTED_FROM_AN_INDEX.contains(view) || (who == "admin" && *view == "runner=1");
            assert_eq!(covered, from_an_index, "{who} {view:?}:\n{count}");
            if view.is_empty() {
                assert!(
                    page.contains("rowid<?") || page.contains("members_1"),
                    "{seen}"
                );
                assert!(
                    count.contains("runs_state") || count.contains("runs_project_state"),
                    "{seen}"
                );
            }
        }
        let (project, anchor) = if who == "admin" {
            (None, i64::MAX)
        } else {
            (Some(3), 49_000)
        };
        let floor = plans::floor(&app.store, &scope, project, anchor).await?;
        seen += &format!("--- {who} | floor\n{floor}\n");
        assert_plan_is_indexed(&format!("{who} floor"), &floor, false);
    }
    println!("{seen}");
    for (who, cookie) in [("admin", &admin), ("member of 5", &member_cookie)] {
        for view in [
            "",
            "state=running",
            "state=queued,running",
            "state=failure,timed_out,lost",
            "state=success,failure,timed_out,cancelled,lost,skipped",
            "state=lost",
            "project=3",
            "runner=1",
            "from=1702990000",
            "from=1703000000",
            "kind=pr&from=1702990000",
            "branch=main&kind=tag",
            "q=fix",
            "q=zzzz",
            "limit=50",
            "counts=0",
        ] {
            let (median, worst) = timed(&app, cookie, view, 15).await?;
            println!("{who:12} {view:54} median {median:6.2} ms, slowest {worst:6.2} ms");
            assert!(worst < 2000.0, "{who} {view}: {worst} ms");
        }
    }

    // A search reads the newest 5,000 runs the caller sees, and says so.
    let oldest: i64 = sqlx::query_scalar(
        "SELECT MIN(id) FROM runs WHERE project_id IN (SELECT project_id FROM members WHERE user_id = ?)",
    )
    .bind(member_id)
    .fetch_one(&app.db)
    .await?;
    let query = format!("q=number%20{oldest}%20fix");
    let old = ok(&app, &admin, &query).await?;
    assert!(
        ids(&old).is_empty() && old["search_capped"] == true,
        "{old}"
    );
    let mine = ok(&app, &member_cookie, &query).await?;
    assert_eq!(ids(&mine), [oldest]);
    assert_eq!(mine["search_capped"], false);
    let recent = ok(&app, &admin, "q=number%2049999%20fix").await?;
    assert_eq!(ids(&recent), [49999]);
    // A page without a search is never capped, and reaches the oldest run.
    assert_eq!(ok(&app, &admin, "").await?["search_capped"], false);
    let mut cursor = String::new();
    let mut last = 0;
    for _ in 0..2000 {
        let query = if cursor.is_empty() {
            "limit=50&counts=0".into()
        } else {
            format!("limit=50&before={cursor}")
        };
        let page = ok(&app, &admin, &query).await?;
        last = ids(&page).last().copied().unwrap_or(last);
        match page["next"].as_str() {
            Some(next) => cursor = next.to_owned(),
            None => break,
        }
    }
    assert_eq!(last, 1);

    // Page two of a search looks at the window page one did, however many runs arrive between.
    let first = ok(&app, &admin, "q=fix&limit=50").await?;
    assert_eq!(first["search_capped"], true);
    let next = first["next"].as_str().context("no next")?.to_owned();
    assert!(
        next.contains('.'),
        "a search cursor carries its anchor: {next}"
    );
    arrive(&app, 6000).await?;
    let second = ok(&app, &admin, &format!("q=fix&limit=50&before={next}")).await?;
    assert_eq!(ids(&second).len(), 50, "{second}");
    assert_eq!(
        ids(&second)[0],
        ids(&first)[49] - 1,
        "page two starts where page one stopped"
    );
    assert_eq!(second["search_capped"], true);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// `n` runs arrive, all of which a search for "fix" finds.
async fn arrive(app: &App, n: i64) -> anyhow::Result<()> {
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?)
         INSERT INTO runs (project_id, state, runner_id, created_at, number, kind, sha, author, message)
           SELECT 1, 'success', 1, 1800000000 + i, 90000 + i, 'manual', printf('%040x', 700000000 + i), 'x',
                  'Commit message fix ' || i
           FROM n",
    )
    .bind(n)
    .execute(&app.db)
    .await?;
    Ok(())
}

/// One project holds nine runs in ten, and a user is a member of that project and no other.
#[tokio::test]
async fn a_member_of_the_one_busy_project_sorts_nothing() -> anyhow::Result<()> {
    let (app, dir, admin, _, _) = big().await?;
    // The numbers stay the run's own, and apart from those the project already has.
    sqlx::query("UPDATE runs SET project_id = 1, number = 100000 + id WHERE id % 10 != 0")
        .execute(&app.db)
        .await?;
    let (heavy, cookie) = user(&app, "heavy", false).await?;
    member(&app, heavy, 1, "viewer").await?;
    for view in [
        "",
        "state=failure,timed_out,lost",
        "state=success,failure,timed_out,cancelled,lost,skipped",
        "state=lost",
        "kind=pr",
        "branch=main",
        "runner=1",
        "from=1702990000",
        "q=fix",
    ] {
        let f = super::runs_list::parse_query(&format!("{view}&project=1")).filters;
        let page = plans::page(
            &app.store,
            &Access::Member { user: heavy },
            &f,
            None,
            None,
            25,
        )
        .await?;
        // The labels of each row are joined in a subquery of their own: that sort is of at
        // most sixteen words per row, not of the page.
        let sorts = page
            .lines()
            .any(|l| l.contains("TEMP B-TREE") && !l.contains("group_concat"));
        assert!(!sorts, "{view:?}:\n{page}");
        assert!(
            page.contains("INDEX runs_project (project_id=? AND rowid<?)")
                || page.contains("rowid<?"),
            "{view:?}:\n{page}"
        );
    }
    // The same runs as an admin's page of that project, in the same order, page after page.
    let mut cursor = String::new();
    let mut seen = Vec::new();
    for _ in 0..4 {
        let query = if cursor.is_empty() {
            "limit=50".to_owned()
        } else {
            format!("limit=50&before={cursor}")
        };
        let page = ok(&app, &cookie, &query).await?;
        let theirs = ok(
            &app,
            &admin,
            &format!(
                "project=1&{}",
                query.replace("limit=50", "limit=50&counts=0")
            ),
        )
        .await?;
        assert_eq!(ids(&page), ids(&theirs));
        seen.extend(ids(&page));
        cursor = page["next"].as_str().context("no next")?.to_owned();
    }
    assert!(seen.windows(2).all(|w| w[0] > w[1]));
    let (median, worst) = timed(&app, &cookie, "", 15).await?;
    println!(
        "member of the busy project (45,000 runs): median {median:.2} ms, slowest {worst:.2} ms"
    );
    let (median, worst) = timed(&app, &cookie, "counts=0", 15).await?;
    println!("  page without counts: median {median:.2} ms, slowest {worst:.2} ms");
    let (median, worst) = timed(&app, &cookie, "q=fix", 15).await?;
    println!("  search: median {median:.2} ms, slowest {worst:.2} ms");
    assert!(worst < 2000.0);

    // Its search also keeps its window while runs arrive.
    let first = ok(&app, &cookie, "q=fix&limit=50").await?;
    assert_eq!(first["search_capped"], true);
    let next = first["next"].as_str().context("no next")?.to_owned();
    arrive(&app, 6000).await?;
    let second = ok(&app, &cookie, &format!("q=fix&limit=50&before={next}")).await?;
    assert_eq!(ids(&second).len(), 50);
    assert!(
        ids(&second)
            .iter()
            .all(|i| *i < *ids(&first).last().unwrap_or(&0))
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
