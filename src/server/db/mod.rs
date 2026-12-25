//! The data layer: every statement of the server is in this directory.
//!
//! * [`Db`] is the one pooled SQLite connection (WAL, foreign keys, one connection so that nothing
//!   holds a transaction across slow work) seen through SeaORM. [`Tx`] is a transaction on it.
//! * `entity/` has one generated, private entity per table. Nothing outside this directory can
//!   name one.
//! * [`Access`] says who is asking. A repository function that can return or change data owned by
//!   a project takes one, and applies the visibility rule itself: a handler cannot forget it.
//! * Repositories are the other files here, one per area. Their functions take a [`Conn`] (a
//!   [`Db`] or a [`Tx`]) and an [`Access`] and speak plain structs, never entities.
//! * [`sql::Sql`] is the escape hatch for what the query builder says badly (joins, aggregates,
//!   keyset paging, upserts): fixed `&'static str` fragments and bound values only.
//!
//! The rules and how to add a query: docs/CODING_STANDARDS.md and docs/DATABASE.md.

pub mod access;
pub mod ai;
pub mod artifacts;
pub mod audit;
pub mod bitbucket;
pub mod connect;
mod entity;
pub mod forge;
pub mod gate;
pub mod github;
pub mod health;
pub mod jenkins;
pub mod notify;
pub mod projects;
pub mod registries;
pub mod runners;
pub mod runs;
pub mod runs_home;
pub mod runs_list;
pub mod secrets;
pub mod sessions;
pub mod shipping;
pub mod sql;
pub mod sso;
pub mod tokens;
pub mod users;

#[cfg(test)]
mod conventions_tests;
#[cfg(test)]
mod debug_tests;
#[cfg(test)]
mod entity_tests;
#[cfg(test)]
mod leak_tests;

pub use access::Access;
pub use sql::Sql;

use sea_orm::{DatabaseConnection, DatabaseTransaction, SqlxSqliteConnector, TransactionTrait};
use sqlx::SqlitePool;
use sqlx::migrate::MigrateError;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

/// What a repository function can fail with.
pub type Error = sea_orm::DbErr;
pub type Result<T> = std::result::Result<T, Error>;

/// Whether the error is a `UNIQUE` or `PRIMARY KEY` constraint that refused a row.
pub fn is_unique_violation(error: &Error) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}

mod sealed {
    /// The SeaORM handle behind a [`super::Db`] or a [`super::Tx`]. Only the repositories can
    /// name this trait, so only they can reach the handle.
    pub trait Raw {
        type C: sea_orm::ConnectionTrait;
        fn raw(&self) -> &Self::C;
    }
}
pub(in crate::server::db) use sealed::Raw;

/// A [`Db`] or a [`Tx`]: what a repository function runs on.
pub trait Conn: sealed::Raw + Sync {}
impl<T: sealed::Raw + Sync> Conn for T {}

/// The database. A clone is another handle to the same one connection.
#[derive(Clone)]
pub struct Db {
    orm: DatabaseConnection,
    /// Tests seed and inspect rows with plain SQL, through the same connection.
    #[cfg(test)]
    pool: SqlitePool,
}

impl sealed::Raw for Db {
    type C = DatabaseConnection;
    fn raw(&self) -> &DatabaseConnection {
        &self.orm
    }
}

/// A transaction. Dropped without `commit`, it rolls back. It holds the one connection: never
/// keep it across a call to anything outside the database.
pub struct Tx(DatabaseTransaction);

impl sealed::Raw for Tx {
    type C = DatabaseTransaction;
    fn raw(&self) -> &DatabaseTransaction {
        &self.0
    }
}

impl Tx {
    pub async fn commit(self) -> Result<()> {
        self.0.commit().await
    }

    /// For the tests that show a rollback; dropping a `Tx` does the same.
    #[cfg(test)]
    pub async fn rollback(self) -> Result<()> {
        self.0.rollback().await
    }
}

/// The newest migration this build carries.
pub fn latest_migration() -> i64 {
    sqlx::migrate!()
        .iter()
        .map(|m| m.version)
        .max()
        .unwrap_or(0)
}

impl Db {
    /// Opens (and creates) `flowgrid.db` in `data_dir` and brings it to the newest migration.
    pub async fn open(data_dir: &std::path::Path) -> anyhow::Result<Db> {
        let options = SqliteConnectOptions::new()
            .filename(data_dir.join("flowgrid.db"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true);
        // ponytail: one connection serialises every query. Add a read pool if list pages get slow.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        sqlx::migrate!()
            .run(&pool)
            .await
            .map_err(|error| match error {
                // `0001_init.sql` was edited in place until the first release.
                MigrateError::VersionMismatch(1) => anyhow::Error::new(error).context(
                    "this database was made by a build from before the first release and cannot be \
                     upgraded automatically (docs/GETTING_STARTED.md, \"Upgrading\")",
                ),
                error => error.into(),
            })?;
        Ok(Db::from_pool(pool))
    }

    /// The same connection, for SeaORM. The pool is the one `open` made.
    pub(crate) fn from_pool(pool: SqlitePool) -> Db {
        Db {
            #[cfg(test)]
            pool: pool.clone(),
            orm: SqlxSqliteConnector::from_sqlx_sqlite_pool(pool),
        }
    }

    /// Starts a transaction, which owns the one connection until it ends.
    pub async fn begin(&self) -> Result<Tx> {
        Ok(Tx(self.orm.begin().await?))
    }

    /// For tests: the pool under the handle, to seed and inspect with plain SQL.
    #[cfg(test)]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }
}
