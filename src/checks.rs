//! What an editor is told beyond the parser's one error: where each step is, which field is
//! wrong, and warnings. Warnings never block a save or a run. The text is hostile input: every
//! pass is linear, the warnings are capped, and a message carries no text from the file except
//! variable names.

use crate::jenkins::{draft::PLACEHOLDER_IMAGE, scan};
use crate::pipeline;
use granit_parser::{Event, Parser, ScalarStyle, StructureStyle};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

pub const MAX_WARNINGS: usize = 50;

#[derive(Serialize, Debug, PartialEq)]
pub struct Problem {
    pub line: u64,
    pub message: String,
    /// Counted from 0.
    pub step: Option<usize>,
    pub field: Option<&'static str>,
}

/// A step as far as the file says it, also when a field of it is wrong.
#[derive(Serialize, Debug, PartialEq)]
pub struct Step {
    pub name: String,
    pub image: String,
    pub timeout_secs: Option<u64>,
    pub run: String,
    pub stage: String,
    pub on_failure: String,
    pub uses: String,
    pub with: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "pipeline::When::is_empty")]
    pub when: pipeline::When,
    /// `when` is written in a way an editor cannot hold: not only the known keys, each with a
    /// text or a list of texts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub when_odd: bool,
    pub secrets: Vec<String>,
    pub artifacts: Vec<String>,
    /// First and last line of the step's list item, counted from 1.
    pub line: u64,
    pub end_line: u64,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Warning {
    /// Counted from 0.
    pub step: Option<usize>,
    pub field: Option<&'static str>,
    pub line: Option<u64>,
    pub code: &'static str,
    pub message: String,
}

#[derive(Serialize, Debug)]
pub struct Checked {
    pub problem: Option<Problem>,
    pub steps: Vec<Step>,
    pub warnings: Vec<Warning>,
}

pub fn check(source: &str, max_timeout: u64) -> Checked {
    checked(source, max_timeout, false)
}

/// [`check`] for the pipeline of a project added by URL: all its runs are started by hand, which
/// is told apart in what is said about `when`.
pub fn check_url(source: &str, max_timeout: u64) -> Checked {
    checked(source, max_timeout, true)
}

fn checked(source: &str, max_timeout: u64, by_hand: bool) -> Checked {
    let parsed = pipeline::parse(source.as_bytes(), max_timeout);
    // Only text the parser's first pass takes is read again: size capped, no aliases, shallow.
    let found = if source.len() <= pipeline::MAX_BYTES && pipeline::strict(source).is_ok() {
        outline(source)
    } else {
        Vec::new()
    };
    let problem = parsed.err().map(|e| {
        let mut problem = Problem {
            line: e.line,
            message: e.message,
            step: e.step,
            field: e.field,
        };
        if problem.step.is_none() {
            locate(&mut problem, &found);
        }
        problem
    });
    let warnings = warnings(&found, by_hand);
    Checked {
        problem,
        steps: found.into_iter().map(|f| f.step).collect(),
        warnings,
    }
}

/// Which step and field an error of the YAML reader is about.
fn locate(problem: &mut Problem, found: &[Found]) {
    const REQUIRED: [&str; 3] = ["name", "image", "run"];
    for field in REQUIRED {
        if problem.message.contains("missing field") && problem.message.contains(field) {
            problem.step = found.iter().position(|f| !f.fields.contains_key(field));
            problem.field = problem.step.map(|_| field);
            return;
        }
    }
    let line = problem.line;
    let Some(at) = found
        .iter()
        .position(|f| (f.step.line..=f.step.end_line).contains(&line))
    else {
        return;
    };
    problem.step = Some(at);
    problem.field = found[at]
        .fields
        .iter()
        .find(|(_, span)| (span.0..=span.1).contains(&line))
        .map(|(name, _)| *name);
}

// ----- the file as a tree with positions -----

struct Node {
    line: usize,
    col: usize,
    end_line: usize,
    body: Body,
}

enum Body {
    Scalar {
        value: String,
        literal: bool,
        quoted: bool,
    },
    Seq {
        flow: bool,
        items: Vec<Node>,
    },
    Map {
        flow: bool,
        pairs: Vec<(Node, Node)>,
    },
}

/// Only for text that passed `pipeline::strict`, which bounds the depth.
fn tree(text: &str) -> Option<Node> {
    let mut open: Vec<(Node, Option<Node>)> = Vec::new();
    for item in Parser::new_from_str(text) {
        let (event, span) = item.ok()?;
        let mut node = Node {
            line: span.start.line(),
            col: span.start.col(),
            end_line: span.end.line(),
            body: Body::Scalar {
                value: String::new(),
                literal: false,
                quoted: false,
            },
        };
        let node = match event {
            Event::Scalar { value, style, .. } => {
                // An omitted value reads as `~`: it is nothing.
                let omitted = matches!(style, ScalarStyle::Plain { implicit: true, .. });
                node.body = Body::Scalar {
                    value: if omitted {
                        String::new()
                    } else {
                        value.into_owned()
                    },
                    literal: matches!(style, ScalarStyle::Literal { .. }),
                    quoted: matches!(
                        style,
                        ScalarStyle::SingleQuoted { .. } | ScalarStyle::DoubleQuoted { .. }
                    ),
                };
                node
            }
            Event::SequenceStart { style, .. } => {
                node.body = Body::Seq {
                    flow: style == StructureStyle::Flow,
                    items: Vec::new(),
                };
                open.push((node, None));
                continue;
            }
            Event::MappingStart { style, .. } => {
                node.body = Body::Map {
                    flow: style == StructureStyle::Flow,
                    pairs: Vec::new(),
                };
                open.push((node, None));
                continue;
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                let (mut done, _) = open.pop()?;
                done.end_line = span.start.line();
                done
            }
            _ => continue,
        };
        match open.last_mut() {
            None => return Some(node),
            Some((parent, key)) => match &mut parent.body {
                Body::Seq { items, .. } => items.push(node),
                Body::Map { pairs, .. } => match key.take() {
                    None => *key = Some(node),
                    Some(name) => pairs.push((name, node)),
                },
                Body::Scalar { .. } => return None,
            },
        }
    }
    None
}

fn scalar(node: &Node) -> &str {
    match &node.body {
        Body::Scalar { value, .. } => value,
        _ => "",
    }
}

/// A map of texts, such as `with`. What is not one is left out: the parser refuses it.
fn text_map(node: &Node) -> BTreeMap<String, String> {
    let Body::Map { pairs, .. } = &node.body else {
        return BTreeMap::new();
    };
    pairs
        .iter()
        .map(|(k, v)| (scalar(k).to_owned(), scalar(v).to_owned()))
        .collect()
}

/// `when` as far as the file says it, and whether it says more than that holds.
fn read_when(node: &Node) -> (pipeline::When, bool) {
    let mut when = pipeline::When::default();
    let Body::Map { pairs, .. } = &node.body else {
        return (when, true);
    };
    let mut odd = false;
    for (key, value) in pairs {
        let list = match scalar(key) {
            "branch" => &mut when.branch,
            "tag" => &mut when.tag,
            "trigger" => &mut when.trigger,
            "paths" => &mut when.paths,
            _ => {
                odd = true;
                continue;
            }
        };
        let items = match &value.body {
            Body::Seq { items, .. } => items.as_slice(),
            _ => std::slice::from_ref(value),
        };
        for item in items {
            match scalar(item) {
                "" => odd = true,
                text => list.push(text.to_owned()),
            }
        }
    }
    (when, odd)
}

struct Found {
    step: Step,
    /// First and last line of each field that is there.
    fields: HashMap<&'static str, (u64, u64)>,
    /// The line of the script's first line, when the script's lines are the file's.
    block: Option<u64>,
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The line of the `-` of the item whose content starts at `line`, or `line` itself.
fn dash(lines: &[&str], line: usize, col: usize, after: usize) -> usize {
    let prefix: String = lines[line - 1].chars().take(col).collect();
    if prefix.trim_start().starts_with('-') {
        return line;
    }
    for at in (after + 1..line).rev() {
        let text = lines[at - 1].trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        let rest = text.strip_prefix('-').map(str::trim_start);
        if rest.is_some_and(|r| r.is_empty() || r.starts_with('#')) {
            return at;
        }
        break;
    }
    line
}

/// First and last line of a list item. A block item ends before the next line that is not
/// indented deeper than its `-`, so its own comments are in it and the next item's are not.
fn extent(lines: &[&str], item: &Node, flow_list: bool, after: usize) -> (usize, usize) {
    let Body::Map { flow, pairs } = &item.body else {
        return (item.line, item.end_line.max(item.line));
    };
    if flow_list {
        return (item.line, item.end_line);
    }
    let first = dash(lines, item.line, item.col, after);
    if *flow {
        return (first, item.end_line);
    }
    // Everything else of a value is indented deeper and found below. A quoted or bracketed
    // one may not be, and says where it ends. Where an omitted value "is" means nothing.
    let mut last = first;
    for (key, value) in pairs {
        last = last.max(key.line);
        if matches!(
            value.body,
            Body::Scalar { quoted: true, .. }
                | Body::Seq { flow: true, .. }
                | Body::Map { flow: true, .. }
        ) {
            last = last.max(value.end_line.min(lines.len()));
        }
    }
    let dashed = indent(lines[first - 1]);
    for (at, line) in lines.iter().enumerate().skip(last) {
        if line.trim().is_empty() {
            continue;
        }
        if indent(line) <= dashed {
            break;
        }
        last = at + 1;
    }
    // With `|+` the blank lines after the script are part of it.
    if let Some((key, value)) = pairs.last()
        && scalar(key) == "run"
        && matches!(value.body, Body::Scalar { literal: true, .. })
    {
        let keep = scalar(value).len() - scalar(value).trim_end_matches('\n').len();
        last += lines[last..]
            .iter()
            .take(keep.saturating_sub(1))
            .take_while(|l| l.trim().is_empty())
            .count();
    }
    (first, last)
}

fn outline(source: &str) -> Vec<Found> {
    let Some(Node {
        body: Body::Map { pairs, .. },
        ..
    }) = tree(source)
    else {
        return Vec::new();
    };
    let Some(Node {
        body: Body::Seq { flow, items },
        ..
    }) = pairs
        .into_iter()
        .find(|(k, _)| scalar(k) == "steps")
        .map(|(_, v)| v)
    else {
        return Vec::new();
    };
    // The YAML reader counts a lone CR as a line break too.
    let unix = source.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = unix.split('\n').collect();
    let mut after = 0;
    let mut found = Vec::new();
    for item in &items {
        if item.line == 0 || item.line > lines.len() {
            break;
        }
        let (line, end_line) = extent(&lines, item, flow, after);
        after = end_line.min(lines.len());
        let mut step = Step {
            name: String::new(),
            image: String::new(),
            timeout_secs: None,
            run: String::new(),
            stage: String::new(),
            on_failure: String::new(),
            uses: String::new(),
            with: BTreeMap::new(),
            headers: BTreeMap::new(),
            when: pipeline::When::default(),
            when_odd: false,
            secrets: Vec::new(),
            artifacts: Vec::new(),
            line: line as u64,
            end_line: end_line as u64,
        };
        let mut fields = HashMap::new();
        let mut block = None;
        if let Body::Map { pairs, .. } = &item.body {
            for (key, value) in pairs {
                let text = scalar(value).to_owned();
                let name = match scalar(key) {
                    "name" => {
                        step.name = text;
                        "name"
                    }
                    "image" => {
                        step.image = text;
                        "image"
                    }
                    "run" => {
                        step.run = text;
                        if matches!(value.body, Body::Scalar { literal: true, .. }) {
                            block = (key.line..=lines.len())
                                .find(|&n| lines[n - 1].contains('|'))
                                .map(|n| n as u64 + 1);
                        }
                        "run"
                    }
                    "timeout" => {
                        step.timeout_secs = pipeline::seconds(&text);
                        "timeout"
                    }
                    "stage" => {
                        step.stage = text;
                        "stage"
                    }
                    "on_failure" => {
                        step.on_failure = text;
                        "on_failure"
                    }
                    "uses" => {
                        step.uses = text;
                        "uses"
                    }
                    "with" => {
                        step.with = text_map(value);
                        "with"
                    }
                    "headers" => {
                        step.headers = text_map(value);
                        "headers"
                    }
                    "when" => {
                        (step.when, step.when_odd) = read_when(value);
                        "when"
                    }
                    "secrets" => {
                        if let Body::Seq { items, .. } = &value.body {
                            step.secrets = items.iter().map(|n| scalar(n).to_owned()).collect();
                        }
                        "secrets"
                    }
                    "artifacts" => {
                        if let Body::Seq { items, .. } = &value.body {
                            step.artifacts = items.iter().map(|i| scalar(i).to_owned()).collect();
                        }
                        "artifacts"
                    }
                    _ => continue,
                };
                let end = value.end_line.max(value.line).min(end_line);
                fields.insert(name, (key.line as u64, end as u64));
            }
        }
        found.push(Found {
            step,
            fields,
            block,
        });
    }
    found
}

// ----- warnings -----

/// What a step's environment holds besides what its script sets: what the runner and the server
/// give it, what the shell and the container runtime set, and what common images set.
const KNOWN: &[&str] = &[
    "CI",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_KEY_0",
    "GIT_CONFIG_VALUE_0",
    "FLOWGRID_RUN_NUMBER",
    "FLOWGRID_RUN_URL",
    "FLOWGRID_COMMIT",
    "FLOWGRID_BRANCH",
    "FLOWGRID_TAG",
    "FLOWGRID_PR_NUMBER",
    "_",
    "BASH",
    "BASH_REMATCH",
    "BASH_SOURCE",
    "BASH_VERSION",
    "CDPATH",
    "COLUMNS",
    "DISPLAY",
    "EDITOR",
    "ENV",
    "EPOCHREALTIME",
    "EPOCHSECONDS",
    "EUID",
    "FUNCNAME",
    "GID",
    "GROUPS",
    "HISTFILE",
    "HOME",
    "HOSTNAME",
    "HOSTTYPE",
    "IFS",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LINENO",
    "LINES",
    "LOGNAME",
    "MACHTYPE",
    "MAIL",
    "OLDPWD",
    "OPTARG",
    "OPTIND",
    "OSTYPE",
    "PATH",
    "PIPESTATUS",
    "PPID",
    "PS1",
    "PS2",
    "PS4",
    "PWD",
    "RANDOM",
    "REPLY",
    "SECONDS",
    "SHELL",
    "SHLVL",
    "TERM",
    "TMPDIR",
    "TZ",
    "UID",
    "USER",
    "CC",
    "CFLAGS",
    "CLASSPATH",
    "CPP",
    "CPPFLAGS",
    "CXX",
    "CXXFLAGS",
    "ASPNET_VERSION",
    "DEBIAN_FRONTEND",
    "DOCKER_BUILDX_VERSION",
    "DOCKER_COMPOSE_VERSION",
    "DOCKER_HOST",
    "DOCKER_TLS_CERTDIR",
    "DOCKER_VERSION",
    "MYSQL_VERSION",
    "NGINX_VERSION",
    "PG_MAJOR",
    "PG_VERSION",
    "REDIS_VERSION",
    "GOCACHE",
    "GOFLAGS",
    "GOMODCACHE",
    "GOPATH",
    "GOPROXY",
    "GOROOT",
    "GOTOOLCHAIN",
    "GPG_KEY",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "LDFLAGS",
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "MAKEFLAGS",
    "MANPATH",
    "NVM_DIR",
    "PGDATA",
    "PKG_CONFIG_PATH",
    "PLAYWRIGHT_BROWSERS_PATH",
    "PYTHONPATH",
    "VIRTUAL_ENV",
    "container",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// Toolchain images set many variables of their own.
const KNOWN_PREFIXES: &[&str] = &[
    "ANDROID_",
    "BUNDLE_",
    "CARGO_",
    "COMPOSER_",
    "DOTNET_",
    "GEM_",
    "GOLANG_",
    "GRADLE_",
    "JAVA_",
    "MAVEN_",
    "NODE_",
    "NPM_",
    "NUGET_",
    "PHP_",
    "PIP_",
    "PYTHON_",
    "RUBY_",
    "RUSTUP_",
    "RUST_",
    "YARN_",
    "npm_config_",
];

/// Directories of a Jenkins host, and the socket a step does not get.
const HOST_PATHS: &[&str] = &[
    "/var/jenkins_home",
    "/var/lib/jenkins",
    "/var/jenkins",
    "/home/jenkins",
    "/opt/jenkins",
    "/var/run/docker.sock",
];

fn known(name: &str) -> bool {
    KNOWN.contains(&name)
        || name.ends_with("_HOME")
        || KNOWN_PREFIXES.iter().any(|p| name.starts_with(p))
}

fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether `line` names `path` itself, not a longer name that starts or ends like it.
fn names_path(line: &str, path: &str) -> bool {
    line.match_indices(path).any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| line.as_bytes()[i]);
        let after = line.as_bytes().get(at + path.len());
        !before.is_some_and(|b| word_byte(b) || b".-".contains(&b))
            && !after.is_some_and(|&b| word_byte(b) || b == b'-')
    })
}

struct Warnings(Vec<Warning>);

impl Warnings {
    fn add(
        &mut self,
        step: usize,
        field: &'static str,
        line: u64,
        code: &'static str,
        message: String,
    ) {
        if self.0.len() < MAX_WARNINGS {
            self.0.push(Warning {
                step: Some(step),
                field: Some(field),
                line: Some(line),
                code,
                message,
            });
        }
    }
}

/// What a condition does that its author may not expect.
fn when_warning(when: &pipeline::When, by_hand: bool) -> Option<(&'static str, &'static str)> {
    if when.is_empty() {
        return None;
    }
    if by_hand {
        let manual = pipeline::Change {
            kind: "manual",
            ref_name: "",
            files: None,
        };
        if when.skips(manual).is_some() {
            return Some((
                "when_never_by_hand",
                "this project is built only when started by hand, and its conditions leave this step \
                 out of such a run: it never runs here.",
            ));
        }
        return (!when.branch.is_empty() || !when.paths.is_empty()).then_some((
            "when_no_effect_by_hand",
            "this project is built only when started by hand, which counts as any branch and \
             any change: the branch and path conditions do not limit the step here.",
        ));
    }
    if !when.trigger.is_empty() && when.trigger.iter().all(|t| t == "manual") {
        return Some((
            "when_only_by_hand",
            "only a run started by hand meets this, and a project on GitHub or Bitbucket has \
             none: there the step never runs.",
        ));
    }
    // Changed files are known of a push to a branch and of a pull request, and of nothing else.
    let may = |t: &str| when.trigger.is_empty() || when.trigger.iter().any(|x| x == t);
    let push = may("push") && (!when.branch.is_empty() || when.tag.is_empty());
    let pull_request = may("pull_request") && when.branch.is_empty() && when.tag.is_empty();
    (!when.paths.is_empty() && !push && !pull_request).then_some((
        "paths_never_checked",
        "changed paths are known only for pushes to a branch and for pull requests: here the \
         path condition never limits the step.",
    ))
}

fn warnings(found: &[Found], by_hand: bool) -> Vec<Warning> {
    let mut all = Warnings(Vec::new());
    let mut names: HashMap<&str, usize> = HashMap::new();
    for (i, f) in found.iter().enumerate() {
        if all.0.len() >= MAX_WARNINGS {
            break;
        }
        let line_of = |field: &str| f.fields.get(field).map_or(f.step.line, |s| s.0);
        let name = f.step.name.trim();
        if !name.is_empty() {
            let first = *names.entry(name).or_insert(i);
            if first != i {
                let message = format!(
                    "step {} has the same name. Give each step its own.",
                    first + 1
                );
                all.add(i, "name", line_of("name"), "duplicate_name", message);
            }
        }
        if f.step.image == PLACEHOLDER_IMAGE {
            all.add(
                i,
                "image",
                line_of("image"),
                "placeholder_image",
                "the image is still the Jenkins importer's placeholder. Choose one with the tools \
                 this step needs."
                    .to_owned(),
            );
        }
        if let Some((code, message)) = when_warning(&f.step.when, by_hand) {
            all.add(i, "when", line_of("when"), code, message.to_owned());
        }
        if f.fields.contains_key("run") {
            script_warnings(&mut all, i, f, line_of("run"));
        }
    }
    all.0
}

fn script_warnings(all: &mut Warnings, i: usize, f: &Found, run_line: u64) {
    // A block script's lines are the file's lines. Other styles get the line of `run`.
    let at = |offset: usize| f.block.map_or(run_line, |first| first + offset as u64);
    let mut redacted = false;
    let mut paths = HashSet::new();
    for (n, line) in f.step.run.lines().enumerate() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        if !redacted && line.contains(scan::REDACTED) {
            redacted = true;
            let message = format!(
                "the Jenkins importer took a secret out here and left {}. The step cannot work \
                 until the real value is given to it.",
                scan::REDACTED
            );
            all.add(i, "run", at(n), "redacted_secret", message);
        }
        for path in HOST_PATHS {
            if !paths.contains(path) && names_path(line, path) {
                paths.insert(path);
                let message = format!(
                    "{path} belongs to the Jenkins host. A step sees only its image and the \
                     workspace."
                );
                all.add(i, "run", at(n), "host_path", message);
            }
        }
    }

    let script = read_script(&f.step.run);
    if let Some(n) = script.sudo {
        all.add(
            i,
            "run",
            at(n),
            "sudo",
            "sudo does not help in a step: it cannot gain privileges, and most images do not \
             have it. Run the command directly."
                .to_owned(),
        );
    }
    let mut seen = HashSet::new();
    for (prefix, name, braced, n) in &script.dotted {
        // `$env.x` without braces is the variable `env`, which the script may well set.
        if (*braced || !script.set.contains(prefix.as_str())) && seen.insert(name.as_str()) {
            let instead = if prefix == "params" {
                format!(
                    "Flowgrid has no job parameters: set {name} in the script and read ${name}."
                )
            } else {
                format!("Read ${name}, and see that something sets it.")
            };
            let message =
                format!("{prefix}.{name} is Jenkins syntax that the shell cannot read. {instead}");
            all.add(i, "run", at(*n), "former_parameter", message);
        }
    }
    if !script.readable {
        return;
    }
    if !script.commands {
        all.add(
            i,
            "run",
            run_line,
            "empty_command",
            "the script has no command, so the step does nothing and succeeds.".to_owned(),
        );
    }
    // A sourced file or `eval` can set anything.
    if script.sources {
        return;
    }
    let mut seen = HashSet::new();
    for (name, n) in &script.reads {
        // A secret the step lists is a variable it is given.
        if script.set.contains(name.as_str())
            || f.step.secrets.contains(name)
            || !seen.insert(name.as_str())
        {
            continue;
        }
        if let Some((_, mapped)) = scan::JENKINS_VARIABLES.iter().find(|(j, _)| j == name) {
            let instead = match (*mapped, name.as_str()) {
                ("", "WORKSPACE") => "A step starts in the workspace: use $PWD.".to_owned(),
                ("", _) => "Flowgrid sets nothing in its place.".to_owned(),
                (mapped, _) => format!("The closest here is {mapped}."),
            };
            let message = format!("{name} is set by Jenkins, not by Flowgrid. {instead}");
            all.add(i, "run", at(*n), "jenkins_variable", message);
        } else if !known(name) {
            let message = format!(
                "{name} is read but nothing in this step sets it, and each step starts a new \
                 shell. If it was a Jenkins job parameter, set it in the script: Flowgrid has \
                 none."
            );
            all.add(i, "run", at(*n), "unset_variable", message);
        }
    }
}

// ----- the little of the shell that the warnings need -----

/// What a script reads, sets and runs. Lines are counted from 0.
#[derive(Default)]
struct Script {
    reads: Vec<(String, usize)>,
    /// Set by the script, or read in a way that copes with it being unset.
    set: HashSet<String>,
    /// `params.X` and `env.X`: prefix, name, whether in braces, line.
    dotted: Vec<(String, String, bool, usize)>,
    sudo: Option<usize>,
    sources: bool,
    commands: bool,
    /// Quotes, brackets and heredocs all closed. If not, nothing is said about variables.
    readable: bool,
}

struct Heredoc {
    end: String,
    quoted: bool,
    strip: bool,
}

enum Mode {
    Command,
    Double,
    /// Inside `${name...}`, and whether that is inside double quotes.
    Braces(bool),
    Arithmetic(u32),
    Body(Heredoc),
}

struct Word {
    text: String,
    /// How much of the start of `text` had no quote, escape or expansion.
    bare: usize,
    plain: bool,
    first_read: usize,
    /// Holds a `$(...)`, backticks or `$((...))`.
    computed: bool,
}

impl Word {
    fn push(&mut self, b: u8) {
        // Only names and keywords are looked at, so the start is enough.
        if self.text.len() < 128 {
            self.text
                .push(if b.is_ascii() { char::from(b) } else { '?' });
            if self.plain {
                self.bare = self.text.len();
            }
        }
    }
}

#[derive(Default, PartialEq)]
enum Collect {
    #[default]
    None,
    Next,
    All,
}

/// One command line being read: the top one, or that of a `$(...)` or backticks.
struct Frame {
    close: u8,
    parens: u32,
    cases: u32,
    word: Option<Word>,
    /// The two words before this one, and the reads of the last.
    prev: [String; 2],
    prev_reads: std::ops::Range<usize>,
    /// The next word names a command.
    start: bool,
    collect: Collect,
}

impl Frame {
    fn new(close: u8) -> Self {
        Self {
            close,
            parens: 0,
            cases: 0,
            word: None,
            prev: Default::default(),
            prev_reads: 0..0,
            start: true,
            collect: Collect::None,
        }
    }

    fn word(&mut self, reads: usize) -> &mut Word {
        self.word.get_or_insert_with(|| Word {
            text: String::new(),
            bare: 0,
            plain: true,
            first_read: reads,
            computed: false,
        })
    }

    fn end_command(&mut self) {
        self.prev = Default::default();
        self.start = true;
        self.collect = Collect::None;
    }

    fn finish(&mut self, out: &mut Script, line: usize) {
        let Some(word) = self.word.take() else {
            return;
        };
        out.commands = true;
        let text = word.text.as_str();
        let name = &text[..ident(text.as_bytes())];
        let reads = word.first_read..out.reads.len();
        // `X=$X` passes a value on; it does not make one. `X=$(f "$X")` may.
        let itself = !word.computed
            && text.len() == name.len() + 1
            && reads.len() == 1
            && out.reads[word.first_read].0 == name;
        let rest = &text[name.len()..];
        let assigns = !name.is_empty()
            && word.bare > name.len()
            && (rest.starts_with('=') || rest.starts_with("+=") || rest.starts_with('['));
        let collected = self.collect != Collect::None;
        // `export $(cat vars)` and `export "$line"` can set anything.
        if self.collect == Collect::All && text.is_empty() && (word.computed || !reads.is_empty()) {
            out.sources = true;
        }
        if self.collect == Collect::Next {
            self.collect = Collect::None;
        }
        // `printf -v name`, `test -v name`.
        let named = self.prev[1] == "-v";
        if !name.is_empty() && !itself && (assigns || collected || named) {
            out.set.insert(name.to_owned());
        }
        // `[ -z "$X" ]`, `[ -n "$X" ]` and `[ "$X" ]` cope with X unset.
        let test = |w: &str| matches!(w, "" | "[" | "[[" | "test" | "!" | "-a" | "-o");
        let guarded = if matches!(self.prev[1].as_str(), "-z" | "-n") && test(&self.prev[0]) {
            reads.clone()
        } else if matches!(text, "]" | "]]") && !self.prev[0].is_empty() && test(&self.prev[0]) {
            self.prev_reads.clone()
        } else {
            0..0
        };
        for (read, _) in &out.reads[guarded] {
            out.set.insert(read.clone());
        }
        if self.start && word.bare == text.len() {
            match text {
                "sudo" => {
                    out.sudo.get_or_insert(line);
                }
                "." | "source" | "eval" => out.sources = true,
                "read" | "export" | "local" | "readonly" | "declare" | "typeset" | "unset"
                | "mapfile" | "readarray" | "getopts" => self.collect = Collect::All,
                "for" | "select" => self.collect = Collect::Next,
                "case" => self.cases += 1,
                "esac" => self.cases = self.cases.saturating_sub(1),
                _ => {}
            }
        }
        self.start = self.start
            && (assigns
                || matches!(
                    text,
                    "then"
                        | "do"
                        | "else"
                        | "elif"
                        | "if"
                        | "while"
                        | "until"
                        | "!"
                        | "{"
                        | "}"
                        | "time"
                        | "exec"
                        | "env"
                        | "nohup"
                ));
        self.prev = [std::mem::take(&mut self.prev[1]), text.to_owned()];
        self.prev_reads = reads;
    }
}

/// The length of the name at the start of `s`.
fn ident(s: &[u8]) -> usize {
    if !s
        .first()
        .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_')
    {
        return 0;
    }
    s.iter().take_while(|&&b| word_byte(b)).count()
}

/// A name cut to what a message may carry.
fn name_at(s: &[u8], from: usize, len: usize) -> String {
    String::from_utf8_lossy(&s[from..from + len.min(64)]).into_owned()
}

fn find(s: &[u8], from: usize, byte: u8) -> Option<usize> {
    s.get(from..)?
        .iter()
        .position(|&b| b == byte)
        .map(|n| from + n)
}

fn computed(frames: &mut [Frame]) {
    if let Some(word) = frames.last_mut().and_then(|f| f.word.as_mut()) {
        word.computed = true;
    }
}

/// `$` at `i`: notes what is read, opens what it opens, and says where to go on.
fn expansion(
    s: &[u8],
    i: usize,
    line: usize,
    out: &mut Script,
    modes: &mut Vec<Mode>,
    frames: &mut Vec<Frame>,
) -> usize {
    let quoted = matches!(
        modes.last(),
        Some(Mode::Double | Mode::Body(_) | Mode::Braces(true))
    );
    let at = |j: usize| s.get(j).copied();
    let dotted = |end: usize, prefix: &str| {
        let len = match (prefix, at(end)) {
            ("params" | "env", Some(b'.')) => ident(&s[end + 1..]),
            _ => 0,
        };
        (len > 0).then(|| name_at(s, end + 1, len))
    };
    if at(i + 1) == Some(b'(') {
        computed(frames);
    }
    match at(i + 1) {
        Some(b'(') if at(i + 2) == Some(b'(') => {
            modes.push(Mode::Arithmetic(0));
            i + 3
        }
        Some(b'(') => {
            modes.push(Mode::Command);
            frames.push(Frame::new(b')'));
            i + 2
        }
        Some(b'{') => {
            let mut from = i + 2;
            if matches!(at(from), Some(b'#' | b'!')) && ident(&s[from + 1..]) > 0 {
                from += 1;
            }
            modes.push(Mode::Braces(quoted));
            let len = ident(&s[from..]);
            if len == 0 {
                return from;
            }
            let end = from + len;
            let name = name_at(s, from, len);
            if let Some(member) = dotted(end, &name) {
                out.dotted.push((name, member, true, line));
                return end;
            }
            let op = if at(end) == Some(b':') {
                at(end + 1)
            } else {
                at(end)
            };
            if matches!(op, Some(b'-' | b'+' | b'?' | b'=')) {
                out.set.insert(name);
            } else {
                out.reads.push((name, line));
            }
            end
        }
        _ => {
            let len = ident(&s[i + 1..]);
            if len == 0 {
                // `$1`, `$?`, `$$` and the like. Anything else is a `$` on its own, and what
                // follows it, such as the `)` of a pattern, still counts.
                let parameter =
                    at(i + 1).is_some_and(|b| b.is_ascii_digit() || b"?#@*!$-".contains(&b));
                return i + 1 + usize::from(parameter);
            }
            let end = i + 1 + len;
            let name = name_at(s, i + 1, len);
            // `$env.x` is one warning, about the Jenkins syntax, not also one about `env`.
            match dotted(end, &name) {
                Some(member) => out.dotted.push((name, member, false, line)),
                None => out.reads.push((name, line)),
            }
            end
        }
    }
}

/// Past the bodies of the quoted heredocs that start at `pos`, into the first unquoted one.
/// `None` when a body never ends.
fn bodies(
    s: &[u8],
    mut pos: usize,
    waiting: &mut VecDeque<Heredoc>,
    modes: &mut Vec<Mode>,
) -> Option<usize> {
    while let Some(doc) = waiting.pop_front() {
        if !doc.quoted {
            modes.push(Mode::Body(doc));
            break;
        }
        loop {
            if pos >= s.len() {
                return None;
            }
            let end = find(s, pos, b'\n').unwrap_or(s.len());
            let done = ends(&s[pos..end], &doc);
            pos = end + 1;
            if done {
                break;
            }
        }
    }
    Some(pos)
}

fn ends(mut line: &[u8], doc: &Heredoc) -> bool {
    if doc.strip {
        while let Some(rest) = line.strip_prefix(b"\t") {
            line = rest;
        }
    }
    line.strip_suffix(b"\r").unwrap_or(line) == doc.end.as_bytes()
}

/// The delimiter after `<<`, and where it ends.
fn heredoc(s: &[u8], mut i: usize) -> (Option<Heredoc>, usize) {
    let strip = s.get(i) == Some(&b'-');
    i += usize::from(strip);
    while matches!(s.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    let mut end = Vec::new();
    let mut quoted = false;
    while let Some(&b) = s.get(i) {
        match b {
            b'\'' | b'"' => {
                let Some(close) = find(s, i + 1, b) else {
                    break;
                };
                end.extend_from_slice(&s[i + 1..close]);
                quoted = true;
                i = close + 1;
            }
            b'\\' => {
                end.extend(s.get(i + 1));
                quoted = true;
                i += 2;
            }
            b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')' => break,
            _ => {
                end.push(b);
                i += 1;
            }
        }
    }
    let end = String::from_utf8_lossy(&end).into_owned();
    let doc = (!end.is_empty()).then_some(Heredoc { end, quoted, strip });
    (doc, i)
}

/// One pass over the script. Anything odd leaves `readable` false, and then less is said.
fn read_script(text: &str) -> Script {
    let s = text.as_bytes();
    let mut out = Script::default();
    let mut modes = vec![Mode::Command];
    let mut frames = vec![Frame::new(0)];
    let mut waiting: VecDeque<Heredoc> = VecDeque::new();
    let (mut i, mut counted, mut line) = (0, 0, 0);
    while i < s.len() {
        if modes.len() > 32 || waiting.len() > 8 {
            return out;
        }
        if i > counted {
            line += s[counted..i].iter().filter(|&&b| b == b'\n').count();
            counted = i;
        }
        let b = s[i];
        let next = s.get(i + 1).copied();
        let (Some(mode), Some(frame)) = (modes.last_mut(), frames.last_mut()) else {
            return out;
        };
        let reads = out.reads.len();
        match mode {
            Mode::Command => match b {
                b'\\' => {
                    if let Some(c) = next.filter(|&c| c != b'\n') {
                        let word = frame.word(reads);
                        word.plain = false;
                        word.push(c);
                    }
                    i += 2;
                }
                b'\'' => {
                    let Some(close) = find(s, i + 1, b'\'') else {
                        return out;
                    };
                    let word = frame.word(reads);
                    word.plain = false;
                    for &c in s[i + 1..close].iter().take(128) {
                        word.push(c);
                    }
                    i = close + 1;
                }
                b'"' => {
                    frame.word(reads).plain = false;
                    modes.push(Mode::Double);
                    i += 1;
                }
                b'$' if next == Some(b'\'') => {
                    // `$'...'`: quoted, with escapes.
                    let mut j = i + 2;
                    while s.get(j).is_some_and(|&c| c != b'\'') {
                        j += if s[j] == b'\\' { 2 } else { 1 };
                    }
                    if j >= s.len() {
                        return out;
                    }
                    frame.word(reads).plain = false;
                    i = j + 1;
                }
                b'$' => {
                    frame.word(reads).plain = false;
                    i = expansion(s, i, line, &mut out, &mut modes, &mut frames);
                }
                b'`' if frame.close == b'`' => {
                    frame.finish(&mut out, line);
                    frames.pop();
                    modes.pop();
                    i += 1;
                }
                b'`' => {
                    let word = frame.word(reads);
                    (word.plain, word.computed) = (false, true);
                    modes.push(Mode::Command);
                    frames.push(Frame::new(b'`'));
                    i += 1;
                }
                b'#' if frame.word.is_none() => {
                    i = find(s, i, b'\n').unwrap_or(s.len());
                }
                b' ' | b'\t' | b'\r' => {
                    frame.finish(&mut out, line);
                    i += 1;
                }
                b'\n' => {
                    frame.finish(&mut out, line);
                    frame.end_command();
                    let Some(to) = bodies(s, i + 1, &mut waiting, &mut modes) else {
                        return out;
                    };
                    i = to;
                }
                b';' | b'&' | b'|' => {
                    frame.finish(&mut out, line);
                    frame.end_command();
                    i += 1;
                }
                b'<' if next == Some(b'<') && s.get(i + 2) != Some(&b'<') => {
                    frame.finish(&mut out, line);
                    let (doc, to) = heredoc(s, i + 2);
                    waiting.extend(doc);
                    i = to;
                }
                b'<' | b'>' => {
                    frame.finish(&mut out, line);
                    i += 1;
                    while matches!(s.get(i), Some(b'<' | b'>' | b'&' | b'|')) {
                        i += 1;
                    }
                }
                b'(' => {
                    frame.finish(&mut out, line);
                    frame.end_command();
                    frame.parens += 1;
                    i += 1;
                }
                b')' => {
                    frame.finish(&mut out, line);
                    if frame.cases == 0 && frame.parens == 0 && frame.close == b')' {
                        frames.pop();
                        modes.pop();
                    } else {
                        if frame.cases == 0 {
                            frame.parens = frame.parens.saturating_sub(1);
                        }
                        frame.end_command();
                    }
                    i += 1;
                }
                _ => {
                    frame.word(reads).push(b);
                    i += 1;
                }
            },
            Mode::Double => match b {
                b'\\' => {
                    if let Some(c) = next.filter(|&c| c != b'\n') {
                        frame.word(reads).push(c);
                    }
                    i += 2;
                }
                b'"' => {
                    modes.pop();
                    i += 1;
                }
                b'$' => i = expansion(s, i, line, &mut out, &mut modes, &mut frames),
                b'`' => {
                    computed(&mut frames);
                    modes.push(Mode::Command);
                    frames.push(Frame::new(b'`'));
                    i += 1;
                }
                _ => {
                    frame.word(reads).push(b);
                    i += 1;
                }
            },
            Mode::Braces(quoted) => match b {
                b'\\' => i += 2,
                b'}' => {
                    modes.pop();
                    i += 1;
                }
                b'\'' if !*quoted => {
                    let Some(close) = find(s, i + 1, b'\'') else {
                        return out;
                    };
                    i = close + 1;
                }
                b'"' => {
                    modes.push(Mode::Double);
                    i += 1;
                }
                b'$' => i = expansion(s, i, line, &mut out, &mut modes, &mut frames),
                b'`' => {
                    modes.push(Mode::Command);
                    frames.push(Frame::new(b'`'));
                    i += 1;
                }
                _ => i += 1,
            },
            Mode::Arithmetic(depth) => match b {
                b'(' => {
                    *depth += 1;
                    i += 1;
                }
                b')' if *depth > 0 => {
                    *depth -= 1;
                    i += 1;
                }
                b')' => {
                    modes.pop();
                    i += if next == Some(b')') { 2 } else { 1 };
                }
                b'$' => i = expansion(s, i, line, &mut out, &mut modes, &mut frames),
                _ if ident(&s[i..]) > 0 => {
                    let len = ident(&s[i..]);
                    let mut j = i + len;
                    while s.get(j) == Some(&b' ') {
                        j += 1;
                    }
                    let assigned =
                        matches!(
                            s.get(j..j + 2),
                            Some([b'=', c]) if *c != b'='
                        ) || matches!(s.get(j..j + 2), Some(b"++" | b"--" | b"+=" | b"-="));
                    if assigned {
                        out.set.insert(name_at(s, i, len));
                    }
                    i += len;
                }
                _ => i += 1,
            },
            Mode::Body(doc) => {
                if i == 0 || s[i - 1] == b'\n' {
                    let end = find(s, i, b'\n').unwrap_or(s.len());
                    if ends(&s[i..end], doc) {
                        modes.pop();
                        let Some(to) = bodies(s, end + 1, &mut waiting, &mut modes) else {
                            return out;
                        };
                        i = to;
                        continue;
                    }
                }
                match b {
                    // A backslash before the line break must not hide the end of the body.
                    b'\\' if next != Some(b'\n') => i += 2,
                    b'$' => i = expansion(s, i, line, &mut out, &mut modes, &mut frames),
                    b'`' => {
                        modes.push(Mode::Command);
                        frames.push(Frame::new(b'`'));
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
        }
    }
    if let Some(frame) = frames.last_mut() {
        line += s[counted..].iter().filter(|&&b| b == b'\n').count();
        frame.finish(&mut out, line);
    }
    out.readable = modes.len() == 1 && waiting.is_empty();
    out
}

#[cfg(test)]
mod tests;
