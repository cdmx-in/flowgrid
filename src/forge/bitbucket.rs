//! The Bitbucket Cloud API with a workspace access token. Requests go one at a time. A
//! repository is named by its UUID, which a rename does not change. Bitbucket counts every
//! request against 1,000 an hour: see "Bitbucket request budget" in docs/PLAN.md.

use super::answers::{self as shared, bitbucket as bb};
use super::{Answer, Error, Http, other};
use reqwest::Method;
use serde_json::Value;
use std::sync::Arc;

pub const API: &str = "https://api.bitbucket.org/2.0";
/// Pages of one list: 2,000 repositories or branches, 1,000 pull requests.
// ponytail: raise the cap if a repository has more, or switch to git `info/refs` (PLAN.md).
const MAX_PAGES: usize = 20;

pub struct Client {
    http: Http,
}

/// A workspace slug is put into URLs. Letters, digits, `-`, `_` and `.` only.
pub fn valid_workspace(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 100
        && !slug.starts_with(['-', '.'])
        && slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// `/repositories/{workspace}/{uuid}`, with the braces escaped.
fn repo_path(workspace: &str, uuid: &str) -> String {
    let uuid = uuid.replace('{', "%7B").replace('}', "%7D");
    format!("/repositories/{workspace}/{uuid}")
}

impl Client {
    pub fn new(api: &str) -> anyhow::Result<Self> {
        Ok(Self {
            http: Http::new(api, API, None)?,
        })
    }

    /// The end of the current rate-limit pause, if there is one.
    pub fn blocked_until(&self) -> Option<i64> {
        self.http.blocked_until()
    }

    async fn call(
        &self,
        method: Method,
        url: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<Answer, Error> {
        let (_, answer) = self
            .http
            .send(method, url, Some(token), "application/json", body, None)
            .await?;
        Ok(answer)
    }

    async fn at(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<Answer, Error> {
        let url = format!("{}{path}", self.http.api);
        self.call(method, &url, token, body).await
    }

    /// Every page of a list, and the token's scopes if the first answer says what they are.
    async fn list<T>(
        &self,
        path: String,
        token: &str,
        parse: fn(&[u8]) -> Result<bb::Page<T>, String>,
    ) -> Result<(Vec<T>, Option<String>), Error> {
        let mut url = Some(format!("{}{path}", self.http.api));
        let (mut all, mut scopes) = (Vec::new(), None);
        for round in 0..MAX_PAGES {
            let Some(current) = url else {
                return Ok((all, scopes));
            };
            let answer = self.call(Method::GET, &current, token, None).await?;
            let page = parse(&answer.body).map_err(|e| other(anyhow::anyhow!(e)))?;
            if round == 0 {
                scopes = answer.scopes;
            }
            all.extend(page.items);
            // On to a page of the API itself, and nowhere else.
            url = match page.next {
                Some(next)
                    if next
                        .strip_prefix(&self.http.api)
                        .is_some_and(|r| r.starts_with('/')) =>
                {
                    Some(next)
                }
                Some(_) => return Err(other(anyhow::anyhow!("a next page off the API"))),
                None => None,
            };
        }
        Err(other(anyhow::anyhow!(
            "more than {MAX_PAGES} pages in a list"
        )))
    }

    /// The repositories of the workspace the token can see, and the token's scopes if known.
    pub async fn repositories(
        &self,
        workspace: &str,
        token: &str,
    ) -> Result<(Vec<bb::Repo>, Option<String>), Error> {
        let path = format!("/repositories/{workspace}?pagelen=100");
        self.list(path, token, bb::repos).await
    }

    /// What the repository with this UUID is called now.
    pub async fn name_of(&self, workspace: &str, uuid: &str, token: &str) -> Result<String, Error> {
        let answer = self
            .at(Method::GET, &repo_path(workspace, uuid), token, None)
            .await?;
        let repo = bb::repo(&answer.body).map_err(|e| other(anyhow::anyhow!(e)))?;
        if repo.uuid != uuid {
            return Err(other(anyhow::anyhow!(
                "Bitbucket answered for another repository"
            )));
        }
        Ok(repo.full_name)
    }

    /// The repository's default branch. Empty: it has none.
    pub async fn default_branch(
        &self,
        workspace: &str,
        uuid: &str,
        token: &str,
    ) -> Result<String, Error> {
        let answer = self
            .at(Method::GET, &repo_path(workspace, uuid), token, None)
            .await?;
        bb::main_branch(&answer.body).map_err(|e| other(anyhow::anyhow!(e)))
    }

    pub async fn branches(
        &self,
        workspace: &str,
        uuid: &str,
        token: &str,
    ) -> Result<Vec<shared::Ref>, Error> {
        let path = format!("{}/refs/branches?pagelen=100", repo_path(workspace, uuid));
        Ok(self.list(path, token, bb::refs).await?.0)
    }

    pub async fn tags(
        &self,
        workspace: &str,
        uuid: &str,
        token: &str,
    ) -> Result<Vec<shared::Ref>, Error> {
        let path = format!("{}/refs/tags?pagelen=100", repo_path(workspace, uuid));
        Ok(self.list(path, token, bb::refs).await?.0)
    }

    /// Open pull requests. 50 is the most a page may hold.
    pub async fn pulls(
        &self,
        workspace: &str,
        uuid: &str,
        token: &str,
    ) -> Result<Vec<shared::Pull>, Error> {
        let path = format!(
            "{}/pullrequests?state=OPEN&pagelen=50",
            repo_path(workspace, uuid)
        );
        Ok(self.list(path, token, bb::pulls).await?.0)
    }

    /// The file's bytes at that commit, or `None` if there is no such file.
    pub async fn file(
        &self,
        workspace: &str,
        uuid: &str,
        sha: &str,
        path: &str,
        token: &str,
    ) -> Result<Option<Arc<Vec<u8>>>, Error> {
        let path = format!("{}/src/{sha}/{path}", repo_path(workspace, uuid));
        match self.at(Method::GET, &path, token, None).await {
            Ok(answer) => Ok(Some(answer.body)),
            Err(Error::Status(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The commit, with its full hash, which `sha` may be the start of.
    pub async fn commit(
        &self,
        workspace: &str,
        uuid: &str,
        sha: &str,
        token: &str,
    ) -> Result<(String, shared::Commit), Error> {
        let path = format!("{}/commit/{sha}", repo_path(workspace, uuid));
        let answer = self.at(Method::GET, &path, token, None).await?;
        bb::commit(&answer.body).map_err(|e| other(anyhow::anyhow!(e)))
    }

    /// The paths that differ between two commits. With `topic`, what `head` did since it left
    /// `base`; without, how the two trees differ.
    pub async fn diffstat(
        &self,
        workspace: &str,
        uuid: &str,
        head: &str,
        base: &str,
        topic: bool,
        token: &str,
    ) -> Result<Vec<String>, Error> {
        // Bitbucket writes the newer side first, the other way round from git.
        let path = format!(
            "{}/diffstat/{head}..{base}?topic={topic}&pagelen=100",
            repo_path(workspace, uuid)
        );
        Ok(self.list(path, token, bb::diffstat).await?.0.concat())
    }

    pub async fn status(
        &self,
        workspace: &str,
        uuid: &str,
        sha: &str,
        token: &str,
        body: &Value,
    ) -> Result<(), Error> {
        let path = format!("{}/commit/{sha}/statuses/build", repo_path(workspace, uuid));
        self.at(Method::POST, &path, token, Some(body)).await?;
        Ok(())
    }

    /// Asks Bitbucket to call `url` on pushes and pull requests, signing with `secret`. The
    /// token needs the "Webhooks" scope. The hook's UUID.
    pub async fn create_hook(
        &self,
        workspace: &str,
        uuid: &str,
        token: &str,
        url: &str,
        secret: &str,
    ) -> Result<String, Error> {
        let body = serde_json::json!({
            "description": "Flowgrid", "url": url, "active": true, "secret": secret,
            "events": ["repo:push", "pullrequest:created", "pullrequest:updated"],
        });
        let path = format!("{}/hooks", repo_path(workspace, uuid));
        let answer = self.at(Method::POST, &path, token, Some(&body)).await?;
        bb::hook(&answer.body).map_err(|e| other(anyhow::anyhow!(e)))
    }

    /// The hooks the repository has, as (UUID, address).
    pub async fn hooks(
        &self,
        workspace: &str,
        uuid: &str,
        token: &str,
    ) -> Result<Vec<(String, String)>, Error> {
        let path = format!("{}/hooks?pagelen=100", repo_path(workspace, uuid));
        Ok(self.list(path, token, bb::hooks).await?.0)
    }

    /// A hook that is already gone is as good as removed.
    pub async fn delete_hook(
        &self,
        workspace: &str,
        uuid: &str,
        hook: &str,
        token: &str,
    ) -> Result<(), Error> {
        let hook = hook.replace('{', "%7B").replace('}', "%7D");
        let path = format!("{}/hooks/{hook}", repo_path(workspace, uuid));
        match self.at(Method::DELETE, &path, token, None).await {
            Ok(_) | Err(Error::Status(404)) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_reach_a_url_are_checked() {
        assert!(valid_workspace("acme-co_1.x"));
        for bad in ["", "../x", "a/b", "-a", ".a", "a b", "a?b"] {
            assert!(!valid_workspace(bad), "{bad}");
        }
        assert_eq!(
            repo_path("acme", "{aaaaaaaa-0000-0000-0000-000000000001}"),
            "/repositories/acme/%7Baaaaaaaa-0000-0000-0000-000000000001%7D"
        );
    }
}
