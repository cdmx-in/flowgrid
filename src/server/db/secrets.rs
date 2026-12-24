//! Project secrets. A value goes in sealed and comes out sealed: only a claim opens it, for the
//! runner that takes the run. What a page lists has no value at all.

use super::{Access, Conn, Result, Sql, Tx};
use crate::server::auth::Role;
use sea_orm::FromQueryResult;

/// A branch or a tag pattern a secret is limited to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Only {
    pub kind: String,
    pub pattern: String,
}

/// A secret as the settings page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    /// No entry: every branch, tag and pull request of the repository itself.
    pub only: Vec<Only>,
    pub updated_at: i64,
    /// The name, or the email, of who set it. `""`: that user is gone.
    pub updated_by: String,
}

/// A secret as a claim reads it. No `Debug`: the value is nobody's to print.
#[allow(dead_code)] // a claim reads it: next commit
pub struct Sealed {
    pub name: String,
    pub value: Vec<u8>,
    pub only: Vec<Only>,
}

/// One row for each limit of a secret, or one without for a secret that has none.
#[derive(FromQueryResult)]
struct ListedRow {
    name: String,
    updated_at: i64,
    updated_by: String,
    kind: Option<String>,
    pattern: Option<String>,
}

#[derive(FromQueryResult)]
struct SealedRow {
    name: String,
    value: Vec<u8>,
    kind: Option<String>,
    pattern: Option<String>,
}

fn only(kind: Option<String>, pattern: Option<String>) -> Option<Only> {
    Some(Only {
        kind: kind?,
        pattern: pattern?,
    })
}

/// The secrets of a project by name, without their values: for a maintainer.
pub async fn list(c: &impl Conn, access: &Access, project_id: i64) -> Result<Vec<Listed>> {
    let rows: Vec<ListedRow> = Sql::new(
        "SELECT s.name AS name, s.updated_at AS updated_at,
                COALESCE(NULLIF(u.name, ''), u.email, '') AS updated_by,
                r.kind AS kind, r.pattern AS pattern
         FROM project_secrets s
         LEFT JOIN users u ON u.id = s.updated_by_user_id
         LEFT JOIN project_secret_refs r ON r.project_secret_id = s.id
         WHERE s.project_id = ",
    )
    .bind(project_id)
    .within_role(access, "s.project_id", Role::Maintainer)
    .text(" ORDER BY s.name, r.kind, r.pattern")
    .all(c)
    .await?;
    let mut secrets: Vec<Listed> = Vec::new();
    for row in rows {
        if secrets.last().is_none_or(|last| last.name != row.name) {
            secrets.push(Listed {
                name: row.name,
                only: Vec::new(),
                updated_at: row.updated_at,
                updated_by: row.updated_by,
            });
        }
        if let Some(last) = secrets.last_mut() {
            last.only.extend(only(row.kind, row.pattern));
        }
    }
    Ok(secrets)
}

/// Every secret of a project with its sealed value: for a runner that serves the project (a
/// claim), and otherwise for a maintainer.
#[allow(dead_code)] // a claim reads it: next commit
pub async fn sealed(c: &impl Conn, access: &Access, project_id: i64) -> Result<Vec<Sealed>> {
    let mut q = Sql::new(
        "SELECT s.name AS name, s.value AS value, r.kind AS kind, r.pattern AS pattern
         FROM project_secrets s
         LEFT JOIN project_secret_refs r ON r.project_secret_id = s.id
         WHERE s.project_id = ",
    )
    .bind(project_id);
    super::runs::guard(&mut q, access, "s.project_id", Role::Maintainer);
    let rows: Vec<SealedRow> = q.text(" ORDER BY s.name, r.kind, r.pattern").all(c).await?;
    let mut secrets: Vec<Sealed> = Vec::new();
    for row in rows {
        if secrets.last().is_none_or(|last| last.name != row.name) {
            secrets.push(Sealed {
                name: row.name,
                value: row.value,
                only: Vec::new(),
            });
        }
        if let Some(last) = secrets.last_mut() {
            last.only.extend(only(row.kind, row.pattern));
        }
    }
    Ok(secrets)
}

/// Sets the value and the limits of a secret, new or not. `false`: the access is not a
/// maintainer of the project, or there is none. The caller has checked name, value and limits.
pub async fn save(
    tx: &Tx,
    access: &Access,
    project_id: i64,
    name: &str,
    value: Vec<u8>,
    limits: &[Only],
    now: i64,
) -> Result<bool> {
    #[derive(FromQueryResult)]
    struct Id {
        id: i64,
    }
    let row: Option<Id> = Sql::new(
        "INSERT INTO project_secrets (project_id, name, value, updated_at, updated_by_user_id)
         SELECT id, ",
    )
    .bind(name)
    .text(", ")
    .bind(value)
    .text(", ")
    .bind(now)
    .text(", ")
    .bind(access.user())
    .text(" FROM projects WHERE id = ")
    .bind(project_id)
    .within_role(access, "id", Role::Maintainer)
    .text(
        " ON CONFLICT (project_id, name) DO UPDATE SET value = excluded.value,
              updated_at = excluded.updated_at, updated_by_user_id = excluded.updated_by_user_id
          RETURNING id",
    )
    .one(tx)
    .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    Sql::new("DELETE FROM project_secret_refs WHERE project_secret_id = ")
        .bind(row.id)
        .exec(tx)
        .await?;
    for limit in limits {
        Sql::new(
            "INSERT OR IGNORE INTO project_secret_refs (project_secret_id, kind, pattern) VALUES (",
        )
        .bind(row.id)
        .text(", ")
        .bind(limit.kind.as_str())
        .text(", ")
        .bind(limit.pattern.as_str())
        .text(")")
        .exec(tx)
        .await?;
    }
    Ok(true)
}

/// Removes a secret. `false`: there is none of that name the access may remove.
pub async fn delete(c: &impl Conn, access: &Access, project_id: i64, name: &str) -> Result<bool> {
    Ok(Sql::new("DELETE FROM project_secrets WHERE project_id = ")
        .bind(project_id)
        .text(" AND name = ")
        .bind(name)
        .within_role(access, "project_id", Role::Maintainer)
        .exec(c)
        .await?
        > 0)
}
