//! Change detection: list branches, tags and pull requests, compare with what was seen
//! last, make one run per change, and tell the forge how each run went.

use super::{App, now, queue};
use crate::forge::answers;
use crate::forge::github::{self, Error};
use crate::pipeline;
use anyhow::Context;
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// What the sealed private key is bound to.
pub const KEY_PURPOSE: &str = "github_app.private_key";

/// A token that proves we are the app. The key is opened for each, and not kept.
pub async fn jwt(app: &App) -> anyhow::Result<String> {
    let row = sqlx::query!("SELECT client_id, private_key FROM github_app")
        .fetch_optional(&app.db)
        .await?
        .context("GitHub is not connected")?;
    let pem = String::from_utf8(app.key.open(KEY_PURPOSE, &row.private_key)?)?;
    github::jwt(&row.client_id, &pem)
}

/// For one checkout: a token for this repository, reading its content, nothing else, and
/// where the repository is now. The URL a run was queued under is not trusted.
pub async fn clone_access(
    app: &App,
    installation: i64,
    repo: i64,
) -> anyhow::Result<(String, String)> {
    let jwt = jwt(app).await?;
    let read = json!({"contents": "read"});
    let token = app
        .github
        .mint(&jwt, installation, Some(repo), read)
        .await?;
    let name = app.github.name_of(repo, &token).await?;
    Ok((token, format!("https://github.com/{name}")))
}

pub struct Project {
    pub id: i64,
    pub full_name: String,
    pub installation: i64,
    pub repo_id: i64,
    pub baselined: bool,
}

/// One branch, tag or pull request as it is now.
struct Seen {
    kind: &'static str,
    name: String,
    sha: String,
    pull: Option<answers::Pull>,
}

async fn list(app: &App, repo: &str, token: &str) -> Result<Vec<Seen>, Error> {
    let mut seen = Vec::new();
    let refs = [
        ("branch", app.github.branches(repo, token).await?),
        ("tag", app.github.tags(repo, token).await?),
    ];
    for (kind, list) in refs {
        seen.extend(list.into_iter().map(|r| Seen {
            kind,
            name: r.name,
            sha: r.sha,
            pull: None,
        }));
    }
    seen.extend(
        app.github
            .pulls(repo, token)
            .await?
            .into_iter()
            .map(|p| Seen {
                kind: "pr",
                name: p.number.to_string(),
                sha: p.sha.clone(),
                pull: Some(p),
            }),
    );
    Ok(seen)
}

async fn remember(tx: &mut sqlx::SqliteConnection, project: i64, seen: &Seen) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO refs (project_id, kind, name, sha) VALUES (?, ?, ?, ?)
         ON CONFLICT (project_id, kind, name) DO UPDATE SET sha = excluded.sha",
        project,
        seen.kind,
        seen.name,
        seen.sha
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// What a change becomes. `None` if the commit has no pipeline file.
async fn plan(
    app: &App,
    project: &Project,
    repo: &str,
    seen: &Seen,
    token: &str,
) -> Result<Option<(queue::NewRun, queue::Plan)>, Error> {
    let mut run = queue::NewRun {
        project_id: project.id,
        kind: seen.kind,
        ref_name: seen.name.clone(),
        sha: seen.sha.clone(),
        branch: if seen.kind == "branch" {
            seen.name.clone()
        } else {
            String::new()
        },
        ..queue::NewRun::default()
    };
    if let Some(pull) = &seen.pull {
        run.branch.clone_from(&pull.branch);
        run.author.clone_from(&pull.author);
        run.message.clone_from(&pull.title);
        // Nothing of a fork is fetched or parsed. Approval arrives with roles.
        if pull.fork {
            let why = "pull request from a fork: not run";
            return Ok(Some((run, queue::Plan::Skipped(why))));
        }
    }
    let Some(file) = app
        .github
        .file(repo, pipeline::FILE, &seen.sha, token)
        .await?
    else {
        return Ok(None);
    };
    let commit = app.github.commit(repo, &seen.sha, token).await?;
    run.author = commit.author;
    run.message = commit.message;
    let plan = match pipeline::parse(&file, app.max_step_timeout) {
        Ok(p) => queue::Plan::Run(p),
        Err(e) => queue::Plan::Invalid(e.to_string()),
    };
    Ok(Some((run, plan)))
}

/// Polls one repository.
pub async fn project(app: &App, project: &Project) -> anyhow::Result<()> {
    let jwt = jwt(app).await?;
    let token = app
        .github
        .poll_token(&jwt, project.installation, project.repo_id)
        .await?;
    // By ID, every time: a freed name may belong to somebody else by now.
    let name = app.github.name_of(project.repo_id, &token).await?;
    if name != project.full_name {
        let url = format!("https://github.com/{name}");
        sqlx::query!(
            "UPDATE projects SET name = CASE name WHEN full_name THEN ?1 ELSE name END,
               full_name = ?1, repo_url = ?2 WHERE id = ?3",
            name,
            url,
            project.id
        )
        .execute(&app.db)
        .await?;
        tracing::info!(project_id = project.id, "repository renamed");
    }
    let seen = list(app, &name, &token).await?;
    let known: HashMap<(String, String), String> = sqlx::query!(
        "SELECT kind, name, sha FROM refs WHERE project_id = ?",
        project.id
    )
    .fetch_all(&app.db)
    .await?
    .into_iter()
    .map(|r| ((r.kind, r.name), r.sha))
    .collect();

    // The lists were asked for by name. Nothing in them counts unless the name still is
    // this repository's.
    let differs = !project.baselined
        || seen.len() != known.len()
        || seen
            .iter()
            .any(|s| known.get(&(s.kind.to_owned(), s.name.clone())) != Some(&s.sha));
    if differs && app.github.name_of(project.repo_id, &token).await? != name {
        anyhow::bail!("the repository was renamed during the poll");
    }

    if !project.baselined {
        // What is already there is recorded and not built.
        let mut tx = app.db.begin().await?;
        for item in &seen {
            remember(&mut tx, project.id, item).await?;
        }
        sqlx::query!("UPDATE projects SET baselined = 1 WHERE id = ?", project.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(());
    }

    let mut present = std::collections::HashSet::new();
    let mut failed = None;
    for item in &seen {
        let key = (item.kind.to_owned(), item.name.clone());
        present.insert(key.clone());
        if known.get(&key) == Some(&item.sha) {
            continue;
        }
        let planned = match plan(app, project, &name, item, &token).await {
            Ok(planned) => planned,
            Err(error @ Error::RateLimited(_)) => return Err(error.into()),
            // One change that cannot be read must not hold back the others. It is not
            // recorded as seen, so the next cycle tries it again.
            Err(error) => {
                failed = Some(anyhow::anyhow!("{} {}: {error}", item.kind, item.name));
                continue;
            }
        };
        let mut tx = app.db.begin().await?;
        if let Some((run, plan)) = &planned {
            // Not recorded as seen, so it is picked up when there is room.
            if queue::full(&mut tx).await? {
                anyhow::bail!("the queue is full");
            }
            if let Some(id) = queue::insert(&mut tx, run, plan).await? {
                tracing::info!(run_id = id, project_id = project.id, "run created");
            }
        }
        remember(&mut tx, project.id, item).await?;
        tx.commit().await?;
    }
    for (kind, name) in known.keys().filter(|k| !present.contains(*k)) {
        sqlx::query!(
            "DELETE FROM refs WHERE project_id = ? AND kind = ? AND name = ?",
            project.id,
            kind,
            name
        )
        .execute(&app.db)
        .await?;
    }
    failed.map_or(Ok(()), Err)
}

/// One round over every connected repository, one after the other. A round that a rate limit
/// cuts short is taken up again at the repository it was cut off in, unless that one already
/// had the first turn: so none is left out for good, and none holds the others up.
pub async fn cycle(app: &App) -> anyhow::Result<()> {
    let mut projects = sqlx::query_as!(
        Project,
        r#"SELECT id AS "id!", full_name, github_installation AS "installation!",
                  github_repo_id AS "repo_id!", baselined AS "baselined!: bool"
           FROM projects WHERE github_repo_id IS NOT NULL ORDER BY id"#
    )
    .fetch_all(&app.db)
    .await?;
    let cursor = app.poll_cursor.load(Ordering::Relaxed);
    projects.sort_by_key(|p| (p.id <= cursor, p.id));
    for (turn, p) in projects.into_iter().enumerate() {
        if app.github.blocked_until().is_some() {
            break;
        }
        app.poll_cursor.store(p.id, Ordering::Relaxed);
        let error = match project(app, &p).await {
            Ok(()) => String::new(),
            Err(error) => {
                // A token that was revoked early must not be used for its full hour.
                if let Some(Error::Status(401)) = error.downcast_ref() {
                    app.github.forget_token(p.repo_id);
                }
                tracing::warn!(
                    error = format!("{error:#}"),
                    project_id = p.id,
                    "poll failed"
                );
                format!("{error:#}")
            }
        };
        sqlx::query!(
            "UPDATE projects SET poll_error = ? WHERE id = ?",
            error,
            p.id
        )
        .execute(&app.db)
        .await?;
        if turn > 0 && app.github.blocked_until().is_some() {
            app.poll_cursor.store(p.id - 1, Ordering::Relaxed);
        }
    }
    Ok(())
}

fn status_of(state: &str) -> &'static str {
    match state {
        "queued" | "running" => "pending",
        "success" => "success",
        "failure" | "timed_out" => "failure",
        _ => "error",
    }
}

/// Sends the commit statuses GitHub does not have yet. Driven by the database, so a restart
/// or a rate limit loses none.
pub async fn statuses(app: &App) -> anyhow::Result<()> {
    if app.github.blocked_until().is_some() {
        return Ok(());
    }
    let rows = sqlx::query!(
        r#"SELECT r.id AS "id!", r.state, r.number, r.kind, r.sha, r.status_sent,
                  p.full_name, p.github_installation AS "installation!",
                  p.github_repo_id AS "repo_id!"
           FROM runs r JOIN projects p ON p.id = r.project_id
           WHERE p.github_repo_id IS NOT NULL AND r.sha != '' AND r.state != 'skipped'
             AND r.status_sent != CASE
               WHEN r.state IN ('queued', 'running') THEN 'pending'
               WHEN r.state = 'success' THEN 'success'
               WHEN r.state IN ('failure', 'timed_out') THEN 'failure'
               ELSE 'error' END
           ORDER BY r.id"#
    )
    .fetch_all(&app.db)
    .await?;
    for row in rows {
        // One repository that cannot be reached, such as after the app was uninstalled,
        // must not hold back the statuses of the others.
        if app.status_paused(row.repo_id) {
            continue;
        }
        let status = status_of(&row.state);
        let mut body = json!({
            "state": status,
            "context": format!("millgate/{}", row.kind),
            "description": format!("run #{}: {}", row.number, row.state),
        });
        if let Some(url) = &app.external_url {
            body["target_url"] = json!(format!("{url}/runs/{}", row.id));
        }
        let jwt = jwt(app).await?;
        let sent = async {
            let token = app
                .github
                .poll_token(&jwt, row.installation, row.repo_id)
                .await?;
            app.github
                .status(&row.full_name, &row.sha, &token, &body)
                .await
                // Refused for good, such as a commit that is gone: do not ask for ever.
                .or_else(|error| match error {
                    Error::Status(code @ (403 | 404 | 422)) => {
                        tracing::warn!(code, run_id = row.id, "commit status refused");
                        Ok(())
                    }
                    error => Err(error),
                })
        }
        .await;
        match sent {
            Ok(()) => {
                sqlx::query!(
                    "UPDATE runs SET status_sent = ? WHERE id = ?",
                    status,
                    row.id
                )
                .execute(&app.db)
                .await?;
            }
            Err(error @ Error::RateLimited(_)) => return Err(error.into()),
            Err(error) => {
                if let Error::Status(401) = error {
                    app.github.forget_token(row.repo_id);
                }
                tracing::warn!(error = %error, run_id = row.id, "commit status failed");
                app.pause_status(row.repo_id);
            }
        }
    }
    Ok(())
}

/// The two loops: changes every `interval`, statuses as soon as a run moves.
pub fn start(app: App, interval: Duration) {
    let poller = app.clone();
    tokio::spawn(async move {
        loop {
            if let Err(error) = cycle(&poller).await {
                tracing::error!(error = format!("{error:#}"), "poll cycle failed");
            }
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = poller.poll_now.notified() => {}
            }
        }
    });
    tokio::spawn(async move {
        let mut wait = 1;
        loop {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            wait = 1;
            if let Err(error) = statuses(&app).await {
                tracing::warn!(
                    error = format!("{error:#}"),
                    at = now(),
                    "commit status failed"
                );
                wait = 30;
            }
        }
    });
}
