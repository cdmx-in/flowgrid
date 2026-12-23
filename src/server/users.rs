//! Users, their roles, their own password, and the audit log. All but the password are the
//! admin's: the route table says so.

use super::api::{Id, avatar_url, bad, email_ok, name_ok, password_ok};
use super::audit::events::{self, Event};
use super::audit::{self, Actor, Changes, Entry, Subject};
use super::auth::{self, Caller, Role, still_admin};
use super::db;
use super::sessions_list::Client;
use super::{App, Fail, now};
use axum::Extension;
use axum::extract::{ConnectInfo, Json, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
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
    email: String,
    /// `""`: none.
    name: String,
    /// Where their picture is, or `null`.
    avatar: Option<String>,
    admin: bool,
    disabled: bool,
    access: Vec<Access>,
    /// When the account was made, from the audit log. `None` for one that predates it.
    created_at: Option<i64>,
    /// The last time they signed in, by password or provider, from the audit log.
    last_login_at: Option<i64>,
    /// The single sign-on providers linked to the account.
    providers: Vec<String>,
    /// How many sessions they have open now.
    sessions: i64,
}

pub async fn list(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
) -> Result<Json<Vec<User>>, Fail> {
    let access = db::Access::of(&by);
    let mut users: Vec<User> = db::users::list(&app.store, &access, super::now())
        .await?
        .into_iter()
        .map(|u| User {
            id: u.id,
            email: u.email,
            name: u.name,
            avatar: avatar_url(u.id, u.avatar),
            admin: u.admin,
            disabled: u.disabled,
            access: Vec::new(),
            created_at: u.created_at,
            last_login_at: u.last_login_at,
            providers: Vec::new(),
            sessions: u.sessions,
        })
        .collect();
    for (user_id, name) in db::sso::linked_names(&app.store, &access).await? {
        if let Some(user) = users.iter_mut().find(|u| u.id == user_id) {
            user.providers.push(name);
        }
    }
    for m in db::users::memberships(&app.store, &access).await? {
        if let Some(user) = users.iter_mut().find(|u| u.id == m.user_id) {
            user.access.push(Access {
                project_id: m.project_id,
                project: m.name,
                role: m.role,
            });
        }
    }
    Ok(Json(users))
}

/// The picture a user's provider gave. A token is refused by the route table.
pub async fn avatar(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Response, Fail> {
    let found = db::users::avatar(&app.store, &db::Access::of(&by), id)
        .await?
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    let headers = [
        (header::CONTENT_TYPE, found.mime),
        // The address changes with the bytes, so the browser may keep them.
        (header::CACHE_CONTROL, "private, max-age=86400".to_owned()),
    ];
    Ok((headers, found.image).into_response())
}

fn taken() -> Fail {
    Fail::Status(StatusCode::CONFLICT, "that address is taken")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewUser {
    email: String,
    name: Option<String>,
    password: String,
    #[serde(default)]
    admin: bool,
}

pub async fn add(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Json(form): Json<NewUser>,
) -> Result<Json<Id>, Fail> {
    let email = email_ok(&form.email)?;
    let name = name_ok(form.name.as_deref().unwrap_or_default())?;
    password_ok(&form.password)?;
    let hash = auth::hash_password(&app, form.password).await?;
    let access = db::Access::of(&by);
    let tx = app.store.begin().await?;
    still_admin(&tx, &by).await?;
    let id = db::users::add(&tx, &access, &email, &hash, form.admin)
        .await?
        .ok_or_else(taken)?;
    let mut changes = Changes::default();
    changes.text("email", None, Some(&email));
    if !name.is_empty() {
        db::users::set_name(&tx, &access, id, &name).await?;
        changes.text("name", None, Some(&name));
    }
    changes.bool("admin", None, Some(form.admin));
    changes.secret("password");
    let entry = Entry::new("user.created", Actor::user(&by))
        .target(Subject::user(id, &email))
        .changes(changes);
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    Ok(Json(Id { id }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    email: Option<String>,
    /// The display name. `""` clears it.
    name: Option<String>,
    admin: Option<bool>,
    disabled: Option<bool>,
    password: Option<String>,
    /// With `password`: also end the user's API tokens. Absent: yes.
    revoke_tokens: Option<bool>,
}

pub async fn change(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
    Json(form): Json<Change>,
) -> Result<StatusCode, Fail> {
    let email = form.email.as_deref().map(email_ok).transpose()?;
    let full_name = form.name.as_deref().map(name_ok).transpose()?;
    let hash = match form.password {
        Some(password) => {
            password_ok(&password)?;
            Some(auth::hash_password(&app, password).await?)
        }
        None => None,
    };
    let access = db::Access::of(&by);
    let tx = app.store.begin().await?;
    still_admin(&tx, &by).await?;
    let old = db::users::flags(&tx, &access, id)
        .await?
        .ok_or(Fail::Status(StatusCode::NOT_FOUND, "not found"))?;
    let admin = form.admin.unwrap_or(old.admin);
    let disabled = form.disabled.unwrap_or(old.disabled);
    // One statement, so that two admins cannot demote each other at once.
    if !db::users::set_flags(&tx, &access, id, admin, disabled).await? {
        return Err(Fail::Status(StatusCode::CONFLICT, "this is the last admin"));
    }
    // One entry for each thing that was done, each with its before and after.
    let mut entries = Vec::new();
    let mut name = db::audit::names::user_name(&tx, id)
        .await?
        .unwrap_or_default();
    if let Some(email) = email.filter(|e| *e != name) {
        // The flags above found the row, so what is left to go wrong is another's address.
        if db::users::set_email(&tx, &access, id, &email).await? != db::users::EmailSet::Done {
            return Err(taken());
        }
        let mut changes = Changes::default();
        changes.text("email", Some(&name), Some(&email));
        entries.push(("user.email_changed", changes));
        name = email;
    }
    if let Some(new) = full_name {
        let old = db::users::set_name(&tx, &access, id, &new)
            .await?
            .unwrap_or_default();
        if old != new {
            let mut changes = Changes::default();
            changes.text("name", Some(&old), Some(&new));
            entries.push(("user.name_changed", changes));
        }
    }
    let who = Subject::user(id, &name);
    if admin != old.admin {
        let mut changes = Changes::default();
        changes.bool("admin", Some(old.admin), Some(admin));
        let action = if admin {
            "user.admin_granted"
        } else {
            "user.admin_revoked"
        };
        entries.push((action, changes));
    }
    if disabled != old.disabled {
        let mut changes = Changes::default();
        changes.bool("disabled", Some(old.disabled), Some(disabled));
        entries.push((
            if disabled {
                "user.disabled"
            } else {
                "user.enabled"
            },
            changes,
        ));
    }
    if let Some(hash) = &hash {
        db::users::set_password(&tx, &access, id, hash).await?;
        let mut changes = Changes::default();
        changes.secret("password");
        entries.push(("user.password_reset", changes));
        // A token is a credential that outlives a password. A reset is what an admin does when
        // an account may be in other hands, so by default it ends them too, and says how many.
        if form.revoke_tokens.unwrap_or(true) {
            super::tokens::revoke_for_password_change(&tx, &access, audit::by(&by), id).await?;
        }
    }
    // Sessions end with the change. A change of role needs none: it is read on every request.
    let mut ended = 0;
    if hash.is_some() || disabled {
        ended = db::sessions::end_for_user(&tx, &access, id)
            .await?
            .cast_signed();
    }
    for (action, changes) in entries {
        let entry = Entry::new(action, Actor::user(&by))
            .target(who.clone())
            .changes(changes);
        audit::change(&tx, entry).await?;
    }
    if ended > 0 {
        let why = if hash.is_some() {
            "password reset"
        } else {
            "account disabled"
        };
        let ev = Event::new("auth.sessions_ended")
            .actor(Actor::user(&by))
            .target(who)
            .count(ended)
            .value(why);
        events::record(&tx, ev).await?;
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
    let access = db::Access::of(&by);
    let tx = app.store.begin().await?;
    let old = match db::users::set_member(&tx, &access, id, form.project_id, form.role.as_deref())
        .await?
    {
        db::users::Granted::Unknown => {
            return Err(Fail::Status(StatusCode::NOT_FOUND, "not found"));
        }
        db::users::Granted::Same => return Ok(StatusCode::NO_CONTENT),
        db::users::Granted::Changed { old } => old,
    };
    let action = match (&old, &form.role) {
        (None, Some(_)) => "member.added",
        (Some(_), Some(_)) => "member.role_changed",
        _ => "member.removed",
    };
    let user = db::audit::names::user_name(&tx, id)
        .await?
        .unwrap_or_default();
    let project = db::audit::names::project_name(&tx, &access, form.project_id)
        .await?
        .unwrap_or_default();
    let mut changes = Changes::default();
    changes.role("role", old.as_deref(), form.role.as_deref());
    let entry = Entry::new(action, Actor::user(&by))
        .target(Subject::user(id, &user))
        .project(form.project_id, &project)
        .changes(changes);
    audit::change(&tx, entry).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Password {
    current: String,
    new: String,
    /// Also end the user's API tokens. Absent: yes. The UI shows it as a box, ticked.
    revoke_tokens: Option<bool>,
}

/// A user's own password. It ends every session of theirs and starts a fresh one here.
pub async fn password(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(form): Json<Password>,
) -> Result<Response, Fail> {
    password_ok(&form.new)?;
    let address = super::api::address(peer);
    let client = Client::new(&headers, address.clone());
    if let Err(wait) = app.limiter.attempt(&user.email, &address, now()) {
        return Ok(super::api::too_many(wait));
    }
    let access = db::Access::of(&user);
    let checked = db::users::password_hash(&app.store, &access)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the signed-in user has no row"))?;
    if form.current.len() > 256 || !auth::verify(&app, form.current, checked.clone()).await? {
        events::password_change_failed(&app, &user).await?;
        return Err(Fail::Status(
            StatusCode::FORBIDDEN,
            "Wrong current password.",
        ));
    }
    app.limiter.forgive(&user.email, &address);
    let hash = auth::hash_password(&app, form.new).await?;
    let tx = app.store.begin().await?;
    if !db::users::change_password(&tx, &access, &hash, &checked).await? {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "your account changed meanwhile",
        ));
    }
    let ended = db::sessions::end_for_user(&tx, &access, user.id)
        .await?
        .cast_signed();
    let mut changes = Changes::default();
    changes.secret("password");
    let who = Subject::user(user.id, &user.email);
    let entry = Entry::new("auth.password_changed", Actor::user(&user))
        .target(who.clone())
        .changes(changes);
    audit::change(&tx, entry).await?;
    if ended > 0 {
        let ev = Event::new("auth.sessions_ended")
            .actor(Actor::user(&user))
            .target(who)
            .count(ended)
            .value("password change");
        events::record(&tx, ev).await?;
    }
    if form.revoke_tokens.unwrap_or(true) {
        super::tokens::revoke_for_password_change(&tx, &access, audit::by(&user), user.id).await?;
    }
    tx.commit().await?;
    let cookie = auth::new_session(&app, user.id, &hash, &client)
        .await?
        .ok_or(Fail::Status(
            StatusCode::CONFLICT,
            "your account changed meanwhile",
        ))?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}
