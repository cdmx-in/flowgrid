//! What GitHub answers, into typed values. The answers are untrusted input: strictly typed,
//! names and hashes checked, free text cut and stripped of control characters.
//!
//! Self-contained (also compiled into the fuzz target).

use serde::Deserialize;
use serde::de::DeserializeOwned;

/// A branch or a tag.
#[derive(Debug, PartialEq)]
pub struct Ref {
    pub name: String,
    pub sha: String,
}

#[derive(Debug, PartialEq)]
pub struct Pull {
    pub number: u64,
    pub sha: String,
    pub branch: String,
    pub title: String,
    pub author: String,
    /// The head is in another repository, or in one that no longer exists.
    pub fork: bool,
}

pub struct Commit {
    pub author: String,
    pub message: String,
}

pub struct App {
    pub id: i64,
    pub slug: String,
    pub client_id: String,
    pub pem: String,
}

pub struct Repo {
    pub id: i64,
    pub full_name: String,
}

fn json<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    // The error names the place, never the content.
    serde_json::from_slice(body).map_err(|e| {
        format!(
            "unexpected answer at line {}, column {}",
            e.line(),
            e.column()
        )
    })
}

fn sha(text: String) -> Result<String, String> {
    if matches!(text.len(), 40 | 64) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(text)
    } else {
        Err("a commit hash is not hexadecimal".into())
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
}

/// One line, without control characters, cut to `max` characters.
pub fn text(input: &str, max: usize) -> String {
    input
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

#[derive(Deserialize)]
struct RawRef {
    name: String,
    commit: RawSha,
}

#[derive(Deserialize)]
struct RawSha {
    sha: String,
}

/// `GET /repos/{repo}/branches` and `/tags`. A name too long to store is left out.
pub fn refs(body: &[u8]) -> Result<Vec<Ref>, String> {
    json::<Vec<RawRef>>(body)?
        .into_iter()
        .filter(|r| valid_name(&r.name))
        .map(|r| {
            Ok(Ref {
                name: r.name,
                sha: sha(r.commit.sha)?,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct RawPull {
    number: u64,
    title: String,
    user: Option<RawUser>,
    head: RawHead,
    base: RawBase,
}

#[derive(Deserialize)]
struct RawUser {
    login: String,
}

#[derive(Deserialize)]
struct RawHead {
    sha: String,
    #[serde(rename = "ref")]
    branch: String,
    repo: Option<RawId>,
}

#[derive(Deserialize)]
struct RawBase {
    repo: RawId,
}

#[derive(Deserialize)]
struct RawId {
    id: i64,
}

/// `GET /repos/{repo}/pulls`.
pub fn pulls(body: &[u8]) -> Result<Vec<Pull>, String> {
    json::<Vec<RawPull>>(body)?
        .into_iter()
        .map(|p| {
            Ok(Pull {
                number: p.number,
                sha: sha(p.head.sha)?,
                fork: p.head.repo.is_none_or(|r| r.id != p.base.repo.id),
                branch: text(&p.head.branch, 255),
                title: text(&p.title, 200),
                author: text(&p.user.map(|u| u.login).unwrap_or_default(), 100),
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct RawCommit {
    message: String,
    author: RawAuthor,
}

#[derive(Deserialize)]
struct RawAuthor {
    name: String,
}

/// `GET /repos/{repo}/git/commits/{sha}`.
pub fn commit(body: &[u8]) -> Result<Commit, String> {
    let c: RawCommit = json(body)?;
    Ok(Commit {
        author: text(&c.author.name, 100),
        message: text(&c.message, 200),
    })
}

#[derive(Deserialize)]
struct RawApp {
    id: i64,
    slug: String,
    client_id: String,
    pem: String,
}

/// `POST /app-manifests/{code}/conversions`. The other secrets it returns are dropped.
pub fn app(body: &[u8]) -> Result<App, String> {
    let a: RawApp = json(body)?;
    let plain = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    if !plain(&a.slug) || !plain(&a.client_id) || a.pem.len() > 16 * 1024 {
        return Err("unexpected app name or key".into());
    }
    Ok(App {
        id: a.id,
        slug: a.slug,
        client_id: a.client_id,
        pem: a.pem,
    })
}

#[derive(Deserialize)]
struct RawToken {
    token: String,
}

/// `POST /app/installations/{id}/access_tokens`.
pub fn token(body: &[u8]) -> Result<String, String> {
    let t: RawToken = json(body)?;
    // It goes into a header. The test server answers an empty one, which clones anonymously.
    if t.token.len() <= 4096 && t.token.bytes().all(|b| b.is_ascii_graphic()) {
        Ok(t.token)
    } else {
        Err("unexpected token".into())
    }
}

/// `GET /app/installations`.
pub fn installations(body: &[u8]) -> Result<Vec<i64>, String> {
    Ok(json::<Vec<RawId>>(body)?
        .into_iter()
        .map(|i| i.id)
        .collect())
}

#[derive(Deserialize)]
struct RawRepos {
    repositories: Vec<RawRepo>,
}

#[derive(Deserialize)]
struct RawRepo {
    id: i64,
    full_name: String,
}

/// `owner/name`, safe to put into a URL.
pub fn valid_full_name(name: &str) -> bool {
    let ok = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part.len() <= 100
            && !part.starts_with('-')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    name.split_once('/').is_some_and(|(o, r)| ok(o) && ok(r))
}

/// `GET /installation/repositories`.
pub fn repos(body: &[u8]) -> Result<Vec<Repo>, String> {
    Ok(json::<RawRepos>(body)?
        .repositories
        .into_iter()
        .filter(|r| valid_full_name(&r.full_name))
        .map(|r| Repo {
            id: r.id,
            full_name: r.full_name,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(head_repo: &str) -> String {
        format!(
            r#"[{{"number":7,"title":"a\nb\u001b[31m","user":{{"login":"u"}},
            "head":{{"sha":"{}","ref":"x$(id)","repo":{head_repo}}},"base":{{"repo":{{"id":1}}}}}}]"#,
            "a".repeat(40)
        )
    }

    #[test]
    fn forks_and_hostile_text() {
        let same = &pulls(pull(r#"{"id":1}"#).as_bytes()).unwrap()[0];
        assert!(!same.fork);
        assert_eq!((same.title.as_str(), same.branch.as_str()), ("a", "x$(id)"));
        assert!(pulls(pull(r#"{"id":2}"#).as_bytes()).unwrap()[0].fork);
        assert!(pulls(pull("null").as_bytes()).unwrap()[0].fork);
    }

    #[test]
    fn hashes_and_names_are_checked() {
        let body = r#"[{"name":"main","commit":{"sha":"--upload-pack=x"}}]"#;
        assert!(refs(body.as_bytes()).is_err());
        for name in ["../x", "a/..", "a", "a/b/c", "a/b?x", "-a/b", "a /b"] {
            assert!(!valid_full_name(name), "{name}");
        }
        assert!(valid_full_name("cdmx-in/mill.gate_1"));
    }
}
