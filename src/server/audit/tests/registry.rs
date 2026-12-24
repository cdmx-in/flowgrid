//! The registry is complete, its sentences are the ones in the docs, odd names are safe, and
//! the exports are what they say.

use super::super::chain::Stored;
use super::super::prepare::{DIFF_CAP, MAX_CHANGES, VALUE_CAP};
use super::super::redact;
use super::super::registry::{self, DEFS, Def, Facts, Part, Party};
use super::super::types::{Icon, Stream, TargetKind, ValueType};
use super::super::{Actor, Changes, Entry, Subject, change};
use super::*;
use std::collections::BTreeSet;

fn id_is_well_formed(id: &str) -> bool {
    let mut parts = id.split('.');
    let ok = |p: &str| {
        p.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    parts.clone().count() >= 2 && parts.all(ok)
}

#[test]
fn every_definition_is_complete_and_consistent() {
    let icons = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/web/src/icons.tsx"))
        .expect("web/src/icons.tsx");
    let mut seen = BTreeSet::new();
    let mut titles = BTreeSet::new();
    for d in DEFS {
        assert!(
            id_is_well_formed(d.id),
            "{}: an id is words.with_underscores",
            d.id
        );
        assert!(
            seen.insert((d.stream.as_str(), d.id)),
            "{} twice in the {} log",
            d.id,
            d.stream.as_str()
        );
        assert!(!d.text.trim().is_empty(), "{}: no sentence", d.id);
        assert!(
            d.title.chars().next().is_some_and(char::is_uppercase) && !d.title.contains(['{', '.']),
            "{}: a title is a few words",
            d.id
        );
        assert!(
            titles.insert((d.stream.as_str(), d.title)),
            "{}: the title {:?} is another's in the same log",
            d.id,
            d.title
        );
        registry::check_template(d.text).unwrap_or_else(|e| panic!("{}: {e}", d.id));
        assert!(
            d.text.chars().next().is_some_and(char::is_uppercase) || d.text.starts_with('{'),
            "{}: a sentence starts with a capital",
            d.id
        );
        assert!(!d.text.ends_with('.'), "{}: no full stop", d.id);
        assert!(
            icons.contains(&format!("\"{}\"", d.icon.as_str())),
            "{}: web/src/icons.tsx does not draw {}",
            d.id,
            d.icon.as_str()
        );
        let names: BTreeSet<_> = d.fields.iter().map(|f| f.name).collect();
        assert_eq!(names.len(), d.fields.len(), "{}: a field twice", d.id);
        for f in d.fields {
            // A field that is named like a secret is one, so that a branch cannot record, say, a
            // client secret as text. And no field is a long text kept whole: those are diffs.
            if redact::is_sensitive_name(f.name) {
                assert_eq!(
                    f.format,
                    ValueType::Secret,
                    "{}: the field {} sounds like a secret",
                    d.id,
                    f.name
                );
            }
            assert_ne!(
                f.format,
                ValueType::LongText,
                "{}: {} is kept whole",
                d.id,
                f.name
            );
            assert!(!f.label.is_empty() && !f.name.is_empty(), "{}", d.id);
            assert!(
                f.label.chars().next().is_some_and(char::is_uppercase),
                "{}: {}",
                d.id,
                f.label
            );
        }
        if d.needs_changes {
            assert!(
                !d.fields.is_empty(),
                "{}: it records changes, of which fields?",
                d.id
            );
        }
        // What the sentence asks for, the action must be able to give.
        if d.stream == Stream::Audit {
            if d.text.contains("{value}") {
                let f = d
                    .value_field
                    .unwrap_or_else(|| panic!("{}: {{value}} from which field?", d.id));
                assert!(names.contains(f), "{}: value field {f}", d.id);
            }
            if d.text.contains("{count") {
                let f = d
                    .count_field
                    .unwrap_or_else(|| panic!("{}: {{count}} from which field?", d.id));
                assert!(names.contains(f), "{}: count field {f}", d.id);
            }
            if d.text.contains("{fields}") {
                assert!(!d.fields.is_empty(), "{}", d.id);
            }
            if d.text.contains("{target}") {
                assert!(d.target.is_some(), "{}: {{target}} of what?", d.id);
            }
        }
    }
    // Every icon the set draws is one a definition may use, and the set is the fixed list.
    for icon in Icon::ALL {
        assert!(
            icons.contains(&format!("\"{}\"", icon.as_str())),
            "{} is not drawn",
            icon.as_str()
        );
    }
    // And a registered id is found, in its own log.
    assert!(registry::find(Stream::Audit, "user.disabled").is_some());
    assert!(registry::find(Stream::Event, "user.disabled").is_none());
}

#[test]
fn every_name_in_the_schema_is_snake_case_and_ours_are_strict() {
    let sql = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/migrations/0001_init.sql"
    ))
    .expect("migration");
    for table in [
        "audit_entries",
        "audit_changes",
        "audit_chain",
        "log_settings",
        "events",
        "event_states",
    ] {
        let at = sql
            .find(&format!("CREATE TABLE {table} ("))
            .unwrap_or_else(|| panic!("{table}"));
        let end = sql[at..]
            .find(") STRICT;")
            .unwrap_or_else(|| panic!("{table} is not STRICT"));
        // Column names: the first word of each line of the definition.
        for line in sql[at..at + end].lines().skip(1) {
            let word = line.split_whitespace().next().unwrap_or("");
            if word.is_empty()
                || word.starts_with("--")
                || ["CHECK", "UNIQUE", "('", "(", "'", "ELSE"]
                    .iter()
                    .any(|k| word.starts_with(k))
            {
                continue;
            }
            if word
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            {
                let ok = word.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                    && !word.contains("__")
                    && !word.ends_with('_');
                assert!(ok, "{table}.{word}");
            }
        }
    }
}

#[tokio::test]
async fn every_table_and_column_of_the_database_is_snake_case() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let name = |n: &str| {
        n.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && n.split('_').all(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            })
    };
    let tables: Vec<String> = sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite_%'").fetch_all(&app.db).await?;
    for t in &tables {
        assert!(name(t), "table {t}");
        let columns: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT name FROM pragma_table_info('{t}')"
        )))
        .fetch_all(&app.db)
        .await?;
        for c in columns {
            assert!(name(&c), "column {t}.{c}");
        }
    }
    // Strict, and every foreign key has an index to start with.
    for t in [
        "audit_entries",
        "audit_changes",
        "audit_chain",
        "log_settings",
        "events",
        "event_states",
    ] {
        let strict: i64 = sqlx::query_scalar("SELECT strict FROM pragma_table_list WHERE name = ?")
            .bind(t)
            .fetch_one(&app.db)
            .await?;
        assert_eq!(strict, 1, "{t}");
    }
    let fks: Vec<(String, String)> = sqlx::query_as("SELECT m.name, f.\"from\" FROM sqlite_master m, pragma_foreign_key_list(m.name) f WHERE m.type = 'table' AND m.name IN ('audit_changes')").fetch_all(&app.db).await?;
    assert!(!fks.is_empty());
    for (table, column) in fks {
        let first: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT (SELECT name FROM pragma_index_info(l.name) WHERE seqno = 0) FROM pragma_index_list('{table}') l"
        ))).fetch_all(&app.db).await?;
        let pk: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT name FROM pragma_table_info('{table}') WHERE pk = 1"
        )))
        .fetch_all(&app.db)
        .await?;
        assert!(
            first.contains(&column) || pk.contains(&column),
            "{table}.{column} has no index"
        );
    }
    done(dir)
}

/// The facts a sentence of this definition is shown with in the table of actions.
fn canned(d: &Def) -> Facts {
    let party = |kind: TargetKind| {
        let (id, name) = match kind {
            TargetKind::User => (3, "raj"),
            TargetKind::Project => (5, "api-server"),
            TargetKind::Runner => (2, "build-01"),
            TargetKind::Run => (42, "#42"),
            TargetKind::GithubApp => (7, "flowgrid-ci"),
            TargetKind::Webhook => (1, "GitHub webhook"),
            TargetKind::Integration => (1, "GitHub"),
            TargetKind::Setting => (1, "Log retention"),
            TargetKind::AuditLog => (1, "Audit log"),
            TargetKind::System => (1, "Flowgrid"),
            _ => (1, "something"),
        };
        Party::new(kind.as_str(), Some(id), name)
    };
    let value = match (d.value_field, d.id) {
        (Some("role"), _) => "maintainer",
        (Some("scope"), _) => "dedicated",
        (Some("format"), _) => "csv",
        (Some("broken_entry"), _) => "17",
        (Some("through_entry"), _) => "1200",
        (_, "secret.created" | "secret.replaced" | "secret.deleted") => "NPM_TOKEN",
        (_, "run.secrets_sent") => "NPM_TOKEN",
        (_, "run.created") => "push to branch main",
        (_, "run.skipped") => "pull request from a fork: not run",
        (_, "poll.failed") => "GitHub answered 502",
        (_, "integration.failed") => "connection refused",
        (_, "webhook.rejected") => "bad signature",
        (_, "auth.sessions_ended") => "password reset",
        (_, "system.started") => "0.1.0",
        (_, "audit.verified" | "audit.chain_broken") => "1200",
        _ => "",
    };
    Facts {
        actor: Some(match d.id {
            "runner.registered" if d.stream == Stream::Audit => {
                Party::new("runner", Some(2), "build-01")
            }
            "run.started" | "run.secrets_sent" => Party::new("runner", Some(2), "build-01"),
            _ => Party::new("user", Some(1), "Priya"),
        }),
        target: d.target.map(party),
        project: Some(Party::new("project", Some(5), "api-server")),
        value: value.to_owned(),
        value_kind: if d.value_field == Some("role") {
            "role"
        } else {
            "text"
        },
        count: Some(if d.id == "audit.pruned" { 1200 } else { 3 }),
        duration: Some(if d.id == "forge.rate_limited" {
            600
        } else {
            192
        }),
        address: Some("10.0.0.5".to_owned()),
        fields: vec!["Name".to_owned(), "Runner labels".to_owned()],
    }
}

fn golden() -> String {
    let mut out = String::from(
        "# Actions and events\n\nGenerated from `src/server/audit/registry.rs` by the test \
         `the_table_of_actions_is_the_registry`: do not edit by hand. Run the tests with \
         `UPDATE_GOLDEN=1` to write it again. The sentences are shown with Priya as the actor, \
         the user raj, the project api-server and the runner build-01.\n\n",
    );
    for stream in [Stream::Audit, Stream::Event] {
        let title = if stream == Stream::Audit {
            "Audit log"
        } else {
            "Event log"
        };
        out.push_str(&format!(
            "## {title}\n\n| Id | Title | Category | Tone | Icon | Sentence |\n|---|---|---|---|---|---|\n"
        ));
        for d in DEFS.iter().filter(|d| d.stream == stream) {
            let sentence = registry::plain(&registry::render(d.text, &canned(d), true));
            out.push_str(&format!(
                "| `{}` | {} | {} | {} | {} |\n",
                d.id,
                d.category.as_str(),
                d.tone.as_str(),
                d.icon.as_str(),
                sentence
            ));
        }
        out.push('\n');
    }
    out
}

#[test]
fn the_table_of_actions_is_the_registry() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/docs/AUDIT_ACTIONS.md");
    let now = golden();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(path, &now).expect("write the table");
    }
    let written = std::fs::read_to_string(path).unwrap_or_default();
    assert_eq!(
        written, now,
        "docs/AUDIT_ACTIONS.md is not the registry: run the tests with UPDATE_GOLDEN=1"
    );
}

#[test]
fn the_sentences_the_users_asked_for_are_these() {
    let say = |id: &str, stream, f: Facts| {
        let d = registry::find(stream, id).expect(id);
        registry::plain(&registry::render(d.text, &f, true))
    };
    let mut f = canned(registry::find(Stream::Audit, "user.disabled").expect("def"));
    assert_eq!(
        say("user.disabled", Stream::Audit, f.clone()),
        "Priya disabled the user raj"
    );
    f.target = Some(Party::new("project", Some(5), "api-server"));
    assert_eq!(
        say("project.pipeline_changed", Stream::Audit, f.clone()),
        "Priya changed the pipeline of api-server"
    );
    f.target = Some(Party::new("runner", Some(2), "build-01"));
    assert_eq!(
        say("runner.offline", Stream::Event, f.clone()),
        "Runner build-01 went offline"
    );
    f.target = Some(Party::new("run", Some(42), "#42"));
    f.duration = Some(192);
    assert_eq!(
        say("run.failed", Stream::Event, f.clone()),
        "Run #42 of api-server failed after 3 min 12 s"
    );
    f.target = Some(Party::new("user", Some(1), "admin"));
    f.count = Some(3);
    assert_eq!(
        say("auth.login_failed", Stream::Audit, f.clone()),
        "Sign-in failed for admin from 10.0.0.5 (3rd attempt in 10 minutes)"
    );
    f.actor = Some(Party::new("anonymous", None, ""));
    f.target = Some(Party::new("project", Some(9), "billing"));
    assert_eq!(
        say("access.denied", Stream::Event, f.clone()),
        "Someone tried to open billing without access"
    );
    // Roles are values, and the sentence says which.
    let parts = registry::render(
        "{value}",
        &Facts {
            value: "viewer".into(),
            value_kind: "role",
            ..Facts::default()
        },
        true,
    );
    assert_eq!(
        parts,
        [Part::Value {
            kind: "role",
            text: "viewer".into()
        }]
    );
}

#[tokio::test]
async fn names_that_try_to_be_markup_stay_text_in_every_form() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let (_, boss) = user(&app, "boss", true).await?;
    let long = "x".repeat(500);
    let names = [
        "<script>alert(1)</script>",
        "\"quotes\" and 'apostrophes' & <b>bold</b>",
        "emoji 🚀🔥 ok",
        "עברית \u{202e}reversed\u{202c} text",
        "=HYPERLINK(\"http://evil\")",
        "+1+1",
        "-1",
        "@SUM(A1)",
        "\tTAB",
        "line\nbreak",
        long.as_str(),
    ];
    for (i, name) in names.iter().enumerate() {
        let p = project(&app, &format!("p{i}")).await?;
        let (code, ..) = call(
            &app,
            post(
                &format!("/api/v1/projects/{p}/settings"),
                &boss,
                &json!({"name": name.replace('\n', " ")}),
            ),
        )
        .await
        .map(|r| (r.0,))?;
        assert!(
            code == StatusCode::NO_CONTENT || code == StatusCode::BAD_REQUEST,
            "{name}: {code}"
        );
    }
    // Directly too, for names the form would refuse: the log takes what it is given and
    // gives it back as it was.
    let db = &app.store;
    for name in names {
        let mut c = Changes::default();
        c.text("name", Some("before"), Some(name));
        change(
            db,
            Entry::new("project.updated", Actor::system())
                .target(Subject::project(1, name))
                .project(1, name)
                .changes(c),
        )
        .await?;
    }
    let (_, page, text_) = call(
        &app,
        get("/api/v1/audit?limit=100&action=project.updated", &boss),
    )
    .await?;
    // JSON, with its own escapes, and not HTML: nothing was turned into entities.
    assert!(!text_.contains("&lt;") && !text_.contains("&amp;"));
    let shown: Vec<&str> = page["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["message"].as_str().unwrap_or_default())
        .collect();
    assert!(
        shown
            .iter()
            .any(|m| m.contains("<script>alert(1)</script>"))
    );
    assert!(shown.iter().any(|m| m.contains("🚀🔥")));
    assert!(shown.iter().any(|m| m.contains("עברית")));
    // Stored names are cut at a bound, on a character boundary.
    let longest = shown.iter().map(|m| m.len()).max().unwrap_or(0);
    assert!(longest < 600, "{longest}");
    // The entry a name is in: parts are text, entity and value, and the label is the name.
    let target = page["entries"][0]["message_parts"]
        .as_array()
        .expect("parts")
        .iter()
        .find(|p| p["type"] == "entity" && p["kind"] == "project")
        .expect("entity");
    assert!(target["label"].as_str().is_some());
    // CSV: every cell that could be a formula is text.
    let (_, _, csv) = call(
        &app,
        post(
            "/api/v1/audit/export",
            &boss,
            &json!({"format": "csv", "action": "project.updated"}),
        ),
    )
    .await?;
    let rows = parse_csv(&csv);
    assert!(rows.len() > names.len());
    for row in &rows[1..] {
        for cell in row {
            assert!(
                !cell.starts_with(['=', '+', '-', '@', '\t', '\r']),
                "formula in a cell: {cell:?}"
            );
        }
    }
    assert!(
        rows.iter()
            .flatten()
            .any(|c| c == "'=HYPERLINK(\"http://evil\")" || c.starts_with("'=HYPERLINK")),
        "{csv}"
    );
    assert!(
        csv.contains("<script>alert(1)</script>"),
        "the name is kept, as text"
    );
    // JSON: valid, whole, and with the hashes an archive needs.
    let (_, _, json_text) = call(
        &app,
        post("/api/v1/audit/export", &boss, &json!({"format": "json"})),
    )
    .await?;
    let all: Value = serde_json::from_str(&json_text)?;
    assert_eq!(all["complete"], true);
    let n = count(&app, "SELECT COUNT(*) FROM audit_entries").await?;
    assert_eq!(
        all["entries"]
            .as_array()
            .map(|a| i64::try_from(a.len()).unwrap_or(-1)),
        Some(n)
    );
    assert!(
        all["entries"][0]["entry"]["entry_hash"]
            .as_str()
            .is_some_and(|h| h.len() == 64)
    );
    done(dir)
}

/// RFC 4180, enough for these tests.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => row.push(std::mem::take(&mut cell)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            (c, _) => cell.push(c),
        }
    }
    rows
}

#[tokio::test]
async fn values_are_cut_at_a_bound_and_the_cut_is_marked() -> anyhow::Result<()> {
    let (app, dir) = test_app().await?;
    let db = &app.store;
    let wide = format!("{}é", "a".repeat(VALUE_CAP - 1));
    // Every line different, so that the diff is long: far over what the log keeps.
    let long: String = (0..3000)
        .map(|i| format!("  - run: echo step number {i}\n"))
        .collect();
    let mut c = Changes::default();
    c.text("short", None, Some("fits"));
    c.text("wide", Some(&wide), Some(&"b".repeat(VALUE_CAP + 50)));
    c.long_text(
        "pipeline",
        Some("steps:\n"),
        Some(&format!("steps:\n{long}")),
    );
    for i in 0..MAX_CHANGES + 5 {
        c.text(&format!("f{i}"), None, Some("v"));
    }
    let made = c.0.len();
    let id = change(
        db,
        Entry::new("project.updated", Actor::system()).changes(c),
    )
    .await?
    .expect("written");
    let e: Stored = sqlx::query_as("SELECT * FROM audit_entries WHERE id = ?")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    assert_eq!(
        (e.change_count, e.changes_omitted),
        (
            i64::try_from(MAX_CHANGES)?,
            i64::try_from(made - MAX_CHANGES)?
        )
    );
    let rows = crate::server::db::audit::read::changes_of(
        &app.store,
        &crate::server::db::Access::system(),
        id,
    )
    .await?;
    let by = |f: &str| rows.iter().find(|r| r.field == f).expect(f).clone();
    assert!(!by("short").after_truncated);
    // A value that is cut stops before the character that would not fit, and says so.
    let w = by("wide");
    assert_eq!((w.before_truncated, w.after_truncated), (true, true));
    assert_eq!(w.before_value.as_deref().map(str::len), Some(VALUE_CAP - 1));
    assert_eq!(w.after_value.as_deref().map(str::len), Some(VALUE_CAP));
    // A pipeline is never kept whole: a diff of at most 8 KiB, marked if it was cut, and
    // the hash of each side, which is not cut.
    let p = by("pipeline");
    assert_eq!(
        (
            p.value_type.as_str(),
            p.before_value.as_deref(),
            p.after_truncated
        ),
        ("diff", None, true)
    );
    assert!(
        p.after_value
            .as_deref()
            .is_some_and(|d| d.len() <= DIFF_CAP && d.starts_with("@@ "))
    );
    let h = by("pipeline_sha256");
    assert_eq!(
        (h.before_value, h.after_value),
        (
            Some(crate::hash::sha256_hex(b"steps:\n")),
            Some(crate::hash::sha256_hex(
                format!("steps:\n{long}").as_bytes()
            ))
        )
    );
    assert_eq!(by("wide").value_type, ValueType::Text.as_str());
    done(dir)
}
