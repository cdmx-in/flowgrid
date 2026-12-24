//! The rules of the data layer, as tests that read the source.
//!
//! 1. Nothing outside `src/server/db/` talks to the database: no `sqlx`, no `sea_orm`, no raw
//!    statement, no entity. Code outside it asks a repository, with an `Access`.
//! 2. The files that may use `Access::system()` (work no request started) are listed.
//!
//! "Outside" is production code: test modules and test files (`#[cfg(test)]`) seed and inspect
//! rows with plain SQL on purpose, so that a test does not trust the repository it checks.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Production files outside `db/` that still use the database directly, and why. Minimal on
/// purpose: every line here is a reviewed exception, and it is shown in docs/DATABASE.md.
const ALLOWED: &[(&str, &str)] = &[];

/// Files not yet converted to a repository. Empty when the port is done; a file that no longer
/// violates must be removed from here (a test fails otherwise).
const PENDING: &[&str] = &[];

/// Files that make `Access::system()`: background work and startup, never a request.
const SYSTEM_ACCESS: &[(&str, &str)] = &[
    (
        "src/server/artifacts.rs",
        "retention removes old kept files with no request, and a file that could not take its name takes its row back",
    ),
    (
        "src/server/poll.rs",
        "the poller and the commit-status sender are background loops: they watch every connected repository and report on every run of one, no request started them",
    ),
    (
        "src/server/hooks.rs",
        "the hourly upkeep registers the webhooks that are missing, for every connected repository, with no request",
    ),
    (
        "src/server/queue.rs",
        "the queue's own upkeep (lease expiry and renewal) runs with no request, and a run's end, a give-back and a run made by the poller or a test are on the queue's behalf after the route or the runner's lease said who may",
    ),
    (
        "src/server/gate.rs",
        "the server's own verdict on a security run, when its runner says it ended: it is judged as the server, whoever reported it",
    ),
    (
        "src/server/triage.rs",
        "asking a model about a check's findings starts when the run ends, with no request: it reads that check and writes opinions that nothing is decided by",
    ),
    (
        "src/server/health.rs",
        "the health page is one cached answer for every admin, and the readiness probe has no caller: whole-server counts, no request's own view",
    ),
    (
        "src/server/metrics.rs",
        "a scrape is judged by the metrics token, not by a user: whole-server counts for the operator",
    ),
    (
        "src/server/audit/events.rs",
        "the event log writes itself: what a sign-in, a refusal, a run or a detector reports is looked up (names, facts, how often it happened lately) whoever the request was for, and the refused project is named although the caller may not see it",
    ),
    (
        "src/server/audit/maintain.rs",
        "the upkeep of the logs: the background task checks the chain and prunes by retention, no request started it",
    ),
    (
        "src/server/audit/mod.rs",
        "an entry names what it points at (a project, a run) as the writer of the log, not as the caller",
    ),
    (
        "src/server/jenkins.rs",
        "a scan outlives the request that started it: its progress, result and failure are written as the system, and start-up fails the scans a stopped server left running",
    ),
    (
        "src/server/notify/mod.rs",
        "the notification worker sends what the outbox holds for every channel, and records how it went: no request started it",
    ),
    (
        "src/server/shipper/deliver.rs",
        "the shipper task: reads what is new and moves the checkpoints for the whole server, no request started it",
    ),
];

/// What no production code outside the data layer may contain.
const FORBIDDEN: &[&str] = &[
    "sqlx",
    "sea_orm",
    "SqlitePool",
    "SqliteConnection",
    "DatabaseConnection",
    "Statement::from_",
    "FromQueryResult",
    "Sql::new(",
    "db::Sql",
    "db::sql",
    "db::entity",
    "query!(",
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("source dir")
        .map(|e| e.expect("entry").path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The code of a file without what is compiled only for tests, and the `mod x;` it declares for
/// tests (their files are test files).
fn production_text(text: &str) -> (String, Vec<String>) {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept = String::new();
    let mut test_mods = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim() != "#[cfg(test)]" {
            kept.push_str(line);
            kept.push('\n');
            i += 1;
            continue;
        }
        // Skip the item the attribute is on: to a line at its own indentation that ends it.
        let at = indent(line);
        i += 1;
        while i < lines.len() {
            let item = lines[i];
            let end = indent(item) == at
                && (item.ends_with(';')
                    || item.ends_with(',')
                    || item.trim_start().starts_with('}'));
            if let Some(name) = item
                .trim()
                .strip_prefix("mod ")
                .or_else(|| item.trim().strip_prefix("pub mod "))
                .or_else(|| item.trim().strip_prefix("pub(crate) mod "))
                .and_then(|m| m.strip_suffix(';'))
            {
                test_mods.push(name.to_owned());
            }
            i += 1;
            if end {
                break;
            }
        }
    }
    (kept, test_mods)
}

/// Production sources outside `db/`: path (from the crate root) and the code.
fn production_sources() -> Vec<(String, String)> {
    let mut files = Vec::new();
    rust_files(&root().join("src"), &mut files);
    let mut texts: BTreeMap<PathBuf, (String, Vec<String>)> = BTreeMap::new();
    for f in &files {
        texts.insert(
            f.clone(),
            production_text(&std::fs::read_to_string(f).expect("read")),
        );
    }
    // Files that only tests compile.
    let mut test_files: Vec<PathBuf> = Vec::new();
    for (file, (_, mods)) in &texts {
        let parent = file.parent().expect("parent");
        let stem = file.file_stem().expect("stem");
        let dir = if matches!(stem.to_str(), Some("mod" | "main" | "lib")) {
            parent.to_path_buf()
        } else {
            parent.join(stem)
        };
        for m in mods {
            test_files.push(dir.join(format!("{m}.rs")));
            test_files.push(dir.join(m).join("mod.rs"));
            test_files.push(dir.join(m));
        }
    }
    let db = root().join("src/server/db");
    texts
        .into_iter()
        .filter(|(f, _)| {
            !f.starts_with(&db)
                && !test_files
                    .iter()
                    .any(|t| f == t || (t.extension().is_none() && f.starts_with(t)))
        })
        .map(|(f, (code, _))| {
            let rel = f.strip_prefix(root()).expect("under root");
            (rel.to_string_lossy().into_owned(), code)
        })
        .collect()
}

fn violations() -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, code) in production_sources() {
        for (n, line) in code.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") {
                continue;
            }
            if let Some(word) = FORBIDDEN.iter().find(|w| line.contains(**w)) {
                out.entry(path.clone()).or_default().push(format!(
                    "{}:{}: `{word}`: {}",
                    path,
                    n + 1,
                    t
                ));
            }
        }
    }
    out
}

#[test]
fn nothing_outside_the_data_layer_talks_to_the_database() {
    let found = violations();
    let mut unexplained = Vec::new();
    for (file, lines) in &found {
        let known = ALLOWED.iter().any(|(f, _)| f == file) || PENDING.contains(&file.as_str());
        if !known {
            unexplained.extend(lines.iter().take(3).cloned());
        }
    }
    assert!(
        unexplained.is_empty(),
        "code outside src/server/db/ uses the database directly. Move the query into a repository \
         (src/server/db/<area>.rs) that takes an `&Access`:\n{}",
        unexplained.join("\n")
    );
    // An entry that no longer violates is a stale excuse.
    for file in ALLOWED
        .iter()
        .map(|(f, _)| *f)
        .chain(PENDING.iter().copied())
    {
        assert!(
            found.contains_key(file),
            "{file} is in the allow-list of conventions_tests.rs but no longer uses the database: remove it"
        );
    }
    for (file, why) in ALLOWED {
        assert!(!why.trim().is_empty(), "{file} is allowed without a reason");
    }
}

#[test]
fn only_listed_files_make_a_system_access() {
    let mut users: Vec<String> = production_sources()
        .into_iter()
        .filter(|(_, code)| {
            code.lines()
                .any(|l| !l.trim_start().starts_with("//") && l.contains("Access::system("))
        })
        .map(|(path, _)| path)
        .collect();
    users.sort();
    let mut listed: Vec<String> = SYSTEM_ACCESS.iter().map(|(f, _)| (*f).to_owned()).collect();
    listed.sort();
    assert_eq!(
        users, listed,
        "`Access::system()` is for work no request started: add the file to SYSTEM_ACCESS in conventions_tests.rs with the reason (or take the caller's access)"
    );
}

#[test]
fn the_test_stripper_removes_test_code_and_only_that() {
    let text = "use a;\n#[cfg(test)]\nmod tests {\n    use sqlx::x;\n}\nfn f() {}\n    #[cfg(test)]\n    pub db: SqlitePool,\n    pub keep: u8,\n#[cfg(test)]\nmod more_tests;\n#[cfg(not(test))]\nfn g() {}\n";
    let (kept, mods) = production_text(text);
    assert_eq!(
        kept,
        "use a;\nfn f() {}\n    pub keep: u8,\n#[cfg(not(test))]\nfn g() {}\n"
    );
    assert_eq!(mods, ["more_tests"]);
}
