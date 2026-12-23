//! `flowgrid migrate jenkins` as a real process against the fake Jenkins: what it writes, where,
//! its exit codes, and that the token appears nowhere.

mod fake_jenkins;

use anyhow::{Context, ensure};
use fake_jenkins::Fake;
use std::path::{Path, PathBuf};
use std::process::Output;

const BIN: &str = env!("CARGO_BIN_EXE_flowgrid");
const SENTINEL: &str = "tok-CLI-SENTINEL-77c1e2-never-print";

/// A directory of one test's own, under `target/test-data`, removed when the test ends: by its
/// end, by a failed assertion and by a panic alike. Each run used to leave its directory and
/// every draft in it behind, thousands of them after a while.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> anyhow::Result<Scratch> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-data")
            .join(format!("cli-{}-{}", std::process::id(), rand_suffix()));
        std::fs::create_dir_all(&dir)?;
        Ok(Scratch(dir))
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

async fn run(args: Vec<String>, env: Vec<(&'static str, String)>) -> anyhow::Result<Output> {
    tokio::task::spawn_blocking(move || {
        let mut command = std::process::Command::new(BIN);
        command
            .args(args)
            .env_remove("JENKINS_API_TOKEN")
            .env_remove("HTTPS_PROXY")
            .env_remove("HTTP_PROXY");
        for (k, v) in env {
            command.env(k, v);
        }
        command.output()
    })
    .await?
    .context("cannot run the binary")
}

fn all_text(dir: &Path) -> anyhow::Result<String> {
    let mut out = String::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            out.push_str(&all_text(&path)?);
        } else {
            out.push_str(&String::from_utf8_lossy(&std::fs::read(&path)?));
        }
    }
    Ok(out)
}

fn count_files(dir: &Path) -> anyhow::Result<usize> {
    let mut n = 0;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        n += if path.is_dir() {
            count_files(&path)?
        } else {
            1
        };
    }
    Ok(n)
}

fn args(fake: &Fake, out: &Path, extra: &[&str]) -> Vec<String> {
    let mut a: Vec<String> = [
        "migrate",
        "jenkins",
        "--url",
        &fake.url,
        "--user",
        fake_jenkins::USER,
        "--allow-plain-http",
        "--pause-ms",
        "0",
        "--out",
        &out.display().to_string(),
    ]
    .map(String::from)
    .to_vec();
    a.extend(extra.iter().map(|s| (*s).to_owned()));
    a
}

#[tokio::test]
async fn a_dry_run_writes_drafts_and_a_report_only_under_out_and_never_the_token()
-> anyhow::Result<()> {
    let fake = fake_jenkins::start_with(fake_jenkins::USER, SENTINEL).await?;
    fake.with_golden_samples();
    // Names that are awkward as directory names.
    for name in [
        ".hidden-job",
        "~root",
        "weird name; rm -rf x",
        "..x",
        "unicode \u{e9}\u{4e2d}",
        "*",
    ] {
        fake.add(name, "<project><builders><hudson.tasks.Shell><command>true</command></hudson.tasks.Shell></builders></project>");
    }
    let parent = Scratch::new()?;
    let out = parent.join("out");
    let before = count_files(&parent)?;
    assert_eq!(before, 0);
    let result = run(
        args(&fake, &out, &["--format", "json"]),
        vec![("JENKINS_API_TOKEN", SENTINEL.into())],
    )
    .await?;
    let stdout = String::from_utf8_lossy(&result.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    // Some jobs need work by hand: the exit code says so.
    assert_eq!(result.status.code(), Some(10), "{stderr}");
    assert!(!stdout.contains(SENTINEL) && !stderr.contains(SENTINEL));
    assert!(!all_text(&out)?.contains(SENTINEL));
    // The samples have secrets typed into their scripts: no file, no report and no line on the
    // screen has one. Each draft has the placeholder where it was. Built from parts: the text
    // of this file is scanned for secrets too.
    let (written, shown) = (all_text(&out)?, format!("{stdout}{stderr}"));
    assert!(
        written.contains("__REDACTED_SECRET__"),
        "the placeholder is not in any draft"
    );
    for secret in [
        "AKIAIOSFODNN7EXAMPLE",
        "correct-horse-battery-staple",
        "S3cretPassw0rd",
        &["ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat(),
        "abcdef0123456789abcdef",
    ] {
        assert!(!written.contains(secret), "{secret} was written");
        assert!(!shown.contains(secret), "{secret} was printed");
    }
    // Nothing next to `out`.
    let siblings: Vec<_> = std::fs::read_dir(&parent)?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<Result<_, _>>()?;
    assert_eq!(siblings, vec![std::ffi::OsString::from("out")]);
    // One directory per draft, each holding exactly flowgrid.yml, and `lint` agrees with each.
    let mut drafts = 0;
    for entry in std::fs::read_dir(&out)? {
        let path = entry?.path();
        if path.is_dir() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            assert!(!name.starts_with('.') && !name.contains(".."), "{name}");
            let files: Vec<_> = std::fs::read_dir(&path)?
                .map(|e| e.map(|e| e.file_name()))
                .collect::<Result<_, _>>()?;
            assert_eq!(
                files,
                vec![std::ffi::OsString::from("flowgrid.yml")],
                "{name}"
            );
            let lint = run(
                vec![
                    "lint".into(),
                    path.join("flowgrid.yml").display().to_string(),
                ],
                vec![],
            )
            .await?;
            ensure!(
                lint.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&lint.stderr)
            );
            drafts += 1;
        }
    }
    assert!(drafts > 25, "{drafts} drafts");
    assert!(out.join("report.json").exists() && out.join("report.csv").exists());
    let json: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    assert!(json["summary"]["jobs"].as_u64().unwrap_or(0) > 40);
    // Only GET reached Jenkins.
    assert!(fake.methods().iter().all(|m| m == "GET"));
    // A second run changes nothing but rewrites its own files.
    let again = run(
        args(&fake, &out, &[]),
        vec![("JENKINS_API_TOKEN", SENTINEL.into())],
    )
    .await?;
    assert_eq!(again.status.code(), Some(10));
    Ok(())
}

#[tokio::test]
async fn the_token_is_read_from_the_named_variable_and_nowhere_else() -> anyhow::Result<()> {
    let fake = fake_jenkins::start_with(fake_jenkins::USER, SENTINEL).await?;
    let sample = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/jenkins_golden/freestyle_basic.xml"),
    )?;
    fake.add("a", &sample);
    let scratch = Scratch::new()?;
    let out = scratch.join("out");
    // Another variable name.
    let named = run(
        args(&fake, &out, &["--token-env", "MY_JENKINS_TOKEN"]),
        vec![("MY_JENKINS_TOKEN", SENTINEL.into())],
    )
    .await?;
    assert_eq!(
        named.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&named.stderr)
    );
    // Not set: a clear failure that has nothing to print.
    let unset = run(args(&fake, &out, &[]), vec![]).await?;
    assert_eq!(unset.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unset.stderr).contains("JENKINS_API_TOKEN"));
    // A token on the command line is refused, and not echoed.
    let flag = run(args(&fake, &out, &["--token", SENTINEL]), vec![]).await?;
    assert_eq!(flag.status.code(), Some(2));
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&flag.stdout),
        String::from_utf8_lossy(&flag.stderr)
    );
    assert!(!said.contains(SENTINEL), "{said}");
    // A wrong token: refused, nothing written, nothing echoed.
    let wrong = run(
        args(&fake, &scratch.join("w"), &[]),
        vec![("JENKINS_API_TOKEN", "wrong-token-value-0001".into())],
    )
    .await?;
    assert_eq!(wrong.status.code(), Some(1));
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&wrong.stdout),
        String::from_utf8_lossy(&wrong.stderr)
    );
    assert!(
        said.contains("401") && !said.contains("wrong-token-value") && !said.contains(SENTINEL),
        "{said}"
    );
    Ok(())
}

#[tokio::test]
async fn plain_http_is_refused_without_the_flag() -> anyhow::Result<()> {
    let fake = fake_jenkins::start_with(fake_jenkins::USER, SENTINEL).await?;
    let scratch = Scratch::new()?;
    let out = scratch.join("out");
    let mut a = args(&fake, &out, &[]);
    a.retain(|x| x != "--allow-plain-http");
    let result = run(a, vec![("JENKINS_API_TOKEN", SENTINEL.into())]).await?;
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("https"));
    assert!(fake.methods().is_empty());
    assert!(!out.exists());
    Ok(())
}

/// Not a test: a fake Jenkins that stays up, for looking at the web pages. Run with
/// `cargo test --test jenkins_cli serve_the_fake -- --ignored --nocapture`, stop it with a signal.
#[tokio::test]
#[ignore]
async fn serve_the_fake() -> anyhow::Result<()> {
    let token = std::env::var("FAKE_JENKINS_TOKEN").unwrap_or_else(|_| "fake-token".into());
    let fake = fake_jenkins::start_with(fake_jenkins::USER, &token).await?;
    let n = fake.with_golden_samples();
    println!(
        "FAKE_JENKINS={} user={} samples={n}",
        fake.url,
        fake_jenkins::USER
    );
    tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    Ok(())
}

#[tokio::test]
async fn the_address_and_the_user_may_come_from_the_environment_like_the_token()
-> anyhow::Result<()> {
    let fake = fake_jenkins::start_with(fake_jenkins::USER, SENTINEL).await?;
    let sample = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/jenkins_golden/freestyle_basic.xml"),
    )?;
    fake.add("a", &sample);
    let scratch = Scratch::new()?;
    let out = scratch.join("out");
    let result = run(
        vec![
            "migrate".into(),
            "jenkins".into(),
            "--allow-plain-http".into(),
            "--pause-ms".into(),
            "0".into(),
            "--out".into(),
            out.display().to_string(),
        ],
        vec![
            ("JENKINS_URL", fake.url.clone()),
            ("JENKINS_USER", fake_jenkins::USER.into()),
            ("JENKINS_API_TOKEN", SENTINEL.into()),
        ],
    )
    .await?;
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Neither the user name nor the token was on the command line, which `ps` shows.
    assert!(out.join("a/flowgrid.yml").exists());
    Ok(())
}

#[tokio::test]
async fn files_are_written_new_and_private_and_never_through_a_link() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let fake = fake_jenkins::start_with(fake_jenkins::USER, SENTINEL).await?;
    let sample = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/jenkins_golden/freestyle_basic.xml"),
    )?;
    fake.add("a", &sample);
    let parent = Scratch::new()?;
    let out = parent.join("out");
    std::fs::create_dir_all(out.join("a"))?;
    // A link where the report goes, pointing at a file that must stay as it is, and an old file
    // with open permissions where a draft goes.
    let victim = parent.join("victim.txt");
    std::fs::write(&victim, "precious")?;
    std::os::unix::fs::symlink(&victim, out.join("report.csv"))?;
    std::fs::write(out.join("a/flowgrid.yml"), "old")?;
    std::fs::set_permissions(
        out.join("a/flowgrid.yml"),
        std::fs::Permissions::from_mode(0o644),
    )?;
    let result = run(
        args(&fake, &out, &[]),
        vec![("JENKINS_API_TOKEN", SENTINEL.into())],
    )
    .await?;
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&victim)?,
        "precious",
        "a write went through a link"
    );
    assert!(
        !std::fs::symlink_metadata(out.join("report.csv"))?
            .file_type()
            .is_symlink()
    );
    assert!(std::fs::read_to_string(out.join("a/flowgrid.yml"))?.contains("steps:"));
    for file in ["a/flowgrid.yml", "report.csv", "report.txt"] {
        let mode = std::fs::metadata(out.join(file))?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{file}");
    }
    // No temporary file is left behind.
    assert!(
        std::fs::read_dir(&out)?
            .all(|e| e.is_ok_and(|e| !e.file_name().to_string_lossy().ends_with(".tmp")))
    );
    Ok(())
}
