//! `.flowgrid.yml` into a typed [`Pipeline`]. The file is hostile input: strict schema, no
//! anchors, aliases, tags, merge keys or duplicate keys, size-capped, errors with a line.
//!
//! Self-contained (also compiled into the fuzz target).

use serde::{Deserialize, Serialize};
use serde_saphyr::{MergeKeyPolicy, Spanned};
use std::collections::BTreeMap;

pub const FILE: &str = ".flowgrid.yml";
pub const MAX_BYTES: usize = 64 * 1024;
/// The longest step a server allows unless configured otherwise.
pub const DEFAULT_MAX_TIMEOUT: u64 = 3600;
pub const MAX_STEPS: usize = 32;
const MAX_CACHE: usize = 8;
const MAX_HEADERS: usize = 16;
const MAX_STEP_SECRETS: usize = 16;

/// The step types the runner has built in (`uses:`), and the inputs each takes under `with:`.
/// The image and the command of each are the runner's: `runner/native.rs`.
pub const ACTIONS: [(&str, &[&str]); 8] = [
    ("secret-scan", &[]),
    ("dependency-scan", &["severity"]),
    ("code-scan", &["ruleset"]),
    ("api-test", &["collection", "environment"]),
    ("browser-test", &["version", "directory"]),
    ("webhook", &["url", "method", "body", "expect"]),
    ("zscan", &["profile", "kind", "fail_on", "wait"]),
    ("qa-sephire", &["plan", "wait"]),
];
const METHODS: [&str; 6] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"];
const SEVERITIES: [&str; 5] = ["UNKNOWN", "LOW", "MEDIUM", "HIGH", "CRITICAL"];

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Pipeline {
    /// Commits to fetch. `0` is the full history.
    pub depth: u32,
    /// Directories, relative to the workspace, kept between runs of the project.
    pub cache: Vec<String>,
    pub steps: Vec<Step>,
}

/// A script step has `image` and `run`. A built-in one has `uses` instead, and both are empty.
#[derive(Serialize, Deserialize, Debug, PartialEq, Default)]
pub struct Step {
    pub name: String,
    pub image: String,
    pub run: String,
    pub timeout_secs: Option<u64>,
    /// Groups steps on the pages. Says nothing about the order: steps run as listed.
    #[serde(default)]
    pub stage: String,
    /// What a failure of this step does. `""` (`stop`): the run ends. `continue`: the other
    /// steps run and the run still fails. `ignore`: they run and it can still succeed.
    #[serde(default)]
    pub on_failure: String,
    #[serde(default)]
    pub uses: String,
    #[serde(default)]
    pub with: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Names of the project's secrets this step gets, each as a variable of the same name. The
    /// values are never here: the server reads them when a runner takes the run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Error {
    pub line: u64,
    pub message: String,
    /// The step, from 0, and its field, when the error is about one.
    pub step: Option<usize>,
    pub field: Option<&'static str>,
}

impl Error {
    fn new(line: u64, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
            step: None,
            field: None,
        }
    }

    fn of(mut self, step: usize, field: &'static str) -> Self {
        (self.step, self.field) = (Some(step), Some(field));
        self
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{FILE}:{}: {}", self.line, self.message)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPipeline {
    #[serde(default)]
    clone: Option<RawClone>,
    #[serde(default)]
    cache: Vec<Spanned<String>>,
    steps: Spanned<Vec<RawStep>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClone {
    depth: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    name: Spanned<String>,
    #[serde(default, deserialize_with = "present")]
    image: Option<Spanned<String>>,
    #[serde(default, deserialize_with = "present")]
    run: Option<Spanned<String>>,
    #[serde(default)]
    timeout: Option<Spanned<String>>,
    #[serde(default)]
    stage: Option<Spanned<String>>,
    #[serde(default)]
    on_failure: Option<Spanned<String>>,
    #[serde(default)]
    uses: Option<Spanned<String>>,
    #[serde(default)]
    with: Option<Spanned<BTreeMap<String, String>>>,
    #[serde(default)]
    headers: Option<Spanned<BTreeMap<String, String>>>,
    #[serde(default)]
    secrets: Option<Spanned<Vec<Spanned<String>>>>,
}

/// A key that is there is read as text even when nothing follows it.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Spanned<String>>, D::Error> {
    Spanned::<String>::deserialize(d).map(Some)
}

pub fn valid_image(image: &str) -> bool {
    image.len() <= 256
        && image.starts_with(|c: char| c.is_ascii_alphanumeric())
        && image
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"./:_-@".contains(&b))
}

/// Where an image comes from and what it names there, as Docker reads a reference.
#[derive(Debug, PartialEq, Eq)]
pub struct ImageRef<'a> {
    /// The host of the registry: `docker.io` for Docker Hub.
    pub registry: &'a str,
    /// The repository there: `library/node`, `acme/app`.
    pub repository: String,
    /// `""`, `:tag`, `@sha256:...` or both.
    pub suffix: &'a str,
}

impl ImageRef<'_> {
    /// The name with the registry written out.
    pub fn full(&self) -> String {
        format!("{}/{}{}", self.registry, self.repository, self.suffix)
    }
}

/// Splits an image reference. `None` for one that is not plainly a registry's, which is given no
/// login. It may refuse what Docker takes, never read another registry out of it than Docker.
pub fn image_ref(image: &str) -> Option<ImageRef<'_>> {
    let word = |b: u8| b.is_ascii_alphanumeric();
    let named = match image.split_once('@') {
        Some((named, digest)) => {
            let (algorithm, hex) = digest.split_once(':')?;
            let length = match algorithm {
                "sha256" => 64,
                "sha512" => 128,
                _ => return None,
            };
            let lower = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
            (hex.len() == length && hex.bytes().all(lower)).then_some(named)?
        }
        None => image,
    };
    // A `:` after the last `/` starts the tag; before it, it is the registry's port.
    let name = match named.rfind(':') {
        Some(at) if !named[at..].contains('/') => {
            let tag = &named[at + 1..];
            let fine = |b: u8| word(b) || b"_.-".contains(&b);
            let started = tag.bytes().next().is_some_and(|b| word(b) || b == b'_');
            (started && tag.len() <= 128 && tag.bytes().all(fine)).then_some(&named[..at])?
        }
        _ => named,
    };
    let suffix = &image[name.len()..];
    let (registry, path) = match name.split_once('/') {
        Some((first, rest)) if first == "localhost" || first.contains(['.', ':']) => (first, rest),
        // Docker takes a first part with a capital for a host too. It is none we would know.
        Some((first, _)) if first.bytes().any(|b| b.is_ascii_uppercase()) => return None,
        _ => ("docker.io", name),
    };
    let registry = match registry {
        "index.docker.io" => "docker.io",
        other => other,
    };
    let (host, port) = registry
        .split_once(':')
        .map_or((registry, None), |(host, port)| (host, Some(port)));
    let label = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| word(b) || b == b'-')
    };
    let digits = |p: &str| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
    let part = |p: &str| {
        p.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && p.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && p.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
    };
    if !host.split('.').all(label) || !port.is_none_or(digits) || !path.split('/').all(part) {
        return None;
    }
    let repository = if registry == "docker.io" && !path.contains('/') {
        format!("library/{path}")
    } else {
        path.to_owned()
    };
    Some(ImageRef {
        registry,
        repository,
        suffix,
    })
}

fn valid_cache_path(path: &str) -> bool {
    path.len() <= 128
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | ".." | ".git")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

/// Why a name cannot be a secret's. It becomes a variable of the step, so it may not take the
/// place of one that the runner or a shell relies on.
pub fn secret_name(name: &str) -> Result<(), &'static str> {
    let shape = (1..=64).contains(&name.len())
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !shape {
        return Err("a secret's name is A-Z 0-9 _, at most 64, and starts with no digit");
    }
    let reserved = ["CI", "PATH", "HOME"].contains(&name)
        || ["FLOWGRID_", "FG_", "GIT_"]
            .iter()
            .any(|prefix| name.starts_with(prefix));
    if reserved {
        return Err("CI, PATH, HOME and names starting FLOWGRID_, FG_ or GIT_ are reserved");
    }
    Ok(())
}

/// A file of the repository, and nothing a program could take for one of its options.
fn workspace_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 200
        && !path.starts_with(['-', '/'])
        && !path.split('/').any(|part| part == "..")
        && !path.chars().any(char::is_control)
}

fn header_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// The id of a record of another service: it goes into that service's address.
fn record_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Why the inputs of a built-in step are not usable.
fn check_action(uses: &str, with: &BTreeMap<String, String>) -> Result<(), String> {
    let Some((_, inputs)) = ACTIONS.iter().find(|a| a.0 == uses) else {
        let known: Vec<&str> = ACTIONS.iter().map(|a| a.0).collect();
        return Err(format!("uses: one of {}", known.join(", ")));
    };
    for (key, value) in with {
        if !inputs.contains(&key.as_str()) {
            return Err(match inputs {
                [] => format!("with: {uses} takes no inputs"),
                _ => format!("with: {uses} takes {}", inputs.join(", ")),
            });
        }
        if value.len() > 16 * 1024 || value.contains('\0') {
            return Err(format!("with: {key}: at most 16 KiB"));
        }
    }
    let get = |key: &str| with.get(key).map(String::as_str);
    let paths: &[&str] = match uses {
        "code-scan" => &["ruleset"],
        "api-test" => &["collection", "environment"],
        "browser-test" => &["directory"],
        _ => &[],
    };
    if let Some(key) = paths
        .iter()
        .find(|k| get(k).is_some_and(|v| !workspace_path(v)))
    {
        return Err(format!("with: {key}: a path inside the repository"));
    }
    let one_of = |key: &str, allowed: &[&str]| match get(key) {
        Some(v) if !allowed.contains(&v) => Err(format!("with: {key}: {}", allowed.join(", "))),
        _ => Ok(()),
    };
    match uses {
        "zscan" => {
            if !record_id(get("profile").unwrap_or_default()) {
                return Err("with: profile: the id of a ZScan scan profile".into());
            }
            one_of("kind", &["web", "code"])?;
            one_of("fail_on", &["critical", "high", "medium", "low", "none"])?;
            one_of("wait", &["true", "false"])?;
        }
        "qa-sephire" => {
            if !record_id(get("plan").unwrap_or_default()) {
                return Err("with: plan: the id of a QA Sephire test plan".into());
            }
            one_of("wait", &["true", "false"])?;
        }
        "dependency-scan" => {
            if get("severity").is_some_and(|v| !v.split(',').all(|s| SEVERITIES.contains(&s))) {
                return Err(format!("with: severity: some of {}", SEVERITIES.join(",")));
            }
        }
        "api-test" if get("collection").is_none() => {
            return Err("with: collection: the Postman collection to run".into());
        }
        "browser-test" => {
            let version = get("version").unwrap_or_default();
            if version.len() > 16
                || version.split('.').count() != 3
                || !version
                    .split('.')
                    .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(
                    "with: version: the project's Playwright version, such as 1.56.1".into(),
                );
            }
        }
        "webhook" => {
            let url = get("url").unwrap_or_default();
            let rest = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"));
            if url.len() > 2048
                || rest.is_none_or(str::is_empty)
                || url.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err("with: url: an http or https address".into());
            }
            if get("method").is_some_and(|m| !METHODS.contains(&m)) {
                return Err(format!("with: method: one of {}", METHODS.join(", ")));
            }
            let status = |v: &str| v.len() == 3 && v.bytes().all(|b| b.is_ascii_digit());
            if get("expect").is_some_and(|v| !status(v)) {
                return Err("with: expect: an HTTP status, such as 200".into());
            }
        }
        _ => {}
    }
    Ok(())
}

/// `30s`, `10m` or `2h`.
pub(crate) fn seconds(text: &str) -> Option<u64> {
    let unit = match text.chars().last()? {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return None,
    };
    let number = &text[..text.len() - 1];
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number
        .parse::<u64>()
        .ok()?
        .checked_mul(unit)
        .filter(|&s| s > 0)
}

fn at<T>(node: &Spanned<T>, message: impl Into<String>) -> Error {
    Error::new(node.referenced.line(), message)
}

/// What the parser says, on one line and without control characters.
fn clean(message: &str) -> String {
    message
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect()
}

pub fn parse(source: &[u8], max_timeout: u64) -> Result<Pipeline, Error> {
    let whole = |line, message: &str| Error::new(line, message);
    if source.len() > MAX_BYTES {
        let line = source[..MAX_BYTES].iter().filter(|&&b| b == b'\n').count() as u64 + 1;
        return Err(whole(line, "the file is larger than 64 KiB"));
    }
    let text = std::str::from_utf8(source).map_err(|e| {
        let line = source[..e.valid_up_to()]
            .iter()
            .filter(|&&b| b == b'\n')
            .count() as u64
            + 1;
        whole(line, "the file is not UTF-8")
    })?;
    strict(text)?;
    let options = serde_saphyr::options! {
        with_snippet: false,
        merge_keys: MergeKeyPolicy::Error,
    };
    let raw: RawPipeline = serde_saphyr::from_str_with_options(text, options)
        .map_err(|e| Error::new(e.location().map_or(1, |l| l.line()), clean(&e.to_string())))?;

    if raw.steps.value.is_empty() || raw.steps.value.len() > MAX_STEPS {
        return Err(at(&raw.steps, "steps: 1 to 32 of them"));
    }
    let mut steps = Vec::new();
    for (i, step) in raw.steps.value.into_iter().enumerate() {
        let name = &step.name.value;
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            return Err(at(&step.name, "name: 1 to 64 bytes, one line").of(i, "name"));
        }
        let stage = match &step.stage {
            None => String::new(),
            Some(t) if t.value.len() <= 32 && !t.value.chars().any(char::is_control) => {
                t.value.clone()
            }
            Some(t) => return Err(at(t, "stage: at most 32 bytes, one line").of(i, "stage")),
        };
        let on_failure = match &step.on_failure {
            None => String::new(),
            Some(t) => match t.value.as_str() {
                "stop" => String::new(),
                "continue" | "ignore" => t.value.clone(),
                _ => {
                    let message = "on_failure: stop, continue or ignore";
                    return Err(at(t, message).of(i, "on_failure"));
                }
            },
        };
        if let Some(uses) = &step.uses {
            if step.image.is_some() || step.run.is_some() {
                return Err(at(uses, "uses: a built-in step has no image and no run").of(i, "uses"));
            }
        } else {
            let needs = |field: &'static str| {
                let message = format!("missing field `{field}`: a step has image and run, or uses");
                at(&step.name, message).of(i, field)
            };
            let image = step.image.as_ref().ok_or_else(|| needs("image"))?;
            if !valid_image(&image.value) {
                return Err(at(image, "image: not a valid image reference").of(i, "image"));
            }
            let run = step.run.as_ref().ok_or_else(|| needs("run"))?;
            let text = &run.value;
            if text.trim().is_empty() || text.len() > 16 * 1024 || text.contains('\0') {
                return Err(at(run, "run: 1 byte to 16 KiB").of(i, "run"));
            }
            if let Some(with) = &step.with {
                return Err(at(with, "with: only for a step with uses").of(i, "with"));
            }
        }
        let uses = step.uses.as_ref().map_or("", |u| u.value.as_str());
        let with = step
            .with
            .as_ref()
            .map(|w| w.value.clone())
            .unwrap_or_default();
        if let Some(node) = &step.uses {
            check_action(uses, &with).map_err(|m| {
                let field = if m.starts_with("uses") {
                    "uses"
                } else {
                    "with"
                };
                at(node, m).of(i, field)
            })?;
        }
        if let Some(headers) = &step.headers {
            if uses != "webhook" {
                return Err(at(headers, "headers: only for uses: webhook").of(i, "headers"));
            }
            let fine = |(name, value): (&String, &String)| {
                header_name(name) && value.len() <= 1024 && !value.chars().any(char::is_control)
            };
            if headers.value.len() > MAX_HEADERS || !headers.value.iter().all(fine) {
                let message = "headers: at most 16, a name of A-Z a-z 0-9 - _ and a one-line value";
                return Err(at(headers, message).of(i, "headers"));
            }
        }
        let mut secrets: Vec<String> = Vec::new();
        if let Some(list) = step.secrets {
            if !matches!(uses, "" | "browser-test") {
                let message = "secrets: only for a script step or uses: browser-test";
                return Err(at(&list, message).of(i, "secrets"));
            }
            if list.value.len() > MAX_STEP_SECRETS {
                return Err(at(&list, "secrets: at most 16 in a step").of(i, "secrets"));
            }
            for name in &list.value {
                secret_name(&name.value)
                    .map_err(|m| at(name, format!("secrets: {m}")).of(i, "secrets"))?;
                if secrets.contains(&name.value) {
                    return Err(at(name, "secrets: each name once").of(i, "secrets"));
                }
                secrets.push(name.value.clone());
            }
        }
        let timeout_secs = match &step.timeout {
            None => None,
            Some(t) => match seconds(&t.value) {
                None => {
                    let message = "timeout: a number with s, m or h, such as 10m";
                    return Err(at(t, message).of(i, "timeout"));
                }
                Some(s) if s > max_timeout => {
                    let message = format!("timeout: the server allows at most {max_timeout}s");
                    return Err(at(t, message).of(i, "timeout"));
                }
                some => some,
            },
        };
        steps.push(Step {
            name: step.name.value,
            image: step.image.map(|v| v.value).unwrap_or_default(),
            run: step.run.map(|v| v.value).unwrap_or_default(),
            timeout_secs,
            stage,
            on_failure,
            uses: step.uses.map(|v| v.value).unwrap_or_default(),
            with,
            headers: step.headers.map(|v| v.value).unwrap_or_default(),
            secrets,
        });
    }
    if let Some(path) = raw.cache.get(MAX_CACHE) {
        return Err(at(path, "cache: at most 8 directories"));
    }
    let mut cache: Vec<String> = Vec::new();
    for path in raw.cache {
        if !valid_cache_path(&path.value) || cache.contains(&path.value) {
            return Err(at(
                &path,
                "cache: distinct directories below the workspace, of A-Z a-z 0-9 . _ -",
            ));
        }
        cache.push(path.value);
    }
    Ok(Pipeline {
        depth: raw.clone.map_or(1, |c| c.depth),
        cache,
        steps,
    })
}

/// Refuses anchors, aliases, tags and a second document, whatever the schema says.
pub(crate) fn strict(text: &str) -> Result<(), Error> {
    use granit_parser::{Event, Parser};
    let mut depth = 0u32;
    let mut documents = 0u32;
    for item in Parser::new_from_str(text) {
        let (event, span) =
            item.map_err(|e| Error::new(e.marker().line() as u64, clean(&e.info())))?;
        let refuse = |what: &str| {
            Err(Error::new(
                span.start.line() as u64,
                format!("{what} are not allowed"),
            ))
        };
        let (anchored, tagged) = match &event {
            Event::Alias { .. } | Event::UnresolvedAlias { .. } => return refuse("aliases"),
            Event::Anchor { .. } => return refuse("anchors"),
            Event::Scalar { anchor_id, tag, .. }
            | Event::SequenceStart { anchor_id, tag, .. }
            | Event::MappingStart { anchor_id, tag, .. } => (*anchor_id != 0, tag.is_some()),
            _ => (false, false),
        };
        if anchored {
            return refuse("anchors");
        }
        if tagged {
            return refuse("tags");
        }
        match event {
            Event::SequenceStart { .. } | Event::MappingStart { .. } => {
                depth += 1;
                if depth > 8 {
                    return refuse("structures nested this deep");
                }
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                depth = depth.saturating_sub(1);
            }
            Event::DocumentStart { .. } => {
                documents += 1;
                if documents > 1 {
                    return refuse("several documents");
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "clone: { depth: 0 }\ncache: [target, .cargo/registry]\nsteps:\n  - name: test\n    image: alpine:3\n    run: |\n      cargo test\n    timeout: 10m\n";

    #[test]
    fn a_valid_file() {
        let p = parse(GOOD.as_bytes(), 3600).unwrap();
        assert_eq!((p.depth, p.cache.len(), p.steps.len()), (0, 2, 1));
        assert_eq!(p.steps[0].timeout_secs, Some(600));
        assert_eq!(p.steps[0].run, "cargo test\n");
        let min = "steps: [{name: a, image: alpine, run: 'true'}]";
        assert_eq!(parse(min.as_bytes(), 1).unwrap().depth, 1);
    }

    #[test]
    fn built_in_steps() {
        let hook = "steps:\n  - name: n\n    stage: Notify\n    uses: webhook\n    with: {url: 'https://h/x', method: PUT, expect: 204}\n    headers: {X-Team: pay}\n";
        let step = &parse(hook.as_bytes(), 1).unwrap().steps[0];
        assert_eq!(
            (step.stage.as_str(), step.uses.as_str()),
            ("Notify", "webhook")
        );
        assert_eq!((step.image.as_str(), step.run.as_str()), ("", ""));
        assert_eq!(step.with["expect"], "204");
        assert_eq!(step.headers["X-Team"], "pay");
        assert_eq!(step.on_failure, "");
        let one = |rest: &str| parse(format!("steps:\n  - name: a\n    {rest}\n").as_bytes(), 1);
        for good in [
            "uses: secret-scan",
            "uses: dependency-scan\n    with: {severity: 'HIGH,LOW'}",
            "uses: code-scan\n    with: {ruleset: p/ci}",
            "uses: api-test\n    with: {collection: tests/api.json}",
            "uses: browser-test\n    with: {version: 1.56.1, directory: .}",
            "uses: zscan\n    with: {profile: 2eb76212-aa, kind: code, fail_on: none, wait: false}",
            "uses: qa-sephire\n    with: {plan: ef432512, wait: true}\n    on_failure: ignore",
        ] {
            one(good).unwrap();
        }
        for (bad, text) in [
            ("uses: shell", "one of"),
            ("uses: zscan", "profile"),
            ("uses: zscan\n    with: {profile: ../scans}", "profile"),
            (
                "uses: zscan\n    with: {profile: a, fail_on: info}",
                "fail_on",
            ),
            ("uses: qa-sephire\n    with: {plan: a, wait: 'no'}", "wait"),
            ("uses: secret-scan\n    run: x", "no image and no run"),
            ("uses: secret-scan\n    with: {a: b}", "takes no inputs"),
            ("uses: api-test", "collection"),
            (
                "uses: api-test\n    with: {collection: --bail}",
                "inside the repository",
            ),
            (
                "uses: code-scan\n    with: {ruleset: ../x}",
                "inside the repository",
            ),
            (
                "uses: dependency-scan\n    with: {severity: ALL}",
                "severity",
            ),
            ("uses: browser-test\n    with: {version: latest}", "version"),
            (
                "uses: webhook\n    with: {url: 'file:///etc/passwd'}",
                "url",
            ),
            (
                "uses: webhook\n    with: {url: 'https://h', method: 'X Y'}",
                "method",
            ),
            (
                "uses: webhook\n    with: {url: 'https://h'}\n    headers: {'a: b': c}",
                "headers",
            ),
            (
                "uses: webhook\n    with: {url: 'https://h'}\n    headers: {a: \"b\\r\\nc\"}",
                "headers",
            ),
            (
                "uses: secret-scan\n    headers: {a: b}",
                "only for uses: webhook",
            ),
            (
                "image: alpine\n    run: x\n    with: {a: b}",
                "only for a step with uses",
            ),
            ("image: alpine", "missing field `run`"),
            (
                "uses: secret-scan\n    on_failure: retry",
                "stop, continue or ignore",
            ),
        ] {
            let error = one(bad).unwrap_err();
            assert!(error.message.contains(text), "{bad}: {error}");
        }
    }

    #[test]
    fn a_step_lists_the_secrets_it_gets_by_name() {
        let of = |step: &str| parse(format!("steps:\n  - name: a\n    {step}\n").as_bytes(), 1);
        let script = "image: alpine\n    run: x\n    secrets: [NPM_TOKEN, _K2]";
        assert_eq!(of(script).unwrap().steps[0].secrets, ["NPM_TOKEN", "_K2"]);
        of("uses: browser-test\n    with: {version: 1.56.1}\n    secrets: [A]").unwrap();
        let many: Vec<String> = (0..17).map(|i| format!("S{i}")).collect();
        for (list, text) in [
            ("[npm_token]", "A-Z 0-9 _"),
            ("[1ABC]", "A-Z 0-9 _"),
            ("['A B']", "A-Z 0-9 _"),
            ("[CI]", "reserved"),
            ("[PATH]", "reserved"),
            ("[HOME]", "reserved"),
            ("[FLOWGRID_RUN_URL]", "reserved"),
            ("[FG_KEY]", "reserved"),
            ("[GIT_DIR]", "reserved"),
            ("[A, A]", "once"),
            (&format!("[{}]", many.join(", ")), "at most 16"),
            ("A", ""),
        ] {
            let error = of(&format!("image: alpine\n    run: x\n    secrets: {list}")).unwrap_err();
            assert!(error.message.contains(text), "{list}: {error}");
            assert_eq!(error.line, 5, "{list}: {error}");
        }
        let error = of("uses: secret-scan\n    secrets: [A]").unwrap_err();
        assert_eq!((error.step, error.field), (Some(0), Some("secrets")));
    }

    #[test]
    fn refusals_name_the_line() {
        let step = "steps:\n  - name: a\n    image: alpine\n    run: x\n";
        for (file, line, text) in [
            (format!("{step}privileged: true\n"), 5, "privileged"),
            (format!("{step}    privileged: true\n"), 5, "privileged"),
            (format!("{step}deploy: []\n"), 5, "deploy"),
            (
                "steps:\n  - name: &n a\n    image: alpine\n    run: x\n".into(),
                2,
                "anchors",
            ),
            (format!("{step}  - name: *n\n"), 5, "anchor"),
            (
                "steps: &s\n  - {name: a, image: alpine, run: x}\n".into(),
                2,
                "anchors",
            ),
            (
                "steps:\n  - name: !!str a\n    image: alpine\n    run: x\n".into(),
                2,
                "tags",
            ),
            (format!("{step}    run: y\n"), 5, "duplicate"),
            (format!("{step}    <<: {{timeout: 1s}}\n"), 5, ""),
            (format!("{step}---\n{step}"), 5, "documents"),
            (format!("{step}    timeout: 2h\n"), 5, "at most 3600s"),
            (format!("{step}    timeout: '+5s'\n"), 5, "timeout"),
            (format!("cache: [../x]\n{step}"), 1, "cache"),
            (format!("cache: [/root]\n{step}"), 1, "cache"),
            (format!("cache: [.git/hooks]\n{step}"), 1, "cache"),
            ("steps: []\n".into(), 1, "steps"),
            (
                "steps:\n  - name: a\n    image: -v\n    run: x\n".into(),
                3,
                "image",
            ),
            (format!("{step}#{}", "x".repeat(MAX_BYTES)), 5, "larger"),
        ] {
            let error = parse(file.as_bytes(), 3600).unwrap_err();
            assert_eq!(error.line, line, "{file:.200}: {error}");
            assert!(
                error.message.to_lowercase().contains(text),
                "{file:.200}: {error}"
            );
        }
        assert_eq!(parse(b"steps:\n\xff", 1).unwrap_err().line, 2);
        assert!(parse(&[b'['; 60000], 1).is_err());
    }

    #[test]
    fn an_image_names_the_registry_docker_would_ask() {
        let digest = format!("sha256:{}", "a".repeat(64));
        for (image, full) in [
            ("node", "docker.io/library/node"),
            ("node:24", "docker.io/library/node:24"),
            ("acme/x", "docker.io/acme/x"),
            ("index.docker.io/acme/x", "docker.io/acme/x"),
            ("index.docker.io/node", "docker.io/library/node"),
            ("docker.io/node", "docker.io/library/node"),
            ("ghcr.io/acme/app:v1.2", "ghcr.io/acme/app:v1.2"),
            ("localhost/x", "localhost/x"),
            ("localhost:5000/x:1", "localhost:5000/x:1"),
            // No `/`: a name of Docker Hub with a tag, not a host with a port.
            ("localhost:5000", "docker.io/library/localhost:5000"),
            ("GHCR.IO/acme/app", "GHCR.IO/acme/app"),
            ("ghcr.io.example.com/a/b", "ghcr.io.example.com/a/b"),
        ] {
            assert_eq!(
                image_ref(image).map(|r| r.full()).as_deref(),
                Some(full),
                "{image}"
            );
        }
        let pinned = format!("ghcr.io/acme/app:1@{digest}");
        let found = image_ref(&pinned).unwrap();
        assert_eq!(found.repository, "acme/app");
        assert_eq!(found.suffix, format!(":1@{digest}"));
        assert_eq!(found.full(), pinned);
        let short = "ghcr.io/a@sha256:abc";
        for image in [
            "",
            "Node",
            "Acme/x",
            "ghcr.io/",
            "ghcr.io//a",
            "ghcr.io/Acme/x",
            "ghcr.io/a/../b",
            "ghcr.io/a:",
            "ghcr.io/a:-x",
            "-a.io/x",
            "a.io:x/y",
            "ghcr.io/a@sha1:abc",
            short,
        ] {
            assert_eq!(image_ref(image), None, "{image}");
        }
    }
}
