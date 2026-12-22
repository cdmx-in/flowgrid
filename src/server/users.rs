//! Users, their roles, their own password, and the audit log. All but the password are the
//! admin's: the route table says so.

use super::api::{Id, bad, password_ok};
use super::auth::{self, Caller, Role};
use super::{App, Fail, audit, now};
use axum::Extension;
use axum::extract::{ConnectInfo, Json, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Serialize)]
struct Access {
    project_id: i64,
    project: String,
    role: String,
}

#[derive(Serialize)]
pub struct User {
    id: i64,
    username: String,
    admin: bool,
    disabled: bool,
    access: Vec<Access>,
}

/// Hashing takes a while: ask again, inside the transaction of the change.
async fn still_admin(db: &mut sqlx::SqliteConnection, by: &Caller) -> Result<(), Fail> {
    sqlx::query(
        "SELECT 1 FROM users u JOIN sessions s ON s.user_id = u.id
         WHERE s.token_hash = ? AND u.is_admin = 1 AND u.disabled = 0",
    )
    .bind(&by.session_hash)
    .fetch_optional(db)
    .await?
    .map(|_| ())
    .ok_or(Fail::Status(StatusCode::UNAUTHORIZED, "log in first"))
}

pub async fn list(State(app): State<App>) -> Result<Json<Vec<User>>, Fail> {
    let mut users: Vec<User> = sqlx::query!(
        r#"SELECT id AS "id!", username, is_admin AS "admin!: bool",
                  disabled AS "disabled!: bool"
           FROM users ORDER BY username"#
    )
    .fetch_all(&app.db)
    .await?
    .into_iter()
    .map(|u| User {
        id: u.id,
        username: u.username,
        admin: u.admin,
        disabled: u.disabled,
        access: Vec::new(),
    })
    .collect();
    let rows = sqlx::query!(
        r#"SELECT m.user_id AS "user_id!", m.project_id AS "project_id!", p.name, m.role
           FROM members m JOIN projects p ON p.id = m.project_id ORDER BY p.name"#
    )
    .fetch_all(&app.db)
    .await?;
    for row in rows {
        if let Some(user) = users.iter_mut().find(|u| u.id == row.user_id) {
            user.access.push(Access {
                project_id: row.project_id,
                project: row.name,
                role: row.role,
            });
        }
    }
    Ok(Json(users))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewUser {
    username: String,
    password: String,
    #[serde(default)]
    admin: bool,
}

pub async fn add(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Json(form): Json<NewUser>,
) -> Result<Json<Id>, Fail> {
    let name_ok = (1..=64).contains(&form.username.len())
        && form
            .username
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
    if !name_ok {
        return Err(bad("username: 1 to 64 of a-z 0-9 . _ -"));
    }
    password_ok(&form.password)?;
    let hash = auth::hash_password(&app, form.password).await?;
    let mut tx = app.db.begin().await?;
    still_admin(&mut tx, &by).await?;
    let row = sqlx::query!(
        r#"INSERT OR IGNORE INTO users (username, password_hash, is_admin)
           VALUES (?, ?, ?) RETURNING id AS "id!""#,
        form.username,
        hash,
        form.admin
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Fail::Status(StatusCode::CONFLICT, "that name is taken"))?;
    let detail = if form.admin { "admin" } else { "" };
    audit::record(
        &mut tx,
        audit::by(&by),
        "user_created",
        audit::user(row.id),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Id { id: row.id }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    admin: Option<bool>,
    disabled: Option<bool>,
    password: Option<String>,
}

pub async fn change(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Change>,
) -> Result<StatusCode, Fail> {
    let hash = match form.password {
        Some(password) => {
            password_ok(&password)?;
            Some(auth::hash_password(&app, password).await?)
        }
        None => None,
    };
    let mut tx = app.db.begin().await?;
    still_admin(&mut tx, &by).await?;
    let old = sqlx::query!(
        r#"SELECT is_admin AS "admin!: bool", disabled AS "disabled!: bool"
           FROM users WHERE id = ?"#,
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    let admin = form.admin.unwrap_or(old.admin);
    let disabled = form.disabled.unwrap_or(old.disabled);
    // One statement, so that two admins cannot demote each other at once.
    let done = sqlx::query!(
        "UPDATE users SET is_admin = ?1, disabled = ?2 WHERE id = ?3
           AND ((?1 = 1 AND ?2 = 0)
             OR EXISTS (SELECT 1 FROM users WHERE id != ?3 AND is_admin = 1 AND disabled = 0))",
        admin,
        disabled,
        id
    )
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Fail::Status(StatusCode::CONFLICT, "this is the last admin"));
    }
    let mut actions = Vec::new();
    if admin != old.admin {
        actions.push(if admin {
            "admin_granted"
        } else {
            "admin_revoked"
        });
    }
    if disabled != old.disabled {
        actions.push(if disabled {
            "user_disabled"
        } else {
            "user_enabled"
        });
    }
    if let Some(hash) = &hash {
        sqlx::query!("UPDATE users SET password_hash = ? WHERE id = ?", hash, id)
            .execute(&mut *tx)
            .await?;
        actions.push("password_reset");
    }
    // Sessions end with the change. A change of role needs none: it is read on every request.
    if hash.is_some() || disabled {
        sqlx::query!("DELETE FROM sessions WHERE user_id = ?", id)
            .execute(&mut *tx)
            .await?;
    }
    for action in actions {
        audit::record(&mut tx, audit::by(&by), action, audit::user(id), "").await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    project_id: i64,
    /// Absent or null takes the access away.
    role: Option<String>,
}

pub async fn set_access(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Grant>,
) -> Result<StatusCode, Fail> {
    if let Some(role) = &form.role
        && !Role::parse(role).is_some_and(|r| r < Role::Admin)
    {
        return Err(bad("role: viewer, operator or maintainer"));
    }
    let mut tx = app.db.begin().await?;
    let known = sqlx::query!(
        r#"SELECT (SELECT COUNT(*) FROM users WHERE id = ?) AS "users!: i64",
                  (SELECT COUNT(*) FROM projects WHERE id = ?) AS "projects!: i64""#,
        id,
        form.project_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if known.users == 0 || known.projects == 0 {
        return Err(Fail::Status(StatusCode::NOT_FOUND, "not found"));
    }
    let old = sqlx::query!(
        "SELECT role FROM members WHERE user_id = ? AND project_id = ?",
        id,
        form.project_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .map(|r| r.role);
    if old == form.role {
        return Ok(StatusCode::NO_CONTENT);
    }
    let (action, detail) = match &form.role {
        Some(role) => {
            sqlx::query!(
                "INSERT INTO members (user_id, project_id, role) VALUES (?1, ?2, ?3)
                 ON CONFLICT (user_id, project_id) DO UPDATE SET role = ?3",
                id,
                form.project_id,
                role
            )
            .execute(&mut *tx)
            .await?;
            let was = old.as_deref().unwrap_or("none");
            ("member_set", format!("{was} -> {role}"))
        }
        None => {
            sqlx::query!(
                "DELETE FROM members WHERE user_id = ? AND project_id = ?",
                id,
                form.project_id
            )
            .execute(&mut *tx)
            .await?;
            ("member_removed", old.unwrap_or_default())
        }
    };
    let target = audit::Target {
        user: Some(id),
        project: Some(form.project_id),
        runner: None,
    };
    audit::record(&mut tx, audit::by(&by), action, target, &detail).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Password {
    current: String,
    new: String,
}

/// A user's own password. It ends every session of theirs and starts a fresh one here.
pub async fn password(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(form): Json<Password>,
) -> Result<Response, Fail> {
    password_ok(&form.new)?;
    let address = super::api::address(peer);
    if let Err(wait) = app.limiter.attempt(&user.username, &address, now()) {
        return Ok(super::api::too_many(wait));
    }
    let row = sqlx::query!("SELECT password_hash FROM users WHERE id = ?", user.id)
        .fetch_one(&app.db)
        .await?;
    let checked = row.password_hash;
    if form.current.len() > 256 || !auth::verify(&app, form.current, checked.clone()).await? {
        return Err(Fail::Status(
            StatusCode::FORBIDDEN,
            "Wrong current password.",
        ));
    }
    app.limiter.forgive(&user.username, &address);
    let hash = auth::hash_password(&app, form.new).await?;
    let mut tx = app.db.begin().await?;
    let done = sqlx::query(
        "UPDATE users SET password_hash = ? WHERE id = ? AND password_hash = ? AND disabled = 0",
    )
    .bind(&hash)
    .bind(user.id)
    .bind(&checked)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "your account changed meanwhile",
        ));
    }
    sqlx::query!("DELETE FROM sessions WHERE user_id = ?", user.id)
        .execute(&mut *tx)
        .await?;
    let target = audit::user(user.id);
    audit::record(&mut tx, audit::by(&user), "password_changed", target, "").await?;
    tx.commit().await?;
    let cookie = auth::new_session(&app, user.id, &hash)
        .await?
        .ok_or(Fail::Status(
            StatusCode::CONFLICT,
            "your account changed meanwhile",
        ))?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

#[derive(Deserialize)]
pub struct Before {
    before: Option<i64>,
}

#[derive(Serialize)]
pub struct Entry {
    id: i64,
    at: i64,
    actor: String,
    action: String,
    user: Option<String>,
    project: Option<String>,
    runner: Option<String>,
    detail: String,
}

/// The newest hundred, or the hundred before `before`.
pub async fn audit_log(
    State(app): State<App>,
    Query(query): Query<Before>,
) -> Result<Json<Vec<Entry>>, Fail> {
    let before = query.before.unwrap_or(i64::MAX);
    let entries = sqlx::query_as!(
        Entry,
        r#"SELECT a.id AS "id!", a.at, a.actor, a.action, a.detail,
                  u.username AS "user?: String", p.name AS "project?: String",
                  r.name AS "runner?: String"
           FROM audit a
             LEFT JOIN users u ON u.id = a.user_id
             LEFT JOIN projects p ON p.id = a.project_id
             LEFT JOIN runners r ON r.id = a.runner_id
           WHERE a.id < ? ORDER BY a.id DESC LIMIT 100"#,
        before
    )
    .fetch_all(&app.db)
    .await?;
    Ok(Json(entries))
}
