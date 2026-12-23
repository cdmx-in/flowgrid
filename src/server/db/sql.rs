//! A statement made of fixed text and bound values, and nothing else.
//!
//! For what the query builder says badly: joins, aggregates, keyset paging, upserts, queries whose
//! plan a test asserts. The text is `&'static str` fragments written in this directory, and every
//! value goes through [`Sql::bind`], so no user text becomes SQL.
//!
//! ```ignore
//! let rows: Vec<Row> = Sql::new("SELECT id, name FROM projects WHERE id > ?")
//!     .bind(10)
//!     .all(&db)
//!     .await?;
//! ```

use super::{Conn, Result};
use sea_orm::{ConnectionTrait, DbBackend, FromQueryResult, Statement, TryGetable, Value};

#[derive(Clone, Debug)]
pub struct Sql {
    text: String,
    values: Vec<Value>,
}

impl Sql {
    pub fn new(base: &'static str) -> Self {
        Sql {
            text: base.to_owned(),
            values: Vec::new(),
        }
    }

    /// Appends fixed text, spaces included: `.text(" AND x = ")`.
    pub fn text(mut self, fragment: &'static str) -> Self {
        self.text.push_str(fragment);
        self
    }

    /// A `?` bound to `value`.
    pub fn bind(mut self, value: impl Into<Value>) -> Self {
        self.push_bind(value);
        self
    }

    /// `(?, ?, ?)`, one placeholder for each of `values`; `(NULL)` for none, which matches
    /// nothing in an `IN`.
    pub fn list<V: Into<Value>>(mut self, values: impl IntoIterator<Item = V>) -> Self {
        self.push_list(values);
        self
    }

    /// The same, for code that builds a statement in steps.
    pub fn push(&mut self, fragment: &'static str) -> &mut Self {
        self.text.push_str(fragment);
        self
    }

    pub fn push_bind(&mut self, value: impl Into<Value>) -> &mut Self {
        self.text.push('?');
        self.values.push(value.into());
        self
    }

    pub fn push_list<V: Into<Value>>(&mut self, values: impl IntoIterator<Item = V>) -> &mut Self {
        let before = self.values.len();
        self.text.push('(');
        for (i, value) in values.into_iter().enumerate() {
            if i > 0 {
                self.text.push_str(", ");
            }
            self.text.push('?');
            self.values.push(value.into());
        }
        if self.values.len() == before {
            self.text.push_str("NULL");
        }
        self.text.push(')');
        self
    }

    fn statement(&self) -> Statement {
        Statement::from_sql_and_values(DbBackend::Sqlite, self.text.clone(), self.values.clone())
    }

    /// The text, for the tests that check a plan.
    #[cfg(test)]
    pub fn sql(&self) -> &str {
        &self.text
    }

    /// Every row, as `T`.
    pub async fn all<T: FromQueryResult>(&self, c: &impl Conn) -> Result<Vec<T>> {
        T::find_by_statement(self.statement()).all(c.raw()).await
    }

    /// The first row, if there is one.
    pub async fn one<T: FromQueryResult>(&self, c: &impl Conn) -> Result<Option<T>> {
        T::find_by_statement(self.statement()).one(c.raw()).await
    }

    /// The first column of every row.
    pub async fn column<T: TryGetable>(&self, c: &impl Conn) -> Result<Vec<T>> {
        let rows = c.raw().query_all_raw(self.statement()).await?;
        rows.iter().map(|r| r.try_get_by_index(0)).collect()
    }

    /// The first column of the first row, if there is one.
    pub async fn scalar<T: TryGetable>(&self, c: &impl Conn) -> Result<Option<T>> {
        let row = c.raw().query_one_raw(self.statement()).await?;
        row.map(|r| r.try_get_by_index(0)).transpose()
    }

    /// Runs a statement that returns no rows; the number of rows it changed.
    pub async fn exec(&self, c: &impl Conn) -> Result<u64> {
        Ok(c.raw().execute_raw(self.statement()).await?.rows_affected())
    }

    /// For the plan tests: every row as text columns, whatever its shape.
    #[cfg(test)]
    pub async fn rows_as_text(&self, c: &impl Conn) -> Result<Vec<String>> {
        let rows = c.raw().query_all_raw(self.statement()).await?;
        rows.iter().map(|r| r.try_get_by_index(3)).collect()
    }
}
