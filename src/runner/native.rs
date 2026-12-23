//! The steps the runner has built in (`uses:` in the pipeline): a pinned image and a fixed
//! command for each. As in [`super::clone`], a value from the pipeline is only ever one
//! argument or one variable, never part of a script. `pipeline.rs` checked the inputs on the
//! server.

use anyhow::{Context, bail};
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
    let (image, command) = match uses {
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
