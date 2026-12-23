//! A declarative Jenkinsfile read as data, never run. The `pipeline { ... }` directives are
//! mapped to steps and findings. Anything that would need Groovy to be understood is a finding
//! that stops the conversion, not a guess.

use super::draft::Step;
use super::findings::{Finding, Severity};
use super::groovy::{self, Arg, Call, Stmt, Value};
use crate::pipeline;

/// A step as the pipeline wrote it, and the environment it was written to run in.
#[derive(Debug)]
pub struct Planned {
    pub step: Step,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub findings: Vec<Finding>,
    pub steps: Vec<Planned>,
    pub labels: Vec<String>,
    pub uses_credentials: bool,
    /// Every shell script in the pipeline, also those that did not become a step.
    pub scripts: Vec<String>,
    pub parameters: Vec<Parameter>,
    pub image: Option<String>,
    /// The address a `git url: '...'` step names.
    pub repository: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub name: String,
    pub kind: String,
    pub default: Option<String>,
}

pub enum Read {
    Declarative(Box<Outcome>),
    Scripted { labels: Vec<String> },
    Unreadable { message: String, declarative: bool },
}

/// Does the text start like a declarative pipeline, comments aside?
fn starts_declarative(source: &str) -> bool {
    source
        .lines()
        .map(str::trim)
        .find(|l| {
            !l.is_empty() && !l.starts_with("//") && !l.starts_with("/*") && !l.starts_with('*')
        })
        .is_some_and(|l| l.starts_with("pipeline"))
}

pub fn read(source: &str) -> Read {
    let stmts = match groovy::parse(source) {
        Ok(s) => s,
        Err(e) => {
            return Read::Unreadable {
                message: format!("line {}: {}", e.line, e.message),
                declarative: starts_declarative(source),
            };
        }
    };
    let at = stmts
        .iter()
        .position(|s| matches!(s, Stmt::Call(c) if c.name == "pipeline" && c.block.is_some()));
    let Some(at) = at else {
        let mut labels = Vec::new();
        node_labels(&stmts, &mut labels, 0);
        return Read::Scripted { labels };
    };
    let mut walk = Walk::default();
    let library = source.contains("@Library");
    if library {
        walk.add(Finding::new("shared_library", Severity::Fatal, ""));
    }
    for (i, stmt) in stmts.iter().enumerate() {
        // `@Library('x') _` reads as a line of code of its own: it is the library, reported above.
        let annotation = library && matches!(stmt, Stmt::Unparsed { .. });
        if i != at && !annotation {
            let what = format!("line {}, outside the pipeline block", stmt.line());
            walk.add(Finding::new("groovy_code", Severity::Fatal, what).at(stmt.line()));
        }
    }
    if let Stmt::Call(call) = &stmts[at] {
        walk.pipeline(call);
    }
    Read::Declarative(Box::new(walk.finish()))
}

fn node_labels(stmts: &[Stmt], out: &mut Vec<String>, depth: usize) {
    if depth > 40 {
        return;
    }
    for stmt in stmts {
        if let Stmt::Call(call) = stmt {
            if call.name == "node"
                && let Some(label) = call.first().and_then(Value::plain)
            {
                out.push(label.to_owned());
            }
            if let Some(block) = &call.block {
                node_labels(block, out, depth + 1);
            }
        }
    }
}

#[derive(Clone, Default)]
struct Scope {
    image: Option<String>,
    env: Vec<(String, String)>,
    timeout: Option<u64>,
    dir: Option<String>,
    stage: String,
    /// `false` inside `post`: the steps are looked at, not kept.
    keep: bool,
}

#[derive(Default)]
struct Walk {
    out: Outcome,
    global: Scope,
    /// What `options { timeout }` set for the whole pipeline.
    timeout: Option<u64>,
    named: std::collections::HashMap<String, usize>,
    /// Names of the steps seen while looking inside `post`.
    post_seen: Vec<String>,
    post_shell: bool,
    /// How many `git` and `checkout` steps were seen.
    checkouts: u32,
}

/// How much an option matters. `None`: it only tunes Jenkins' own bookkeeping or display. Any
/// option not named here may change when, how often or how safely the job runs, so it is at
/// least a warning.
fn option_severity(name: &str) -> Option<Severity> {
    match name {
        "timestamps"
        | "ansiColor"
        | "buildDiscarder"
        | "skipStagesAfterUnstable"
        | "preserveStashes"
        | "quietPeriod"
        | "durabilityHint"
        | "disableResume" => None,
        // A lock keeps two deploys from running at once: without it they can.
        "lock" => Some(Severity::Blocker),
        _ => Some(Severity::Warn),
    }
}

const WINDOWS: &[&str] = &["bat", "powershell"];
const NOTIFY: &[&str] = &[
    "mail",
    "emailext",
    "slackSend",
    "office365ConnectorSend",
    "hipchatSend",
    "telegramSend",
    "msTeamsSend",
    "discordSend",
    "mattermostSend",
];
const REPORTS: &[&str] = &[
    "junit",
    "publishHTML",
    "recordIssues",
    "jacoco",
    "cobertura",
    "publishCoverage",
    "xunit",
    "allure",
    "perfReport",
    "archiveJUnit",
];
const IGNORED: &[&str] = &[
    "stash",
    "unstash",
    "cleanWs",
    "deleteDir",
    "echo",
    "println",
    "milestone",
    "fingerprint",
    "step",
    "ansiColor",
    "timestamps",
    "sleep",
];

impl Walk {
    fn add(&mut self, finding: Finding) {
        let same = |f: &Finding| {
            f.code == finding.code && f.detail == finding.detail && f.line == finding.line
        };
        if !self.out.findings.iter().any(same) {
            self.out.findings.push(finding);
        }
    }

    fn finish(mut self) -> Outcome {
        if self.out.steps.is_empty()
            && !self
                .out
                .findings
                .iter()
                .any(|f| f.severity == Severity::Fatal)
        {
            self.add(Finding::new("no_steps", Severity::Fatal, ""));
        }
        self.out
    }

    fn pipeline(&mut self, call: &Call) {
        let Some(body) = &call.block else { return };
        self.global.keep = true;
        // Order matters: the agent and environment are in force when the stages are read.
        for pass in 0..2 {
            for stmt in body {
                let Stmt::Call(c) = stmt else {
                    if pass == 0 {
                        self.groovy(stmt.line(), "a statement in the pipeline block");
                    }
                    continue;
                };
                let early = matches!(
                    c.name.as_str(),
                    "agent"
                        | "environment"
                        | "options"
                        | "parameters"
                        | "triggers"
                        | "tools"
                        | "libraries"
                );
                if (pass == 0) != early {
                    continue;
                }
                match c.name.as_str() {
                    "agent" => self.agent(c, true),
                    "environment" => {
                        let mut scope = self.global.clone();
                        self.environment(c, &mut scope);
                        self.global = scope;
                    }
                    "options" => self.options(c),
                    "parameters" => self.parameters(c),
                    "triggers" => self.triggers(c),
                    "tools" => {
                        let tools = c.block.iter().flatten().filter_map(|s| match s {
                            Stmt::Call(t) => Some(t.name.clone()),
                            _ => None,
                        });
                        let list = tools.collect::<Vec<_>>().join(", ");
                        self.add(Finding::new("tools_block", Severity::Warn, list));
                    }
                    "stages" => {
                        let scope = self.global.clone();
                        self.stages(c.block.as_deref().unwrap_or_default(), &scope, "");
                    }
                    "post" => self.post(c),
                    "libraries" => self.add(Finding::new("shared_library", Severity::Fatal, "")),
                    other => self.add(Finding::new(
                        format!("unsupported_directive:{other}"),
                        Severity::Blocker,
                        "",
                    )),
                }
            }
        }
        // The pipeline-wide timeout applies to every step that has none of its own.
        if let Some(secs) = self.timeout {
            let mut mapped = false;
            for planned in &mut self.out.steps {
                if planned.step.timeout_secs.is_none() {
                    planned.step.timeout_secs = Some(secs);
                    mapped = true;
                }
            }
            if mapped {
                self.add(Finding::new(
                    "timeout_mapped",
                    Severity::Warn,
                    format!("{} minutes for each step", secs / 60),
                ));
            }
        }
        self.out.image = self.global.image.clone();
    }

    fn groovy(&mut self, line: u32, what: &str) {
        self.add(
            Finding::new(
                "groovy_code",
                Severity::Fatal,
                format!("line {line}: {what}"),
            )
            .at(line),
        );
    }

    fn agent(&mut self, call: &Call, global: bool) {
        self.agent_scope(call, global, None);
    }

    fn agent_scope(&mut self, call: &Call, global: bool, scope: Option<&mut Scope>) {
        let mut image: Option<String> = None;
        let label = |w: &mut Walk, text: &str| {
            w.out.labels.push(text.to_owned());
        };
        match (&call.first(), &call.block) {
            (Some(Value::Word(w)), None) if w == "any" || w == "none" => {}
            (_, Some(block)) => {
                for stmt in block {
                    let Stmt::Call(c) = stmt else {
                        self.groovy(stmt.line(), "an agent setting");
                        continue;
                    };
                    match c.name.as_str() {
                        "label" => match c.first().and_then(Value::plain) {
                            Some(l) => label(self, l),
                            None => self.groovy(c.line, "a label that is computed"),
                        },
                        "node" => {
                            for s in c.block.iter().flatten() {
                                if let Stmt::Call(n) = s
                                    && n.name == "label"
                                    && let Some(l) = n.first().and_then(Value::plain)
                                {
                                    label(self, l);
                                }
                            }
                        }
                        "docker" => {
                            if let Some(name) = c.first().and_then(Value::plain) {
                                image = Some(name.to_owned());
                            }
                            for s in c.block.iter().flatten() {
                                let Stmt::Call(d) = s else { continue };
                                match d.name.as_str() {
                                    "image" => match d.first().and_then(Value::plain) {
                                        Some(name) => image = Some(name.to_owned()),
                                        None => {
                                            self.groovy(d.line, "an image name that is computed")
                                        }
                                    },
                                    "args" => self.add(Finding::new(
                                        "docker_agent_args",
                                        Severity::Blocker,
                                        d.first()
                                            .and_then(Value::plain)
                                            .unwrap_or("computed")
                                            .to_owned(),
                                    )),
                                    "label" => {
                                        if let Some(l) = d.first().and_then(Value::plain) {
                                            label(self, l);
                                        }
                                    }
                                    "registryUrl"
                                    | "registryCredentialsId"
                                    | "alwaysPull"
                                    | "reuseNode" => {}
                                    other => self.add(Finding::new(
                                        format!("unsupported_directive:docker.{other}"),
                                        Severity::Blocker,
                                        "",
                                    )),
                                }
                            }
                        }
                        "dockerfile" => self.add(Finding::new(
                            "docker_agent_dockerfile",
                            Severity::Blocker,
                            "",
                        )),
                        other => self.add(Finding::new(
                            format!("unsupported_agent:{other}"),
                            Severity::Fatal,
                            "",
                        )),
                    }
                }
            }
            (Some(Value::Word(w)), None) => self.add(Finding::new(
                format!("unsupported_agent:{w}"),
                Severity::Fatal,
                "",
            )),
            _ => self.groovy(call.line, "an agent that is computed"),
        }
        if let Some(name) = image {
            if pipeline::valid_image(&name) {
                match scope {
                    Some(scope) => scope.image = Some(name),
                    None if global => self.global.image = Some(name),
                    None => {}
                }
            } else {
                self.add(Finding::new("image_not_valid", Severity::Warn, name));
            }
        }
    }

    fn environment(&mut self, call: &Call, scope: &mut Scope) {
        for stmt in call.block.iter().flatten() {
            let Stmt::Assign { name, value, line } = stmt else {
                self.groovy(stmt.line(), "an environment entry");
                continue;
            };
            match value {
                Value::Str {
                    value: text,
                    interpolated: false,
                } => {
                    if valid_env_name(name) && !text.contains('\0') {
                        scope.env.push((name.clone(), text.clone()));
                    } else {
                        self.add(Finding::new(
                            format!("env_name_invalid:{name}"),
                            Severity::Blocker,
                            "",
                        ));
                    }
                }
                Value::Call(c) if c.name == "credentials" => {
                    self.out.uses_credentials = true;
                    self.add(Finding::new(
                        "credentials_binding:environment",
                        Severity::Blocker,
                        format!(
                            "{name} comes from the credential {}",
                            c.first().and_then(Value::plain).unwrap_or("?")
                        ),
                    ));
                }
                _ => self.add(
                    Finding::new(
                        format!("environment_interpolated:{name}"),
                        Severity::Blocker,
                        "",
                    )
                    .at(*line),
                ),
            }
        }
    }

    fn options(&mut self, call: &Call) {
        for stmt in call.block.iter().flatten() {
            let Stmt::Call(c) = stmt else {
                self.groovy(stmt.line(), "an option");
                continue;
            };
            match c.name.as_str() {
                "timeout" => {
                    if c.named("activity").is_some() {
                        self.add(Finding::new(
                            "options_unmapped:timeout_activity",
                            Severity::Warn,
                            "",
                        ));
                    } else {
                        let found = self.seconds(c);
                        self.timeout = found;
                    }
                }
                "retry" => self.add(Finding::new(
                    "retry_not_supported_yet",
                    Severity::Warn,
                    "the whole pipeline",
                )),
                other => {
                    if let Some(severity) = option_severity(other) {
                        self.add(Finding::new(
                            format!("options_unmapped:{other}"),
                            severity,
                            "",
                        ));
                    }
                }
            }
        }
    }

    /// `timeout(time: 30, unit: 'MINUTES')` as seconds, when it fits a step.
    fn seconds(&mut self, call: &Call) -> Option<u64> {
        let number = match call.arg("time") {
            Some(Value::Num(n)) => n.parse::<u64>().ok(),
            _ => None,
        };
        let unit = match call.named("unit") {
            None => Some(60),
            Some(Value::Str {
                value,
                interpolated: false,
            }) => unit_seconds(value),
            Some(Value::Word(w)) => unit_seconds(w.rsplit('.').next().unwrap_or("")),
            Some(_) => None,
        };
        let (Some(n), Some(unit)) = (number, unit) else {
            self.groovy(call.line, "a timeout that is computed");
            return None;
        };
        let secs = n.saturating_mul(unit);
        if secs == 0 {
            return None;
        }
        if secs > pipeline::DEFAULT_MAX_TIMEOUT {
            self.add(Finding::new(
                "timeout_exceeds_limit",
                Severity::Warn,
                format!("{} minutes", secs / 60),
            ));
            return None;
        }
        Some(secs)
    }

    fn parameters(&mut self, call: &Call) {
        let mut names = Vec::new();
        for stmt in call.block.iter().flatten() {
            let Stmt::Call(c) = stmt else { continue };
            let Some(name) = c.named("name").and_then(Value::plain) else {
                self.groovy(c.line, "a parameter without a plain name");
                continue;
            };
            let default = match c.named("defaultValue") {
                Some(Value::Str {
                    value,
                    interpolated: false,
                }) => Some(value.clone()),
                Some(Value::Word(w)) if w == "true" || w == "false" => Some(w.clone()),
                Some(Value::Num(n)) => Some(n.clone()),
                _ => None,
            };
            let default = if c.name == "choice" {
                match c.named("choices") {
                    Some(Value::List(items)) => items
                        .first()
                        .and_then(|a| a.value.plain())
                        .map(str::to_owned),
                    Some(Value::Str {
                        value,
                        interpolated: false,
                    }) => value.lines().next().map(str::to_owned),
                    _ => None,
                }
            } else {
                default
            };
            let kind = match c.name.as_str() {
                "booleanParam" => "boolean",
                "string" => "string",
                "text" => "text",
                "choice" => "choice",
                "password" => "password",
                other => other,
            };
            names.push(format!("{name} ({kind})"));
            self.out.parameters.push(Parameter {
                name: name.to_owned(),
                kind: kind.to_owned(),
                default,
            });
        }
        self.parameter_exports();
        if !names.is_empty() {
            self.add(Finding::new(
                "parameters_not_supported_yet",
                Severity::Blocker,
                names.join(", "),
            ));
        }
    }

    fn parameter_exports(&mut self) {
        let params: Vec<(String, String)> = self
            .out
            .parameters
            .iter()
            .filter(|p| {
                matches!(p.kind.as_str(), "string" | "text" | "boolean" | "choice")
                    && valid_env_name(&p.name)
            })
            .filter_map(|p| p.default.clone().map(|d| (p.name.clone(), d)))
            .collect();
        self.global
            .env
            .retain(|(n, _)| !params.iter().any(|(p, _)| p == n));
        let mut all = params;
        all.append(&mut self.global.env);
        self.global.env = all;
    }

    fn triggers(&mut self, call: &Call) {
        let mut cron = Vec::new();
        for stmt in call.block.iter().flatten() {
            let Stmt::Call(c) = stmt else { continue };
            let spec = c.first().and_then(Value::plain).unwrap_or("").to_owned();
            match c.name.as_str() {
                "pollSCM" => self.add(Finding::new("scm_poll_builtin", Severity::Warn, spec)),
                "githubPush" => {
                    self.add(Finding::new("github_webhook_trigger", Severity::Warn, ""))
                }
                "cron" => cron.push(spec),
                "upstream" => {
                    let from = c
                        .named("upstreamProjects")
                        .and_then(Value::plain)
                        .unwrap_or("other jobs")
                        .to_owned();
                    self.add(Finding::new("upstream_trigger", Severity::Blocker, from));
                }
                other => self.add(Finding::new(
                    format!("unsupported_trigger:{other}"),
                    Severity::Warn,
                    "",
                )),
            }
        }
        // Always a blocker: a schedule that never fires is a job that silently stops running.
        if !cron.is_empty() {
            self.add(Finding::new(
                "cron_trigger_not_supported_yet",
                Severity::Blocker,
                cron.join("; "),
            ));
        }
    }

    fn post(&mut self, call: &Call) {
        let mut scope = self.global.clone();
        scope.keep = false;
        let before = self.out.steps.len();
        self.post_seen.clear();
        self.post_shell = false;
        let mut parts = Vec::new();
        for stmt in call.block.iter().flatten() {
            let Stmt::Call(condition) = stmt else {
                continue;
            };
            self.post_seen.clear();
            self.steps(condition.block.as_deref().unwrap_or_default(), &scope);
            parts.push(format!("{}: {}", condition.name, self.post_seen.join(", ")));
        }
        self.out.steps.truncate(before);
        if !parts.is_empty() {
            let severity = if self.post_shell {
                Severity::Blocker
            } else {
                Severity::Warn
            };
            self.add(Finding::new("post_actions", severity, parts.join("; ")));
        }
    }

    fn stages(&mut self, stmts: &[Stmt], scope: &Scope, prefix: &str) {
        for stmt in stmts {
            match stmt {
                Stmt::Call(c) if c.name == "stage" => self.stage(c, scope, prefix),
                other => self.groovy(other.line(), "a statement between stages"),
            }
        }
    }

    fn stage(&mut self, call: &Call, outer: &Scope, prefix: &str) {
        let name = call.first().and_then(Value::plain).unwrap_or("stage");
        let full = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix} / {name}")
        };
        let mut scope = outer.clone();
        scope.stage = full.clone();
        let body = call.block.as_deref().unwrap_or_default();
        // Settings first, then what runs.
        for stmt in body {
            let Stmt::Call(c) = stmt else { continue };
            match c.name.as_str() {
                "agent" => self.agent_scope(c, false, Some(&mut scope)),
                "environment" => self.environment(c, &mut scope),
                "options" => {
                    for o in c.block.iter().flatten() {
                        if let Stmt::Call(opt) = o
                            && opt.name == "timeout"
                        {
                            scope.timeout = self.seconds(opt);
                        } else if let Stmt::Call(opt) = o
                            && let Some(severity) = option_severity(&opt.name)
                        {
                            self.add(Finding::new(
                                format!("options_unmapped:{}", opt.name),
                                severity,
                                "",
                            ));
                        }
                    }
                }
                "when" => self.when(c),
                "tools" => self.add(Finding::new("tools_block", Severity::Warn, name.to_owned())),
                "input" => self.add(Finding::new(
                    "input_step",
                    Severity::Blocker,
                    c.named("message")
                        .and_then(Value::plain)
                        .unwrap_or("")
                        .to_owned(),
                )),
                "failFast" => {}
                _ => {}
            }
        }
        for stmt in body {
            let Stmt::Call(c) = stmt else {
                self.groovy(stmt.line(), "a statement in a stage");
                continue;
            };
            match c.name.as_str() {
                "steps" => self.steps(c.block.as_deref().unwrap_or_default(), &scope),
                "stages" => self.stages(c.block.as_deref().unwrap_or_default(), &scope, &full),
                "parallel" => {
                    let names: Vec<String> = c
                        .block
                        .iter()
                        .flatten()
                        .filter_map(|s| match s {
                            Stmt::Call(k) if k.name == "stage" => {
                                k.first().and_then(Value::plain).map(str::to_owned)
                            }
                            _ => None,
                        })
                        .collect();
                    self.add(Finding::new(
                        "parallel_stages",
                        Severity::Warn,
                        names.join(", "),
                    ));
                    self.stages(c.block.as_deref().unwrap_or_default(), &scope, &full);
                }
                "post" => self.post(c),
                "matrix" => self.add(Finding::new(
                    "unsupported_directive:matrix",
                    Severity::Fatal,
                    "",
                )),
                "agent" | "environment" | "options" | "when" | "tools" | "input" | "failFast" => {}
                other => self.add(Finding::new(
                    format!("unsupported_directive:{other}"),
                    Severity::Blocker,
                    "",
                )),
            }
        }
    }

    fn when(&mut self, call: &Call) {
        let mut parts = Vec::new();
        for stmt in call.block.iter().flatten() {
            if let Stmt::Call(c) = stmt {
                let arg = c.first().and_then(Value::plain).unwrap_or("");
                parts.push(if arg.is_empty() {
                    c.name.clone()
                } else {
                    format!("{} {arg}", c.name)
                });
            }
        }
        self.add(
            Finding::new("when_condition", Severity::Blocker, parts.join(" and ")).at(call.line),
        );
    }

    fn steps(&mut self, stmts: &[Stmt], scope: &Scope) {
        for stmt in stmts {
            let Stmt::Call(c) = stmt else {
                self.groovy(stmt.line(), "Groovy statement");
                continue;
            };
            self.step(c, scope);
        }
    }

    fn step(&mut self, c: &Call, scope: &Scope) {
        let name = c.name.as_str();
        if !scope.keep {
            self.post_seen.push(name.to_owned());
            // Reporting and tidying are small losses. Any other step may deploy, push or call out.
            let small = NOTIFY.contains(&name)
                || REPORTS.contains(&name)
                || IGNORED.contains(&name)
                || matches!(
                    name,
                    "archiveArtifacts"
                        | "script"
                        | "timeout"
                        | "retry"
                        | "dir"
                        | "withEnv"
                        | "withCredentials"
                );
            if !small {
                self.post_shell = true;
            }
        }
        match name {
            "sh" => self.shell(c, scope),
            n if WINDOWS.contains(&n) => {
                self.add(Finding::new(format!("windows_batch:{n}"), Severity::Fatal, "").at(c.line))
            }
            n if NOTIFY.contains(&n) => self.add(Finding::new(
                "notification_step",
                Severity::Warn,
                n.to_owned(),
            )),
            n if REPORTS.contains(&n) => self.add(Finding::new(
                "test_reports_not_supported",
                Severity::Warn,
                n.to_owned(),
            )),
            "archiveArtifacts" => {
                let what = c
                    .arg("artifacts")
                    .and_then(Value::plain)
                    .unwrap_or("files")
                    .to_owned();
                self.add(Finding::new(
                    "artifacts_not_supported_yet",
                    Severity::Warn,
                    what,
                ));
            }
            "checkout" | "git" => self.checkout(c, scope),
            "def" | "if" | "else" | "for" | "while" | "try" | "catch" | "finally" | "return"
            | "switch" | "throw" | "new" | "import" | "class" | "final" | "assert" => {
                self.groovy(c.line, "Groovy code");
            }
            "input" => self.add(Finding::new(
                "input_step",
                Severity::Blocker,
                c.named("message")
                    .and_then(Value::plain)
                    .unwrap_or("")
                    .to_owned(),
            )),
            "build" => self.add(Finding::new(
                "downstream_trigger",
                Severity::Blocker,
                c.named("job")
                    .and_then(Value::plain)
                    .unwrap_or("a job")
                    .to_owned(),
            )),
            "retry" => {
                self.add(Finding::new(
                    "retry_not_supported_yet",
                    Severity::Warn,
                    "a step",
                ));
                self.steps(c.block.as_deref().unwrap_or_default(), scope);
            }
            "script" => self.steps(c.block.as_deref().unwrap_or_default(), scope),
            "timeout" => {
                let mut inner = scope.clone();
                inner.timeout = self.seconds(c);
                self.steps(c.block.as_deref().unwrap_or_default(), &inner);
            }
            "dir" => {
                let mut inner = scope.clone();
                match c.first().and_then(Value::plain) {
                    Some(dir) if safe_dir(dir) => inner.dir = Some(dir.to_owned()),
                    _ => self.groovy(
                        c.line,
                        "a directory that is computed or outside the workspace",
                    ),
                }
                self.steps(c.block.as_deref().unwrap_or_default(), &inner);
            }
            "withEnv" => {
                let mut inner = scope.clone();
                if let Some(Value::List(items)) = c.first() {
                    for item in items {
                        match item.value.plain().and_then(|s| s.split_once('=')) {
                            Some((k, v)) if valid_env_name(k) && !v.contains('\0') => {
                                inner.env.push((k.to_owned(), v.to_owned()))
                            }
                            Some((k, _)) => self.add(Finding::new(
                                format!("env_name_invalid:{k}"),
                                Severity::Blocker,
                                "",
                            )),
                            None => self.groovy(c.line, "an environment entry that is computed"),
                        }
                    }
                } else {
                    self.groovy(c.line, "an environment list that is computed");
                }
                self.steps(c.block.as_deref().unwrap_or_default(), &inner);
            }
            "withCredentials" => {
                self.out.uses_credentials = true;
                self.credentials(c);
                self.steps(c.block.as_deref().unwrap_or_default(), scope);
            }
            // Wrappers that only decorate the log: what is inside still runs.
            "timestamps" | "ansiColor" if c.block.is_some() => {
                self.steps(c.block.as_deref().unwrap_or_default(), scope);
            }
            n if IGNORED.contains(&n) => {
                let severity = if matches!(n, "sleep" | "milestone" | "step") {
                    Severity::Warn
                } else {
                    Severity::Info
                };
                self.add(Finding::new(format!("dropped_step:{n}"), severity, ""));
            }
            "parallel" => {
                self.add(Finding::new("unsupported_step:parallel", Severity::Fatal, "").at(c.line))
            }
            other => self.add(
                Finding::new(format!("unsupported_step:{other}"), Severity::Fatal, "").at(c.line),
            ),
        }
    }

    /// `git` and `checkout`. The project's own clone happens before the first step, so one
    /// checkout of the project's repository is already done. Another, or one into a
    /// directory, is a second repository or a second state of the code.
    fn checkout(&mut self, c: &Call, scope: &Scope) {
        let name = c.name.as_str();
        self.checkouts += 1;
        if let Some(dir) = &scope.dir {
            self.add(Finding::new(
                "scm_multiple",
                Severity::Blocker,
                format!("a checkout into the directory {dir}"),
            ));
            return;
        }
        if self.checkouts > 1 {
            self.add(Finding::new(
                "scm_multiple",
                Severity::Blocker,
                "a second checkout in the pipeline",
            ));
            return;
        }
        if name == "git" {
            self.add(Finding::new("checkout_step", Severity::Info, "git step"));
            if let Some(url) = c.arg("url").and_then(Value::plain) {
                self.out.repository.get_or_insert_with(|| url.to_owned());
            }
            if let Some(branch) = c.named("branch") {
                match branch.plain() {
                    Some(b) => self.add(super::findings::branch_finding(b)),
                    None => self.groovy(c.line, "a branch that is computed"),
                }
            }
            if c.named("credentialsId").is_some() {
                self.add(Finding::new("scm_credentials", Severity::Blocker, ""));
            }
        } else if matches!(c.first(), Some(Value::Word(w)) if w == "scm") {
            self.add(Finding::new(
                "checkout_step",
                Severity::Info,
                "checkout scm",
            ));
        } else {
            // `checkout([$class: 'GitSCM', ...])`: its repository and options are not read.
            self.add(Finding::new(
                "checkout_step",
                Severity::Warn,
                "its repository and options are not read",
            ));
        }
    }

    fn credentials(&mut self, call: &Call) {
        let Some(Value::List(items)) = call.first() else {
            self.add(Finding::new(
                "credentials_binding:unknown",
                Severity::Blocker,
                "",
            ));
            return;
        };
        for Arg { value, .. } in items {
            let Value::Call(b) = value else { continue };
            let kind = match b.name.as_str() {
                "string" => "secret_text",
                "usernamePassword" | "usernameColonPassword" => "username_password",
                "file" => "secret_file",
                "sshUserPrivateKey" => "ssh_key",
                "certificate" => "certificate",
                "zip" => "zip",
                "gitUsernamePassword" => "username_password",
                other => other,
            };
            let id = b
                .named("credentialsId")
                .and_then(Value::plain)
                .unwrap_or("?");
            let variable = ["variable", "usernameVariable"]
                .iter()
                .find_map(|k| b.named(k).and_then(Value::plain))
                .unwrap_or("?");
            self.add(Finding::new(
                format!("credentials_binding:{kind}"),
                Severity::Blocker,
                format!("variable {variable} from the credential {id}"),
            ));
        }
    }

    fn shell(&mut self, c: &Call, scope: &Scope) {
        if c.named("returnStdout").is_some() || c.named("returnStatus").is_some() {
            self.add(
                Finding::new(
                    "groovy_code",
                    Severity::Fatal,
                    format!("line {}: a shell step whose result is used", c.line),
                )
                .at(c.line),
            );
            return;
        }
        let Some((script, interpolated)) = c.arg("script").and_then(Value::string) else {
            self.groovy(c.line, "a shell script that is computed");
            return;
        };
        self.out.scripts.push(script.to_owned());
        if !scope.keep {
            return;
        }
        if interpolated {
            self.add(Finding::new("groovy_interpolation", Severity::Warn, "").at(c.line));
        }
        let mut run = String::new();
        if let Some(dir) = &scope.dir {
            run.push_str(&format!("cd -- {}\n", super::draft::shell_quote(dir)));
        }
        run.push_str(script);
        let n = self.named.entry(scope.stage.clone()).or_insert(0);
        *n += 1;
        let base = if scope.stage.is_empty() {
            "step".to_owned()
        } else {
            scope.stage.clone()
        };
        let raw = if *n == 1 { base } else { format!("{base} {n}") };
        let step = Step {
            name: raw,
            image: scope.image.clone(),
            run,
            timeout_secs: scope.timeout,
        };
        self.out.steps.push(Planned {
            step,
            env: scope.env.clone(),
        });
    }
}

/// The `export` lines every step of the job starts with, later ones winning.
pub fn preamble(env: &[(String, String)]) -> String {
    if env.is_empty() {
        return String::new();
    }
    let mut out =
        String::from("# From the Jenkins environment. Move secrets to Flowgrid secrets.\n");
    for (name, value) in env {
        out.push_str(&format!(
            "export {name}={}\n",
            super::draft::shell_quote(value)
        ));
    }
    out
}

pub fn valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn unit_seconds(unit: &str) -> Option<u64> {
    match unit {
        "SECONDS" => Some(1),
        "MINUTES" => Some(60),
        "HOURS" => Some(3600),
        "DAYS" => Some(86_400),
        _ => None,
    }
}

/// A relative path that stays below the workspace.
fn safe_dir(dir: &str) -> bool {
    !dir.is_empty()
        && dir.len() <= 200
        && !dir.starts_with('/')
        && !dir
            .split('/')
            .any(|p| p == ".." || p.is_empty() && dir != ".")
        && !dir.chars().any(char::is_control)
}
