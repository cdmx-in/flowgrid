//! One Jenkins job's `config.xml` in, an honest analysis out: what kind of job it is, coded
//! findings, and a draft `.flowgrid.yml` where a faithful conversion exists. Nothing from
//! Jenkins is ever run, and nothing is guessed: a part that cannot be read is a finding.

use super::declarative::{self, Planned, Read, preamble, valid_env_name};
use super::draft::{self, Step};
use super::findings::{Class, Finding, Severity, classify};
use super::scan;
use super::xml::{self, child, flag, plugin_id, raw_of, text_of};
use crate::pipeline;
use roxmltree::Node;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Freestyle,
    DeclarativePipeline,
    ScriptedPipeline,
    /// A pipeline whose Jenkinsfile is in the repository, so not in the configuration.
    PipelineScm,
    Multibranch,
    Folder,
    Matrix,
    Other,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Freestyle => "freestyle",
            Kind::DeclarativePipeline => "declarative_pipeline",
            Kind::ScriptedPipeline => "scripted_pipeline",
            Kind::PipelineScm => "pipeline_scm",
            Kind::Multibranch => "multibranch",
            Kind::Folder => "folder",
            Kind::Matrix => "matrix",
            Kind::Other => "other",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Kind::Freestyle,
            Kind::DeclarativePipeline,
            Kind::ScriptedPipeline,
            Kind::PipelineScm,
            Kind::Multibranch,
            Kind::Folder,
            Kind::Matrix,
            Kind::Other,
        ]
        .into_iter()
        .find(|k| k.as_str() == text)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Freestyle => "Freestyle",
            Kind::DeclarativePipeline => "Declarative pipeline",
            Kind::ScriptedPipeline => "Scripted pipeline",
            Kind::PipelineScm => "Pipeline from repository",
            Kind::Multibranch => "Multibranch",
            Kind::Folder => "Folder",
            Kind::Matrix => "Matrix",
            Kind::Other => "Other",
        }
    }
}

/// What the job is, worked out from its configuration alone.
#[derive(Debug)]
pub struct Analysis {
    pub kind: Kind,
    pub findings: Vec<Finding>,
    /// The repository, only when it is a plain https address a project can clone.
    pub scm_url: String,
    /// Jenkins node labels the job asks for.
    pub labels: Vec<String>,
    /// Those as Flowgrid runner labels, which only allow `a-z 0-9 - _ .`.
    pub suggested_labels: Vec<String>,
    pub plugins: Vec<String>,
    pub disabled: bool,
    pub draft: Option<String>,
    pub placeholder_image: bool,
    /// For the preview: what the job is, in a few lines.
    pub facts: Vec<(String, String)>,
    pub uses_credentials: bool,
}

impl Analysis {
    pub fn class(&self) -> Class {
        classify(&self.findings)
    }
}

/// Plugins that only provide the job type, the checkout or the pipeline machinery, or whose
/// effect has a finding of its own. Naming them would be noise.
const PLAIN_PLUGINS: &[&str] = &[
    "git",
    "git-client",
    "github",
    "github-api",
    "github-branch-source",
    "workflow-job",
    "workflow-cps",
    "workflow-multibranch",
    "workflow-scm-step",
    "workflow-basic-steps",
    "workflow-durable-task-step",
    "workflow-api",
    "workflow-support",
    "pipeline-model-definition",
    "pipeline-model-api",
    "pipeline-model-extensions",
    "pipeline-stage-step",
    "pipeline-build-step",
    "pipeline-input-step",
    "branch-api",
    "scm-api",
    "cloudbees-folder",
    "credentials",
    "credentials-binding",
    "plain-credentials",
    "ssh-credentials",
    "timestamper",
    "build-timeout",
    "ws-cleanup",
    "ansicolor",
    "junit",
    "mailer",
    "matrix-project",
    "matrix-auth",
    "email-ext",
    "durable-task",
    "script-security",
    "docker-workflow",
    "docker-commons",
    "structs",
    "pipeline-groovy-lib",
    "pipeline-utility-steps",
];

fn short(class: &str) -> &str {
    class.rsplit(['.', '$']).next().unwrap_or(class)
}

/// A Jenkins label as a Flowgrid runner label, or `None` if it cannot be one.
pub fn runner_label(label: &str) -> Option<String> {
    let mapped: String = label
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mapped = mapped.trim_matches('-').to_owned();
    (!mapped.is_empty() && mapped.len() <= 32).then_some(mapped)
}

/// Whether a project can clone this address: https, no user name, no password.
pub fn usable_https(url: &str) -> bool {
    url.len() <= 512
        && url.bytes().all(|b| b.is_ascii_graphic())
        && url.strip_prefix("https://").is_some_and(|rest| {
            let host = rest.split('/').next().unwrap_or("");
            !host.is_empty() && !host.contains('@') && !host.starts_with('-')
        })
}

struct Work {
    path: String,
    kind: Kind,
    findings: Vec<Finding>,
    scm_url: String,
    scm_present: bool,
    clone_depth: Option<u32>,
    labels: Vec<String>,
    disabled: bool,
    steps: Vec<Planned>,
    image: Option<String>,
    timeout: Option<u64>,
    env: Vec<(String, String)>,
    scripts: Vec<String>,
    facts: Vec<(String, String)>,
    uses_credentials: bool,
    /// The job is a skeleton: the steps are in the repository.
    skeleton: bool,
    scm_triggers: bool,
}

impl Work {
    fn new(path: &str, kind: Kind) -> Self {
        Work {
            path: path.to_owned(),
            kind,
            findings: Vec::new(),
            scm_url: String::new(),
            scm_present: false,
            clone_depth: None,
            labels: Vec::new(),
            disabled: false,
            steps: Vec::new(),
            image: None,
            timeout: None,
            env: Vec::new(),
            scripts: Vec::new(),
            facts: vec![("Type".into(), kind.label().into())],
            uses_credentials: false,
            skeleton: false,
            scm_triggers: false,
        }
    }

    fn add(&mut self, finding: Finding) {
        // Past this nothing more is kept: each one is compared with all that came before it.
        if self.findings.len() >= MAX_COLLECTED {
            return;
        }
        let same = |f: &Finding| {
            f.code == finding.code && f.detail == finding.detail && f.line == finding.line
        };
        if !self.findings.iter().any(same) {
            self.findings.push(finding);
        }
    }

    fn note(&mut self, code: &str, severity: Severity, detail: &str) {
        self.add(Finding::new(code, severity, detail));
    }

    fn fact(&mut self, label: &str, value: impl Into<String>) {
        let value = super::findings::clean(&value.into());
        if !value.is_empty() && self.facts.len() < MAX_FACTS {
            self.facts.push((label.to_owned(), value));
        }
    }
}

/// A hostile Jenkins can make a job with any number of findings or facts. These are the most
/// anyone reads: the worst findings come first, so the cap drops only the least important.
const MAX_FINDINGS: usize = 200;
const MAX_FACTS: usize = 40;
/// Findings gathered before they are sorted and cut to `MAX_FINDINGS`: enough that the worst of any
/// job a person wrote is among them, few enough that comparing each with the rest stays cheap.
const MAX_COLLECTED: usize = 1000;
/// Plugins named in one job, and Jenkins labels it asks for. A job asks for a handful: a list in
/// the thousands is stored as rows and compared name by name for nothing.
const MAX_PLUGINS: usize = 1000;
const MAX_LABELS: usize = 64;

pub fn analyze(path: &str, config: &[u8]) -> Analysis {
    let mut w = Work::new(path, Kind::Other);
    let plugins = match xml::text(config).and_then(xml::parse) {
        Err(why) => {
            // The text is parsed twice only in this arm: parse takes text, not bytes.
            w.note("config_unreadable", Severity::Fatal, &why.to_string());
            Vec::new()
        }
        Ok(doc) => {
            let root = doc.root_element();
            w.kind = kind_of(root);
            w.facts[0].1 = w.kind.label().to_owned();
            w.disabled = flag(root, "disabled");
            if w.disabled {
                w.note("disabled_job", Severity::Info, "");
            }
            match w.kind {
                Kind::Freestyle => freestyle(&mut w, root),
                Kind::DeclarativePipeline | Kind::ScriptedPipeline | Kind::PipelineScm => {
                    flow(&mut w, root)
                }
                Kind::Multibranch => multibranch(&mut w, root),
                Kind::Matrix => {
                    w.note("matrix_job", Severity::Fatal, "");
                    assigned_node(&mut w, root);
                    if let Some(scm) = child(root, "scm") {
                        scm_reader(&mut w, scm);
                    }
                }
                Kind::Folder => {}
                Kind::Other => {
                    let name = short(root.tag_name().name()).to_owned();
                    w.note(&format!("unsupported_job_type:{name}"), Severity::Fatal, "");
                }
            }
            plugin_list(&doc)
        }
    };
    conclude(w, plugins)
}

fn kind_of(root: Node) -> Kind {
    match root.tag_name().name() {
        "project" => Kind::Freestyle,
        "flow-definition" => {
            let scm = child(root, "definition")
                .and_then(|d| d.attribute("class"))
                .is_some_and(|c| c.ends_with("CpsScmFlowDefinition"));
            if scm {
                Kind::PipelineScm
            } else {
                Kind::ScriptedPipeline
            }
        }
        "org.jenkinsci.plugins.workflow.multibranch.WorkflowMultiBranchProject" => {
            Kind::Multibranch
        }
        "com.cloudbees.hudson.plugins.folder.Folder" | "jenkins.branch.OrganizationFolder" => {
            Kind::Folder
        }
        "matrix-project" | "hudson.matrix.MatrixProject" => Kind::Matrix,
        _ => Kind::Other,
    }
}

fn plugin_list(doc: &roxmltree::Document<'_>) -> Vec<String> {
    let set: BTreeSet<String> = doc
        .descendants()
        .filter(|n| n.is_element())
        .filter_map(plugin_id)
        .map(str::to_owned)
        .collect();
    set.into_iter().take(MAX_PLUGINS).collect()
}

/// `assignedNode`: one label, or an expression.
fn assigned_node(w: &mut Work, root: Node) {
    if let Some(expr) = text_of(root, "assignedNode") {
        labels_from(w, expr);
    }
}

fn labels_from(w: &mut Work, expr: &str) {
    let expr = expr.trim();
    if expr.is_empty() || matches!(expr, "master" | "built-in" | "any") {
        return;
    }
    if expr.contains("||") || expr.contains('!') || expr.contains('(') || expr.contains("->") {
        w.note("node_label_expression", Severity::Warn, expr);
        return;
    }
    for label in expr.split("&&").map(|l| l.trim().trim_matches(['"', '\''])) {
        if !label.is_empty() && w.labels.len() < MAX_LABELS && !w.labels.iter().any(|l| l == label)
        {
            w.labels.push(label.to_owned());
        }
    }
}

// ----- source control -----

fn scm_reader(w: &mut Work, scm: Node) {
    let class = scm.attribute("class").unwrap_or("");
    match short(class) {
        "NullSCM" => w.note("scm_missing", Severity::Blocker, ""),
        "GitSCM" => git_scm(w, scm),
        other => w.note(&format!("scm_unsupported:{other}"), Severity::Blocker, ""),
    }
}

fn git_scm(w: &mut Work, scm: Node) {
    w.scm_present = true;
    let remotes: Vec<Node> = child(scm, "userRemoteConfigs")
        .map(|r| r.children().filter(Node::is_element).collect())
        .unwrap_or_default();
    if remotes.len() > 1 {
        w.note(
            "scm_multiple",
            Severity::Blocker,
            &format!("{} repositories", remotes.len()),
        );
    }
    if let Some(first) = remotes.first() {
        let url = text_of(*first, "url").unwrap_or("");
        let credential = text_of(*first, "credentialsId").is_some_and(|c| !c.is_empty());
        if credential {
            w.note("scm_credentials", Severity::Blocker, "");
        }
        set_source(w, url);
    } else {
        w.note("scm_missing", Severity::Blocker, "");
    }
    let branches: Vec<&str> = child(scm, "branches")
        .map(|b| children_text(b, "name"))
        .unwrap_or_default();
    match branches.as_slice() {
        [] => {}
        [one]
            if !one.contains(['*', '?', '$'])
                || one.starts_with("*/") && !one[2..].contains(['*', '?', '$']) =>
        {
            let name = one.strip_prefix("*/").unwrap_or(one);
            w.fact("Branch", name);
            w.add(super::findings::branch_finding(name));
        }
        many => {
            w.fact("Branches", many.join(", "));
            w.note(
                "scm_branch",
                Severity::Warn,
                &format!("several or patterned branches ({})", many.join(", ")),
            );
        }
    }
    for extension in child(scm, "extensions")
        .map(|e| e.children().filter(Node::is_element).collect::<Vec<_>>())
        .unwrap_or_default()
    {
        let name = short(extension.tag_name().name()).to_owned();
        match name.as_str() {
            "CloneOption" => {
                if flag(extension, "shallow") {
                    let depth = text_of(extension, "depth")
                        .and_then(|d| d.parse::<u32>().ok())
                        .unwrap_or(1);
                    w.clone_depth = Some(depth.max(1));
                }
            }
            "CleanBeforeCheckout"
            | "CleanCheckout"
            | "WipeWorkspace"
            | "PruneStaleBranch"
            | "LocalBranch"
            | "BuildChooserSetting" => {}
            _ => w.note(&format!("scm_extension:{name}"), Severity::Warn, ""),
        }
    }
}

fn children_text<'a>(node: Node<'a, '_>, name: &str) -> Vec<&'a str> {
    node.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == name)
        .map(|n| n.text().unwrap_or("").trim())
        .collect()
}

/// Takes the address when a project can clone it. Never keeps one with a password in it.
fn set_source(w: &mut Work, url: &str) {
    if !w.scm_url.is_empty() {
        return;
    }
    if usable_https(url) {
        w.scm_url = url.to_owned();
        w.fact("Repository", url);
        return;
    }
    let what = if url.is_empty() {
        "empty"
    } else if url.starts_with("https://") && url.contains('@') {
        "has a user name or password"
    } else if url.contains('$') {
        "a variable"
    } else if url.starts_with("http://") {
        "plain http"
    } else if url.starts_with("ssh://") || url.contains('@') && url.contains(':') {
        "ssh"
    } else if url.starts_with("git://") {
        "git"
    } else if url.starts_with("file:") || url.starts_with('/') {
        "a local path"
    } else {
        "not recognised"
    };
    w.note("scm_not_https", Severity::Blocker, what);
}

// ----- triggers, parameters -----

fn triggers(w: &mut Work, node: Option<Node>) {
    let mut cron = Vec::new();
    for t in node
        .into_iter()
        .flat_map(|n| n.children().filter(Node::is_element))
    {
        let name = short(t.tag_name().name()).to_owned();
        let spec = text_of(t, "spec").unwrap_or("");
        match name.as_str() {
            "SCMTrigger" => {
                w.scm_triggers = true;
                w.note("scm_poll_builtin", Severity::Warn, spec);
            }
            "GitHubPushTrigger" => {
                w.scm_triggers = true;
                w.note("github_webhook_trigger", Severity::Warn, "");
            }
            "TimerTrigger" => cron.push(spec.to_owned()),
            "ReverseBuildTrigger" => {
                let up = text_of(t, "upstreamProjects").unwrap_or("other jobs");
                w.note("upstream_trigger", Severity::Blocker, up);
            }
            other => w.note(&format!("unsupported_trigger:{other}"), Severity::Warn, ""),
        }
    }
    // Always a blocker: a schedule that never fires is a job that silently stops running.
    if !cron.is_empty() {
        w.fact("Schedule", cron.join("; "));
        w.note(
            "cron_trigger_not_supported_yet",
            Severity::Blocker,
            &cron.join("; "),
        );
    }
}

fn parameters(w: &mut Work, props: Node) {
    let Some(defs) = props
        .children()
        .filter(Node::is_element)
        .find(|p| short(p.tag_name().name()) == "ParametersDefinitionProperty")
        .and_then(|p| child(p, "parameterDefinitions"))
    else {
        return;
    };
    let mut names = Vec::new();
    for def in defs.children().filter(Node::is_element) {
        let kind = short(def.tag_name().name())
            .trim_end_matches("ParameterDefinition")
            .to_lowercase();
        let Some(name) = text_of(def, "name") else {
            continue;
        };
        names.push(format!("{name} ({kind})"));
        let default = match kind.as_str() {
            "string" | "text" | "boolean" => text_of(def, "defaultValue").map(str::to_owned),
            "choice" => child(def, "choices").and_then(|c| {
                c.descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "string")
                    .map(|n| n.text().unwrap_or("").trim().to_owned())
            }),
            _ => None,
        };
        let usable = matches!(kind.as_str(), "string" | "text" | "boolean" | "choice");
        if let (true, Some(value)) = (usable && valid_env_name(name), default)
            && !value.contains('\0')
        {
            w.env.retain(|(n, _)| n != name);
            w.env.push((name.to_owned(), value));
        }
    }
    if !names.is_empty() {
        w.fact("Parameters", names.join(", "));
        w.note(
            "parameters_not_supported_yet",
            Severity::Blocker,
            &names.join(", "),
        );
    }
}

fn other_properties(w: &mut Work, props: Node) {
    for p in props.children().filter(Node::is_element) {
        match short(p.tag_name().name()) {
            "ParametersDefinitionProperty"
            | "BuildDiscarderProperty"
            | "GithubProjectProperty"
            | "PipelineTriggersJobProperty"
            | "RebuildSettings"
            | "DurabilityHintJobProperty"
            | "DisableResumeJobProperty" => {}
            // Anything else may change how or when the job runs: a concurrency limit, a
            // throttle, a permission rule. Not knowing it is a reason to look.
            other => w.note(&format!("options_unmapped:{other}"), Severity::Warn, ""),
        }
    }
}

// ----- freestyle -----

fn freestyle(w: &mut Work, root: Node) {
    assigned_node(w, root);
    if let Some(props) = child(root, "properties") {
        parameters(w, props);
        other_properties(w, props);
    }
    match child(root, "scm") {
        Some(scm) => scm_reader(w, scm),
        None => w.note("scm_missing", Severity::Blocker, ""),
    }
    triggers(w, child(root, "triggers"));
    if text_of(root, "customWorkspace").is_some_and(|c| !c.is_empty()) {
        w.note("options_unmapped:customWorkspace", Severity::Warn, "");
    }
    if text_of(root, "jdk").is_some_and(|c| !c.is_empty()) {
        w.note("tools_block", Severity::Warn, "a JDK");
    }
    wrappers(w, child(root, "buildWrappers"));
    let mut shells = Vec::new();
    for b in child(root, "builders")
        .into_iter()
        .flat_map(|b| b.children().filter(Node::is_element))
    {
        let class = short(b.tag_name().name()).to_owned();
        match class.as_str() {
            "Shell" => shells.push(raw_of(b, "command").unwrap_or("").replace("\r\n", "\n")),
            "BatchFile" => w.note("windows_batch:BatchFile", Severity::Fatal, ""),
            "PowerShell" => w.note("windows_batch:PowerShell", Severity::Fatal, ""),
            other => w.note(&format!("unsupported_builder:{other}"), Severity::Fatal, ""),
        }
    }
    let many = shells.len() > 1;
    for (i, script) in shells.into_iter().enumerate() {
        w.scripts.push(script.clone());
        let name = if many {
            format!("Build {}", i + 1)
        } else {
            "Build".to_owned()
        };
        let step = Step {
            name,
            image: None,
            run: script,
            timeout_secs: w.timeout,
        };
        w.steps.push(Planned {
            step,
            env: Vec::new(),
        });
    }
    publishers(w, child(root, "publishers"));
}

fn wrappers(w: &mut Work, node: Option<Node>) {
    for b in node
        .into_iter()
        .flat_map(|n| n.children().filter(Node::is_element))
    {
        let class = short(b.tag_name().name()).to_owned();
        match class.as_str() {
            "BuildTimeoutWrapper" => {
                let strategy = child(b, "strategy");
                let minutes = strategy
                    .filter(|s| {
                        s.attribute("class")
                            .is_some_and(|c| c.ends_with("AbsoluteTimeOutStrategy"))
                    })
                    .and_then(|s| text_of(s, "timeoutMinutes"))
                    .and_then(|m| m.parse::<u64>().ok());
                match minutes {
                    Some(m) if m * 60 <= pipeline::DEFAULT_MAX_TIMEOUT && m > 0 => {
                        w.timeout = Some(m * 60);
                        w.fact("Timeout", format!("{m} minutes"));
                        w.note(
                            "timeout_mapped",
                            Severity::Warn,
                            &format!("{m} minutes for each step"),
                        );
                    }
                    Some(m) => w.note(
                        "timeout_exceeds_limit",
                        Severity::Warn,
                        &format!("{m} minutes"),
                    ),
                    None => w.note(
                        "unsupported_wrapper:BuildTimeoutWrapper",
                        Severity::Blocker,
                        "",
                    ),
                }
            }
            "TimestamperBuildWrapper" | "PreBuildCleanup" | "AnsiColorBuildWrapper" => {}
            "SecretBuildWrapper" => {
                w.uses_credentials = true;
                for binding in child(b, "bindings")
                    .into_iter()
                    .flat_map(|n| n.children().filter(Node::is_element))
                {
                    let kind = match short(binding.tag_name().name()) {
                        "StringBinding" => "secret_text",
                        "UsernamePasswordMultiBinding" | "UsernamePasswordBinding" => {
                            "username_password"
                        }
                        "FileBinding" => "secret_file",
                        "SSHUserPrivateKeyBinding" => "ssh_key",
                        "CertificateMultiBinding" => "certificate",
                        "ZipFileBinding" => "zip",
                        _ => "other",
                    };
                    let id = text_of(binding, "credentialsId").unwrap_or("?");
                    let var = text_of(binding, "variable")
                        .or_else(|| text_of(binding, "usernameVariable"))
                        .unwrap_or("?");
                    w.note(
                        &format!("credentials_binding:{kind}"),
                        Severity::Blocker,
                        &format!("variable {var} from the credential {id}"),
                    );
                }
            }
            other => w.note(
                &format!("unsupported_wrapper:{other}"),
                Severity::Blocker,
                "",
            ),
        }
    }
}

fn publishers(w: &mut Work, node: Option<Node>) {
    let mut listed = Vec::new();
    for p in node
        .into_iter()
        .flat_map(|n| n.children().filter(Node::is_element))
    {
        let class = short(p.tag_name().name()).to_owned();
        match class.as_str() {
            "ArtifactArchiver" => w.note(
                "artifacts_not_supported_yet",
                Severity::Warn,
                text_of(p, "artifacts").unwrap_or("files"),
            ),
            "JUnitResultArchiver" | "HtmlPublisher" | "JacocoPublisher" | "CoberturaPublisher" => {
                w.note("test_reports_not_supported", Severity::Warn, &class);
            }
            "Mailer" | "ExtendedEmailPublisher" | "SlackNotifier" => {
                w.note("notification_step", Severity::Warn, &class)
            }
            "BuildTrigger" => w.note(
                "downstream_trigger",
                Severity::Blocker,
                text_of(p, "childProjects").unwrap_or("other jobs"),
            ),
            // The workspace is fresh for every run, and fingerprints are only bookkeeping.
            "WsCleanup" | "Fingerprinter" => {}
            // Anything else may deploy, push, tag or call out: the job does less without it.
            other => listed.push(other.to_owned()),
        }
    }
    if !listed.is_empty() {
        w.note("post_actions", Severity::Blocker, &listed.join(", "));
    }
}

// ----- pipelines -----

fn flow(w: &mut Work, root: Node) {
    assigned_node(w, root);
    if let Some(props) = child(root, "properties") {
        parameters(w, props);
        other_properties(w, props);
        for p in props.children().filter(Node::is_element) {
            if short(p.tag_name().name()) == "PipelineTriggersJobProperty" {
                triggers(w, child(p, "triggers"));
            }
        }
    }
    triggers_in_root(w, root);
    let Some(def) = child(root, "definition") else {
        w.note(
            "config_unreadable",
            Severity::Fatal,
            "the job has no pipeline definition",
        );
        return;
    };
    if w.kind == Kind::PipelineScm {
        if let Some(scm) = child(def, "scm") {
            scm_reader(w, scm);
        }
        let path = text_of(def, "scriptPath").unwrap_or("Jenkinsfile");
        w.fact("Pipeline file", path);
        w.note("jenkinsfile_in_repository", Severity::Blocker, path);
        w.skeleton = true;
        return;
    }
    let Some(script) = raw_of(def, "script") else {
        w.note(
            "config_unreadable",
            Severity::Fatal,
            "the pipeline has no script",
        );
        return;
    };
    match declarative::read(script) {
        Read::Scripted { labels } => {
            w.kind = Kind::ScriptedPipeline;
            w.note("groovy_scripted", Severity::Fatal, "");
            w.scripts.push(script.to_owned());
            for l in labels {
                labels_from(w, &l);
            }
        }
        Read::Unreadable {
            message,
            declarative,
        } => {
            w.kind = if declarative {
                Kind::DeclarativePipeline
            } else {
                Kind::ScriptedPipeline
            };
            let code = if declarative {
                "groovy_unreadable"
            } else {
                "groovy_scripted"
            };
            w.note(code, Severity::Fatal, &message);
            w.scripts.push(script.to_owned());
        }
        Read::Declarative(outcome) => {
            w.kind = Kind::DeclarativePipeline;
            let o = *outcome;
            for f in o.findings {
                w.add(f);
            }
            for l in &o.labels {
                labels_from(w, l);
            }
            w.steps.extend(o.steps);
            w.image = o.image;
            match o.repository {
                Some(url) => {
                    w.scm_present = true;
                    set_source(w, &url);
                }
                // An inline pipeline has no repository of its own: if it never says which one
                // it clones, the project made from it has no source and cannot run.
                None => w.note("scm_missing", Severity::Blocker, ""),
            }
            w.uses_credentials |= o.uses_credentials;
            w.scripts.extend(o.scripts);
            if !o.parameters.is_empty() {
                let names: Vec<String> = o.parameters.iter().map(|p| p.name.clone()).collect();
                w.fact("Parameters", names.join(", "));
            }
        }
    }
    w.facts[0].1 = w.kind.label().to_owned();
}

/// Triggers of a `flow-definition` sit in its `properties`; old ones directly in `triggers`.
fn triggers_in_root(w: &mut Work, root: Node) {
    if let Some(t) = child(root, "triggers") {
        triggers(w, Some(t));
    }
}

fn multibranch(w: &mut Work, root: Node) {
    let sources: Vec<Node> = child(root, "sources")
        .and_then(|s| child(s, "data"))
        .map(|d| {
            d.children()
                .filter(Node::is_element)
                .filter_map(|b| child(b, "source"))
                .collect()
        })
        .unwrap_or_default();
    if sources.len() > 1 {
        w.note(
            "scm_multiple",
            Severity::Blocker,
            &format!("{} sources", sources.len()),
        );
    }
    match sources.first() {
        None => w.note("scm_missing", Severity::Blocker, ""),
        Some(source) => {
            w.scm_present = true;
            let class = short(source.attribute("class").unwrap_or("")).to_owned();
            if text_of(*source, "credentialsId").is_some_and(|c| !c.is_empty()) {
                w.note("scm_credentials", Severity::Blocker, "");
            }
            match class.as_str() {
                "GitSCMSource" => set_source(w, text_of(*source, "remote").unwrap_or("")),
                "GitHubSCMSource" | "BitbucketSCMSource" => {
                    let owner = text_of(*source, "repoOwner").unwrap_or("");
                    let repo = text_of(*source, "repository").unwrap_or("");
                    let api = text_of(
                        *source,
                        if class == "GitHubSCMSource" {
                            "apiUri"
                        } else {
                            "serverUrl"
                        },
                    )
                    .unwrap_or("");
                    let host = match (class.as_str(), api.trim_end_matches('/')) {
                        ("GitHubSCMSource", "" | "https://api.github.com") => {
                            Some("https://github.com".to_owned())
                        }
                        ("BitbucketSCMSource", "" | "https://bitbucket.org") => {
                            Some("https://bitbucket.org".to_owned())
                        }
                        ("GitHubSCMSource", other) => {
                            other.strip_suffix("/api/v3").map(str::to_owned)
                        }
                        _ => None,
                    };
                    let name_ok = |s: &str| {
                        !s.is_empty()
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    };
                    match host {
                        Some(host) if name_ok(owner) && name_ok(repo) => {
                            set_source(w, &format!("{host}/{owner}/{repo}"))
                        }
                        _ => w.note("scm_not_https", Severity::Blocker, "not recognised"),
                    }
                }
                other => w.note(&format!("scm_unsupported:{other}"), Severity::Blocker, ""),
            }
        }
    }
    let file = child(root, "factory")
        .and_then(|f| text_of(f, "scriptPath"))
        .unwrap_or("Jenkinsfile");
    w.fact("Pipeline file", file);
    w.note(
        "multibranch_discovery",
        Severity::Info,
        "Their pipeline file is read from each one",
    );
    w.note("jenkinsfile_in_repository", Severity::Blocker, file);
    w.skeleton = true;
}

// ----- the end of every analysis -----

fn script_problems(w: &mut Work) {
    let mut shebangs = Vec::new();
    for script in &w.scripts {
        if let Some(line) = script.lines().next().filter(|l| l.starts_with("#!")) {
            // Only these run the way Flowgrid runs a step: `sh -e`. A plain `#!/bin/sh` ran
            // without -e in Jenkins, and goes on after a failing command.
            let plain = matches!(
                line.trim_end(),
                "#!/bin/sh -e" | "#!/bin/sh -xe" | "#!/bin/sh -ex"
            );
            if !plain {
                shebangs.push(line.chars().take(60).collect::<String>());
            }
        }
    }
    for line in shebangs {
        w.note("shebang_ignored", Severity::Warn, &line);
    }
}

fn skeleton_step() -> Step {
    Step {
        name: "Write the pipeline".to_owned(),
        image: None,
        run: "echo 'Replace this step with the steps of your Jenkinsfile.' >&2\nexit 1\n"
            .to_owned(),
        timeout_secs: None,
    }
}

fn fit_name(raw: &str, index: usize) -> (String, bool) {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut name = cleaned.trim().to_owned();
    while name.len() > 64 {
        name.pop();
    }
    let name = name.trim().to_owned();
    if name.is_empty() {
        return (format!("step {}", index + 1), true);
    }
    let changed = name != raw;
    (name, changed)
}

struct Drafted {
    yaml: String,
    placeholder: bool,
    runs: Vec<String>,
}

/// Later entries win, so an earlier one of the same name is dropped.
fn merged(mut base: Vec<(String, String)>, more: &[(String, String)]) -> Vec<(String, String)> {
    for (name, value) in more {
        base.retain(|(n, _)| n != name);
        base.push((name.clone(), value.clone()));
    }
    base
}

fn make_draft(w: &mut Work) -> Option<Drafted> {
    if w.skeleton {
        w.steps = vec![Planned {
            step: skeleton_step(),
            env: Vec::new(),
        }];
    }
    if w.steps.is_empty() {
        if !w.findings.iter().any(|f| f.severity == Severity::Fatal) {
            w.note("no_steps", Severity::Fatal, "");
        }
        return None;
    }
    if w.findings.iter().any(|f| f.severity == Severity::Fatal) {
        return None;
    }
    if w.steps.len() > pipeline::MAX_STEPS {
        w.note("too_many_steps", Severity::Fatal, "");
        return None;
    }
    let mut steps = Vec::new();
    let mut renamed = Vec::new();
    // Variables Jenkins sets for every build and Flowgrid does not: name, the Flowgrid name
    // that is closest, and whether any script decides something by it.
    let mut variables: std::collections::BTreeMap<&'static str, (&'static str, bool)> =
        Default::default();
    for (i, planned) in std::mem::take(&mut w.steps).into_iter().enumerate() {
        let step = planned.step;
        let (name, changed) = fit_name(&step.name, i);
        if changed {
            renamed.push(step.name.chars().take(40).collect::<String>());
        }
        let env = merged(w.env.clone(), &planned.env);
        let run = format!("{}{}", preamble(&env), step.run);
        if run.len() > 16 * 1024 || run.trim().is_empty() || run.contains('\0') {
            w.note(
                "script_too_large",
                Severity::Fatal,
                &format!("step {}", i + 1),
            );
            return None;
        }
        for (name, mapped, conditional) in scan::jenkins_variables(&run) {
            let entry = variables.entry(name).or_insert((mapped, false));
            entry.1 |= conditional;
        }
        let image = step.image.or_else(|| w.image.clone());
        steps.push(Step {
            name,
            image,
            run,
            timeout_secs: step.timeout_secs,
        });
    }
    if !renamed.is_empty() {
        w.note("step_name_adjusted", Severity::Info, &renamed.join(", "));
    }
    if !variables.is_empty() {
        let severity = if variables.values().any(|(_, conditional)| *conditional) {
            Severity::Blocker
        } else {
            Severity::Warn
        };
        let list: Vec<String> = variables
            .iter()
            .map(|(name, (mapped, _))| {
                if mapped.is_empty() {
                    (*name).to_owned()
                } else {
                    format!("{name} (closest: {mapped})")
                }
            })
            .collect();
        w.note("jenkins_variable", severity, &list.join(", "));
    }
    if steps.iter().any(|s| s.image.is_none()) {
        w.note("image_required", Severity::Warn, "");
    }
    let depth = w.clone_depth.unwrap_or(if w.scm_present { 0 } else { 1 });
    match draft::render(&w.path, depth, None, &steps) {
        Ok(r) => Some(Drafted {
            yaml: r.yaml,
            placeholder: r.placeholder_image,
            runs: steps.into_iter().map(|s| s.run).collect(),
        }),
        Err(_) => {
            let size: usize = steps.iter().map(|s| s.run.len()).sum();
            w.note(
                if size > 40_000 {
                    "script_too_large"
                } else {
                    "draft_not_faithful"
                },
                Severity::Fatal,
                "",
            );
            None
        }
    }
}

/// The draft with every secret that `scan` finds replaced by a placeholder, and nothing else
/// changed: the same steps, read back by the strict parser. `None` when that cannot be done,
/// because a draft that may hold a secret is not kept at all.
fn without_secrets(yaml: &str) -> Option<String> {
    let limit = pipeline::DEFAULT_MAX_TIMEOUT;
    let before = pipeline::parse(yaml.as_bytes(), limit).ok()?;
    let clean = scan::redact(yaml);
    let after = pipeline::parse(clean.as_bytes(), limit).ok()?;
    let same = before.steps.len() == after.steps.len()
        && before.steps.iter().zip(&after.steps).all(|(a, b)| {
            a.name == b.name && a.image == b.image && a.timeout_secs == b.timeout_secs
        });
    (same && scan::scan(&clean).is_empty()).then_some(clean)
}

fn conclude(mut w: Work, plugins: Vec<String>) -> Analysis {
    script_problems(&mut w);
    let labels = std::mem::take(&mut w.labels);
    let mut suggested = Vec::new();
    for label in &labels {
        match runner_label(label) {
            Some(s) => {
                w.note(&format!("node_label:{label}"), Severity::Info, &s);
                suggested.push(s);
            }
            None => w.note("node_label_expression", Severity::Warn, label),
        }
    }
    suggested.sort();
    suggested.dedup();
    if !labels.is_empty() {
        w.fact("Jenkins labels", labels.join(", "));
    }
    for id in &plugins {
        if !PLAIN_PLUGINS.contains(&id.as_str()) {
            w.note(&format!("unsupported_plugin:{id}"), Severity::Warn, "");
        }
    }
    let drafted = if w.kind == Kind::Folder {
        None
    } else {
        make_draft(&mut w)
    };
    // Secrets. In the draft the line is the draft's own. A script that did not become a step
    // is scanned on its own, and its line is the script's.
    let mut hits: Vec<(Option<u32>, scan::Hit, bool)> = Vec::new();
    match &drafted {
        Some(d) => {
            hits.extend(
                scan::scan(&d.yaml)
                    .into_iter()
                    .map(|h| (Some(h.line), h, false)),
            );
            for script in w
                .scripts
                .iter()
                .filter(|s| !d.runs.iter().any(|r| r.contains(s.as_str())))
            {
                hits.extend(scan::scan(script).into_iter().map(|h| (None, h, true)));
            }
        }
        None => {
            for script in &w.scripts {
                hits.extend(scan::scan(script).into_iter().map(|h| (None, h, true)));
            }
        }
    }
    // The draft leaves here without a secret in it: the findings below say where each was.
    let in_draft = hits.iter().any(|(_, _, in_script)| !in_script);
    let drafted = drafted.and_then(|mut d| {
        if in_draft {
            d.yaml = without_secrets(&d.yaml)?;
        }
        Some(d)
    });
    if in_draft && drafted.is_none() {
        w.note("draft_not_faithful", Severity::Fatal, "");
    }
    for (line, hit, in_script) in hits {
        let detail = if in_script {
            format!("{}, line {} of a script", hit.kind, hit.line)
        } else {
            hit.kind.to_owned()
        };
        let mut finding = Finding::new("possible_secret", Severity::Blocker, detail);
        finding.line = line;
        finding.preview = Some(hit.preview);
        w.add(finding);
    }
    w.findings.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.code.cmp(&b.code))
    });
    if w.findings.len() > MAX_FINDINGS {
        let dropped = w.findings.len() - (MAX_FINDINGS - 1);
        w.findings.truncate(MAX_FINDINGS - 1);
        w.findings.push(Finding::new(
            "more_findings",
            Severity::Info,
            dropped.to_string(),
        ));
    }
    if let Some(d) = &drafted {
        w.fact("Steps", d.runs.len().to_string());
    }
    let (draft, placeholder_image) = match drafted {
        Some(d) => (Some(d.yaml), d.placeholder),
        None => (None, false),
    };
    Analysis {
        kind: w.kind,
        findings: w.findings,
        scm_url: w.scm_url,
        labels,
        suggested_labels: suggested,
        plugins,
        disabled: w.disabled,
        draft,
        placeholder_image,
        facts: w.facts,
        uses_credentials: w.uses_credentials,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(first_name: &str, first_run: &str) -> String {
        format!(
            "clone: {{ depth: 1 }}\nsteps:\n  - name: \"{first_name}\"\n    image: \"alpine:3\"\n    run: |\n      {first_run}\n  - name: \"second\"\n    image: \"alpine:3\"\n    run: |\n      echo second\n"
        )
    }

    #[test]
    fn a_draft_is_kept_only_when_the_secret_can_be_taken_out_and_nothing_else_changes() {
        // Built from parts: the text of this file is scanned for secrets too.
        let token = ["ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
        let out = without_secrets(&draft("one", &format!("export T={token}"))).expect("a draft");
        assert!(!out.contains(&token) && out.contains("export T=__REDACTED_SECRET__"));
        assert!(out.ends_with("      echo second\n"));
        // A header with no footer is not a reason to cut the rest of the draft off.
        let header = format!("echo '-----BEGIN {} PRIVATE KEY-----'", "RSA");
        let out = without_secrets(&draft("one", &header)).expect("a draft");
        let parsed = pipeline::parse(out.as_bytes(), pipeline::DEFAULT_MAX_TIMEOUT).unwrap();
        assert_eq!(parsed.steps.len(), 2);
        assert!(!out.contains("BEGIN RSA"), "{out}");
        // A secret in a name would change the step, so there is no draft at all.
        assert_eq!(without_secrets(&draft(&token, "true")), None);
        // Nothing to take out: the same text.
        let plain = draft("one", "make test");
        assert_eq!(without_secrets(&plain).as_deref(), Some(plain.as_str()));
    }
}
