//! Golden tests: every sample `config.xml` under `tests/jenkins_golden/` is analysed and the
//! result is compared with its `.golden` file. After a deliberate change, rewrite them with
//! `UPDATE_GOLDEN=1 cargo test golden` and read the diff.

use super::analyze::{Analysis, Kind, analyze};
use super::findings::{Class, Severity};
use super::scan;
use crate::pipeline;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/jenkins_golden")
}

fn show(a: &Analysis) -> String {
    let mut out = format!("kind: {}\nclass: {}\n", a.kind.as_str(), a.class().as_str());
    out.push_str(&format!("repository: {}\n", a.scm_url));
    out.push_str(&format!(
        "labels: {}\nrunner labels: {}\n",
        a.labels.join(", "),
        a.suggested_labels.join(", ")
    ));
    out.push_str(&format!(
        "plugins: {}\nplaceholder image: {}\ncredentials: {}\ndisabled: {}\n",
        a.plugins.join(", "),
        a.placeholder_image,
        a.uses_credentials,
        a.disabled
    ));
    out.push_str("findings:\n");
    for f in &a.findings {
        let line = f.line.map_or(String::new(), |l| format!(" line {l}"));
        let preview = f
            .preview
            .as_ref()
            .map_or(String::new(), |p| format!(" preview {p}"));
        out.push_str(&format!(
            "  {} {}{line}{preview}: {}\n",
            f.severity.as_str(),
            f.code,
            f.detail
        ));
    }
    out.push_str("facts:\n");
    for (k, v) in &a.facts {
        out.push_str(&format!("  {k}: {v}\n"));
    }
    match &a.draft {
        Some(d) => out.push_str(&format!("--- draft\n{d}")),
        None => out.push_str("--- no draft\n"),
    }
    out
}

#[test]
fn every_sample_matches_its_golden_file() {
    let update = std::env::var("UPDATE_GOLDEN").is_ok();
    let mut names: Vec<_> = std::fs::read_dir(dir())
        .unwrap()
        .filter_map(|e| {
            e.ok()?
                .path()
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .filter(|n| dir().join(format!("{n}.xml")).exists())
        .collect();
    names.sort();
    names.dedup();
    assert!(names.len() >= 45, "{} samples", names.len());
    let mut wrong = Vec::new();
    for name in &names {
        let config = std::fs::read(dir().join(format!("{name}.xml"))).unwrap();
        let a = analyze(name, &config);
        let got = show(&a);
        let path = dir().join(format!("{name}.golden"));
        if update {
            std::fs::write(&path, &got).unwrap();
        } else if std::fs::read_to_string(&path).ok().as_deref() != Some(got.as_str()) {
            wrong.push(name.clone());
        }
        // Whatever the sample, these hold.
        let class = a.class();
        if a.kind == Kind::Folder {
            assert!(a.draft.is_none(), "{name}");
        } else {
            assert_eq!(
                class == Class::Manual,
                a.draft.is_none(),
                "{name}: no draft exactly when manual"
            );
        }
        if let Some(draft) = &a.draft {
            let parsed = pipeline::parse(draft.as_bytes(), pipeline::DEFAULT_MAX_TIMEOUT);
            assert!(parsed.is_ok(), "{name}: {parsed:?}\n{draft}");
            // A secret is taken out when the draft is made, so it is in no copy of it.
            assert!(
                scan::scan(draft).is_empty(),
                "{name}: the draft holds a secret\n{draft}"
            );
            assert!(
                !a.findings.iter().any(|f| f.severity == Severity::Fatal),
                "{name}"
            );
        }
        for f in &a.findings {
            assert!(
                f.preview.as_ref().is_none_or(|p| p.chars().count() <= 4),
                "{name}: {f:?}"
            );
            assert!(!f.detail.contains('\n'), "{name}");
            assert!(scan::scan(&f.detail).is_empty(), "{name}: {f:?}");
        }
        for (label, value) in &a.facts {
            assert!(scan::scan(value).is_empty(), "{name}: {label}: {value}");
        }
        assert!(
            !show(&a).contains("hunter2"),
            "{name}: a password in a URL was kept"
        );
    }
    assert!(
        wrong.is_empty(),
        "differs from the golden file (UPDATE_GOLDEN=1 to rewrite): {wrong:?}"
    );
}

/// Every code has words, every code a sample can produce has words, and every code that has
/// words appears in some sample (the few that only guard against our own bugs are listed).
#[test]
fn the_catalog_and_the_samples_agree() {
    use super::findings::{self, CODES};
    let internal = ["draft_not_faithful"];
    let mut seen = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "xml") {
            let a = analyze(
                &path.file_stem().unwrap().to_string_lossy(),
                &std::fs::read(&path).unwrap(),
            );
            for f in &a.findings {
                seen.insert(f.name().to_owned());
                assert!(CODES.contains(&f.name()), "{} has no words", f.code);
                let v = findings::view(f);
                assert!(
                    !v.title.is_empty()
                        && !v.explain.is_empty()
                        && !v.explain.contains("{arg}")
                        && !v.explain.contains("{detail}"),
                    "{}",
                    f.code
                );
                assert!(
                    !v.suggestion.contains("{arg}") && !v.suggestion.contains("{detail}"),
                    "{}",
                    f.code
                );
            }
        }
    }
    let missing: Vec<&&str> = CODES
        .iter()
        .filter(|c| !seen.contains(**c) && !internal.contains(*c))
        .collect();
    assert!(
        missing.is_empty(),
        "no sample shows these codes: {missing:?}"
    );
}

/// Not a fuzzer, a smoke test that runs everywhere: thousands of damaged copies of the samples
/// must neither panic nor produce a draft the strict parser refuses.
#[test]
fn damaged_samples_never_panic_and_never_make_a_draft_the_parser_refuses() {
    let tokens: [&[u8]; 14] = [
        b"<",
        b">",
        b"&",
        b"'''",
        b"\"",
        b"${",
        b"\\",
        b"{",
        b"}",
        b"\n",
        b"<!DOCTYPE",
        b"]]>",
        b"\0",
        b"\xff\xfe",
    ];
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut drafts = 0;
    for entry in std::fs::read_dir(dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "xml") {
            continue;
        }
        let original = std::fs::read(&path).unwrap();
        for _ in 0..120 {
            let mut data = original.clone();
            for _ in 0..=(next() % 4) {
                let at = (next() as usize) % data.len().max(1);
                match next() % 5 {
                    0 => {
                        let last = data.len() - 1;
                        data[at.min(last)] ^= 1 << (next() % 8);
                    }
                    1 => data.truncate(at),
                    2 => {
                        let end = (at + (next() as usize) % 200).min(data.len());
                        data.drain(at..end);
                    }
                    3 => {
                        let end = (at + (next() as usize) % 200).min(data.len());
                        let copy = data[at..end].to_vec();
                        data.splice(at..at, copy);
                    }
                    _ => {
                        let token = tokens[(next() as usize) % tokens.len()];
                        data.splice(at..at, token.iter().copied());
                    }
                }
                if data.is_empty() {
                    break;
                }
            }
            let a = analyze("damaged", &data);
            if let Some(draft) = &a.draft {
                drafts += 1;
                assert!(
                    pipeline::parse(draft.as_bytes(), pipeline::DEFAULT_MAX_TIMEOUT).is_ok(),
                    "{draft}"
                );
            }
        }
    }
    assert!(drafts > 100, "{drafts}");
}

/// What the review of the first version found: jobs that run differently, or not at all, were
/// `ready`. Each of these is a job like that, and says what it must say.
#[test]
fn a_job_that_would_run_differently_is_never_ready() {
    use super::findings::Severity::{Blocker, Info, Warn};
    type Case<'a> = (&'a str, Class, &'a [(&'a str, Severity)]);
    let cases: &[Case] = &[
        (
            "zz_decl_branch_env",
            Class::Partial,
            &[
                ("scm_branch", Warn),
                ("scm_multiple", Blocker),
                ("options_unmapped:lock", Blocker),
                ("scm_poll_builtin", Warn),
                ("jenkins_variable", Blocker),
            ],
        ),
        (
            "zz_decl_cron_poll",
            Class::Partial,
            &[
                ("cron_trigger_not_supported_yet", Blocker),
                ("scm_poll_builtin", Warn),
                ("jenkins_variable", Warn),
            ],
        ),
        (
            "zz_free_post",
            Class::Partial,
            &[
                ("post_actions", Blocker),
                ("scm_poll_builtin", Warn),
                ("notification_step", Warn),
            ],
        ),
        (
            "freestyle_variable_tests",
            Class::ReadyWithNotes,
            &[("jenkins_variable", Warn)],
        ),
        (
            "freestyle_cron_only",
            Class::Partial,
            &[("cron_trigger_not_supported_yet", Blocker)],
        ),
        (
            "freestyle_full",
            Class::Partial,
            &[
                ("cron_trigger_not_supported_yet", Blocker),
                ("downstream_trigger", Blocker),
                ("scm_poll_builtin", Warn),
            ],
        ),
        (
            "freestyle_two_repositories",
            Class::Partial,
            &[("scm_multiple", Blocker)],
        ),
        (
            "freestyle_shebang",
            Class::ReadyWithNotes,
            &[("shebang_ignored", Warn)],
        ),
        (
            "declarative_ready",
            Class::Partial,
            &[("scm_missing", Blocker)],
        ),
        (
            "declarative_secrets",
            Class::Partial,
            &[("possible_secret", Blocker)],
        ),
        (
            "freestyle_secrets_in_script",
            Class::Partial,
            &[("possible_secret", Blocker)],
        ),
        (
            "declarative_clean",
            Class::Ready,
            &[("checkout_step", Info), ("scm_branch", Info)],
        ),
    ];
    for (name, class, wanted) in cases {
        let config = std::fs::read(dir().join(format!("{name}.xml"))).unwrap();
        let a = analyze(name, &config);
        assert_eq!(
            a.class(),
            *class,
            "{name}: {:?}",
            a.findings
                .iter()
                .map(|f| (&f.code, f.severity))
                .collect::<Vec<_>>()
        );
        for (code, severity) in *wanted {
            assert!(
                a.findings
                    .iter()
                    .any(|f| f.code.starts_with(code) && f.severity == *severity),
                "{name}: no {severity:?} {code}: {:?}",
                a.findings
                    .iter()
                    .map(|f| (&f.code, f.severity))
                    .collect::<Vec<_>>()
            );
        }
    }
    // A shell with -e is what Flowgrid runs; a plain `#!/bin/sh` is not.
    let a = analyze(
        "shebang",
        &std::fs::read(dir().join("freestyle_shebang.xml")).unwrap(),
    );
    assert!(a.findings.iter().any(|f| f.code == "shebang_ignored"));
    // Capped: the worst first, one line that says how many more.
    let a = analyze(
        "many",
        &std::fs::read(dir().join("freestyle_many_findings.xml")).unwrap(),
    );
    assert_eq!(a.findings.len(), 200);
    assert_eq!(a.findings.last().map(|f| f.name()), Some("more_findings"));
    assert_eq!(a.class(), Class::Partial);
    assert!(a.facts.len() <= 40);
}

/// A job's configuration is written by whoever may create jobs in Jenkins, up to the size cap of
/// one file. What a list of labels or plugins in it makes stays within bounds: each is a row
/// stored and a name compared with every other, so an unbounded list costs the server minutes.
#[test]
fn a_huge_list_of_labels_and_plugins_stays_within_bounds() {
    let labels: Vec<String> = (0..40_000).map(|i| format!("l{i}")).collect();
    let plugins: String = (0..20_000)
        .map(|i| format!("<x plugin=\"p{i}@1.0\"/>"))
        .collect();
    let config = format!(
        "<project><assignedNode>{}</assignedNode><builders>{plugins}</builders></project>",
        labels.join("&amp;&amp;")
    );
    let a = analyze("hostile", config.as_bytes());
    assert!(a.labels.len() <= 64, "{} labels", a.labels.len());
    assert!(a.plugins.len() <= 1000, "{} plugins", a.plugins.len());
    assert!(a.findings.len() <= 200, "{} findings", a.findings.len());
}

fn freestyle(command: &str) -> Vec<u8> {
    format!(
        "<project><scm class=\"hudson.plugins.git.GitSCM\" plugin=\"git@5.2.0\"><configVersion>2</configVersion><userRemoteConfigs><hudson.plugins.git.UserRemoteConfig><url>https://git.example.invalid/team/app.git</url></hudson.plugins.git.UserRemoteConfig></userRemoteConfigs><branches><hudson.plugins.git.BranchSpec><name>*/main</name></hudson.plugins.git.BranchSpec></branches><extensions></extensions></scm><builders><hudson.tasks.Shell><command>{command}</command><configuredLocalRules/></hudson.tasks.Shell></builders></project>"
    )
    .into_bytes()
}

/// A secret is taken out when the draft is made, so that the database, the browser and the files
/// of the command line never hold it. The finding stays, and its line is a line of that draft.
#[test]
fn a_secret_is_taken_out_when_the_draft_is_made_and_the_finding_says_where_it_was() {
    // Built from parts: the text of this file is scanned for secrets too.
    let header = format!("-----BEGIN {} PRIVATE KEY-----", "RSA");
    let footer = format!("-----END {} PRIVATE KEY-----", "RSA");
    let body = "MIIEowIBAAKCAQEAxyz0123456789qwertyuiopASDFGH";
    let token = ["ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    let script = format!(
        "echo start\ncat > id &lt;&lt;EOF\n{header}\n{body}\n{footer}\nEOF\nexport TOKEN={token}\necho done\n"
    );
    let a = analyze("with a key", &freestyle(&script));
    let draft = a
        .draft
        .as_deref()
        .unwrap_or_else(|| panic!("no draft: {:?}", a.findings));
    for gone in [body, token.as_str(), "BEGIN RSA", "END RSA"] {
        assert!(!draft.contains(gone), "{gone} is in the draft:\n{draft}");
    }
    assert!(scan::scan(draft).is_empty(), "{draft}");
    assert!(pipeline::parse(draft.as_bytes(), pipeline::DEFAULT_MAX_TIMEOUT).is_ok());
    // What was around the secrets is as it was.
    assert!(draft.contains("      echo start\n") && draft.ends_with("      echo done\n"));
    assert!(draft.contains("      EOF\n"), "{draft}");
    // The findings are kept, and each line is a line of the draft that holds the placeholder.
    let lines: Vec<&str> = draft.lines().collect();
    let found: Vec<_> = a
        .findings
        .iter()
        .filter(|f| f.code == "possible_secret")
        .collect();
    assert!(found.len() >= 3, "{:?}", a.findings);
    for f in found {
        let line = lines[f.line.expect("a line") as usize - 1];
        assert!(line.contains(scan::REDACTED), "{f:?}: {line}");
        assert!(scan::scan(&f.detail).is_empty() && !f.detail.contains(&token));
    }
}

/// A script with a character that YAML will not take in a block is a draft of one quoted line,
/// and a line holds more than one secret. Both are taken out, and the draft still reads back.
#[test]
fn a_draft_of_one_quoted_line_has_every_secret_it_can_be_found_to_hold_taken_out() {
    let token = ["ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    let script = format!(
        "echo start&#8232;\nexport T={token}\ncurl -u admin:\"S3cretPassw0rd\" -d 'password=hunter2hunter2' https://x.example.invalid\necho done\n"
    );
    let a = analyze("quoted", &freestyle(&script));
    let draft = a
        .draft
        .as_deref()
        .unwrap_or_else(|| panic!("no draft: {:?}", a.findings));
    assert!(draft.contains("    run: \""), "not a quoted line:\n{draft}");
    for gone in [token.as_str(), "S3cretPassw0rd", "hunter2hunter2"] {
        assert!(!draft.contains(gone), "{gone} is in the draft:\n{draft}");
    }
    assert!(scan::scan(draft).is_empty(), "{draft}");
    let parsed = pipeline::parse(draft.as_bytes(), pipeline::DEFAULT_MAX_TIMEOUT).unwrap();
    assert!(parsed.steps[0].run.ends_with("echo done\n"));
    assert!(a.findings.iter().any(|f| f.code == "possible_secret"));
}

/// The options of a docker agent are not in the draft, and they are the text of a finding. A
/// secret in them is taken out of the finding as well.
#[test]
fn a_secret_in_what_a_finding_quotes_is_taken_out_too() {
    let secret = "s3cr3tdeploytoken1234";
    let config = format!(
        "<flow-definition plugin=\"workflow-job@1385.vb_58b_86ea_fff1\"><definition class=\"org.jenkinsci.plugins.workflow.cps.CpsFlowDefinition\"><script>pipeline {{\n  agent {{ docker {{ image 'alpine:3'\n    args '-e DEPLOY_TOKEN={secret} -v /a:/b' }} }}\n  stages {{ stage('Go') {{ steps {{ sh 'true' }} }} }}\n}}\n</script><sandbox>true</sandbox></definition></flow-definition>"
    );
    let a = analyze("args", config.as_bytes());
    let finding = a
        .findings
        .iter()
        .find(|f| f.name() == "docker_agent_args")
        .expect("the options are reported");
    assert!(finding.detail.contains("DEPLOY_TOKEN"), "{finding:?}");
    for f in &a.findings {
        let v = super::findings::view(f);
        let shown = format!("{} {} {} {}", f.detail, v.title, v.explain, v.suggestion);
        assert!(!shown.contains(secret), "{f:?}");
    }
}
