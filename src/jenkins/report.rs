//! The readiness report: counts, and one line per job. Text for a terminal, Markdown and CSV to
//! keep, JSON for scripts. The same numbers feed the web page.

use super::analyze::Kind;
use super::client::Node;
use super::findings::{self, Class, Finding, Severity};
use super::migrate::Scanned;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub struct JobLine {
    pub path: String,
    pub kind: Kind,
    pub class: Class,
    /// `not_started`, `draft_ready`, `imported`, `needs_manual_work`.
    pub status: &'static str,
    pub scm_url: String,
    pub labels: Vec<String>,
    pub suggested_labels: Vec<String>,
    pub plugins: Vec<String>,
    pub findings: Vec<Finding>,
    pub uses_credentials: bool,
    pub has_draft: bool,
    pub placeholder_image: bool,
    /// The MillGate project it became, once imported.
    pub project: Option<String>,
}

pub struct Overview {
    pub version: String,
    pub folders: usize,
    pub jobs: Vec<JobLine>,
    pub nodes: Vec<Node>,
    pub notes: Vec<String>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    pub jobs: usize,
}

#[derive(Serialize, Debug)]
pub struct NodeLine {
    pub name: String,
    pub labels: Vec<String>,
    pub executors: u32,
    pub online: bool,
}

#[derive(Serialize, Debug)]
pub struct Summary {
    pub version: String,
    pub scanned_at: i64,
    pub jobs: usize,
    pub kinds: BTreeMap<String, usize>,
    pub classes: BTreeMap<String, usize>,
    pub statuses: BTreeMap<String, usize>,
    pub plugins: Vec<Named>,
    pub labels: Vec<Named>,
    pub nodes: Vec<NodeLine>,
    pub jobs_with_credentials: usize,
    pub jobs_with_secrets: usize,
    pub top_findings: Vec<TopFinding>,
}

#[derive(Serialize, Debug)]
pub struct TopFinding {
    pub code: String,
    pub jobs: usize,
}

pub fn status_of(class: Class, has_draft: bool) -> &'static str {
    if has_draft && class != Class::Manual {
        "draft_ready"
    } else {
        "needs_manual_work"
    }
}

fn ranked(counts: BTreeMap<String, usize>, limit: usize) -> Vec<Named> {
    let mut list: Vec<Named> = counts
        .into_iter()
        .map(|(name, jobs)| Named { name, jobs })
        .collect();
    list.sort_by(|a, b| b.jobs.cmp(&a.jobs).then_with(|| a.name.cmp(&b.name)));
    list.truncate(limit);
    list
}

impl Overview {
    pub fn from_scan(scan: &Scanned) -> Self {
        let jobs = scan
            .jobs
            .iter()
            .map(|j| {
                let a = &j.analysis;
                JobLine {
                    path: j.path.clone(),
                    kind: a.kind,
                    class: a.class(),
                    status: status_of(a.class(), a.draft.is_some()),
                    scm_url: a.scm_url.clone(),
                    labels: a.labels.clone(),
                    suggested_labels: a.suggested_labels.clone(),
                    plugins: a.plugins.clone(),
                    findings: a.findings.clone(),
                    uses_credentials: a.uses_credentials,
                    has_draft: a.draft.is_some(),
                    placeholder_image: a.placeholder_image,
                    project: None,
                }
            })
            .collect();
        Overview {
            version: scan.version.clone(),
            folders: scan.folders,
            jobs,
            nodes: scan.nodes.clone(),
            notes: scan.notes.clone(),
        }
    }

    pub fn summary(&self, scanned_at: i64) -> Summary {
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        let mut classes: BTreeMap<String, usize> = BTreeMap::new();
        let mut statuses: BTreeMap<String, usize> = BTreeMap::new();
        let mut plugins: BTreeMap<String, usize> = BTreeMap::new();
        let mut labels: BTreeMap<String, usize> = BTreeMap::new();
        let mut codes: BTreeMap<String, usize> = BTreeMap::new();
        let (mut credentials, mut secrets) = (0, 0);
        for job in &self.jobs {
            *kinds.entry(job.kind.as_str().to_owned()).or_default() += 1;
            *classes.entry(job.class.as_str().to_owned()).or_default() += 1;
            *statuses.entry(job.status.to_owned()).or_default() += 1;
            for p in &job.plugins {
                *plugins.entry(p.clone()).or_default() += 1;
            }
            for l in &job.labels {
                *labels.entry(l.clone()).or_default() += 1;
            }
            let names: BTreeSet<&str> = job
                .findings
                .iter()
                .filter(|f| f.severity >= Severity::Warn)
                .map(Finding::name)
                .collect();
            for name in names {
                *codes.entry(name.to_owned()).or_default() += 1;
            }
            credentials += usize::from(job.uses_credentials);
            secrets += usize::from(job.findings.iter().any(|f| f.name() == "possible_secret"));
        }
        if self.folders > 0 {
            kinds.insert(Kind::Folder.as_str().to_owned(), self.folders);
        }
        Summary {
            version: self.version.clone(),
            scanned_at,
            jobs: self.jobs.len(),
            kinds,
            classes,
            statuses,
            plugins: ranked(plugins, 30),
            labels: ranked(labels, 30),
            nodes: self
                .nodes
                .iter()
                .map(|n| NodeLine {
                    name: n.name.clone(),
                    labels: n.labels.clone(),
                    executors: n.executors,
                    online: n.online,
                })
                .collect(),
            jobs_with_credentials: credentials,
            jobs_with_secrets: secrets,
            top_findings: ranked(codes, 12)
                .into_iter()
                .map(|n| TopFinding {
                    code: n.name,
                    jobs: n.jobs,
                })
                .collect(),
        }
    }

    pub fn json(&self) -> String {
        #[derive(Serialize)]
        struct Job<'a> {
            path: &'a str,
            kind: &'a str,
            class: &'a str,
            status: &'a str,
            repository: &'a str,
            jenkins_labels: &'a [String],
            runner_labels: &'a [String],
            plugins: &'a [String],
            has_draft: bool,
            placeholder_image: bool,
            project: Option<&'a str>,
            findings: Vec<findings::View>,
        }
        #[derive(Serialize)]
        struct All<'a> {
            summary: Summary,
            notes: &'a [String],
            jobs: Vec<Job<'a>>,
        }
        let jobs = self
            .jobs
            .iter()
            .map(|j| Job {
                path: &j.path,
                kind: j.kind.as_str(),
                class: j.class.as_str(),
                status: j.status,
                repository: &j.scm_url,
                jenkins_labels: &j.labels,
                runner_labels: &j.suggested_labels,
                plugins: &j.plugins,
                has_draft: j.has_draft,
                placeholder_image: j.placeholder_image,
                project: j.project.as_deref(),
                findings: j.findings.iter().map(findings::view).collect(),
            })
            .collect();
        let all = All {
            summary: self.summary(0),
            notes: &self.notes,
            jobs,
        };
        serde_json::to_string_pretty(&all).unwrap_or_default()
    }

    fn headline(&self) -> String {
        let s = self.summary(0);
        let get = |m: &BTreeMap<String, usize>, k: &str| m.get(k).copied().unwrap_or(0);
        let mut out = format!("{} jobs and {} folders", s.jobs, self.folders);
        if !s.version.is_empty() {
            out.push_str(&format!(" (Jenkins {})", s.version));
        }
        out.push_str(&format!(
            ": {} ready, {} ready with notes, {} partial, {} manual.",
            get(&s.classes, "ready"),
            get(&s.classes, "ready_with_notes"),
            get(&s.classes, "partial"),
            get(&s.classes, "manual")
        ));
        out
    }

    pub fn text(&self) -> String {
        let mut out = format!("{}\n", self.headline());
        for note in &self.notes {
            out.push_str(&format!("Note: {}\n", flat(note)));
        }
        out.push('\n');
        for job in &self.jobs {
            let codes: Vec<&str> = job
                .findings
                .iter()
                .filter(|f| f.severity >= Severity::Warn)
                .map(|f| f.code.as_str())
                .collect();
            let tail = if codes.is_empty() {
                String::new()
            } else {
                format!("  [{}]", codes.join(", "))
            };
            out.push_str(&format!(
                "{:<18} {:<24} {}{tail}\n",
                job.class.label(),
                job.kind.label(),
                flat(&job.path)
            ));
        }
        out
    }

    pub fn markdown(&self) -> String {
        let s = self.summary(0);
        let mut out = String::from("# Jenkins migration report\n\n");
        out.push_str(&format!("{}\n\n", self.headline()));
        for note in &self.notes {
            out.push_str(&format!("> {}\n\n", md(note)));
        }
        out.push_str("## Jobs by type\n\n| Type | Jobs |\n|---|---|\n");
        for (k, n) in &s.kinds {
            out.push_str(&format!(
                "| {} | {n} |\n",
                Kind::parse(k).map_or_else(|| md(k), |kind| kind.label().to_owned())
            ));
        }
        out.push_str(&format!(
            "\nJobs that use Jenkins credentials: {}. Jobs with a possible secret in a script: {}.\n",
            s.jobs_with_credentials, s.jobs_with_secrets
        ));
        if !s.top_findings.is_empty() {
            out.push_str("\n## Top reasons\n\n| Reason | Jobs |\n|---|---|\n");
            for t in &s.top_findings {
                let title =
                    findings::view(&Finding::new(t.code.as_str(), Severity::Warn, "")).title;
                out.push_str(&format!("| {} (`{}`) | {} |\n", md(&title), t.code, t.jobs));
            }
        }
        if !s.plugins.is_empty() {
            out.push_str("\n## Plugins used by jobs\n\n");
            for p in s.plugins.iter().take(15) {
                out.push_str(&format!("- {}: {} jobs\n", md(&p.name), p.jobs));
            }
        }
        if !s.labels.is_empty() {
            out.push_str("\n## Node labels\n\nRegister runners with the suggested labels.\n\n");
            for l in &s.labels {
                out.push_str(&format!("- {}: {} jobs\n", md(&l.name), l.jobs));
            }
        }
        out.push_str("\n## Jobs\n\n| Job | Type | Result | Reasons |\n|---|---|---|---|\n");
        for job in &self.jobs {
            let codes: Vec<String> = job
                .findings
                .iter()
                .filter(|f| f.severity >= Severity::Warn)
                .map(|f| format!("`{}`", f.code.replace(['|', '`'], "/")))
                .collect();
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                md(&job.path),
                job.kind.label(),
                job.class.label(),
                codes.join(" ")
            ));
        }
        let mut seen = BTreeSet::new();
        out.push_str("\n## What the reasons mean\n\n");
        for job in &self.jobs {
            for f in &job.findings {
                if f.severity >= Severity::Warn && seen.insert(f.name().to_owned()) {
                    let v = findings::view(f);
                    out.push_str(&format!(
                        "- **{}** (`{}`): {} {}\n",
                        md(&v.title),
                        f.name(),
                        md(&v.explain),
                        md(&v.suggestion)
                    ));
                }
            }
        }
        out.push_str("\nJenkins never gives out the values of its credentials: create the secrets in MillGate by hand and rotate them.\n");
        out
    }

    pub fn csv(&self) -> String {
        let mut out = String::from(
            "job,type,result,status,repository,jenkins_labels,runner_labels,plugins,reasons,project\n",
        );
        for job in &self.jobs {
            let codes: Vec<&str> = job
                .findings
                .iter()
                .filter(|f| f.severity >= Severity::Warn)
                .map(|f| f.code.as_str())
                .collect();
            let row = [
                job.path.as_str(),
                job.kind.as_str(),
                job.class.as_str(),
                job.status,
                job.scm_url.as_str(),
                &job.labels.join(" "),
                &job.suggested_labels.join(" "),
                &job.plugins.join(" "),
                &codes.join(" "),
                job.project.as_deref().unwrap_or(""),
            ];
            out.push_str(&row.map(csv_cell).join(","));
            out.push('\n');
        }
        out
    }
}

/// One line: a job name is untrusted text.
fn flat(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Markdown from outside: no markup, no table breaks, no links.
fn md(text: &str) -> String {
    flat(text)
        .chars()
        .flat_map(|c| match c {
            '|' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '\\' | '#' | '!' | '~' => vec!['\\', c],
            c => vec![c],
        })
        .collect()
}

/// A spreadsheet runs a cell that starts with `=`, `+`, `-` or `@`. Quote it as text.
pub fn csv_cell(text: &str) -> String {
    let mut cell = flat(text);
    if cell.starts_with(['=', '+', '-', '@']) {
        cell.insert(0, '\'');
    }
    if cell.contains([',', '"', '\n', '\r']) || cell.starts_with('\'') {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cells_are_safe_in_a_spreadsheet() {
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(
            csv_cell("=HYPERLINK(\"http://x\")"),
            "\"'=HYPERLINK(\"\"http://x\"\")\""
        );
        assert!(csv_cell("+1").starts_with("\"'"));
        assert!(csv_cell("-2").starts_with("\"'"));
        assert!(csv_cell("@sum").starts_with("\"'"));
        assert_eq!(csv_cell("two\nlines"), "two?lines");
    }

    #[test]
    fn markdown_from_outside_has_no_markup() {
        let m = md("a|b `c` [x](http://evil) <b>\n#");
        assert!(!m.contains('\n'));
        assert!(
            m.contains("\\|") && m.contains("\\`") && m.contains("\\<") && m.contains("\\]"),
            "{m}"
        );
    }
}
