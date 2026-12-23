//! Scanning a Jenkins: list everything, fetch each job's configuration, analyse it. Shared by
//! the server's wizard and the command line.

use super::analyze::{self, Analysis};
use super::client::{Client, Error, Node, Plugin};
use super::findings::{Finding, Severity};

pub struct ScannedJob {
    pub path: String,
    /// What Jenkins calls the job's type, for the report.
    pub class: String,
    pub analysis: Analysis,
    /// Of the configuration as received, so that a change can be seen later.
    pub config_sha256: String,
    /// Jenkins did not give the configuration this time (a timeout, a 5xx, a refusal). What was
    /// stored from an earlier scan, drafts and edits included, must not be replaced by that.
    pub unreadable: bool,
}

#[derive(Default)]
pub struct Scanned {
    pub version: String,
    pub jobs: Vec<ScannedJob>,
    pub folders: usize,
    pub plugins: Vec<Plugin>,
    pub nodes: Vec<Node>,
    /// Plugin or node lists the user may not read, and caps that were reached.
    pub notes: Vec<String>,
    /// A cap or the budget stopped the scan short: what is missing is not gone.
    pub truncated: bool,
    pub requests: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Listing,
    Analysing,
}

pub struct Progress {
    pub phase: Phase,
    pub done: usize,
    pub total: usize,
    pub requests: usize,
}

/// A job whose configuration could not be had is still listed, with the reason.
fn unreadable(path: &str, class: &str, why: &Error) -> ScannedJob {
    let finding = Finding::new("config_unreadable", Severity::Fatal, why.to_string());
    ScannedJob {
        path: path.to_owned(),
        class: class.to_owned(),
        analysis: Analysis {
            kind: analyze::Kind::Other,
            findings: vec![finding],
            scm_url: String::new(),
            labels: Vec::new(),
            suggested_labels: Vec::new(),
            plugins: Vec::new(),
            disabled: false,
            draft: None,
            placeholder_image: false,
            facts: vec![("Type".into(), "Unknown".into())],
            uses_credentials: false,
        },
        config_sha256: String::new(),
        unreadable: true,
    }
}

pub async fn scan(client: &Client, mut progress: impl FnMut(Progress)) -> Result<Scanned, Error> {
    let mut out = Scanned::default();
    progress(Progress {
        phase: Phase::Listing,
        done: 0,
        total: 0,
        requests: client.requests_used(),
    });
    let identity = client.identity().await?;
    out.version = identity.version;
    let found = client.discover().await?;
    out.folders = found.folders.len();
    if let Some(why) = found.truncated {
        out.notes.push(why.to_owned());
        out.truncated = true;
    }
    // Neither list is needed to convert a job: what a user may not read is left out.
    match client.plugins().await {
        Ok(list) => out.plugins = list,
        Err(Error::Status(403 | 404)) => out.notes.push(
            "the plugin list is not visible to this user: plugins come from the job files only"
                .into(),
        ),
        Err(e) => return Err(e),
    }
    match client.nodes().await {
        Ok(list) => out.nodes = list,
        Err(Error::Status(403 | 404)) => out.notes.push(
            "the node list is not visible to this user: labels come from the job files only".into(),
        ),
        Err(e) => return Err(e),
    }
    let total = found.jobs.len();
    for (i, job) in found.jobs.into_iter().enumerate() {
        progress(Progress {
            phase: Phase::Analysing,
            done: i,
            total,
            requests: client.requests_used(),
        });
        match client.config_xml(&job.path).await {
            Ok(bytes) => {
                let sha = crate::hash::sha256_hex(&bytes);
                let path = job.path.clone();
                let analysis = tokio::task::spawn_blocking(move || analyze::analyze(&path, &bytes))
                    .await
                    .map_err(|_| Error::Format("the analysis stopped"))?;
                out.jobs.push(ScannedJob {
                    path: job.path,
                    class: job.class,
                    analysis,
                    config_sha256: sha,
                    unreadable: false,
                });
            }
            Err(Error::Status(401)) => return Err(Error::Status(401)),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(Error::Budget) => {
                out.notes
                    .push("the request budget ran out: the remaining jobs were not read".into());
                out.truncated = true;
                break;
            }
            Err(e) => out.jobs.push(unreadable(&job.path, &job.class, &e)),
        }
    }
    progress(Progress {
        phase: Phase::Analysing,
        done: total,
        total,
        requests: client.requests_used(),
    });
    out.requests = client.requests_used();
    Ok(out)
}

/// The project a job becomes: its path, as it is, if that is a name a project may have.
/// Control characters become spaces. A long path is cut and ends with a hash, so that two
/// long paths do not meet.
pub fn project_name(path: &str) -> String {
    let flat: String = path
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.trim();
    if flat.len() <= 64 && !flat.is_empty() {
        return flat.to_owned();
    }
    let mut head: String = flat.chars().take(40).collect();
    while head.len() > 54 {
        head.pop();
    }
    let hash = crate::hash::sha256_hex(path.as_bytes());
    format!("{}-{}", head.trim_end(), &hash[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_names_fit_the_rules() {
        assert_eq!(project_name("team/app"), "team/app");
        for hostile in [
            "",
            "   ",
            "a\nb",
            "\u{7}",
            &"x".repeat(500),
            &"\u{e9}".repeat(100),
            "../x",
        ] {
            let name = project_name(hostile);
            assert!(
                !name.trim().is_empty() && name.len() <= 64 && !name.chars().any(char::is_control),
                "{hostile:?} -> {name:?}"
            );
        }
        assert_ne!(
            project_name(&format!("{}a", "x".repeat(100))),
            project_name(&format!("{}b", "x".repeat(100)))
        );
    }
}
