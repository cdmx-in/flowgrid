//! What docs/DATABASE.md promises of the schema, as tests: snake_case names, STRICT tables, the
//! key and foreign-key conventions, a CHECK for every state and flag, `_at` as INTEGER seconds,
//! lists as tables, and a database that passes SQLite's own checks with a row in every table.
//! SQLite's own and sqlx's bookkeeping tables are not ours to name.

use sqlx::sqlite::SqlitePoolOptions;

fn snake(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name.split('_').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

#[test]
fn the_check_itself_knows_snake_case() {
    for good in [
        "users",
        "runner_projects",
        "created_at",
        "step1",
        "a_b_c",
        "notify_outbox_due",
    ] {
        assert!(snake(good), "{good}");
    }
    for bad in [
        "",
        "camelCase",
        "PascalCase",
        "has-hyphen",
        "_leading",
        "trailing_",
        "double__underscore",
        "1st",
        "Upper",
        "with space",
        "\"quoted\"",
        "ünï",
    ] {
        assert!(!snake(bad), "{bad}");
    }
}

#[tokio::test]
async fn every_name_the_migrations_make_is_snake_case() -> anyhow::Result<()> {
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::migrate!().run(&db).await?;
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT type, name FROM sqlite_master
         WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name != '_sqlx_migrations'",
    )
    .fetch_all(&db)
    .await?;
    let mut tables = 0;
    let mut columns = 0;
    for (kind, name) in &objects {
        assert!(snake(name), "the {kind} {name} is not snake_case");
        if kind == "table" {
            tables += 1;
            let fields: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
                .bind(name)
                .fetch_all(&db)
                .await?;
            for field in fields {
                columns += 1;
                assert!(snake(&field), "the column {name}.{field} is not snake_case");
            }
        }
    }
    // The check looked at something.
    assert!(
        tables >= 12 && columns >= 60,
        "{tables} tables, {columns} columns"
    );
    for kind in ["table", "index", "trigger"] {
        assert!(
            objects.iter().any(|(k, _)| k == kind),
            "no {kind} was checked"
        );
    }
    Ok(())
}

// ---- The conventions of docs/DATABASE.md ----------------------------------------------------

use super::db::Db;
use anyhow::Context;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// A migrated database with nothing in it but what the migration puts there.
async fn fresh() -> anyhow::Result<SqlitePool> {
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::migrate!().run(&db).await?;
    Ok(db)
}

/// The same, with a realistic row in every table (schema_seed.sql).
async fn seeded() -> anyhow::Result<SqlitePool> {
    let db = fresh().await?;
    sqlx::raw_sql(include_str!("schema_seed.sql"))
        .execute(&db)
        .await?;
    Ok(db)
}

/// Our tables: not SQLite's, not sqlx's, and not views.
async fn tables(db: &SqlitePool) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT name FROM sqlite_master
         WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name != '_sqlx_migrations'
         ORDER BY name",
    )
    .fetch_all(db)
    .await?)
}

/// What a column is: its name and declared type, whether NULL is refused, and its primary key position.
struct Column {
    name: String,
    kind: String,
    not_null: bool,
    pk: i64,
}

async fn columns(db: &SqlitePool, table: &str) -> anyhow::Result<Vec<Column>> {
    let rows: Vec<(String, String, i64, i64)> =
        sqlx::query_as(r#"SELECT name, type, "notnull", pk FROM pragma_table_info(?)"#)
            .bind(table)
            .fetch_all(db)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(name, kind, not_null, pk)| Column {
            name,
            kind,
            not_null: not_null == 1,
            pk,
        })
        .collect())
}

async fn create_sql(db: &SqlitePool, table: &str) -> anyhow::Result<String> {
    Ok(
        sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?")
            .bind(table)
            .fetch_one(db)
            .await?,
    )
}

/// The text inside every `CHECK (...)` of a CREATE TABLE, parentheses balanced.
fn checks(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = sql;
    while let Some(at) = rest.find("CHECK") {
        rest = &rest[at + 5..];
        let Some(open) = rest.find('(') else { break };
        let mut depth = 0;
        let mut end = None;
        for (i, c) in rest[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(open + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else { break };
        out.push(rest[open + 1..end].to_owned());
        rest = &rest[end..];
    }
    out
}

/// Whether some CHECK says `column IN (...)` or `column = '...'`, on the whole word.
fn restricts(checks: &[String], column: &str, how: &[&str]) -> bool {
    checks.iter().any(|body| {
        let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
        body.match_indices(column).any(|(at, _)| {
            let before = body[..at].chars().next_back();
            let after = &body[at + column.len()..];
            before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
                && how.iter().any(|h| after.trim_start().starts_with(h))
        })
    })
}

fn singular(table: &str) -> String {
    if let Some(stem) = table.strip_suffix("ies") {
        format!("{stem}y")
    } else if let Some(stem) = table.strip_suffix('s') {
        stem.to_owned()
    } else {
        table.to_owned()
    }
}

#[tokio::test]
async fn every_table_is_strict() -> anyhow::Result<()> {
    let db = fresh().await?;
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT name, strict FROM pragma_table_list WHERE schema = 'main' AND type = 'table'",
    )
    .fetch_all(&db)
    .await?;
    // Documented in DATABASE.md: SQLite's sequence table and sqlx's migrations table are not ours.
    let theirs = ["sqlite_sequence", "sqlite_schema", "_sqlx_migrations"];
    let loose: Vec<_> = rows
        .iter()
        .filter(|(name, strict)| *strict != 1 && !theirs.contains(&name.as_str()))
        .map(|(name, _)| name)
        .collect();
    assert!(loose.is_empty(), "tables that are not STRICT: {loose:?}");
    assert!(rows.len() > 50, "{} tables", rows.len());
    Ok(())
}

#[tokio::test]
async fn keys_are_id_and_foreign_keys_are_named_for_what_they_point_at() -> anyhow::Result<()> {
    let db = fresh().await?;
    // Their own key is not `id`: a hash that is looked up, or a row that extends a project (its
    // key is the project's), or a settings row of the key's own name.
    let own_key: BTreeSet<&str> = [
        "sessions",
        "registration_tokens",
        "event_states",
        "project_polls",
        "project_hooks",
        "project_former_url_sources",
        "user_avatars",
    ]
    .into();
    let mut bad = Vec::new();
    for table in tables(&db).await? {
        let keys: Vec<_> = columns(&db, &table)
            .await?
            .into_iter()
            .filter(|c| c.pk > 0)
            .collect();
        match keys.as_slice() {
            [one] if one.name == "id" => assert_eq!(one.kind, "INTEGER", "{table}.id"),
            [one] if own_key.contains(table.as_str()) => {
                assert!(
                    one.not_null || one.kind == "INTEGER",
                    "{table}.{}",
                    one.name
                );
            }
            [_, _, ..] => {} // a join table or a list: its key is its columns
            _ => bad.push(format!(
                "{table}: primary key {:?}",
                keys.iter().map(|k| &k.name).collect::<Vec<_>>()
            )),
        }
        // A foreign key is `<singular of its table>_id`, with a role in front where the role
        // matters. A key of several columns (the sources of a project, the steps of a run) has the
        // names of the key it points at, and is not looked at here.
        let fks: Vec<(i64, String, String)> = sqlx::query_as(
            r#"SELECT id, "table", "from" FROM pragma_foreign_key_list(?)
               WHERE id NOT IN (SELECT id FROM pragma_foreign_key_list(?1) WHERE seq > 0)"#,
        )
        .bind(&table)
        .fetch_all(&db)
        .await?;
        for (_, parent, from) in fks {
            let want = format!("{}_id", singular(&parent));
            if from != want && !from.ends_with(&format!("_{want}")) {
                bad.push(format!(
                    "{table}.{from} points at {parent}: expected {want}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    Ok(())
}

#[tokio::test]
async fn every_foreign_key_is_indexed_and_says_what_deleting_does() -> anyhow::Result<()> {
    let db = fresh().await?;
    let mut bad = Vec::new();
    let mut seen = 0;
    for table in tables(&db).await? {
        let sql = create_sql(&db, &table).await?;
        let rows: Vec<(i64, String, String)> = sqlx::query_as(
            r#"SELECT id, "from", on_delete FROM pragma_foreign_key_list(?) ORDER BY id, seq"#,
        )
        .bind(&table)
        .fetch_all(&db)
        .await?;
        let mut keys: BTreeMap<i64, (Vec<String>, String)> = BTreeMap::new();
        for (id, from, on_delete) in rows {
            let entry = keys.entry(id).or_default();
            entry.0.push(from);
            entry.1 = on_delete;
        }
        // Written out in the CREATE statement, so that nobody inherits SQLite's default by accident.
        let written = sql.matches("REFERENCES").count();
        let said = sql.matches("ON DELETE").count();
        if written != said {
            bad.push(format!(
                "{table}: {written} REFERENCES but {said} ON DELETE"
            ));
        }
        let index_rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT l.name, i.name FROM pragma_index_list(?1) l, pragma_index_info(l.name) i
             ORDER BY l.name, i.seqno",
        )
        .bind(&table)
        .fetch_all(&db)
        .await?;
        let mut indexes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (index, column) in index_rows {
            indexes.entry(index).or_default().push(column);
        }
        let pk: Vec<String> = columns(&db, &table)
            .await?
            .into_iter()
            .filter(|c| c.pk > 0)
            .map(|c| c.name)
            .collect();
        for (cols, on_delete) in keys.into_values() {
            seen += 1;
            if !["CASCADE", "SET NULL", "RESTRICT"].contains(&on_delete.as_str()) {
                bad.push(format!("{table}.{cols:?}: ON DELETE {on_delete}"));
            }
            // An index that starts with exactly these columns, or the primary key does.
            let starts = |list: &Vec<String>| {
                list.len() >= cols.len() && {
                    let mut lead = list[..cols.len()].to_vec();
                    let mut want = cols.clone();
                    lead.sort();
                    want.sort();
                    lead == want
                }
            };
            // A lone INTEGER PRIMARY KEY is the rowid: it needs no index of its own.
            let is_rowid = cols.len() == 1 && pk == cols;
            if !is_rowid && !indexes.values().any(starts) && !starts(&pk) {
                bad.push(format!("{table}.{cols:?}: no index"));
            }
        }
    }
    assert!(seen > 40, "{seen} foreign keys");
    assert!(bad.is_empty(), "{bad:#?}");
    Ok(())
}

#[tokio::test]
async fn every_state_kind_role_and_outcome_has_a_check_and_every_flag_is_a_zero_or_one()
-> anyhow::Result<()> {
    let db = fresh().await?;
    let enum_like = |name: &str| {
        [
            "kind",
            "state",
            "role",
            "status",
            "outcome",
            "phase",
            "severity",
            "category",
            "rule",
            "rotation",
            "stream",
            "via",
            "classification",
        ]
        .contains(&name)
            || ["_kind", "_state", "_role", "_outcome", "_status"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
    };
    // Flags are named for what they say. These are all of them; a new one is a new line here.
    let flags: BTreeSet<&str> = [
        "is_admin",
        "disabled",
        "create_users",
        "link_by_email",
        "password_login",
        "enabled",
        "paused",
        "revoked",
        "restricted",
        "cancel_requested",
        "all_projects",
        "allow_no_expiry",
        "allow_plain_http",
        "uses_credentials",
        "placeholder_image",
        "draft_edited",
        "online",
        "gzip",
        "ship_step_logs",
        "ship_audit_events",
        "ship_run_events",
        "ship_existing",
        "is_done",
        "is_secret",
        "before_truncated",
        "after_truncated",
        "actor_is_admin",
        "baselined",
        "ai_allowed",
        "security_gate",
        "ai_fixable",
        "ai_from_default",
        "fork",
    ]
    .into();
    let mut bad = Vec::new();
    let mut looked_at = (0, 0);
    for table in tables(&db).await? {
        let sql = create_sql(&db, &table).await?;
        let checks = checks(&sql);
        for column in columns(&db, &table).await? {
            let name = column.name.as_str();
            // `scope` is a state of an API token and a word of an OIDC provider: only the first is an enum.
            if enum_like(name) || (name == "scope" && table == "api_tokens") {
                looked_at.0 += 1;
                if !restricts(&checks, name, &["IN (", "= '"]) {
                    bad.push(format!("{table}.{name} has no CHECK of its values"));
                }
            }
            let is_flag = restricts(&checks, name, &["IN (0, 1)"]);
            if flags.contains(name) || name.starts_with("is_") || name.starts_with("has_") {
                looked_at.1 += 1;
                if !is_flag {
                    bad.push(format!(
                        "{table}.{name} is a flag without CHECK ({name} IN (0, 1))"
                    ));
                }
            }
            if is_flag && !(column.kind == "INTEGER" && column.not_null) {
                bad.push(format!("{table}.{name}: a flag is INTEGER NOT NULL"));
            }
        }
    }
    assert!(looked_at.0 > 30 && looked_at.1 > 25, "{looked_at:?}");
    assert!(bad.is_empty(), "{bad:#?}");
    Ok(())
}

#[tokio::test]
async fn every_time_is_an_integer_called_at_and_no_name_hides_a_list() -> anyhow::Result<()> {
    let db = fresh().await?;
    // How a time has been spelled when it was not `<what>_at`.
    let not_a_time_name = |n: &str| {
        [
            "at",
            "time",
            "timestamp",
            "expires",
            "since",
            "until",
            "last_seen",
            "not_before",
            "lease_expires",
            "created",
            "updated",
            "date",
            "next_at",
            "last_at",
        ]
        .contains(&n)
            || n.ends_with("_time")
            || n.ends_with("_date")
            || n.ends_with("_timestamp")
    };
    // A column that holds a list is a table. These are the names such columns had.
    let list_like = |n: &str| {
        [
            "labels",
            "scopes",
            "domains",
            "recipients",
            "to",
            "plugins",
            "steps",
            "ids",
            "tags",
            "items",
        ]
        .contains(&n)
            || n.ends_with("_list")
            || n.ends_with("_ids")
            || n.ends_with("_csv")
            || n.ends_with("_json")
    };
    let mut bad = Vec::new();
    let mut times = 0;
    for table in tables(&db).await? {
        for column in columns(&db, &table).await? {
            let name = column.name.as_str();
            if name.ends_with("_at") {
                times += 1;
                if column.kind != "INTEGER" {
                    bad.push(format!("{table}.{name} is {}, not INTEGER", column.kind));
                }
            }
            if not_a_time_name(name) {
                bad.push(format!(
                    "{table}.{name} is a time and is not called <what>_at"
                ));
            }
            if list_like(name) {
                bad.push(format!("{table}.{name} looks like a list: make it a table"));
            }
        }
    }
    assert!(times > 30, "{times} timestamps");
    assert!(bad.is_empty(), "{bad:#?}");
    Ok(())
}

#[tokio::test]
async fn a_database_with_a_row_in_every_table_passes_sqlites_checks() -> anyhow::Result<()> {
    let db = seeded().await?;
    let mut empty = Vec::new();
    for table in tables(&db).await? {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(&db)
                .await?;
        if n == 0 {
            empty.push(table);
        }
    }
    assert!(
        empty.is_empty(),
        "the fixture leaves these tables empty: {empty:?}"
    );
    let broken: Vec<(String, Option<i64>, String, Option<i64>)> =
        sqlx::query_as("SELECT * FROM pragma_foreign_key_check")
            .fetch_all(&db)
            .await?;
    assert!(broken.is_empty(), "foreign_key_check: {broken:?}");
    let integrity: Vec<String> = sqlx::query_scalar("SELECT * FROM pragma_integrity_check")
        .fetch_all(&db)
        .await?;
    assert_eq!(integrity, ["ok"]);
    let quick: Vec<String> = sqlx::query_scalar("SELECT * FROM pragma_quick_check")
        .fetch_all(&db)
        .await?;
    assert_eq!(quick, ["ok"]);
    Ok(())
}

/// Every project has exactly the source row of its kind, and none of another kind.
const PROJECTS_WITHOUT_THEIR_SOURCE: &str = "
    SELECT p.id FROM projects p
    WHERE (SELECT COUNT(*) FROM project_url_sources WHERE project_id = p.id)
        + (SELECT COUNT(*) FROM project_github_sources WHERE project_id = p.id)
        + (SELECT COUNT(*) FROM project_bitbucket_sources WHERE project_id = p.id) != 1
       OR (p.source_kind = 'url' AND NOT EXISTS (SELECT 1 FROM project_url_sources WHERE project_id = p.id))
       OR (p.source_kind = 'github' AND NOT EXISTS (SELECT 1 FROM project_github_sources WHERE project_id = p.id))
       OR (p.source_kind = 'bitbucket' AND NOT EXISTS (SELECT 1 FROM project_bitbucket_sources WHERE project_id = p.id))";

#[tokio::test]
async fn a_project_has_exactly_the_source_of_its_kind() -> anyhow::Result<()> {
    let db = seeded().await?;
    let wrong: Vec<i64> = sqlx::query_scalar(PROJECTS_WITHOUT_THEIR_SOURCE)
        .fetch_all(&db)
        .await?;
    assert!(wrong.is_empty(), "{wrong:?}");
    // The database makes the row of a url project, and the poll row of a forge project.
    let polls: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM project_polls")
        .fetch_one(&db)
        .await?;
    assert_eq!(polls, 2);
    let urls: Vec<(i64, String)> =
        sqlx::query_as("SELECT project_id, repo_url FROM project_repo_urls ORDER BY project_id")
            .fetch_all(&db)
            .await?;
    assert_eq!(
        urls,
        [
            (1, "https://git.example.invalid/team/by-url".to_owned()),
            (2, "https://github.com/acme/on-github".to_owned()),
            (3, "https://bitbucket.org/acme/on-bitbucket".to_owned()),
        ]
    );
    // A source row of another kind than its project's cannot exist, nor a second one. A project
    // does not become a forge project while its url row is there, and one forge never becomes
    // another.
    for refused in [
        "INSERT INTO project_github_sources (project_id, github_repo_id, github_installation_id, full_name) VALUES (1, 5, 1, 'x/y')",
        "INSERT INTO project_bitbucket_sources (project_id, bitbucket_repo_uuid, full_name) VALUES (2, '{x}', 'x/y')",
        "INSERT INTO project_url_sources (project_id) VALUES (1)",
        "INSERT INTO project_github_sources (project_id, source_kind, github_repo_id, github_installation_id, full_name) VALUES (2, 'url', 5, 1, 'x/y')",
        "UPDATE projects SET source_kind = 'github' WHERE id = 1",
        "UPDATE projects SET source_kind = 'url' WHERE id = 2",
        "UPDATE projects SET source_kind = 'bitbucket' WHERE id = 2",
        "UPDATE projects SET source_kind = 'other' WHERE id = 1",
    ] {
        assert!(
            sqlx::query(sqlx::AssertSqlSafe(refused))
                .execute(&db)
                .await
                .is_err(),
            "{refused}"
        );
    }
    // Disconnecting: the forge rows go first, then the kind, and the database makes the url row.
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM project_polls WHERE project_id = 2")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM project_hooks WHERE project_id = 2")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM project_github_sources WHERE project_id = 2")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE projects SET source_kind = 'url' WHERE id = 2")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let wrong: Vec<i64> = sqlx::query_scalar(PROJECTS_WITHOUT_THEIR_SOURCE)
        .fetch_all(&db)
        .await?;
    assert!(wrong.is_empty(), "{wrong:?}");
    Ok(())
}

#[tokio::test]
async fn deleting_follows_the_policy_of_each_foreign_key() -> anyhow::Result<()> {
    // RESTRICT: a project and a runner with runs are history.
    for refused in [
        "DELETE FROM projects WHERE id = 1",
        "DELETE FROM runners WHERE id = 1",
    ] {
        let db = seeded().await?;
        assert!(
            sqlx::query(refused).execute(&db).await.is_err(),
            "{refused}"
        );
    }
    // CASCADE: a user takes his sessions, tokens, memberships and identities with him, and SET NULL
    // lets what he made stay (the Jenkins connection keeps its acknowledgement time).
    let db = seeded().await?;
    sqlx::query("DELETE FROM users WHERE id = 1")
        .execute(&db)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = 2")
        .execute(&db)
        .await?;
    for (table, left) in [
        ("sessions", 0),
        ("api_tokens", 0),
        ("api_token_projects", 0),
        ("members", 0),
        ("user_identities", 0),
        ("user_avatars", 0),
        ("jenkins_connections", 1),
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(&db)
                .await?;
        assert_eq!(n, left, "{table}");
    }
    let by: Option<i64> = sqlx::query_scalar("SELECT created_by_user_id FROM jenkins_connections")
        .fetch_one(&db)
        .await?;
    assert_eq!(by, None);
    // The audit log names the deleted user all the same: it points at nothing, on purpose.
    let named: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_entries WHERE actor_id = 1")
        .fetch_one(&db)
        .await?;
    assert_eq!(named, 1);
    // A project with no runs goes with every child it has; a run takes its steps and its outbox.
    let db = seeded().await?;
    sqlx::query("DELETE FROM runs WHERE project_id = 2")
        .execute(&db)
        .await?;
    sqlx::query("DELETE FROM projects WHERE id = 2")
        .execute(&db)
        .await?;
    for (table, owner) in [
        ("project_github_sources", "project_id = 2"),
        ("project_polls", "project_id = 2"),
        ("project_hooks", "project_id = 2"),
        ("project_refs", "project_id = 2"),
        ("project_former_url_sources", "project_id = 2"),
        ("notify_outbox", "run_id = 2"),
        ("log_shipping_step_offsets", "run_id = 2"),
    ] {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM {table} WHERE {owner}"
        )))
        .fetch_one(&db)
        .await?;
        assert_eq!(n, 0, "{table}");
    }
    let broken: Vec<(String, Option<i64>, String, Option<i64>)> =
        sqlx::query_as("SELECT * FROM pragma_foreign_key_check")
            .fetch_all(&db)
            .await?;
    assert!(broken.is_empty(), "{broken:?}");
    // A provider takes its scopes, domains, identities and sessions.
    let db = seeded().await?;
    sqlx::query("DELETE FROM sso_providers WHERE id = 1")
        .execute(&db)
        .await?;
    for table in [
        "sso_provider_scopes",
        "sso_provider_domains",
        "sso_provider_groups",
        "user_identities",
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(&db)
                .await?;
        assert_eq!(n, 0, "{table}");
    }
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions")
        .fetch_one(&db)
        .await?;
    assert_eq!(left, 1);
    // The audit log is append-only: its changes outlive nothing they belong to.
    assert!(
        sqlx::query("DELETE FROM audit_entries WHERE id = 1")
            .execute(&db)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn the_tables_refuse_what_the_code_never_writes() -> anyhow::Result<()> {
    let db = seeded().await?;
    for refused in [
        // A state, a kind, a flag, a label and a time that are not what they say.
        "UPDATE runs SET state = 'finished' WHERE id = 3",
        "UPDATE runs SET kind = 'push' WHERE id = 3",
        "UPDATE runs SET cancel_requested = 2 WHERE id = 3",
        "UPDATE steps SET state = 'done' WHERE run_id = 1 AND step_index = 0",
        "INSERT INTO project_labels (project_id, label) VALUES (1, 'Linux')",
        "INSERT INTO project_labels (project_id, label) VALUES (1, 'a b')",
        "INSERT INTO runner_labels (runner_id, label) VALUES (1, '')",
        "INSERT INTO runner_labels (runner_id, label) VALUES (1, 'linux')",
        "UPDATE runners SET capacity = 0",
        "UPDATE notify_channels SET kind = 'sms' WHERE id = 1",
        "UPDATE sessions SET created_at = 'yesterday' WHERE token_hash = 'session-hash-1'",
        // A list item twice, and a value that has no place in its kind of channel.
        "INSERT INTO sso_provider_scopes (sso_provider_id, position, scope) VALUES (1, 5, 'openid')",
        "UPDATE notify_channels SET mail_host = 'smtp.example.invalid' WHERE id = 1",
        // A session whose ID token has no provider.
        "UPDATE sessions SET id_token = x'00' WHERE token_hash = 'session-hash-1'",
        // Two runs of a project with one number.
        "INSERT INTO runs (project_id, number, state, created_at)
           SELECT project_id, number, 'queued', 0 FROM runs WHERE id = 3",
    ] {
        assert!(
            sqlx::query(sqlx::AssertSqlSafe(refused))
                .execute(&db)
                .await
                .is_err(),
            "{refused}"
        );
    }
    // Defaults do what the old triggers did: a session made with nothing but its hash.
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ('session-hash-3', 1, 1)",
    )
    .execute(&db)
    .await?;
    let (public_id, created): (String, i64) = sqlx::query_as(
        "SELECT public_id, created_at FROM sessions WHERE token_hash = 'session-hash-3'",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(public_id.len(), 32);
    assert!(created > 1_700_000_000);
    Ok(())
}

/// The two statements of every claim and every new run read an index, not a project's or a
/// runner's whole history: the next number is one seek, and what a runner holds is counted from
/// the index alone.
#[tokio::test]
async fn the_next_run_number_and_a_runners_load_are_read_from_an_index() -> anyhow::Result<()> {
    let db = seeded().await?;
    let plan = |sql: &'static str| {
        let db = db.clone();
        async move {
            let rows: Vec<(i64, i64, i64, String)> =
                sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                    .fetch_all(&db)
                    .await?;
            anyhow::Ok(rows.into_iter().map(|r| r.3).collect::<Vec<_>>().join("; "))
        }
    };
    let number = plan("SELECT COALESCE(MAX(number), 0) + 1 FROM runs WHERE project_id = 1").await?;
    assert!(number.contains("runs_number"), "{number}");
    let load = plan("SELECT COUNT(*) FROM runs WHERE runner_id = 1 AND state = 'running'").await?;
    assert!(load.contains("COVERING INDEX runs_runner_state"), "{load}");
    Ok(())
}

// ---- Upgrades ---------------------------------------------------------------------------------

/// SHA-384 of `migrations/0001_init.sql`: what sqlx wrote into every database of the first release.
const INIT_CHECKSUM: &str = "7239745d52474784995ece6511640aae5d36afc7bb4119a9fe326bd6dacce32399e99c4d1b01a4c60fc5c03f6532b3bd";

#[test]
fn the_init_migration_is_never_edited_again() {
    let first = sqlx::migrate!().iter().next().map(|m| {
        let hex: String = m.checksum.iter().map(|b| format!("{b:02x}")).collect();
        (m.version, hex)
    });
    assert_eq!(
        first,
        Some((1, INIT_CHECKSUM.to_owned())),
        "migrations/0001_init.sql is frozen, a comment included: a database will not start on \
         another one. Put the change in the next numbered file (docs/DATABASE.md)"
    );
}

/// A new data directory with the database as the first release left it.
async fn first_release() -> anyhow::Result<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(super::auth::random_token("upgrade")?);
    std::fs::create_dir_all(&dir)?;
    let options = SqliteConnectOptions::new()
        .filename(dir.join("flowgrid.db"))
        .create_if_missing(true);
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::migrate!().run_to(1, &db).await?;
    sqlx::raw_sql(include_str!("testdata/first_release_seed.sql"))
        .execute(&db)
        .await?;
    db.close().await;
    Ok(dir)
}

/// Each table, and the ids `AUTOINCREMENT` has given out, with its columns as one expression.
/// Every one of them has a row: an empty table would show no loss.
async fn shape(db: &SqlitePool) -> anyhow::Result<Vec<(String, String)>> {
    let mut all = tables(db).await?;
    all.push("sqlite_sequence".to_owned());
    let mut shape = Vec::new();
    for table in all {
        let count = format!("SELECT COUNT(*) FROM {table}");
        let found: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count))
            .fetch_one(db)
            .await?;
        assert!(found > 0, "the seed leaves {table} empty");
        let columns = columns(db, &table).await?;
        let quoted = columns.iter().map(|c| format!("quote(\"{}\")", c.name));
        shape.push((table, quoted.collect::<Vec<_>>().join(" || ',' || ")));
    }
    Ok(shape)
}

/// Every row of those tables and columns.
async fn rows(db: &SqlitePool, shape: &[(String, String)]) -> anyhow::Result<Vec<String>> {
    let mut all = Vec::new();
    for (table, row) in shape {
        let sql = format!("SELECT '{table}: ' || {row} FROM {table} ORDER BY 1");
        let found: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_all(db)
            .await?;
        all.extend(found);
    }
    Ok(all)
}

/// What a database must still be after any migration.
async fn assert_sound(db: &SqlitePool) -> anyhow::Result<()> {
    let broken: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
        .fetch_one(db)
        .await?;
    assert_eq!(broken, 0, "broken references");
    let keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(db)
        .await?;
    assert_eq!(keys, 1, "a migration left foreign keys off");
    let integrity: Vec<String> = sqlx::query_scalar("SELECT * FROM pragma_integrity_check")
        .fetch_all(db)
        .await?;
    assert_eq!(integrity, ["ok"]);
    Ok(())
}

/// The upgrade an installed server makes: the database of the first release, opened as
/// `flowgrid server` opens it, keeps every row and value. A migration that means to change one
/// says so here.
#[tokio::test]
async fn a_database_of_the_first_release_upgrades_and_loses_no_row() -> anyhow::Result<()> {
    let dir = first_release().await?;
    let options = SqliteConnectOptions::new().filename(dir.join("flowgrid.db"));
    let old = SqlitePoolOptions::new().connect_with(options).await?;
    let shape = shape(&old).await?;
    let before = rows(&old, &shape).await?;
    old.close().await;

    let db = Db::open(&dir).await?;
    assert_eq!(rows(db.pool(), &shape).await?, before);
    assert_sound(db.pool()).await?;

    // A database from before the freeze records another file, and the start says what that means.
    sqlx::query("UPDATE _sqlx_migrations SET checksum = x'00' WHERE version = 1")
        .execute(db.pool())
        .await?;
    db.pool().close().await;
    let refused = Db::open(&dir).await.err().map(|e| format!("{e:#}"));
    let refused = refused.unwrap_or_default();
    assert!(refused.contains("cannot be upgraded"), "{refused}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The table rebuild docs/DATABASE.md gives, run by sqlx as the next migrations would be, on
/// every table that others refer to: no row or value is lost.
#[tokio::test]
async fn the_documented_table_rebuild_loses_no_row() -> anyhow::Result<()> {
    let page = include_str!("../../docs/DATABASE.md");
    let recipe = page
        .split_once("```sql\n-- no-transaction")
        .and_then(|(_, rest)| rest.split_once("```"))
        .map(|(recipe, _)| format!("-- no-transaction{recipe}"))
        .context("the recipe is not on the page")?;
    let dir = first_release().await?;
    let db = Db::open(&dir).await?;
    let pool = db.pool();

    // The first release's rows are frozen, so each table added since gets its row here.
    sqlx::query(
        "INSERT INTO project_former_url_sources (project_id, pipeline) VALUES (2, 'steps: []')",
    )
    .execute(pool)
    .await?;

    let shape = shape(pool).await?;
    let before = rows(pool, &shape).await?;
    let parents: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT f.\"table\" FROM sqlite_master m, pragma_foreign_key_list(m.name) f
         WHERE m.type = 'table' ORDER BY 1",
    )
    .fetch_all(pool)
    .await?;
    assert!(parents.len() > 5, "{parents:?}");
    let views: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT type, name, sql FROM sqlite_master WHERE type IN ('view', 'trigger')
         ORDER BY type = 'trigger', name",
    )
    .fetch_all(pool)
    .await?;
    let dropped: String = views
        .iter()
        .rev()
        .map(|(kind, name, _)| format!("DROP {kind} {name};\n"))
        .collect();
    let again: String = views.iter().map(|(.., sql)| format!("{sql};\n")).collect();

    // The real migrations, and after them one rebuild for each of those tables.
    let files = dir.join("migrations");
    std::fs::create_dir_all(&files)?;
    for entry in std::fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations"))? {
        let entry = entry?;
        std::fs::copy(entry.path(), files.join(entry.file_name()))?;
    }
    for (i, table) in parents.iter().enumerate() {
        let create: String = sqlx::query_scalar("SELECT sql FROM sqlite_master WHERE name = ?")
            .bind(table)
            .fetch_one(pool)
            .await?;
        let new = create.replacen(
            &format!("CREATE TABLE {table} "),
            &format!("CREATE TABLE {table}_new "),
            1,
        );
        assert_ne!(new, create, "{create}");
        let indexes: Vec<String> = sqlx::query_scalar(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND tbl_name = ? AND sql IS NOT NULL",
        )
        .bind(table)
        .fetch_all(pool)
        .await?;
        let indexes: String = indexes.iter().map(|sql| format!("{sql};\n")).collect();
        let names: Vec<String> = columns(pool, table)
            .await?
            .into_iter()
            .map(|c| c.name)
            .collect();
        let script = recipe
            .replace("runs", table)
            .replace("<columns>", &names.join(", "))
            .lines()
            .map(|line| match line.get(..4) {
                Some("-- 1") => dropped.clone(),
                Some("-- 2") => format!("{new};"),
                Some("-- 3") => format!("{indexes}{again}"),
                _ => line.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(
            files.join(format!("{}_rebuild_{table}.sql", 9000 + i)),
            script,
        )?;
    }
    let objects = "SELECT type || ' ' || name FROM sqlite_master ORDER BY 1";
    let had: Vec<String> = sqlx::query_scalar(objects).fetch_all(pool).await?;
    let migrator = sqlx::migrate::Migrator::new(files.as_path()).await?;
    migrator.run(pool).await?;

    assert_eq!(rows(pool, &shape).await?, before);
    let has: Vec<String> = sqlx::query_scalar(objects).fetch_all(pool).await?;
    assert_eq!(has, had, "an index, trigger or view is gone");
    assert_sound(pool).await?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// sqlx runs a migration in a transaction, where foreign keys cannot be switched off, and
/// dropping a table then deletes what refers to its rows. So one that drops a table is written
/// as docs/DATABASE.md says.
#[test]
fn a_migration_that_drops_a_table_keeps_the_rows_that_refer_to_it() {
    for migration in sqlx::migrate!().iter() {
        let sql = migration.sql.as_str();
        if !sql.to_ascii_uppercase().contains("DROP TABLE") {
            continue;
        }
        for needed in [
            "PRAGMA foreign_keys = OFF;",
            "pragma_foreign_key_check",
            "PRAGMA foreign_keys = ON;",
        ] {
            assert!(
                migration.no_tx && sql.contains(needed),
                "migration {}: see \"Rebuilding a table\" in docs/DATABASE.md ({needed})",
                migration.version
            );
        }
    }
}
