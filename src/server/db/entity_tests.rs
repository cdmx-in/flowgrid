//! The entities are generated from the migrated schema, and a test fails when one drifts.
//!
//! `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests` writes `entity/` again from
//! `migrations/0001_init.sql`. Without it the same tests compare what is on disk with what the
//! schema says (names, types, nullability, keys), and compare the compiled entities with the
//! schema through SeaORM's own description of them.

use super::Db;
use sea_orm::{ColumnTrait, ColumnType, EntityTrait, Iterable, PrimaryKeyToColumn};
use sqlx::sqlite::SqlitePoolOptions;
use std::collections::BTreeMap;
use std::fmt::Write;

const HEADER: &str = "// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.\n// Do not edit by hand: a test fails when this file and the schema differ.\n";

#[derive(Debug, Clone, PartialEq)]
struct Col {
    name: String,
    /// `INTEGER`, `TEXT`, `BLOB` or `REAL`.
    sql: String,
    flag: bool,
    not_null: bool,
    /// 1-based position in the primary key, 0 for none.
    pk: i64,
}

#[derive(Debug, Clone, PartialEq)]
struct Table {
    name: String,
    cols: Vec<Col>,
}

impl Col {
    fn rust(&self) -> String {
        let base = if self.flag {
            "bool"
        } else {
            match self.sql.as_str() {
                "INTEGER" => "i64",
                "TEXT" => "String",
                "BLOB" => "Vec<u8>",
                "REAL" => "f64",
                other => panic!(
                    "column {} has the type {other}, which no entity maps",
                    self.name
                ),
            }
        };
        if self.not_null || self.pk > 0 {
            base.to_owned()
        } else {
            format!("Option<{base}>")
        }
    }
}

/// Fields whose names are Rust keywords.
fn field(name: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "type", "ref", "match", "move", "mod", "use", "in", "as", "fn",
    ];
    if KEYWORDS.contains(&name) {
        format!("r#{name}")
    } else {
        name.to_owned()
    }
}

async fn read_schema(pool: &sqlx::SqlitePool) -> Vec<Table> {
    let tables: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, sql FROM sqlite_master
         WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name != '_sqlx_migrations'
         ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .expect("sqlite_master");
    let mut out = Vec::new();
    for (name, sql) in tables {
        let rows: Vec<(String, String, i64, i64)> =
            sqlx::query_as(r#"SELECT name, type, "notnull", pk FROM pragma_table_info(?)"#)
                .bind(&name)
                .fetch_all(pool)
                .await
                .expect("table_info");
        let cols = rows
            .into_iter()
            .map(|(col, sql_type, not_null, pk)| Col {
                // A flag says so in its table: `CHECK (x IN (0, 1))`.
                flag: sql_type == "INTEGER" && sql.contains(&format!("CHECK ({col} IN (0, 1))")),
                name: col,
                sql: sql_type,
                not_null: not_null == 1,
                pk,
            })
            .collect();
        out.push(Table { name, cols });
    }
    out
}

/// A column that holds a secret: a sealed one (every BLOB, as the schema says) or the hash of a
/// password, a token or a credential. The `Debug` of its model prints `[redacted]` in its place,
/// so that a `{:?}` in a log line or a failed assertion cannot leak it.
fn secret(c: &Col) -> bool {
    c.sql == "BLOB"
        || matches!(
            c.name.as_str(),
            "password_hash" | "token_hash" | "secret_hash" | "credential_hash"
        )
}

fn render_table(t: &Table) -> String {
    let keys = t.cols.iter().filter(|c| c.pk > 0).count();
    let sealed = t.cols.iter().any(secret);
    let mut s = String::from(HEADER);
    s.push_str("\nuse sea_orm::entity::prelude::*;\n\n");
    s.push_str(if sealed {
        "#[derive(Clone, PartialEq, DeriveEntityModel)]\n"
    } else {
        "#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]\n"
    });
    let _ = writeln!(s, "#[sea_orm(table_name = \"{}\")]", t.name);
    s.push_str("pub struct Model {\n");
    for c in &t.cols {
        if c.pk > 0 {
            // SQLite makes the rowid of an `INTEGER PRIMARY KEY` itself, and nothing else.
            let own = keys == 1 && c.sql == "INTEGER";
            s.push_str(if own {
                "    #[sea_orm(primary_key)]\n"
            } else {
                "    #[sea_orm(primary_key, auto_increment = false)]\n"
            });
        }
        let _ = writeln!(s, "    pub {}: {},", field(&c.name), c.rust());
    }
    s.push_str("}\n\n");
    if sealed {
        s.push_str("// Not derived: `{:?}` of a derived one prints a secret, byte by byte.\n#[rustfmt::skip]\nimpl std::fmt::Debug for Model {\n    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n        f.debug_struct(\"Model\")\n");
        for c in &t.cols {
            if secret(c) {
                let _ = writeln!(
                    s,
                    "            .field(\"{}\", &format_args!(\"[redacted]\"))",
                    c.name
                );
            } else {
                let _ = writeln!(s, "            .field(\"{0}\", &self.{0})", field(&c.name));
            }
        }
        s.push_str("            .finish()\n    }\n}\n\n");
    }
    s.push_str("#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]\npub enum Relation {}\n\n");
    s.push_str("impl ActiveModelBehavior for ActiveModel {}\n");
    s
}

fn render_mod(tables: &[Table]) -> String {
    let mut s = String::from(HEADER);
    s.push_str(
        "\n// Generated code: most of it is not used yet, and every table has its entity anyway.\n#![allow(dead_code, unused_imports)]\n\n",
    );
    for t in tables {
        let _ = writeln!(s, "pub mod {};", t.name);
    }
    s.push_str("\n/// What each entity says of its table, for the test that compares them with the schema.\n#[cfg(test)]\npub(in crate::server::db) fn described() -> Vec<super::entity_tests::Described> {\n    use super::entity_tests::describe;\n    vec![\n");
    for t in tables {
        let _ = writeln!(s, "        describe::<{}::Entity>(),", t.name);
    }
    s.push_str("    ]\n}\n");
    s
}

fn entity_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/server/db/entity")
}

async fn migrated() -> Db {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("memory db");
    sqlx::migrate!().run(&pool).await.expect("migrate");
    Db::from_pool(pool)
}

/// What the compiled entity says of its table.
#[derive(Debug)]
pub(in crate::server::db) struct Described {
    table: String,
    /// Column name, whether it may be NULL, and its type.
    columns: Vec<(String, bool, ColumnType)>,
    keys: Vec<String>,
}

pub(in crate::server::db) fn describe<E: EntityTrait>() -> Described {
    use sea_orm::IdenStatic;
    let table = E::default().table_name().to_owned();
    let columns = E::Column::iter()
        .map(|c| {
            let def = c.def();
            (
                c.as_str().to_owned(),
                def.is_null(),
                def.get_column_type().clone(),
            )
        })
        .collect();
    let keys = E::PrimaryKey::iter()
        .map(|k| k.into_column().as_str().to_owned())
        .collect();
    Described {
        table,
        columns,
        keys,
    }
}

#[tokio::test]
async fn the_entity_files_are_what_the_schema_generates() {
    use super::sealed::Raw;
    let db = migrated().await;
    let tables = read_schema(db.pool()).await;
    let mut wanted: BTreeMap<String, String> = tables
        .iter()
        .map(|t| (format!("{}.rs", t.name), render_table(t)))
        .collect();
    wanted.insert("mod.rs".into(), render_mod(&tables));
    let dir = entity_dir();
    if std::env::var_os("UPDATE_ENTITIES").is_some() {
        for entry in std::fs::read_dir(&dir).expect("entity dir") {
            let path = entry.expect("entry").path();
            std::fs::remove_file(path).expect("remove");
        }
        for (file, text) in &wanted {
            std::fs::write(dir.join(file), text).expect("write");
        }
    }
    let mut on_disk = BTreeMap::new();
    for entry in std::fs::read_dir(&dir).expect("entity dir") {
        let path = entry.expect("entry").path();
        let file = path
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        on_disk.insert(file, std::fs::read_to_string(&path).expect("read"));
    }
    let _ = db.raw();
    assert_eq!(
        on_disk.keys().collect::<Vec<_>>(),
        wanted.keys().collect::<Vec<_>>(),
        "a table has no entity, or an entity has no table: UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests"
    );
    for (file, text) in &wanted {
        assert_eq!(
            &on_disk[file], text,
            "entity/{file} drifted from the schema: UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests"
        );
    }
    assert_eq!(tables.len(), 61, "the schema has {} tables", tables.len());
}

#[tokio::test]
async fn the_compiled_entities_match_the_schema_column_for_column() {
    let db = migrated().await;
    let tables = read_schema(db.pool()).await;
    let mut compiled: BTreeMap<String, Described> = super::entity::described()
        .into_iter()
        .map(|d| (d.table.clone(), d))
        .collect();
    for t in &tables {
        let d = compiled
            .remove(&t.name)
            .unwrap_or_else(|| panic!("no entity for {}", t.name));
        let names: Vec<&str> = t.cols.iter().map(|c| c.name.as_str()).collect();
        let theirs: Vec<&str> = d.columns.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, theirs, "{}: columns", t.name);
        for (col, (_, null, kind)) in t.cols.iter().zip(&d.columns) {
            let here = format!("{}.{}", t.name, col.name);
            assert_eq!(*null, !col.not_null && col.pk == 0, "{here}: nullability");
            let ok = match (col.flag, col.sql.as_str()) {
                (true, _) => matches!(kind, ColumnType::Boolean),
                (_, "INTEGER") => matches!(kind, ColumnType::BigInteger),
                (_, "TEXT") => matches!(kind, ColumnType::String(_) | ColumnType::Text),
                (_, "BLOB") => matches!(kind, ColumnType::Binary(_) | ColumnType::VarBinary(_)),
                (_, "REAL") => matches!(kind, ColumnType::Double),
                _ => false,
            };
            assert!(ok, "{here}: the entity has {kind:?} for {}", col.sql);
        }
        let mut pk: Vec<(i64, &str)> = t
            .cols
            .iter()
            .filter(|c| c.pk > 0)
            .map(|c| (c.pk, c.name.as_str()))
            .collect();
        pk.sort_unstable();
        let pk: Vec<&str> = pk.into_iter().map(|p| p.1).collect();
        assert_eq!(pk, d.keys, "{}: primary key", t.name);
    }
    assert!(
        compiled.is_empty(),
        "entities without a table: {compiled:?}"
    );
}

#[test]
fn a_drifted_entity_is_noticed() {
    // The generator and the check are the same text, so show that a change shows.
    let col = |name: &str, sql: &str, not_null: bool, pk: i64| Col {
        name: name.into(),
        sql: sql.into(),
        flag: false,
        not_null,
        pk,
    };
    let one = Table {
        name: "things".into(),
        cols: vec![col("id", "INTEGER", true, 1), col("name", "TEXT", true, 0)],
    };
    let mut other = one.clone();
    other.cols[1].not_null = false;
    assert_ne!(render_table(&one), render_table(&other));
    other.cols[1].not_null = true;
    other.cols[1].sql = "BLOB".into();
    assert_ne!(render_table(&one), render_table(&other));
    other.cols[1].sql = "TEXT".into();
    other.cols[0].pk = 0;
    assert_ne!(render_table(&one), render_table(&other));
    assert!(render_table(&one).contains("pub id: i64,"));
}
