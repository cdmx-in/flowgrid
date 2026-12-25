//! The steps the runner has built in (`uses:` in the pipeline): a pinned image and a fixed
//! command for each. As in [`super::clone`], a value from the pipeline is only ever one
//! argument or one variable, never part of a script. `pipeline.rs` checked the inputs on the
//! server.
//!
//! The `gate-*` steps are the server's security check. A pipeline cannot name them: the parser
//! takes only the types of [`crate::pipeline::ACTIONS`].

use super::clone;
use anyhow::{Context, bail};
use serde_json::Value;
use std::collections::BTreeMap;

const GITLEAKS: &str =
    "zricethezav/gitleaks@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f";
const TRIVY: &str =
    "aquasec/trivy@sha256:6c905f47039ccead7e05e9c452b9a880e02d5a410d7eb6b70fa71fd9f7f54a36";
const SEMGREP: &str =
    "semgrep/semgrep@sha256:7addb2e70ff1a67e571b3b5ace219c6148b3cb0ba533008a6e1cf5d6ef164402";
const NEWMAN: &str =
    "postman/newman@sha256:d9b5e780ead0026bbb37f3759cd7b10fc8a88cd4030c8266a7c5e343d75a5198";
const CURL: &str =
    "curlimages/curl@sha256:7e4453d5b75226300a567e6b7b865d8c0da503d1550bbf5cd57849d69c8d9d4c";
const NODE: &str = "node@sha256:5f34ae846dc28d3666d2929d94301a3cf79ca946c36f467525ee869dfb171e33";

/// Starts a ZScan scan or a QA Sephire test plan and, unless told not to, waits for its verdict.
const TRIGGER: &str = include_str!("trigger.js");

/// `$1` is the directory.
const BROWSER: &str = r#"cd -- "$1" && npm ci && npx playwright test"#;

/// `$1` is the address, `$2` the expected status (empty: any 2xx), the rest are curl's options.
const WEBHOOK: &str = r#"url=$1 expect=$2; shift 2
status=$(curl -sS -g --proto =http,https -o /tmp/reply -w '%{http_code}' "$@" -- "$url") || exit 1
head -c 4096 /tmp/reply 2>/dev/null; echo
echo "flowgrid: HTTP $status"
case "$expect" in
  "") case "$status" in 2??) ;; *) exit 1 ;; esac ;;
  *) [ "$status" = "$expect" ] ;;
esac"#;

/// Before the scanners: the commit is the run's, its files are as committed, and nothing the
/// repository holds tells a scanner what to leave out. What is changed here is a copy that nothing
/// builds from.
///
/// - The checkout followed the repository's `.gitattributes`, which can rewrite files (as UTF-16,
///   say) into something no scanner reads. `.git/info/attributes` outranks them, and every file is
///   checked out again.
/// - Where a scanner has a flag that keeps it from reading a file of the repository, the flag is
///   what does it (see `GITLEAKS_SCAN`, `SEMGREP_SCAN` and `trivy`). Two have none: the
///   `.gitleaksignore` at the root, and the module manifest Trivy takes for what `terraform init`
///   wrote. They are renamed, whatever they are, not removed: what they hold is scanned. A name
///   that cannot be made fails the step.
/// - Trivy has no flag to switch its inline ignore comments off. It reads one by its first word,
///   `trivy:` or `tfsec:`, and whatever may stand between that and `ignore`: the word is changed,
///   byte by byte whatever the file's encoding.
///
/// At a new image of a scanner, check again what it reads from the repository.
// ponytail: one grep for each file. Batch them if a large repository makes this step slow.
const PREPARE: &str = r#"set -eu
[ -d .git ]
[ "$(git rev-parse HEAD)" = "$FLOWGRID_COMMIT" ]
mkdir -p .git/info
echo '* -text !eol !ident !filter !working-tree-encoding' > .git/info/attributes
find . -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
rm -f .git/index
git reset -q --hard "$FLOWGRID_COMMIT"
find . -depth ! -path ./.git ! -path './.git/*' \( -path ./.gitleaksignore -o -name modules.json \) \
  -exec sh -ec 'for f do
    to=${f%/*}/flowgrid-kept-${f##*/}
    while [ -e "$to" ] || [ -L "$to" ]; do to=$to-; done
    mv -- "$f" "$to"
  done' sh {} +
LC_ALL=C find . -path ./.git -prune -o -type f -exec grep -qE '(trivy|tfsec):' {} \; \
  -exec sed -i -e 's/trivy:/trivy-off:/g' -e 's/tfsec:/tfsec-off:/g' {} +"#;

/// gitleaks' report, as much SARIF as the server reads. A secret leaves the container only as
/// its SHA-256, which tells two secrets apart and lets neither be read.
const GITLEAKS_REPORT: &str = r#"{"runs":[{"results":[
{{- range $i, $f := . }}{{ if $i }},{{ end }}
{"ruleId":{{ toJson $f.RuleID }},"message":{"text":{{ toJson $f.Description }}},"partialFingerprints":{"secretSha256":"{{ sha256sum $f.Secret }}"},"locations":[{"physicalLocation":{"artifactLocation":{"uri":{{ toJson (replace "\x01" "." $f.File) }}},"region":{"startLine":{{ $f.StartLine }}}}}]}
{{- end }}
]}]}"#;

/// gitleaks' own rules, with nothing passed over by its path: its defaults leave out
/// `node_modules/`, `vendor/`, images, lock files and more. See the file's head.
const GITLEAKS_RULES: &str = include_str!("gitleaks.toml");

/// `$1` is the report's template, `$2` the rules. `--config` comes before anything of the
/// repository in gitleaks' order: its `.gitleaks.toml`, whatever that is, is not read.
///
/// gitleaks scans a copy, for two things it silently passes over:
/// - A file with `.gz`, `.zip`, `.br`, `.tar` and the like anywhere in its name (or ending in `.lz`
///   or `.mz`) is taken for an archive: `app.zip.env`, `db.browser.js`. In the copy that dot is the
///   byte 1, which the report's template turns back. The names are those of the archive library of
///   the pinned version, in any case, with its `İ` that lowers to `i`.
/// - A token in UTF-16: a file with a byte order mark loses its NULs.
// ponytail: gitleaks also leaves out a file whose first bytes say it is a program, a database, a
// PDF or an archive (not an image), and has no switch for that.
const GITLEAKS_SCAN: &str = r#"set -eu
export LC_ALL=C
printf %s "$1" > /tmp/report.tmpl
printf %s "$2" > /tmp/rules.toml
mkdir /tmp/tree
find . -mindepth 1 -maxdepth 1 ! -name .git -exec sh -ec 'cp -RP -- "$@" /tmp/tree/' sh {} +
cd /tmp/tree
find . -type f \( -iname '*.7z*' -o -iname '*.br*' -o -iname '*.bz2*' -o -iname '*.gz*' \
  -o -iname '*.lz*' -o -iname '*.mz*' -o -iname '*.rar*' -o -iname '*.s[2z]*' -o -iname '*.tar*' \
  -o -iname '*.xz*' -o -iname '*.z*' \) -exec sh -ec 'mark=$(printf "\001")
  for f do
    name=${f##*/}
    new=$(printf "%s/" "$name" | sed -E "s/\.(7z|br|bz2|gz|lz|mz|rar|s2|sz|tar|xz|z(i|İ)p|zz|zst)/$mark\1/gI")
    [ "$new" != "$name/" ] || continue
    to=${f%/*}/${new%/}
    if [ -e "$to" ] || [ -L "$to" ]; then echo "flowgrid: no name to scan $f by" >&2; exit 1; fi
    mv -- "$f" "$to"
  done' sh {} +
find . -type f -exec grep -q -e "^$(printf '\377\376')" -e "^$(printf '\376\377')" {} \; \
  -exec sh -ec 'for f do tr -d "\000" < "$f" > /tmp/narrow; cat /tmp/narrow > "$f"; done' sh {} +
exec gitleaks dir . --config /tmp/rules.toml --no-banner --exit-code 0 --ignore-gitleaks-allow \
  --report-format template --report-template /tmp/report.tmpl --report-path -"#;

/// Semgrep, and then what it did not read is put in its report: of a file left out for its size
/// the report says nothing. Each such file is counted, and is a finding of its own, so that
/// padding a file past the limit does not hide what is in it: a new one blocks until a
/// maintainer excepts it. Without limits a large bundle takes more
/// memory than a step has, and its commit can never pass: Semgrep's own size limit, a time for
/// each rule on a file (said in the report when it is met), and one worker: it would start one
/// for each of the host's cores, and two on large bundles come close to a step's memory. `-I`: the current directory is the repository's, and no module of its
/// own is loaded from it.
///
/// No `.semgrepignore` of the repository is read, and none of Semgrep's own list of paths to
/// leave out (tests, `node_modules`): only `.git`. Semgrep ends with 0 when a part of it could
/// not run, and then it has not read the files: that fails the step. It also says nothing of a
/// file or directory whose name is not UTF-8, which it does not read: one fails the step.
const SEMGREP_SCAN: &str = r#"semgrep scan --config p/default --disable-nosem --no-git-ignore \
  --x-ignore-semgrepignore-files --exclude=.git --disable-version-check --metrics=off --max-target-bytes=1000000 --timeout=30 --jobs=1 \
  --verbose --sarif-output=/tmp/report.sarif --json-output=/tmp/report.json . >/dev/null 2>/tmp/said
code=$?
sed -n '/Scan Summary/,$p' /tmp/said >&2
grep -qE 'RPC response indicated an error|incorrect kind of RPC response' /tmp/said && code=2
[ "$code" = 0 ] || { tail -n 40 /tmp/said >&2; exit "$code"; }
exec python3 -I -c 'import json, os, sys
def stop(error):
    raise error
for top, dirs, files in os.walk(b".", onerror=stop):
    dirs[:] = [d for d in dirs if d != b".git"]
    for name in dirs + files:
        try:
            name.decode()
        except UnicodeDecodeError:
            sys.exit(f"flowgrid: Semgrep does not read a name that is not UTF-8: {os.path.join(top, name)!r}")
report = json.load(open("/tmp/report.sarif"))
run = report["runs"][0]
said = run["invocations"][0]["toolExecutionNotifications"]
skipped = json.load(open("/tmp/report.json"))["paths"]["skipped"]
big = [s["path"] for s in skipped if s["reason"] == "exceeded_size_limit"]
if big:
    text = {"text": "Over 1 MB, so Semgrep did not read this file"}
    run["tool"]["driver"].setdefault("rules", []).append({"id": "flowgrid.not-scanned", "fullDescription": text})
for path in big:
    line = " ".join(path.splitlines())
    print("flowgrid: over 1 MB, not read by Semgrep:", line, file=sys.stderr)
    # The words the server takes for a file that was not scanned.
    said.append({"message": {"text": f"Skipped when running the size limit on {line}:"}})
    place = {"physicalLocation": {"artifactLocation": {"uri": path}}}
    run["results"].append({"ruleId": "flowgrid.not-scanned", "level": "error", "message": text, "locations": [place]})
json.dump(report, sys.stdout)'"#;

/// Trivy's misconfigurations, as much SARIF as the server reads. Its own SARIF gives the server
/// nothing to tell two hits of one rule in one file apart. The snippet here does: the resource
/// (or, without one, what the check says) and the first line of the cause. The server keeps only
/// its keyed hash.
const TRIVY_CONFIG_REPORT: &str = r#"{"runs":[{"results":[
{{- $comma := "" }}
{{- range . }}{{ $file := .Target }}{{ range .Misconfigurations }}
{{- $line := "" }}{{ with .CauseMetadata.Code.Lines }}{{ $line = (index . 0).Content }}{{ end }}{{ $comma }}{{ $comma = "," }}
{"ruleId":{{ toJson .ID }},"level":{{ toJson (lower .Severity) }},"message":{"text":{{ toJson .Title }}},"locations":[{"physicalLocation":{"artifactLocation":{"uri":{{ toJson $file }}},"region":{"startLine":{{ .CauseMetadata.StartLine }},"snippet":{"text":{{ toJson (print (default .Message .CauseMetadata.Resource) "\n" $line) }}}}}}]}
{{- end }}{{ end }}
]}]}"#;

/// One of Trivy's two scans in a check. `--config ''` and `--ignorefile ''` are what keeps the
/// repository's trivy.yaml and .trivyignore out. Exit 0 with findings: the server decides.
fn trivy(scanner: &str, more: &[&str]) -> Vec<String> {
    let mut command = words(&["trivy", "fs", "--scanners", scanner]);
    command.extend(words(&["--config", "", "--ignorefile", ""]));
    command.extend(words(&["--exit-code", "0", "--no-progress"]));
    command.extend(words(more));
    command.push(".".to_owned());
    command
}

/// Trivy leaves out `dev`, `sys` and `proc` at the top of what it scans, has no switch for that
/// and says nothing. So the two Trivy scans of a check have the workspace one folder down, at
/// [`UNDER`], and scan [`ABOVE`]: no folder of the repository is a top one. The runner then takes
/// the `w/` out of the report again ([`without_folder`]).
pub const ABOVE: &str = "/scan";
pub const UNDER: &str = "/scan/w";

pub fn from_above(uses: &str) -> bool {
    matches!(uses, "gate-trivy" | "gate-trivy-config")
}

/// A report of a scan of [`ABOVE`], with each path as the repository has it: `w/` is taken from
/// the start of every `uri` and `text`. `text` too, because Trivy names the file in what tells two
/// findings apart (a CloudFormation resource is `path:lines`), and a finding must stay what it
/// was. What is no JSON is returned as it is, for the server to refuse.
pub fn without_folder(report: Vec<u8>) -> Vec<u8> {
    fn strip(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(strip),
            Value::Object(fields) => {
                for (key, value) in fields {
                    match value {
                        Value::String(text) if key == "uri" || key == "text" => {
                            if let Some(rest) = text.strip_prefix("w/") {
                                *text = rest.to_owned();
                            }
                        }
                        value => strip(value),
                    }
                }
            }
            _ => {}
        }
    }
    let Ok(mut parsed) = serde_json::from_slice(&report) else {
        return report;
    };
    strip(&mut parsed);
    serde_json::to_vec(&parsed).unwrap_or(report)
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|&w| w.to_owned()).collect()
}

/// What a built-in step runs: an image, a command (the first word is the entry point) and what
/// is added to its environment.
#[derive(Debug)]
pub struct Action {
    pub image: String,
    pub command: Vec<String>,
    pub env: Vec<String>,
    /// Its standard output is a report for the server, and the workspace is read-only to it.
    pub report: bool,
}

/// Whether a built-in step runs with no network. Trivy fetches every Terraform module source a
/// repository names, which is an address of the choosing of whoever pushed: the scan of the
/// configuration has none to fetch with, and gitleaks needs none.
pub fn offline(uses: &str) -> bool {
    matches!(uses, "gate-gitleaks" | "gate-trivy-config")
}

/// `host` reads the runner's own environment: where ZScan and QA Sephire are, and their keys.
/// Neither is ever in a pipeline, so a key only goes where the runner's operator said.
pub fn action(
    uses: &str,
    with: &BTreeMap<String, String>,
    headers: &BTreeMap<String, String>,
    host: impl Fn(&str) -> Option<String>,
) -> anyhow::Result<Action> {
    let get = |key: &str, default: &'static str| with.get(key).map_or(default, String::as_str);
    let mut env = Vec::new();
    let mut report = false;
    let (image, command) = match uses {
        "gate-prepare" => (clone::IMAGE, words(&["/bin/sh", "-c", PREPARE])),
        "gate-gitleaks" => {
            report = true;
            let script = ["/bin/sh", "-c", GITLEAKS_SCAN, "sh"];
            let command = [&script[..], &[GITLEAKS_REPORT, GITLEAKS_RULES]].concat();
            (GITLEAKS, words(&command))
        }
        // Without `--offline-scan` a pom.xml names the servers Trivy asks.
        "gate-trivy" | "gate-trivy-config" => {
            report = true;
            // Or a credential lookup asks the host's metadata service.
            env.push("AWS_EC2_METADATA_DISABLED=true".to_owned());
            let command = if uses == "gate-trivy" {
                trivy(
                    "vuln",
                    // A lock file can call anything a development dependency.
                    &["--offline-scan", "--include-dev-deps", "--format", "sarif"],
                )
            } else {
                // It has no network: see `offline`. The checks are the image's own.
                let template = ["--format", "template", "--template", TRIVY_CONFIG_REPORT];
                trivy(
                    "misconfig",
                    &[&["--skip-check-update"][..], &template].concat(),
                )
            };
            (TRIVY, command)
        }
        "gate-semgrep" => {
            report = true;
            (SEMGREP, words(&["/bin/sh", "-c", SEMGREP_SCAN]))
        }
        "secret-scan" => (
            GITLEAKS,
            words(&[
                "gitleaks",
                "dir",
                ".",
                "--redact",
                "--no-banner",
                "--verbose",
            ]),
        ),
        "dependency-scan" => (
            TRIVY,
            words(&[
                "trivy",
                "fs",
                "--scanners",
                "vuln,misconfig",
                "--severity",
                get("severity", "HIGH,CRITICAL"),
                "--exit-code",
                "1",
                "--no-progress",
                ".",
            ]),
        ),
        "code-scan" => (
            SEMGREP,
            words(&[
                "semgrep",
                "scan",
                "--config",
                get("ruleset", "p/default"),
                "--error",
                "--metrics=off",
                ".",
            ]),
        ),
        "api-test" => {
            let mut command = words(&["newman", "run", get("collection", "")]);
            if let Some(environment) = with.get("environment") {
                command.extend(words(&["-e", environment]));
            }
            (NEWMAN, command)
        }
        // Not pinned by digest: the browsers must match the Playwright the project installs.
        "browser-test" => {
            return Ok(Action {
                image: format!("mcr.microsoft.com/playwright:v{}-noble", get("version", "")),
                command: words(&["/bin/sh", "-c", BROWSER, "sh", get("directory", ".")]),
                env,
                report,
            });
        }
        "webhook" => (CURL, webhook(with, headers)),
        "zscan" | "qa-sephire" => {
            let (prefix, target) = if uses == "zscan" {
                ("FLOWGRID_ZSCAN", "profile")
            } else {
                ("FLOWGRID_QASEPHIRE", "plan")
            };
            for (name, from) in [("FG_URL", "URL"), ("FG_KEY", "KEY")] {
                let from = format!("{prefix}_{from}");
                let value = host(&from)
                    .filter(|v| !v.is_empty())
                    .with_context(|| format!("this runner has no {from}: its operator adds it"))?;
                env.push(format!("{name}={value}"));
            }
            env.extend([
                format!("FG_TOOL={uses}"),
                format!("FG_TARGET={}", get(target, "")),
                format!("FG_KIND={}", get("kind", "web")),
                format!("FG_FAIL_ON={}", get("fail_on", "high")),
                format!("FG_WAIT={}", get("wait", "true")),
            ]);
            (NODE, words(&["node", "-e", TRIGGER]))
        }
        _ => bail!("this runner has no step type {uses:?}: upgrade it"),
    };
    Ok(Action {
        image: image.to_owned(),
        command,
        env,
        report,
    })
}

fn webhook(with: &BTreeMap<String, String>, headers: &BTreeMap<String, String>) -> Vec<String> {
    let get = |key: &str| with.get(key).map_or("", String::as_str);
    let mut command = words(&["/bin/sh", "-c", WEBHOOK, "sh", get("url"), get("expect")]);
    match with.get("method").map_or("POST", String::as_str) {
        // `-X HEAD` would wait for a body that never comes.
        "HEAD" => command.push("-I".into()),
        method => command.extend(words(&["-X", method])),
    }
    for (name, value) in headers {
        // curl reads "Name:" as "do not send it"; an empty value is written "Name;".
        let header = if value.is_empty() {
            format!("{name};")
        } else {
            format!("{name}: {value}")
        };
        command.extend(["-H".into(), header]);
    }
    if let Some(body) = with.get("body") {
        let typed = headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case("content-type"));
        if !typed && body.trim_start().starts_with(['{', '[']) {
            command.extend(words(&["-H", "Content-Type: application/json"]));
        }
        // Not `--data-binary`: that one reads a file when the body starts with `@`.
        command.extend(words(&["--data-raw", body]));
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    #[test]
    fn every_type_the_parser_takes_is_built_in() {
        for (uses, _) in crate::pipeline::ACTIONS {
            let built = action(uses, &map(&[]), &map(&[]), |_| Some("x".into())).unwrap();
            assert!(
                !built.image.is_empty() && !built.command.is_empty(),
                "{uses}"
            );
        }
        assert!(action("shell", &map(&[]), &map(&[]), |_| None).is_err());
    }

    /// What the flags are for: no file is skipped for its size or given up on, and Trivy asks
    /// no server a file names, nor the host's metadata service.
    #[test]
    fn the_checks_scans_are_bounded_and_fetch_little() -> anyhow::Result<()> {
        let built = |uses: &str| action(uses, &map(&[]), &map(&[]), |_| None);
        // Semgrep is bounded, and what that leaves out is counted. A module of the repository
        // is not loaded by the script that says so.
        let code = built("gate-semgrep")?.command.join(" ");
        for part in [
            // No file of the repository says what is left out.
            "--x-ignore-semgrepignore-files",
            "--exclude=.git",
            "--max-target-bytes=1000000",
            "--timeout=30",
            "--jobs=1",
            "exceeded_size_limit",
            "python3 -I",
        ] {
            assert!(code.contains(part), "{part}");
        }
        for uses in ["gate-trivy", "gate-trivy-config"] {
            let action = built(uses)?;
            assert_eq!(action.env, ["AWS_EC2_METADATA_DISABLED=true"], "{uses}");
            assert!(action.report, "{uses}");
            assert_eq!(action.command.last().map(String::as_str), Some("."));
        }
        assert!(from_above("gate-trivy") && from_above("gate-trivy-config"));
        for uses in [
            "gate-prepare",
            "gate-gitleaks",
            "gate-semgrep",
            "dependency-scan",
        ] {
            assert!(!from_above(uses), "{uses}");
        }
        // What the repository names is not fetched.
        assert!(offline("gate-gitleaks") && offline("gate-trivy-config"));
        for uses in ["gate-prepare", "gate-trivy", "gate-semgrep", "secret-scan"] {
            assert!(!offline(uses), "{uses}");
        }
        let config = built("gate-trivy-config")?.command;
        assert!(config.iter().any(|w| w == "--skip-check-update"));
        let dependencies = built("gate-trivy")?.command;
        for flag in ["--offline-scan", "--include-dev-deps"] {
            assert!(dependencies.iter().any(|w| w == flag), "{flag}");
        }
        Ok(())
    }

    /// Only the folder the scan adds goes, from the path and from what tells findings apart.
    #[test]
    fn a_report_of_a_scan_from_above_names_the_repositorys_paths() -> anyhow::Result<()> {
        assert_eq!(UNDER, format!("{ABOVE}/w"));
        let report = json!({"runs": [{"results": [{"ruleId": "w/r", "locations": [{
            "message": {"text": "w/w/a.yaml: p@1"},
            "physicalLocation": {"artifactLocation": {"uri": "w/w/a.yaml"},
                "region": {"startLine": 3, "snippet": {"text": "w/w/a.yaml:3-6\n  B:"}}}}]}]}]});
        let report: Value = serde_json::from_slice(&without_folder(report.to_string().into()))?;
        let result = &report["runs"][0]["results"][0];
        let place = &result["locations"][0]["physicalLocation"];
        assert_eq!(place["artifactLocation"]["uri"], "w/a.yaml");
        assert_eq!(place["region"]["snippet"]["text"], "w/a.yaml:3-6\n  B:");
        assert_eq!(result["locations"][0]["message"]["text"], "w/a.yaml: p@1");
        assert_eq!(result["ruleId"], "w/r");
        assert_eq!(without_folder(b"cut off {".to_vec()), b"cut off {");
        Ok(())
    }

    /// The two Trivy scans of a check, run with the pinned image and mounted as the runner mounts
    /// them: no folder of the repository is passed over for its name, and what was found with the
    /// workspace at its own place is found as the same finding. CI runs it.
    #[test]
    #[ignore = "needs Docker and the network: cargo test --bin flowgrid -- --ignored trivy_reads"]
    fn trivy_reads_every_folder_of_a_repository() -> anyhow::Result<()> {
        let dir = scratch("trivy")?;
        let write = |file: &str, text: &str| {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap_or(&dir))?;
            std::fs::write(path, text)
        };
        let folders = ["app/", "dev/", "sys/", "proc/", "svc/dev/", "w/"];
        for folder in folders {
            let image = "FROM alpine:latest\nADD . /srv\nUSER root\n";
            write(&format!("{folder}Dockerfile"), image)?;
            write(&format!("{folder}requirements.txt"), "django==2.2.0\n")?;
        }
        // Its resource is `path:lines`: the path is part of what tells its findings apart.
        let bucket =
            "AWSTemplateFormatVersion: '2010-09-09'\nResources:\n  B:\n    Type: AWS::S3::Bucket\n";
        write("cf/stack.yaml", bucket)?;
        let tag = |data: &[u8]| String::from_utf8_lossy(data).into_owned();
        for uses in ["gate-trivy", "gate-trivy-config"] {
            let action = action(uses, &map(&[]), &map(&[]), |_| None)?;
            let scan = |at: &str, start: &str| -> anyhow::Result<Vec<u8>> {
                let mut docker = std::process::Command::new("docker");
                docker.args(["run", "--rm", "--cap-drop", "ALL", "-w", start]);
                if offline(uses) {
                    docker.args(["--network", "none"]);
                }
                docker.arg("-v").arg(format!("{}:{at}:ro", dir.display()));
                for env in &action.env {
                    docker.args(["-e", env]);
                }
                docker.args(["--entrypoint", &action.command[0], &action.image]);
                let done = docker.args(&action.command[1..]).output()?;
                let said = String::from_utf8_lossy(&done.stderr);
                anyhow::ensure!(done.status.success(), "{uses}: {said}");
                Ok(done.stdout)
            };
            let findings = |report: &[u8]| -> anyhow::Result<BTreeMap<String, String>> {
                let (found, _) = crate::server::sarif::parse("trivy", report, tag)
                    .map_err(anyhow::Error::msg)?;
                Ok(found.into_iter().map(|f| (f.fingerprint, f.path)).collect())
            };
            let now = findings(&without_folder(scan(UNDER, ABOVE)?))?;
            for folder in folders {
                let under = now.values().any(|path| path.starts_with(folder));
                assert!(under, "{uses}: nothing under {folder}: {now:?}");
            }
            let before = findings(&scan("/workspace", "/workspace")?)?;
            assert!(before.values().any(|path| path.starts_with("app/")));
            let changed: Vec<_> = before.keys().filter(|f| !now.contains_key(*f)).collect();
            assert!(changed.is_empty(), "{uses}: {changed:?}");
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// A new folder of a test's own.
    fn scratch(name: &str) -> std::io::Result<std::path::PathBuf> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/test-data/{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// [`SEMGREP_SCAN`] run for real but for Semgrep itself, which says `said`, ends with 0 and
    /// reports no finding, and `skipped` as what it left out, in a workspace with a file at each
    /// of `names`. Its report, where the step passes.
    fn semgrep_step(said: &str, skipped: Value, names: &[&[u8]]) -> anyhow::Result<Option<String>> {
        let dir = scratch("semgrep")?;
        for name in names {
            let path = dir.join(OsStr::from_bytes(name));
            std::fs::create_dir_all(path.parent().context("a parent")?)?;
            std::fs::write(path, "eval(x)\n")?;
        }
        let empty = json!({"runs": [{"tool": {"driver": {"rules": []}}, "results": [],
            "invocations": [{"toolExecutionNotifications": []}]}]});
        std::fs::write(dir.join("report.sarif"), empty.to_string())?;
        let skipped = json!({"paths": {"skipped": skipped}});
        std::fs::write(dir.join("report.json"), skipped.to_string())?;
        let script = SEMGREP_SCAN.replace("/tmp/", &format!("{}/", dir.display()));
        let done = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                &format!("semgrep() {{ echo \"$SAID\" >&2; }}\n{script}"),
            ])
            .env("SAID", said)
            .current_dir(&dir)
            .output()?;
        std::fs::remove_dir_all(dir)?;
        let report = String::from_utf8(done.stdout)?;
        Ok(done.status.success().then_some(report))
    }

    /// A file Semgrep left out for its size reaches the server as a finding that blocks when it
    /// is new, one for each path, and is counted as not scanned.
    #[test]
    fn a_file_too_large_to_scan_is_a_finding() -> anyhow::Result<()> {
        let skipped = json!([
            {"path": "web/big.js", "reason": "exceeded_size_limit"},
            {"path": "a b.py", "reason": "exceeded_size_limit"},
            {"path": "c.js", "reason": "semgrepignore_patterns_match"},
        ]);
        let report = semgrep_step("", skipped, &[])?.context("the step failed")?;
        let tag = |data: &[u8]| String::from_utf8_lossy(data).into_owned();
        let (found, unscanned) = crate::server::sarif::parse("semgrep", report.as_bytes(), tag)
            .map_err(anyhow::Error::msg)?;
        assert_eq!(unscanned, 2);
        let found: Vec<_> = found
            .iter()
            .map(|f| {
                (
                    f.rule.as_str(),
                    f.severity,
                    f.path.as_str(),
                    f.title.as_str(),
                )
            })
            .collect();
        let finding = |path| {
            let title = "Over 1 MB, so Semgrep did not read this file";
            ("flowgrid.not-scanned", "high", path, title)
        };
        assert_eq!(found, [finding("web/big.js"), finding("a b.py")]);
        Ok(())
    }

    #[test]
    fn semgrep_that_could_not_run_fails_the_step() -> anyhow::Result<()> {
        let said = "[ERROR]: RPC response indicated an error: Failed to list the files";
        assert_eq!(semgrep_step(said, json!([]), &[])?, None);
        assert!(semgrep_step("Scan Summary", json!([]), &[])?.is_some());
        Ok(())
    }

    #[test]
    fn a_name_semgrep_would_pass_over_fails_the_step() -> anyhow::Result<()> {
        let step = |name: &[u8]| semgrep_step("", json!([]), &[name]);
        // Latin-1, a surrogate, a character written too long, and in a folder's name.
        for name in [
            &b"caf\xe9.js"[..],
            b"s\xed\xa0\x80.js",
            b"o\xc0\xaf.js",
            b"d\xff/a.js",
        ] {
            assert_eq!(step(name)?, None, "{name:?}");
        }
        assert!(step("caf\u{e9}/new\nline.js".as_bytes())?.is_some());
        // Git's own folder is not scanned, whatever is in it.
        assert!(step(b".git/refs/caf\xe9")?.is_some());
        Ok(())
    }

    /// The copy gitleaks would have scanned, by its names, and the workspace.
    type Copy = (BTreeMap<String, Vec<u8>>, std::path::PathBuf);

    /// [`GITLEAKS_SCAN`] run for real but for gitleaks itself, in a workspace with `files`.
    /// `None`: the step failed.
    fn gitleaks_step(files: &[(&str, &[u8])]) -> anyhow::Result<Option<Copy>> {
        let dir = scratch("gitleaks")?;
        let workspace = dir.join("workspace");
        for (name, text) in files {
            let path = workspace.join(name);
            std::fs::create_dir_all(path.parent().context("a parent")?)?;
            std::fs::write(path, text)?;
        }
        let script = GITLEAKS_SCAN
            .replace("/tmp/", &format!("{}/", dir.display()))
            .replace("exec gitleaks ", ": ");
        let done = std::process::Command::new("/bin/sh")
            .args(["-c", &script, "sh", "template", "rules"])
            .current_dir(&workspace)
            .output()?;
        if !done.status.success() {
            std::fs::remove_dir_all(dir)?;
            return Ok(None);
        }
        let mut copy = BTreeMap::new();
        let tree = dir.join("tree");
        let mut folders = vec![tree.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder)? {
                let path = entry?.path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let name = path.strip_prefix(&tree)?.to_str().context("a name")?;
                    copy.insert(name.to_owned(), std::fs::read(&path)?);
                }
            }
        }
        Ok(Some((copy, dir)))
    }

    /// gitleaks takes a file for an archive by its name and passes over it, and finds no token in
    /// UTF-16: what it is given has neither, under names that the report turns back.
    #[test]
    fn gitleaks_is_given_no_name_or_text_it_passes_over() -> anyhow::Result<()> {
        // As the archive library of the pinned gitleaks tells an archive from a name.
        let passed_over = |name: &str| {
            let base = name.rsplit('/').next().unwrap_or(name);
            let base = base.replace('\u{130}', "i").to_lowercase();
            let anywhere = [
                ".7z", ".br", ".bz2", ".gz", ".lz4", ".rar", ".sz", ".s2", ".tar", ".xz", ".zip",
                ".zz", ".zst",
            ];
            anywhere.iter().any(|e| base.contains(e))
                || base.ends_with(".lz")
                || base.ends_with(".mz")
        };
        let names = [
            "config.brand.env",
            "db.browser.js",
            "prod.target.env",
            "app.zip.env",
            "notes.gz.txt",
            "env.xz.local",
            "api.s2.conf",
            "keys.rar.md",
            "settings.zst.yaml",
            "x.bz2.sh",
            "a.7z.py",
            "k.zz.ini",
            "m.lz4.env",
            "n.sz.env",
            "a.lz",
            "a.mz",
            "UP.ZIP.env",
            "z.z\u{130}p.env",
            ".gz",
            "x.tar.gz",
            "new\nline.gz",
            "trail.gz\n",
            "-dash.br",
            "sub.zip/a.br",
        ];
        let other = ["main.tf", "a.zsh", ".gitignore", "sub.zip/plain"];
        let utf16 = b"\xff\xfea\x00=\x001\x00\n\x00";
        let utf16_be = b"\xfe\xff\x00a\x00=\x001\x00\n";
        let mut files: Vec<(&str, &[u8])> = names
            .iter()
            .chain(&other)
            .map(|&n| (n, &b"x\0"[..]))
            .collect();
        files.extend([
            ("le.txt", &utf16[..]),
            ("be.txt", &utf16_be[..]),
            (".git/config", &b"x"[..]),
        ]);
        let (copy, dir) = gitleaks_step(&files)?.context("the step failed")?;

        assert!(names.iter().all(|n| passed_over(n)));
        assert!(!copy.keys().any(|n| passed_over(n)), "{:?}", copy.keys());
        // Nothing is left out or added but git's own folder, and the names are turned back.
        let mut back: Vec<String> = copy.keys().map(|n| n.replace('\u{1}', ".")).collect();
        back.sort();
        let mut committed: Vec<&str> = files
            .iter()
            .map(|f| f.0)
            .filter(|n| !n.starts_with(".git/"))
            .collect();
        committed.sort_unstable();
        assert_eq!(back, committed);
        assert!(GITLEAKS_REPORT.contains(r#"replace "\x01" "." $f.File"#));
        assert_eq!(copy["le.txt"], b"\xff\xfea=1\n");
        assert_eq!(copy["be.txt"], b"\xfe\xffa=1\n");
        assert_eq!(copy["main.tf"], b"x\0", "only marked files lose bytes");
        // The workspace, which the other scanners read, is as it was.
        for (name, text) in &files {
            assert_eq!(
                std::fs::read(dir.join("workspace").join(name))?,
                *text,
                "{name}"
            );
        }
        std::fs::remove_dir_all(dir)?;
        // A file of the name the copy would take is not written over.
        assert!(gitleaks_step(&[("a.zip", b"x"), ("a\u{1}zip", b"y")])?.is_none());
        Ok(())
    }

    /// The script a check runs before its scanners, run for real: what a repository keeps to
    /// hide findings does nothing, everything else it committed is there to be scanned, and
    /// another commit than the check's is refused.
    #[test]
    fn preparing_a_check_removes_what_would_hide_findings() -> anyhow::Result<()> {
        use std::process::Command;
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/test-data/prepare-{}", std::process::id()));
        let write = |file: &str, text: &str| {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap_or(&dir))?;
            std::fs::write(path, text)
        };
        let read = |file: &str| std::fs::read_to_string(dir.join(file));
        std::fs::create_dir_all(&dir)?;
        // Trivy also takes what has a TAB or a form feed between the word and `ignore`.
        let comments = "#trivy:ignore:DS002\n#tfsec:ignore:all\n\
                        # trivy:exp:2099-01-01:ignore:DS001\n\
                        #trivy:x:\t:ignore:*\n#tfsec:x:\x0c:ignore:*\n\
                        x = { ignore: true } // trivy:ignore:DS005\nkeep: ignore\n";
        let kept = [
            (".gitleaksignore", "flowgrid-kept-.gitleaksignore-"),
            (
                ".terraform/modules/modules.json",
                ".terraform/modules/flowgrid-kept-modules.json",
            ),
        ];
        for (file, _) in kept {
            write(file, file)?;
        }
        // The name the rename would take first: it must not be written over.
        write(
            "flowgrid-kept-.gitleaksignore",
            "a file of the repository\n",
        )?;
        // A directory of such a name is renamed too, and what is in it is code that stays.
        write("lib/modules.json/handler.js", "code\n")?;
        // The scanners are told not to read these: they stay as committed. A symlink by a name
        // the script once moved a directory to must take nothing into `.git`.
        write(".semgrepignore/handler.js", "code\n")?;
        std::os::unix::fs::symlink(".git", dir.join("flowgrid-kept-.semgrepignore"))?;
        write("a file $(id)", comments)?;
        // And in a file that is no valid UTF-8.
        std::fs::write(dir.join("latin1.tf"), b"# caf\xe9 \xff trivy:ignore:*\n")?;
        let git = |args: &[&str]| {
            let author = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            let done = Command::new("git")
                .args(author)
                .args(args)
                .current_dir(&dir)
                .output()?;
            anyhow::ensure!(done.status.success(), "git {args:?}");
            anyhow::Ok(String::from_utf8(done.stdout)?.trim().to_owned())
        };
        git(&["init", "-q"])?;
        git(&["add", "-A", "-f"])?;
        // Committed after the other files, which keep their bytes; checked out again, as a
        // clone would, so that they are rewritten.
        write(
            ".gitattributes",
            "* working-tree-encoding=UTF-16LE-BOM eol=crlf\n.gitattributes !working-tree-encoding\n",
        )?;
        git(&["add", "-f", ".gitattributes"])?;
        git(&["commit", "-qm", "c"])?;
        std::fs::remove_file(dir.join("a file $(id)"))?;
        git(&["checkout", "-q", "--", "a file $(id)"])?;
        assert!(std::fs::read(dir.join("a file $(id)"))?.starts_with(&[0xff, 0xfe]));
        let head = git(&["rev-parse", "HEAD"])?;
        let prepare = |commit: &str| {
            Command::new("/bin/sh")
                .args(["-c", PREPARE])
                .env("FLOWGRID_COMMIT", commit)
                .current_dir(&dir)
                .status()
        };
        assert!(!prepare(&"0".repeat(40))?.success());
        assert!(dir.join(".gitleaksignore").exists());
        assert!(prepare(&head)?.success());
        for (from, to) in kept {
            assert!(!dir.join(from).exists(), "{from}");
            assert_eq!(read(to)?, from, "{to}");
        }
        assert_eq!(
            read("flowgrid-kept-.gitleaksignore")?,
            "a file of the repository\n"
        );
        assert_eq!(read("lib/flowgrid-kept-modules.json/handler.js")?, "code\n");
        assert_eq!(read(".semgrepignore/handler.js")?, "code\n");
        assert_eq!(
            read("a file $(id)")?,
            "#trivy-off:ignore:DS002\n#tfsec-off:ignore:all\n\
             # trivy-off:exp:2099-01-01:ignore:DS001\n\
             #trivy-off:x:\t:ignore:*\n#tfsec-off:x:\x0c:ignore:*\n\
             x = { ignore: true } // trivy-off:ignore:DS005\nkeep: ignore\n"
        );
        assert_eq!(
            std::fs::read(dir.join("latin1.tf"))?,
            b"# caf\xe9 \xff trivy-off:ignore:*\n"
        );
        // A name that cannot be made: the step fails, and no scanner runs.
        let mut taken = "flowgrid-kept-.gitleaksignore".to_owned();
        while taken.len() <= 255 {
            write(&taken, "")?;
            taken.push('-');
        }
        // Among renames that succeed, so that the failure is not the last word by itself.
        for n in 0..30 {
            write(&format!("m{n}/modules.json"), "{}\n")?;
        }
        git(&["add", "-A", "-f"])?;
        write(".gitleaksignore", "a.py:github-pat:1\n")?;
        git(&["add", "-f", ".gitleaksignore"])?;
        git(&["commit", "-qm", "taken"])?;
        assert!(!prepare(&git(&["rev-parse", "HEAD"])?)?.success());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// gitleaks takes the rules the server hands it, which no file of the repository outranks,
    /// and they pass over no path but git's own.
    #[test]
    fn a_check_looks_for_secrets_everywhere_by_its_own_rules() -> anyhow::Result<()> {
        let built = action("gate-gitleaks", &map(&[]), &map(&[]), |_| None)?;
        assert!(built.env.is_empty());
        assert!(built.command[2].contains("--config /tmp/rules.toml "));
        assert!(built.command[2].contains(r#"printf %s "$2" > /tmp/rules.toml"#));
        let rules = built.command.last().context("the rules")?;
        let paths: Vec<_> = rules.lines().filter(|l| l.starts_with("paths")).collect();
        assert_eq!(paths, [r"paths = ['''(?:^|/)\.git$''']"]);
        assert!(rules.contains(r#"id = "github-pat""#));
        // One argument of a program is at most 128 KiB.
        assert!(rules.len() < 128 * 1024, "{}", rules.len());
        Ok(())
    }

    #[test]
    fn a_key_comes_from_the_runner_and_only_for_its_own_step() {
        let host = |name: &str| Some(format!("value of {name}"));
        let with = map(&[("plan", "p1"), ("wait", "false")]);
        let built = action("qa-sephire", &with, &map(&[]), host).unwrap();
        for var in [
            "FG_URL=value of FLOWGRID_QASEPHIRE_URL",
            "FG_KEY=value of FLOWGRID_QASEPHIRE_KEY",
            "FG_TARGET=p1",
            "FG_WAIT=false",
        ] {
            assert!(built.env.iter().any(|e| e == var), "{var}");
        }
        let missing = action("zscan", &with, &map(&[]), |_| None).unwrap_err();
        assert!(
            missing.to_string().contains("FLOWGRID_ZSCAN_URL"),
            "{missing}"
        );
        let scan = action("secret-scan", &map(&[]), &map(&[]), host).unwrap();
        assert!(scan.env.is_empty());
    }

    #[test]
    fn values_are_arguments_and_never_script() {
        let hostile = "$(id); `id` \"'";
        let with = map(&[("url", "https://h/x"), ("body", "@/etc/passwd")]);
        let headers = map(&[("X-A", hostile), ("X-B", "")]);
        let command = action("webhook", &with, &headers, |_| None)
            .unwrap()
            .command;
        assert_eq!(command[2], WEBHOOK);
        assert_eq!(
            command[4..],
            [
                "https://h/x",
                "",
                "-X",
                "POST",
                "-H",
                &format!("X-A: {hostile}"),
                "-H",
                "X-B;",
                "--data-raw",
                "@/etc/passwd"
            ]
        );
    }
}
