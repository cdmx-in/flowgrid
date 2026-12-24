//! What a scanner's report (SARIF) says, in our words. A report is written by a program that
//! has just read a hostile repository, so nothing in it is trusted: the route bounds its size,
//! this file bounds how many of anything it keeps in memory, the work is one pass, and no
//! source text comes out. A line of code is used to tell findings apart, and only its keyed
//! hash is kept.

use serde::de::{Deserializer, Error as _, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::marker::PhantomData;

/// Most distinct findings of one report. More fails the check: a cut list could hide the one
/// that matters.
pub const MAX_FINDINGS: usize = 10_000;
/// Most results, and rules, a report may list before it is refused.
const MAX_RESULTS: usize = 50_000;
const MAX_RULES: usize = 20_000;
const TITLE_CHARS: usize = 300;
/// How much of a title is redacted before it is cut, so that the cut never halves a secret
/// into something the redaction does not know.
const TITLE_READ: usize = 2_000;
const PATH_CHARS: usize = 500;
const RULE_CHARS: usize = 200;

/// One finding of a report, with its repeats counted.
#[derive(Debug, Serialize, PartialEq)]
pub struct Found {
    pub fingerprint: String,
    pub rule: String,
    pub severity: &'static str,
    pub path: String,
    /// Of the first place.
    pub line: i64,
    pub title: String,
    pub count: i64,
}

/// A list that stops being read at `N`.
struct Capped<T, const N: usize>(Vec<T>);

impl<T, const N: usize> Default for Capped<T, N> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for Capped<T, N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Each<T, const N: usize>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for Each<T, N> {
            type Value = Capped<T, N>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(item) = seq.next_element()? {
                    if out.len() == N {
                        return Err(A::Error::custom("too many items"));
                    }
                    out.push(item);
                }
                Ok(Capped(out))
            }
        }
        d.deserialize_seq(Each(PhantomData))
    }
}

/// The first of a list, and nothing kept of the rest.
struct First<T>(Option<T>);

impl<T> Default for First<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for First<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct One<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for One<T> {
            type Value = First<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let first = seq.next_element()?;
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(First(first))
            }
        }
        d.deserialize_seq(One(PhantomData))
    }
}

#[derive(Deserialize)]
struct Report {
    runs: Capped<Run, 4>,
}

#[derive(Deserialize)]
struct Run {
    #[serde(default)]
    tool: Tool,
    /// Required: a report without the list says nothing, not "nothing found".
    results: Capped<Entry, MAX_RESULTS>,
}

#[derive(Deserialize, Default)]
struct Tool {
    #[serde(default)]
    driver: Driver,
}

#[derive(Deserialize, Default)]
struct Driver {
    #[serde(default)]
    rules: Capped<Rule, MAX_RULES>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Rule {
    id: String,
    #[serde(default)]
    short_description: Text,
    #[serde(default)]
    full_description: Text,
    #[serde(default)]
    default_configuration: Configuration,
    #[serde(default)]
    properties: Properties,
}

#[derive(Deserialize, Default)]
struct Text {
    #[serde(default)]
    text: String,
}

#[derive(Deserialize, Default)]
struct Configuration {
    level: Option<String>,
}

#[derive(Deserialize, Default)]
struct Properties {
    #[serde(rename = "security-severity")]
    security_severity: Option<String>,
}

/// One result. `suppressions` is not read: a comment in the code that asks a scanner to look
/// away has no say here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    rule_id: String,
    level: Option<String>,
    #[serde(default)]
    message: Text,
    #[serde(default)]
    locations: First<Location>,
    #[serde(default)]
    partial_fingerprints: Marks,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Marks {
    secret_sha256: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Location {
    #[serde(default)]
    physical_location: Physical,
    #[serde(default)]
    message: Text,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Physical {
    #[serde(default)]
    artifact_location: Artifact,
    #[serde(default)]
    region: Region,
}

#[derive(Deserialize, Default)]
struct Artifact {
    #[serde(default)]
    uri: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Region {
    #[serde(default)]
    start_line: i64,
    #[serde(default)]
    snippet: Text,
}

fn level(level: Option<&str>) -> &'static str {
    match level {
        Some("error") => "high",
        Some("note" | "none") => "low",
        // SARIF's default is a warning.
        _ => "medium",
    }
}

fn severity(tool: &str, entry: &Entry, rule: Option<&Rule>) -> &'static str {
    // A secret is a secret: the gate blocks every new one whatever this says.
    if tool == "gitleaks" {
        return "high";
    }
    let score = rule
        .and_then(|r| r.properties.security_severity.as_deref())
        .and_then(|s| s.parse::<f64>().ok());
    match score {
        Some(s) if s >= 9.0 => "critical",
        Some(s) if s >= 7.0 => "high",
        Some(s) if s >= 4.0 => "medium",
        Some(_) => "low",
        None => level(
            entry
                .level
                .as_deref()
                .or_else(|| rule?.default_configuration.level.as_deref()),
        ),
    }
}

/// The first `max` characters, with no control character: a name, not a text.
fn name(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// One line of at most `TITLE_CHARS`, with what looks like a secret taken out.
fn title(text: &str) -> String {
    let read: String = text.chars().take(TITLE_READ).collect();
    let clean = super::explain::cleaned(&read);
    let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(TITLE_CHARS).collect()
}

/// `path: package@version`, as Trivy says where a vulnerable package is.
fn package(location: &Location) -> Option<&str> {
    let (_, package) = location.message.text.split_once(": ")?;
    let (name, version) = package.rsplit_once('@')?;
    (!name.is_empty() && !version.is_empty() && !package.contains(' ')).then_some(package)
}

/// What a finding is, for one tool: its title and what tells it from another of the same rule
/// in the same file.
fn identity(
    tool: &str,
    entry: &Entry,
    rule: Option<&Rule>,
) -> Result<(String, String), &'static str> {
    let location = entry.locations.0.as_ref();
    let short = rule.map_or("", |r| r.short_description.text.as_str());
    Ok(match tool {
        "gitleaks" => {
            let hash = entry
                .partial_fingerprints
                .secret_sha256
                .clone()
                .ok_or("a secret without its hash")?;
            (entry.message.text.clone(), hash)
        }
        "trivy" => match location.and_then(package) {
            // The version is not part of it: a partial upgrade must not read as a new finding.
            Some(found) => (
                format!("{found}: {short}"),
                found.rsplit_once('@').map_or("", |(n, _)| n).to_owned(),
            ),
            None if !short.is_empty() => (short.to_owned(), String::new()),
            None => (entry.message.text.clone(), String::new()),
        },
        // The rule's own text, where the code's words are still `$NAMES`: the result's message
        // may quote the code.
        _ => {
            let full = rule.map_or("", |r| r.full_description.text.as_str());
            let text = if full.is_empty() { short } else { full };
            let snippet = location.map_or("", |l| l.physical_location.region.snippet.text.as_str());
            let words = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
            (text.to_owned(), words)
        }
    })
}

/// The findings of one tool's report. `tag` is the keyed hash that becomes the fingerprint.
pub fn parse(
    tool: &str,
    report: &[u8],
    tag: impl Fn(&[u8]) -> String,
) -> Result<Vec<Found>, &'static str> {
    let report: Report = serde_json::from_slice(report)
        .map_err(|_| "it is not a report this server can read, or it lists too much")?;
    if report.runs.0.is_empty() {
        return Err("it holds no run of a scanner");
    }
    let mut found: Vec<Found> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for run in &report.runs.0 {
        let rules: HashMap<&str, &Rule> = run
            .tool
            .driver
            .rules
            .0
            .iter()
            .map(|r| (r.id.as_str(), r))
            .collect();
        for entry in &run.results.0 {
            let rule = rules.get(entry.rule_id.as_str()).copied();
            let location = entry.locations.0.as_ref();
            let path = location.map_or("", |l| l.physical_location.artifact_location.uri.as_str());
            let (text, mark) = identity(tool, entry, rule)?;
            let rule_name = name(&entry.rule_id, RULE_CHARS);
            if rule_name.is_empty() {
                return Err("a result without a rule");
            }
            let fingerprint = tag([tool, &rule_name, path, &mark].join("\0").as_bytes());
            if let Some(&at) = seen.get(&fingerprint) {
                found[at].count += 1;
                continue;
            }
            if found.len() == MAX_FINDINGS {
                return Err("more than 10000 findings");
            }
            seen.insert(fingerprint.clone(), found.len());
            found.push(Found {
                fingerprint,
                rule: rule_name,
                severity: severity(tool, entry, rule),
                path: name(path, PATH_CHARS),
                line: location.map_or(0, |l| l.physical_location.region.start_line.max(0)),
                title: title(&text),
                count: 1,
            });
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn tag(data: &[u8]) -> String {
        crate::server::auth::hash_token(&String::from_utf8_lossy(data))
    }

    fn report(rules: Value, results: Value) -> Vec<u8> {
        json!({"runs": [{"tool": {"driver": {"rules": rules}}, "results": results}]})
            .to_string()
            .into_bytes()
    }

    fn at(rule: &str, path: &str, line: i64, snippet: &str) -> Value {
        json!({"ruleId": rule, "message": {"text": "m"}, "locations": [{"physicalLocation": {
            "artifactLocation": {"uri": path},
            "region": {"startLine": line, "snippet": {"text": snippet}}}}]})
    }

    #[test]
    fn each_tool_says_how_bad_and_what_is_the_same_finding() -> Result<(), &'static str> {
        // Semgrep: the rule's level, the line's words, and a suppression that changes nothing.
        let rules = json!([{"id": "r", "defaultConfiguration": {"level": "error"},
                            "fullDescription": {"text": "Do not run $CMD"}}]);
        let mut asked = at("r", "a.py", 3, "  run(x)   # nosemgrep");
        asked["suppressions"] = json!([{"kind": "inSource"}]);
        let results = json!([
            at("r", "a.py", 1, "run(x) # nosemgrep"),
            asked,
            at("r", "a.py", 9, "run(y)")
        ]);
        let found = parse("semgrep", &report(rules, results), tag)?;
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].count, found[0].line, found[0].severity),
            (2, 1, "high")
        );
        assert_eq!(found[0].title, "Do not run $CMD");

        // Trivy: the score, and the package without its version.
        let rules = json!([{"id": "CVE-1", "shortDescription": {"text": "bad"},
                            "properties": {"security-severity": "9.8"}}]);
        let package = |version: &str| {
            let mut r = at("CVE-1", "requirements.txt", 1, "");
            r["locations"][0]["message"] =
                json!({"text": format!("requirements.txt: @a/b@{version}")});
            r
        };
        let old = parse(
            "trivy",
            &report(rules.clone(), json!([package("1.0")])),
            tag,
        )?;
        let new = parse("trivy", &report(rules, json!([package("1.1")])), tag)?;
        assert_eq!(
            (old[0].severity, old[0].title.as_str()),
            ("critical", "@a/b@1.0: bad")
        );
        assert_eq!(old[0].fingerprint, new[0].fingerprint);

        // gitleaks: two secrets of one rule in one file are two findings.
        let secret = |hash: &str| {
            let mut r = at("github-pat", "a.py", 1, "");
            r["partialFingerprints"] = json!({"secretSha256": hash});
            r
        };
        let two = parse(
            "gitleaks",
            &report(json!([]), json!([secret("1"), secret("2")])),
            tag,
        )?;
        assert_eq!(two.len(), 2);
        let without = json!([at("github-pat", "a.py", 1, "")]);
        assert!(parse("gitleaks", &report(json!([]), without), tag).is_err());
        Ok(())
    }

    #[test]
    fn a_hostile_report_is_refused_or_cut_never_trusted() -> Result<(), &'static str> {
        for bad in [
            &b""[..],
            b"not json",
            b"{}",
            b"{\"runs\":[]}",
            b"{\"runs\":[{}]}",
            b"{\"runs\":[{\"results\":null}]}",
            b"{\"runs\":[{\"results\":[{\"ruleId\":\"\"}]}]}",
            b"{\"runs\":[{\"results\":[{\"ruleId\":7}]}]}",
            b"\xff\xfe",
        ] {
            assert!(
                parse("semgrep", bad, tag).is_err(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
        // Nesting deeper than any stack, in a field nothing reads and in one that is read.
        let deep = "[".repeat(1_000_000);
        let ignored = format!("{{\"runs\":[{{\"results\":[],\"x\":{deep}");
        assert!(parse("semgrep", ignored.as_bytes(), tag).is_err());
        let read = format!("{{\"runs\":{deep}");
        assert!(parse("semgrep", read.as_bytes(), tag).is_err());
        // Millions of nearly empty results cost a few bytes each to send.
        let many = vec![json!({"ruleId": "r"}); MAX_RESULTS + 1];
        assert!(parse("semgrep", &report(json!([]), json!(many)), tag).is_err());
        let distinct: Vec<Value> = (0..=MAX_FINDINGS)
            .map(|i| at("r", &format!("{i}"), 1, ""))
            .collect();
        assert_eq!(
            parse("semgrep", &report(json!([]), json!(distinct)), tag),
            Err("more than 10000 findings")
        );
        // Long and odd values are cut and cleaned; a token in a title does not stay.
        let token = format!("ghp_{}", "a1B2".repeat(9));
        let rules = json!([{"id": "r", "fullDescription":
            {"text": format!("key {token} \u{1b}[31m{}", "x".repeat(100_000))}}]);
        let odd = at(
            "r",
            &format!("../../etc/{}\n\0", "p".repeat(10_000)),
            -5,
            "s",
        );
        let found = parse("semgrep", &report(rules, json!([odd])), tag)?;
        let found = &found[0];
        assert!(!found.title.contains(&token) && !found.title.contains('\u{1b}'));
        assert!(found.title.chars().count() <= TITLE_CHARS);
        assert!(found.path.chars().count() <= PATH_CHARS && !found.path.contains(['\n', '\0']));
        assert_eq!(found.line, 0);
        Ok(())
    }
}
