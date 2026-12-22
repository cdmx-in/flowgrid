//! The record of who changed what. Rows are only ever added: the database refuses the rest.

use super::auth::Caller;
use super::now;
use sqlx::SqliteConnection;

/// What an action was done to.
#[derive(Clone, Copy, Default)]
pub struct Target {
    pub user: Option<i64>,
    pub project: Option<i64>,
    pub runner: Option<i64>,
}

pub fn user(id: i64) -> Target {
    Target {
        user: Some(id),
        ..Target::default()
    }
}

pub fn project(id: i64) -> Target {
    Target {
        project: Some(id),
        ..Target::default()
    }
}

pub fn runner(id: i64) -> Target {
    Target {
        runner: Some(id),
        ..Target::default()
    }
}

/// Call inside the transaction of the change, so that both happen or neither.
pub async fn record(
    db: &mut SqliteConnection,
    actor: Option<(i64, &str)>,
    action: &str,
    target: Target,
    detail: &str,
) -> sqlx::Result<()> {
    let time = now();
    let (actor_id, actor) = actor.map_or((None, ""), |(id, name)| (Some(id), name));
    sqlx::query!(
        "INSERT INTO audit (at, actor_id, actor, action, user_id, project_id, runner_id, detail)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        time,
        actor_id,
        actor,
        action,
        target.user,
        target.project,
        target.runner,
        detail
    )
    .execute(db)
    .await?;
    tracing::info!(
        audit = action,
        actor,
        user_id = target.user,
        project_id = target.project,
        runner_id = target.runner,
        detail
    );
    Ok(())
}

pub fn by(user: &Caller) -> Option<(i64, &str)> {
    Some((user.id, &user.username))
}
