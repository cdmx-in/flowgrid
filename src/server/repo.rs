//! A connected repository: which forge it is on, and how to ask that forge about it. One
//! place for what differs between GitHub and Bitbucket Cloud, so that polling, statuses and
//! hooks are written once.

use super::App;
use super::db::bitbucket;
use super::poll::{Seen, clone_access, jwt};
use crate::forge::{Error, answers, other};
use anyhow::Context;
use serde_json::json;
use std::sync::Arc;

/// What the sealed Bitbucket admin token is bound to.
pub const BITBUCKET_PURPOSE: &str = "bitbucket_workspace.token";
/// What the sealed Bitbucket clone token is bound to.
pub const BITBUCKET_CLONE_PURPOSE: &str = "bitbucket_workspace.clone_token";
/// Most paths a change may touch and still be filtered by.
const MAX_CHANGED: usize = 1000;

/// The admin token, opened for one use and not kept. It reads, sets build statuses and manages
/// hooks, and it never leaves the server.
pub async fn bitbucket_token(app: &App) -> anyhow::Result<String> {
    let sealed = bitbucket::admin_token(&app.store)
        .await?
        .context("Bitbucket is not connected")?;
    Ok(String::from_utf8(
        app.key.open(BITBUCKET_PURPOSE, &sealed)?,
    )?)
}

/// Where a project's repository is, as its forge names it.
#[derive(Clone)]
pub enum Repo {
    Github {
        installation: i64,
        id: i64,
    },
    /// By UUID, with braces, which a rename keeps.
    Bitbucket {
        workspace: String,
        uuid: String,
    },
}

/// What one commit status says, before it is put into a forge's words.
pub struct Status {
    /// `pending`, `success`, `failure` or `error`, which is also what `runs.status_sent` holds.
    pub state: &'static str,
    pub context: String,
    pub description: String,
    pub url: Option<String>,
}

impl Repo {
    /// From the columns of a project. `None` for one added by URL.
    pub fn of(
        forge: &str,
        installation: Option<i64>,
        github_id: Option<i64>,
        uuid: Option<String>,
        workspace: Option<String>,
    ) -> Option<Self> {
        match forge {
            "github" => Some(Repo::Github {
                installation: installation?,
                id: github_id?,
            }),
            "bitbucket" => Some(Repo::Bitbucket {
                workspace: workspace?,
                uuid: uuid?,
            }),
            _ => None,
        }
    }

    /// What tells this repository from every other, as the database holds it: for a check that
    /// a project still is this repository.
    pub fn key(&self) -> String {
        match self {
            Repo::Github { id, .. } => id.to_string(),
            Repo::Bitbucket { uuid, .. } => uuid.clone(),
        }
    }

    pub fn blocked_until(&self, app: &App) -> Option<i64> {
        match self {
            Repo::Github { .. } => app.github.blocked_until(),
            Repo::Bitbucket { .. } => app.bitbucket.blocked_until(),
        }
    }

    /// For asking about this repository: a token minted for it (GitHub, kept for most of an
    /// hour) or the workspace token (Bitbucket).
    pub async fn token(&self, app: &App) -> Result<String, Error> {
        match self {
            Repo::Github { installation, id } => {
                let jwt = jwt(app).await.map_err(other)?;
                app.github.poll_token(&jwt, *installation, *id).await
            }
            Repo::Bitbucket { .. } => bitbucket_token(app).await.map_err(other),
        }
    }

    /// Forgets a token the forge no longer accepts.
    pub fn forget_token(&self, app: &App) {
        if let Repo::Github { id, .. } = self {
            app.github.forget_token(*id);
        }
    }

    /// What the repository is called now, asked by its ID.
    pub async fn name(&self, app: &App, token: &str) -> Result<String, Error> {
        match self {
            Repo::Github { id, .. } => app.github.name_of(*id, token).await,
            Repo::Bitbucket { workspace, uuid } => {
                app.bitbucket.name_of(workspace, uuid, token).await
            }
        }
    }

    /// The name of the default branch. Empty: it has none, or the forge did not say.
    pub async fn default_branch(&self, app: &App, token: &str) -> Result<String, Error> {
        Ok(match self {
            Repo::Github { id, .. } => app.github.repository(*id, token).await?.default_branch,
            Repo::Bitbucket { workspace, uuid } => {
                app.bitbucket
                    .repository(workspace, uuid, token)
                    .await?
                    .default_branch
            }
        })
    }

    pub async fn list(&self, app: &App, name: &str, token: &str) -> Result<Vec<Seen>, Error> {
        let (branches, tags, pulls) = match self {
            Repo::Github { .. } => (
                app.github.branches(name, token).await?,
                app.github.tags(name, token).await?,
                app.github.pulls(name, token).await?,
            ),
            Repo::Bitbucket { workspace, uuid } => (
                app.bitbucket.branches(workspace, uuid, token).await?,
                app.bitbucket.tags(workspace, uuid, token).await?,
                app.bitbucket.pulls(workspace, uuid, token).await?,
            ),
        };
        let mut seen = Vec::new();
        for (kind, list) in [("branch", branches), ("tag", tags)] {
            seen.extend(list.into_iter().map(|r| Seen {
                kind,
                name: r.name,
                sha: r.sha,
                pull: None,
            }));
        }
        seen.extend(pulls.into_iter().map(|p| Seen {
            kind: "pr",
            name: p.number.to_string(),
            sha: p.sha.clone(),
            pull: Some(p),
        }));
        Ok(seen)
    }

    /// A file at a commit. `path` goes into the forge's address as it is: it is ours, or encoded.
    pub async fn file(
        &self,
        app: &App,
        name: &str,
        path: &str,
        sha: &str,
        token: &str,
    ) -> Result<Option<Arc<Vec<u8>>>, Error> {
        match self {
            Repo::Github { .. } => app.github.file(name, path, sha, token).await,
            Repo::Bitbucket { workspace, uuid } => {
                app.bitbucket.file(workspace, uuid, sha, path, token).await
            }
        }
    }

    /// The commit, and its full hash, which `sha` may only be the start of.
    pub async fn commit(
        &self,
        app: &App,
        name: &str,
        sha: &str,
        token: &str,
    ) -> Result<(String, answers::Commit), Error> {
        match self {
            Repo::Github { .. } => Ok((sha.to_owned(), app.github.commit(name, sha, token).await?)),
            Repo::Bitbucket { workspace, uuid } => {
                app.bitbucket.commit(workspace, uuid, sha, token).await
            }
        }
    }

    /// The paths that changed from `base` to `head`; of a pull request, what its head did
    /// since it left the base. `None` when the forge does not list every one of them, and for
    /// a pull request into any branch but the default one: that branch may hold changes of its
    /// own that are not in the default one yet, and retargeting it makes no new run.
    pub async fn changed(
        &self,
        app: &App,
        name: &str,
        base: &str,
        head: &str,
        pull: Option<&answers::Pull>,
        token: &str,
    ) -> Result<Option<Vec<String>>, Error> {
        if let Some(pull) = pull {
            let default = match self {
                Repo::Github { .. } => pull.default_branch.clone(),
                Repo::Bitbucket { .. } => self.default_branch(app, token).await?,
            };
            if default.is_empty() || pull.into != default {
                return Ok(None);
            }
        }
        let pull = pull.is_some();
        match self {
            Repo::Github { .. } => {
                let c = app.github.compare(name, base, head, token).await?;
                // For a push that rewrote the branch, GitHub lists what changed since the two
                // parted: what was undone would be missing.
                Ok(c.files.filter(|_| pull || c.forward))
            }
            Repo::Bitbucket { workspace, uuid } => {
                let files = app
                    .bitbucket
                    .diffstat(workspace, uuid, head, base, pull, token)
                    .await?;
                Ok((files.len() <= MAX_CHANGED).then_some(files))
            }
        }
    }

    pub async fn status(
        &self,
        app: &App,
        name: &str,
        sha: &str,
        token: &str,
        s: &Status,
    ) -> Result<(), Error> {
        match self {
            Repo::Github { .. } => {
                let mut body = json!({
                    "state": s.state, "context": s.context, "description": s.description,
                });
                if let Some(url) = &s.url {
                    body["target_url"] = json!(url);
                }
                app.github.status(name, sha, token, &body).await
            }
            Repo::Bitbucket { workspace, uuid } => {
                let state = match s.state {
                    "pending" => "INPROGRESS",
                    "success" => "SUCCESSFUL",
                    "failure" => "FAILED",
                    _ => "STOPPED",
                };
                // A build status must link somewhere.
                let url = s
                    .url
                    .clone()
                    .unwrap_or_else(|| format!("https://bitbucket.org/{name}"));
                let body = json!({
                    "key": s.context, "name": "Flowgrid", "state": state,
                    "description": s.description, "url": url,
                });
                app.bitbucket
                    .status(workspace, uuid, sha, token, &body)
                    .await
            }
        }
    }

    /// A token that may manage hooks. For GitHub one minted for that alone.
    pub async fn hook_token(&self, app: &App) -> Result<String, Error> {
        match self {
            Repo::Github { installation, id } => {
                let jwt = jwt(app).await.map_err(other)?;
                let hooks = json!({"repository_hooks": "write"});
                app.github.mint(&jwt, *installation, Some(*id), hooks).await
            }
            Repo::Bitbucket { .. } => bitbucket_token(app).await.map_err(other),
        }
    }

    /// The forge's number for the new hook.
    pub async fn create_hook(
        &self,
        app: &App,
        name: &str,
        token: &str,
        url: &str,
        secret: &str,
    ) -> Result<String, Error> {
        match self {
            Repo::Github { .. } => app.github.create_hook(name, token, url, secret).await,
            Repo::Bitbucket { workspace, uuid } => {
                let hook = app
                    .bitbucket
                    .create_hook(workspace, uuid, token, url, secret);
                hook.await
            }
        }
    }

    /// Number and address of the hooks the repository has.
    pub async fn hooks(
        &self,
        app: &App,
        name: &str,
        token: &str,
    ) -> Result<Vec<(String, String)>, Error> {
        match self {
            Repo::Github { .. } => app.github.hooks(name, token).await,
            Repo::Bitbucket { workspace, uuid } => {
                app.bitbucket.hooks(workspace, uuid, token).await
            }
        }
    }

    pub async fn delete_hook(
        &self,
        app: &App,
        name: &str,
        token: &str,
        id: &str,
    ) -> Result<(), Error> {
        match self {
            Repo::Github { .. } => app.github.delete_hook(name, id, token).await,
            Repo::Bitbucket { workspace, uuid } => {
                app.bitbucket.delete_hook(workspace, uuid, id, token).await
            }
        }
    }
}

/// What runners clone Bitbucket repositories with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CloneWith {
    /// A token that only reads, which an admin pasted for the purpose.
    CloneToken,
    /// The admin token, because an admin accepted that runners get one that can write.
    AdminToken,
    /// Nothing: runs of Bitbucket projects wait until an admin decides.
    Nothing,
}

pub async fn clone_with(app: &App) -> anyhow::Result<CloneWith> {
    Ok(match bitbucket::clone_state(&app.store).await? {
        Some((true, _)) => CloneWith::CloneToken,
        Some((_, accepted)) if accepted > 0 => CloneWith::AdminToken,
        _ => CloneWith::Nothing,
    })
}

/// What a project page says, for as long as it is true.
pub fn clone_warning(with: CloneWith) -> &'static str {
    match with {
        CloneWith::CloneToken => "",
        CloneWith::AdminToken => {
            "Runners receive the workspace token, which can change repositories and webhooks. \
             An admin can set a read-only clone token under Integrations, Bitbucket."
        }
        CloneWith::Nothing => {
            "No clone token: Bitbucket runs wait until an admin sets a read-only one under \
             Integrations, Bitbucket."
        }
    }
}

/// The token a runner clones with, opened for one use.
async fn clone_token(app: &App) -> anyhow::Result<String> {
    match clone_with(app).await? {
        CloneWith::CloneToken => {
            let sealed = bitbucket::clone_token(&app.store)
                .await?
                .context("no clone token")?;
            Ok(String::from_utf8(
                app.key.open(BITBUCKET_CLONE_PURPOSE, &sealed)?,
            )?)
        }
        CloneWith::AdminToken => bitbucket_token(app).await,
        CloneWith::Nothing => anyhow::bail!(
            "no clone token: an admin has to paste a read-only one, or accept that runners \
             get the admin token"
        ),
    }
}

/// For one checkout: a token for this repository, and where it is now.
pub async fn clone_for(app: &App, repo: &Repo) -> anyhow::Result<(String, String)> {
    match repo {
        Repo::Github { installation, id } => clone_access(app, *installation, *id).await,
        // Bitbucket has nothing shorter-lived than a token an admin made. The server asks for
        // the name with its own, and hands the runner the clone token only.
        Repo::Bitbucket { .. } => {
            let admin = bitbucket_token(app).await?;
            let name = repo.name(app, &admin).await?;
            Ok((
                clone_token(app).await?,
                format!("https://bitbucket.org/{name}.git"),
            ))
        }
    }
}
