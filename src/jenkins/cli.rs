//! `millgate migrate jenkins`: read a Jenkins, write a report and one draft per job into a
//! directory. It creates nothing in MillGate and writes nothing outside `--out`. The token
//! comes from an environment variable and is never printed or stored.

use super::client::{Client, Config, Limits, Secret};
use super::migrate::{self, Phase};
use super::report::Overview;
use anyhow::{Context, bail};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Read a Jenkins server and write a report and a draft .millgate.yml per job. Read-only
    Jenkins(Options),
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Format {
    Text,
    Json,
    Markdown,
}

#[derive(clap::Args)]
pub struct Options {
    /// The address of Jenkins, https. For example https://jenkins.example.internal
    #[arg(long, env = "JENKINS_URL")]
    url: String,
    /// The user whose API token is used
    #[arg(long, env = "JENKINS_USER")]
    user: String,
    /// The name of the environment variable that holds the API token. The token itself is
    /// never accepted on the command line
    #[arg(long, default_value = "JENKINS_API_TOKEN")]
    token_env: String,
    /// PEM file with the CA that signed Jenkins' certificate, if it is a private one
    #[arg(long)]
    ca_file: Option<PathBuf>,
    /// Send the credentials unencrypted to an http address. Only for a trial on a trusted network
    #[arg(long)]
    allow_plain_http: bool,
    /// Where the report and the drafts are written: one directory per job
    #[arg(long)]
    out: PathBuf,
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
    /// Milliseconds to wait between two requests, to be gentle with a busy Jenkins
    #[arg(long, default_value_t = 50)]
    pause_ms: u64,
}

/// A name that is one safe directory name: no separator, no dot at the start, no surprise.
pub fn safe_name(path: &str) -> String {
    let mut name: String = path
        .chars()
        .flat_map(|c| match c {
            '/' => vec!['_', '_'],
            c if c.is_ascii_alphanumeric() || c == '-' || c == '_' => vec![c],
            '.' => vec!['.'],
            _ => vec!['_'],
        })
        .collect();
    name = name.trim_start_matches('.').to_owned();
    if name.len() > 80 {
        let hash = crate::hash::sha256_hex(path.as_bytes());
        name.truncate(70);
        name = format!("{name}-{}", &hash[..8]);
    }
    if name.is_empty() {
        "job".to_owned()
    } else {
        name
    }
}

/// Writes a new file, private to the user, and moves it over `path`. The new file is made with
/// `create_new`, which refuses an existing name or a link, and a rename replaces a link at
/// `path` instead of following it. So nothing is written through a link, and an older file with
/// wider permissions is replaced, not reused.
fn write_private(path: &Path, text: &str) -> anyhow::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let temp = dir.join(format!(".millgate-{}-{nonce}.tmp", std::process::id()));
    let written = (|| -> anyhow::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .with_context(|| format!("cannot write in {}", dir.display()))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, path).with_context(|| format!("cannot write {}", path.display()))
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// The drafts and the report, under `out` and nowhere else. Returns how many drafts.
pub fn write_all(
    out: &Path,
    overview: &Overview,
    scan: &migrate::Scanned,
    format: Format,
) -> anyhow::Result<usize> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(out)
        .with_context(|| format!("cannot create {}", out.display()))?;
    let root = std::fs::canonicalize(out)?;
    let mut taken: HashSet<String> = HashSet::new();
    let mut count = 0;
    for job in &scan.jobs {
        let Some(draft) = &job.analysis.draft else {
            continue;
        };
        let mut name = safe_name(&job.path);
        let mut n = 2;
        while !taken.insert(name.to_lowercase()) {
            name = format!("{}-{n}", safe_name(&job.path));
            n += 1;
        }
        let dir = root.join(&name);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        if std::fs::canonicalize(&dir)?.parent() != Some(root.as_path()) {
            bail!("{} would be outside the output directory", dir.display());
        }
        write_private(&dir.join("millgate.yml"), draft)?;
        count += 1;
    }
    let (file, text) = match format {
        Format::Text => ("report.txt", overview.text()),
        Format::Json => ("report.json", overview.json()),
        Format::Markdown => ("report.md", overview.markdown()),
    };
    write_private(&root.join(file), &text)?;
    write_private(&root.join("report.csv"), &overview.csv())?;
    Ok(count)
}

/// 0: every job has a draft that needs no more than a look. 10: some need work by hand.
pub async fn run(options: Options) -> anyhow::Result<u8> {
    let token = std::env::var(&options.token_env).unwrap_or_default();
    if token.trim().is_empty() {
        bail!(
            "the environment variable {} is empty or not set: it must hold the Jenkins API token",
            options.token_env
        );
    }
    let ca_pem = match &options.ca_file {
        Some(path) => {
            let mut text = String::new();
            std::fs::File::open(path)
                .with_context(|| format!("cannot read {}", path.display()))?
                .take(64 * 1024)
                .read_to_string(&mut text)
                .with_context(|| format!("{} is not text", path.display()))?;
            Some(text)
        }
        None => None,
    };
    let client = Client::new(Config {
        url: options.url.clone(),
        user: options.user.clone(),
        token: Secret::new(token.trim()),
        ca_pem,
        allow_plain_http: options.allow_plain_http,
        limits: Limits {
            pause: std::time::Duration::from_millis(options.pause_ms.min(5000)),
            ..Limits::default()
        },
    })
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    if options.allow_plain_http {
        eprintln!("warning: the user name and token are sent without encryption");
    }
    let mut last = 0;
    let scan = migrate::scan(&client, |p| {
        if p.phase == Phase::Analysing && p.done >= last + 100 {
            last = p.done;
            eprintln!("read {} of {} jobs", p.done, p.total);
        }
    })
    .await
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    let overview = Overview::from_scan(&scan);
    let drafts = write_all(&options.out, &overview, &scan, options.format)?;
    let report = match options.format {
        Format::Text => overview.text(),
        Format::Json => overview.json(),
        Format::Markdown => overview.markdown(),
    };
    println!("{report}");
    eprintln!(
        "dry run: {drafts} drafts and the report are in {}. Nothing was created in MillGate.",
        options.out.display()
    );
    let open = overview
        .jobs
        .iter()
        .filter(|j| j.class >= super::findings::Class::Partial)
        .count();
    Ok(if open == 0 { 0 } else { 10 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_names_become_directory_names_inside_the_directory() {
        for hostile in [
            "../../etc/passwd",
            "/abs/olute",
            "..",
            ".",
            ".hidden",
            "a/../b",
            "nul\0byte",
            "new\nline",
            "~root",
            "C:\\x",
            "\u{202e}rtl",
            "",
            "///",
        ] {
            let name = safe_name(hostile);
            assert!(
                !name.is_empty()
                    && !name.contains('/')
                    && !name.starts_with('.')
                    && !name.contains('\0')
                    && !name.contains('\\'),
                "{hostile:?} -> {name:?}"
            );
        }
        assert_eq!(safe_name("team/app build"), "team__app_build");
        assert!(safe_name(&"x".repeat(500)).len() <= 80);
        assert_ne!(
            safe_name(&format!("{}a", "x".repeat(200))),
            safe_name(&format!("{}b", "x".repeat(200)))
        );
    }
}
