//! What GitHub and Bitbucket Cloud answer, into typed values. The answers are untrusted input:
//! strictly typed, names and hashes checked, free text cut and stripped of control characters.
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
    /// The commit of the branch it is to be merged into. Empty: the forge did not say.
    pub base: String,
    /// The name of that branch. Empty: the forge did not say.
    pub into: String,
    /// The repository's default branch, where the list says it (GitHub). Empty otherwise.
    pub default_branch: String,
}

pub struct Commit {
    pub author: String,
    pub message: String,
    /// The message, anywhere in it, asks for nothing to be built.
    pub skip_ci: bool,
}

/// `[skip ci]` or `[ci skip]`, in any case.
fn skips_ci(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("[skip ci]") || message.contains("[ci skip]")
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
    /// Empty: the forge did not say.
    pub default_branch: String,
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
    repo: RawBaseRepo,
    sha: Option<String>,
    #[serde(rename = "ref")]
    branch: Option<String>,
}

#[derive(Deserialize)]
struct RawBaseRepo {
    id: i64,
    default_branch: Option<String>,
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
                // It goes into a URL. One that is not a hash is as good as none.
                base: p.base.sha.and_then(|s| sha(s).ok()).unwrap_or_default(),
                into: text(&p.base.branch.unwrap_or_default(), 255),
                default_branch: text(&p.base.repo.default_branch.unwrap_or_default(), 255),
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
        skip_ci: skips_ci(&c.message),
    })
}

/// GitHub lists at most this many files of a comparison, and does not say that it cut.
pub const GITHUB_FILES: usize = 300;

/// What one commit changed against another.
pub struct Compared {
    /// The head holds all of the base.
    pub forward: bool,
    /// Every path that changed, both names of a renamed file. `None`: the forge did not list
    /// them all. They are only ever matched against patterns.
    pub files: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RawCompare {
    status: String,
    files: Option<Vec<RawFile>>,
}

#[derive(Deserialize)]
struct RawFile {
    filename: String,
    previous_filename: Option<String>,
}

/// `GET /repos/{repo}/compare/{base}...{head}`.
pub fn compare(body: &[u8]) -> Result<Compared, String> {
    let c: RawCompare = json(body)?;
    Ok(Compared {
        forward: matches!(c.status.as_str(), "ahead" | "identical"),
        files: c.files.filter(|f| f.len() < GITHUB_FILES).map(|files| {
            files
                .into_iter()
                .flat_map(|f| [Some(f.filename), f.previous_filename])
                .flatten()
                .collect()
        }),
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

/// `POST /repos/{repo}/hooks`: the new hook's number, which only digits may be.
pub fn hook_id(body: &[u8]) -> Result<String, String> {
    let hook: RawId = json(body)?;
    if hook.id > 0 {
        Ok(hook.id.to_string())
    } else {
        Err("unexpected hook".into())
    }
}

#[derive(Deserialize)]
struct RawHookOf {
    id: i64,
    #[serde(default)]
    config: RawHookConfig,
}

#[derive(Deserialize, Default)]
struct RawHookConfig {
    url: Option<String>,
}

/// `GET /repos/{repo}/hooks`: number and address of each hook that has one.
pub fn hooks(body: &[u8]) -> Result<Vec<(String, String)>, String> {
    Ok(json::<Vec<RawHookOf>>(body)?
        .into_iter()
        .filter(|h| h.id > 0)
        .filter_map(|h| Some((h.id.to_string(), h.config.url?)))
        .collect())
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
    default_branch: Option<String>,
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
            default_branch: text(&r.default_branch.unwrap_or_default(), 255),
        })
        .collect())
}

/// What Bitbucket Cloud answers. Lists come in pages, with the next one's URL in the body.
pub mod bitbucket {
    use super::*;

    pub struct Page<T> {
        pub items: Vec<T>,
        pub next: Option<String>,
    }

    pub struct Repo {
        pub uuid: String,
        pub full_name: String,
    }

    #[derive(Deserialize)]
    struct RawPage<T> {
        values: Vec<T>,
        next: Option<String>,
    }

    fn page<T, U>(
        body: &[u8],
        each: impl FnMut(T) -> Result<Option<U>, String>,
    ) -> Result<Page<U>, String>
    where
        T: DeserializeOwned,
    {
        let raw: RawPage<T> = json(body)?;
        let items = raw
            .values
            .into_iter()
            .map(each)
            .filter_map(Result::transpose)
            .collect::<Result<_, _>>()?;
        Ok(Page {
            items,
            next: raw.next,
        })
    }

    /// `{` and `}` around hexadecimal groups. It goes into URLs, so nothing else passes.
    pub fn uuid(text: &str) -> Option<String> {
        let inner = text.strip_prefix('{')?.strip_suffix('}')?;
        let groups: Vec<_> = inner.split('-').map(str::len).collect();
        (groups == [8, 4, 4, 4, 12] && inner.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit()))
            .then(|| text.to_ascii_lowercase())
    }

    /// Pull requests name their head by its first 12 characters, so seven will do.
    fn head(text: String) -> Result<String, String> {
        if (7..=64).contains(&text.len())
            && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            Ok(text)
        } else {
            Err("a commit hash is not hexadecimal".into())
        }
    }

    #[derive(Deserialize)]
    struct RawRef {
        name: String,
        target: RawTarget,
    }

    #[derive(Deserialize)]
    struct RawTarget {
        hash: String,
    }

    /// `GET .../refs/branches` and `.../refs/tags`. A name too long to store is left out.
    pub fn refs(body: &[u8]) -> Result<Page<Ref>, String> {
        page(body, |r: RawRef| {
            if !valid_name(&r.name) {
                return Ok(None);
            }
            Ok(Some(Ref {
                name: r.name,
                sha: sha(r.target.hash)?,
            }))
        })
    }

    #[derive(Deserialize)]
    struct RawPull {
        id: u64,
        title: String,
        author: Option<RawUser>,
        source: RawSource,
        destination: RawDestination,
    }

    #[derive(Deserialize)]
    struct RawUser {
        display_name: String,
    }

    #[derive(Deserialize)]
    struct RawSource {
        commit: Option<RawTarget>,
        branch: Option<RawBranch>,
        repository: Option<RawUuid>,
    }

    #[derive(Deserialize)]
    struct RawBranch {
        name: String,
    }

    #[derive(Deserialize)]
    struct RawDestination {
        repository: RawUuid,
        commit: Option<RawTarget>,
        branch: Option<RawBranch>,
    }

    #[derive(Deserialize)]
    struct RawUuid {
        uuid: String,
    }

    /// `GET .../pullrequests`. The head's hash may be short. One without a head, or a branch,
    /// has nothing to build and is left out.
    pub fn pulls(body: &[u8]) -> Result<Page<Pull>, String> {
        page(body, |p: RawPull| {
            let (Some(commit), Some(branch)) = (p.source.commit, p.source.branch) else {
                return Ok(None);
            };
            Ok(Some(Pull {
                number: p.id,
                sha: head(commit.hash)?,
                fork: p
                    .source
                    .repository
                    .is_none_or(|r| r.uuid != p.destination.repository.uuid),
                base: p
                    .destination
                    .commit
                    .and_then(|c| head(c.hash).ok())
                    .unwrap_or_default(),
                into: p
                    .destination
                    .branch
                    .map(|b| text(&b.name, 255))
                    .unwrap_or_default(),
                default_branch: String::new(),
                branch: text(&branch.name, 255),
                title: text(&p.title, 200),
                author: text(&p.author.map(|u| u.display_name).unwrap_or_default(), 100),
            }))
        })
    }

    #[derive(Deserialize)]
    struct RawRepo {
        uuid: String,
        full_name: String,
    }

    fn repo_of(r: RawRepo) -> Option<Repo> {
        Some(Repo {
            uuid: uuid(&r.uuid)?,
            full_name: valid_full_name(&r.full_name).then_some(r.full_name)?,
        })
    }

    /// `GET /repositories/{workspace}`.
    pub fn repos(body: &[u8]) -> Result<Page<Repo>, String> {
        page(body, |r: RawRepo| Ok(repo_of(r)))
    }

    /// `GET /repositories/{workspace}/{repository}`.
    pub fn repo(body: &[u8]) -> Result<Repo, String> {
        repo_of(json(body)?).ok_or_else(|| "unexpected repository".into())
    }

    #[derive(Deserialize)]
    struct RawMain {
        mainbranch: Option<RawBranch>,
    }

    /// The default branch, from the same answer. Empty: there is none.
    pub fn main_branch(body: &[u8]) -> Result<String, String> {
        let r: RawMain = json(body)?;
        Ok(r.mainbranch.map(|b| text(&b.name, 255)).unwrap_or_default())
    }

    #[derive(Deserialize)]
    struct RawCommit {
        hash: String,
        message: String,
        author: RawCommitAuthor,
    }

    #[derive(Deserialize)]
    struct RawCommitAuthor {
        raw: String,
        user: Option<RawUser>,
    }

    /// `GET .../commit/{hash}`, with the full hash of what was asked for by a short one.
    pub fn commit(body: &[u8]) -> Result<(String, Commit), String> {
        let c: RawCommit = json(body)?;
        let name = c.author.user.map_or_else(
            || {
                c.author
                    .raw
                    .split('<')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            },
            |u| u.display_name,
        );
        Ok((
            sha(c.hash)?,
            Commit {
                author: text(&name, 100),
                message: text(&c.message, 200),
                skip_ci: skips_ci(&c.message),
            },
        ))
    }

    #[derive(Deserialize)]
    struct RawDiff {
        old: Option<RawPath>,
        new: Option<RawPath>,
    }

    #[derive(Deserialize)]
    struct RawPath {
        path: String,
    }

    /// `GET .../diffstat/{spec}`: of each changed file its names, before and after.
    pub fn diffstat(body: &[u8]) -> Result<Page<Vec<String>>, String> {
        page(body, |d: RawDiff| {
            let names: Vec<String> = [d.old, d.new]
                .into_iter()
                .flatten()
                .map(|p| p.path)
                .collect();
            // A list with a file missing from it is not the list.
            if names.is_empty() {
                return Err("a changed file has no name".into());
            }
            Ok(Some(names))
        })
    }

    #[derive(Deserialize)]
    struct RawHookOf {
        uuid: String,
        url: Option<String>,
    }

    /// `GET .../hooks`: UUID and address of each.
    pub fn hooks(body: &[u8]) -> Result<Page<(String, String)>, String> {
        page(body, |h: RawHookOf| Ok(uuid(&h.uuid).zip(h.url)))
    }

    /// `POST .../hooks`: the new hook's UUID.
    pub fn hook(body: &[u8]) -> Result<String, String> {
        uuid(&json::<RawUuid>(body)?.uuid).ok_or_else(|| "unexpected hook".into())
    }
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
    fn skip_ci_is_read_from_the_whole_message() {
        let github = |message: &str| {
            let body = serde_json::json!({"message": message, "author": {"name": "a"}});
            commit(body.to_string().as_bytes()).unwrap().skip_ci
        };
        for skip in ["[skip ci] x", "docs\n\nbody [CI Skip]", "x [Skip CI]"] {
            assert!(github(skip), "{skip}");
        }
        for build in ["", "skip ci", "[skipci]", "[skip-ci]", "ci [skip]"] {
            assert!(!github(build), "{build}");
        }
        let body = serde_json::json!({"hash": "a".repeat(40), "message": "x\n[ci skip]",
            "author": {"raw": "A <a@b>"}});
        let found = bitbucket::commit(body.to_string().as_bytes()).unwrap().1;
        assert!(found.skip_ci);
        assert_eq!(found.message, "x");
    }

    #[test]
    fn a_list_of_changed_files_that_is_cut_is_no_list() {
        let body = |n: usize| {
            let files: Vec<_> = (0..n)
                .map(|i| serde_json::json!({"filename": format!("f{i}")}))
                .collect();
            serde_json::json!({"status": "ahead", "files": files}).to_string()
        };
        let all = compare(body(299).as_bytes()).unwrap();
        assert!(all.forward);
        assert_eq!(all.files.unwrap().len(), 299);
        assert!(compare(body(300).as_bytes()).unwrap().files.is_none());
        assert!(compare(br#"{"status":"ahead"}"#).unwrap().files.is_none());
        let renamed =
            br#"{"status":"diverged","files":[{"filename":"b","previous_filename":"a"}]}"#;
        let renamed = compare(renamed).unwrap();
        assert!(!renamed.forward);
        assert_eq!(renamed.files.unwrap(), ["b", "a"]);

        let diff = br#"{"values":[{"old":{"path":"a"},"new":null},
            {"old":{"path":"b"},"new":{"path":"c"}}]}"#;
        let page = bitbucket::diffstat(diff).unwrap();
        assert_eq!(page.items.concat(), ["a", "b", "c"]);
        assert!(bitbucket::diffstat(br#"{"values":[{"old":null,"new":null}]}"#).is_err());
        assert!(bitbucket::diffstat(br#"{"values":[{"new":{}}]}"#).is_err());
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

    #[test]
    fn bitbucket_forks_short_hashes_and_hostile_text() {
        let pull = |source_repo: &str| {
            format!(
                r#"{{"values":[{{"id":3,"title":"a\nb\u001b[31m","author":null,
                "source":{{"commit":{{"hash":"abcdef123456"}},"branch":{{"name":"x$(id)"}},
                  "repository":{source_repo}}},
                "destination":{{"repository":{{"uuid":"{{aaaaaaaa-0000-0000-0000-000000000001}}"}}}}}}],
                "next":"https://api.bitbucket.org/2.0/x?page=2"}}"#
            )
        };
        let same = r#"{"uuid":"{aaaaaaaa-0000-0000-0000-000000000001}"}"#;
        let page = bitbucket::pulls(pull(same).as_bytes()).unwrap();
        assert_eq!(
            page.next.as_deref(),
            Some("https://api.bitbucket.org/2.0/x?page=2")
        );
        let p = &page.items[0];
        assert!(!p.fork);
        assert_eq!(
            (p.title.as_str(), p.branch.as_str(), p.sha.as_str()),
            ("a", "x$(id)", "abcdef123456")
        );
        let other = r#"{"uuid":"{bbbbbbbb-0000-0000-0000-000000000002}"}"#;
        assert!(bitbucket::pulls(pull(other).as_bytes()).unwrap().items[0].fork);
        // A deleted fork has no repository at all.
        assert!(bitbucket::pulls(pull("null").as_bytes()).unwrap().items[0].fork);
        let bad = pull(same).replace("abcdef123456", "--upload-pack=x");
        assert!(bitbucket::pulls(bad.as_bytes()).is_err());
    }

    #[test]
    fn bitbucket_ids_go_into_urls_so_they_are_checked() {
        for ok in [
            "{aaaaaaaa-0000-0000-0000-000000000001}",
            "{AAAAAAAA-0000-0000-0000-00000000000F}",
        ] {
            assert!(bitbucket::uuid(ok).is_some(), "{ok}");
        }
        for bad in [
            "",
            "{}",
            "aaaaaaaa-0000-0000-0000-000000000001",
            "{../../../x}",
            "{aaaaaaaa-0000-0000-0000-00000000000g}",
            "{aaaaaaaa-0000-0000-0000-000000000001}/x",
        ] {
            assert!(bitbucket::uuid(bad).is_none(), "{bad}");
        }
        let body =
            r#"{"values":[{"uuid":"{aaaaaaaa-0000-0000-0000-000000000001}","full_name":"../x"}]}"#;
        assert!(bitbucket::repos(body.as_bytes()).unwrap().items.is_empty());
    }
}
