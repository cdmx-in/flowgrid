//! Connecting a project added by URL to a repository of a connected forge, in place: the mirror
//! of `hooks::disconnect`. The project keeps its id and name, so its runs, members, labels,
//! secrets, registry grants, runner scopes and history stay with it. What is in the repository
//! is recorded by the first poll and not built, and the security check stays off.

use super::api::missing;
use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::{Caller, still_admin};
use super::db::connect::Source;
use super::db::{self, Access};
use super::repo::Repo;
use super::{App, Fail, bitbucket_ui, github_ui, hooks, poll};
use axum::Extension;
use axum::extract::{Json, Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

/// Who is given the secrets that have no limit, once the repository says what runs.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    /// The default branch only.
    #[default]
    DefaultBranch,
    /// Every branch, tag and same-repository pull request, as for any secret without a limit.
    All,
}

#[derive(Deserialize)]
#[serde(tag = "forge", rename_all = "lowercase", deny_unknown_fields)]
pub enum Connect {
    Github {
        installation: i64,
        repo: i64,
        #[serde(default)]
        secrets: Reach,
    },
    Bitbucket {
        repo: String,
        #[serde(default)]
        secrets: Reach,
    },
}

#[derive(Serialize)]
pub struct Connected {
    /// The secrets now limited to `branch`.
    limited: Vec<String>,
    branch: String,
}

fn conflict(message: &'static str) -> Fail {
    Fail::Status(StatusCode::CONFLICT, message)
}

const FOLLOWS: &str = "this project follows a repository already: disconnect it first";

pub async fn connect(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Connect>,
) -> Result<Json<Connected>, Fail> {
    let access = Access::of(&user);
    let old = db::projects::settings(&app.store, &access, id)
        .await?
        .ok_or_else(missing)?;
    if old.forge {
        return Err(conflict(FOLLOWS));
    }
    // The repository as the forge has it, not as the form says.
    let (repo, full_name, secrets) = match form {
        Connect::Github {
            installation,
            repo,
            secrets,
        } => {
            let found = github_ui::repository(&app, installation, repo).await?;
            let repo = Repo::Github {
                installation,
                id: found.id,
            };
            (repo, found.full_name, secrets)
        }
        Connect::Bitbucket { repo, secrets } => {
            let (workspace, uuid, name) = bitbucket_ui::repository(&app, &user, &repo).await?;
            (Repo::Bitbucket { workspace, uuid }, name, secrets)
        }
    };
    // Asked before the transaction, which holds the one database connection.
    let branch = if secrets == Reach::DefaultBranch {
        let token = repo.token(&app).await.map_err(anyhow::Error::from)?;
        repo.default_branch(&app, &token).await.unwrap_or_default()
    } else {
        String::new()
    };

    let tx = app.store.begin().await?;
    still_admin(&tx, &user).await?;
    let (source, taken, host) = match &repo {
        Repo::Github {
            installation,
            id: repo_id,
        } => (
            Source::Github {
                installation: *installation,
                repo_id: *repo_id,
            },
            db::github::repo_taken(&tx, &access, *repo_id).await?,
            "github.com",
        ),
        Repo::Bitbucket { uuid, .. } => (
            Source::Bitbucket { uuid },
            db::bitbucket::repo_taken(&tx, &access, uuid).await?,
            "bitbucket.org",
        ),
    };
    if taken {
        return Err(conflict("another project follows that repository already"));
    }
    if !db::connect::connect(&tx, &access, id, source, &full_name).await? {
        return Err(conflict(FOLLOWS));
    }
    let limited = match secrets {
        Reach::DefaultBranch => db::connect::limit_open_secrets(&tx, &access, id, &branch).await?,
        Reach::All => Vec::new(),
    };
    // Nothing is kept: the transaction is dropped.
    if !limited.is_empty() && branch.is_empty() {
        return Err(conflict(
            "the forge did not say which branch is the default, so the secrets cannot be \
             limited to it: try again, or leave them for every branch",
        ));
    }
    let mut changes = Changes::default();
    let url = format!("https://{host}/{full_name}");
    changes.text("repo_url", Some(&old.repo_url), Some(&url));
    if !limited.is_empty() {
        changes.list("limited_to_default_branch", None, Some(&limited));
    }
    let entry = Entry::new("project.connected", Actor::user(&user))
        .target(Subject::project(id, &old.name))
        .project(id, &old.name)
        .changes(changes);
    audit::change(&tx, entry).await?;
    tx.commit().await?;

    // What the poller remembers of a repository this project followed before is not this one's.
    if let Ok(mut clock) = app.clock.lock() {
        clock.default_branches.remove(&id);
        clock.polled.remove(&id);
        clock.hook_polled.remove(&id);
        clock.built.retain(|built| built.0 != id);
    }
    if let Some(p) = poll::load(&app, &access, Some(id)).await?.pop() {
        hooks::register(&app, &access, &p).await?;
    }
    app.poll_now.notify_one();
    Ok(Json(Connected { limited, branch }))
}
