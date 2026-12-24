//! Runners, their labels and the projects a dedicated one serves, and the tokens a runner
//! registers with. A runner is server configuration, not a project's: what an administrator
//! changes takes `access.require_admin()?`, what a runner does before it has a credential is open.

use super::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;

/// A runner as the admin page lists it.
#[derive(Clone, Debug, FromQueryResult)]
pub struct RunnerRow {
    pub id: i64,
    pub name: String,
    pub labels: String,
    pub capacity: i64,
    pub paused: bool,
    pub revoked: bool,
    pub protocol: i64,
    pub last_seen: i64,
    pub restricted: bool,
    /// Which runs it takes: `build` or `security`.
    pub pool: String,
    /// How many runs it holds now.
    pub in_use: i64,
}

/// Every runner, oldest first.
pub async fn list(c: &impl Conn, access: &Access) -> Result<Vec<RunnerRow>> {
    access.require_admin()?;
    Sql::new(
        "SELECT id, name, \
                COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM runner_labels \
                          WHERE runner_id = runners.id), '') AS labels, \
                capacity, paused, revoked, protocol_version AS protocol, \
                last_seen_at AS last_seen, restricted, pool, \
                (SELECT COUNT(*) FROM runs r \
                 WHERE r.runner_id = runners.id AND r.state = 'running') AS in_use \
         FROM runners ORDER BY id",
    )
    .all(c)
    .await
}

#[derive(Clone, Debug, FromQueryResult)]
pub struct Link {
    pub runner_id: i64,
    pub project_id: i64,
}

/// Which runner serves which project, for the runners that are restricted.
pub async fn project_links(c: &impl Conn, access: &Access) -> Result<Vec<Link>> {
    access.require_admin()?;
    Sql::new("SELECT runner_id, project_id FROM runner_projects")
        .all(c)
        .await
}

/// Makes a registration token, shown once: only its hash is kept. Tokens that have expired go.
pub async fn create_registration_token(
    c: &impl Conn,
    access: &Access,
    hash: &str,
    now: i64,
    expires: i64,
    restricted: bool,
    pool: &str,
) -> Result<()> {
    access.require_admin()?;
    Sql::new("DELETE FROM registration_tokens WHERE expires_at < ")
        .bind(now)
        .exec(c)
        .await?;
    Sql::new("INSERT INTO registration_tokens (token_hash, expires_at, restricted, pool) VALUES (")
        .bind(hash)
        .text(", ")
        .bind(expires)
        .text(", ")
        .bind(restricted)
        .text(", ")
        .bind(pool)
        .text(")")
        .exec(c)
        .await?;
    Ok(())
}

/// A runner that registered.
pub struct Registered {
    pub id: i64,
    /// Whether the token made it dedicated: it serves no project until it is given some.
    pub restricted: bool,
}

#[derive(FromQueryResult)]
struct Restricted {
    restricted: bool,
    pool: String,
}

#[derive(FromQueryResult)]
struct Id {
    id: i64,
}

/// What a runner says when it registers.
pub struct Registration<'a> {
    pub token_hash: &'a str,
    pub name: &'a str,
    pub capacity: i64,
    pub credential_hash: &'a str,
    pub protocol: i64,
    /// Comma separated, as [`set_labels`] takes them.
    pub labels: &'a str,
}

/// Spends a registration token (once, and before it expires) and makes the runner it was for.
/// `None`: the token is wrong, used or expired. Before the runner has a credential, so no
/// access: the token is the proof.
pub async fn register(c: &impl Conn, now: i64, r: &Registration<'_>) -> Result<Option<Registered>> {
    let used: Option<Restricted> = Sql::new("DELETE FROM registration_tokens WHERE token_hash = ")
        .bind(r.token_hash)
        .text(" AND expires_at >= ")
        .bind(now)
        .text(" RETURNING restricted, pool")
        .one(c)
        .await?;
    let Some(used) = used else {
        return Ok(None);
    };
    let made: Option<Id> = Sql::new(
        "INSERT INTO runners (name, capacity, credential_hash, protocol_version, restricted, pool) \
         VALUES (",
    )
    .bind(r.name)
    .text(", ")
    .bind(r.capacity)
    .text(", ")
    .bind(r.credential_hash)
    .text(", ")
    .bind(r.protocol)
    .text(", ")
    .bind(used.restricted)
    .text(", ")
    .bind(used.pool.as_str())
    .text(") RETURNING id")
    .one(c)
    .await?;
    let Some(made) = made else {
        return Ok(None);
    };
    set_labels(c, made.id, r.labels).await?;
    Ok(Some(Registered {
        id: made.id,
        restricted: used.restricted,
    }))
}

/// Replaces the labels of a runner with those of the comma-separated text: sorted, without
/// repeats, each of a-z 0-9 - _ . and at most 32 bytes (the table's CHECK refuses the rest). For
/// a runner that is registering: no access.
pub async fn set_labels(c: &impl Conn, runner_id: i64, labels: &str) -> Result<()> {
    Sql::new("DELETE FROM runner_labels WHERE runner_id = ")
        .bind(runner_id)
        .exec(c)
        .await?;
    for label in labels.split(',').filter(|l| !l.is_empty()) {
        Sql::new("INSERT OR IGNORE INTO runner_labels (runner_id, label) VALUES (")
            .bind(runner_id)
            .text(", ")
            .bind(label)
            .text(")")
            .exec(c)
            .await?;
    }
    Ok(())
}

/// Pauses or resumes a runner: it takes no new run while paused. `false`: there is none.
pub async fn set_paused(c: &impl Conn, access: &Access, id: i64, paused: bool) -> Result<bool> {
    access.require_admin()?;
    Ok(Sql::new("UPDATE runners SET paused = ")
        .bind(paused)
        .text(" WHERE id = ")
        .bind(id)
        .exec(c)
        .await?
        > 0)
}

/// Revokes a runner: its credential stops working. `false`: there is none.
pub async fn revoke(c: &impl Conn, access: &Access, id: i64) -> Result<bool> {
    access.require_admin()?;
    Ok(Sql::new("UPDATE runners SET revoked = 1 WHERE id = ")
        .bind(id)
        .exec(c)
        .await?
        > 0)
}

/// The runs a runner holds now.
pub async fn held_runs(c: &impl Conn, access: &Access, id: i64) -> Result<Vec<i64>> {
    access.require_admin()?;
    Sql::new("SELECT id FROM runs WHERE runner_id = ")
        .bind(id)
        .text(" AND state = 'running'")
        .column(c)
        .await
}

/// The runs a runner holds now whose project it does not serve (any more): it is restricted and
/// the project is not on its list. What a change of its scope leaves behind.
pub async fn held_outside_scope(c: &impl Conn, access: &Access, id: i64) -> Result<Vec<i64>> {
    access.require_admin()?;
    Sql::new(
        "SELECT r.id FROM runs r JOIN runners n ON n.id = r.runner_id \
         WHERE r.runner_id = ",
    )
    .bind(id)
    .text(
        " AND r.state = 'running' AND n.restricted = 1 \
           AND r.project_id NOT IN (SELECT project_id FROM runner_projects WHERE runner_id = ",
    )
    .bind(id)
    .text(") ORDER BY r.id")
    .column(c)
    .await
}

/// Which projects' runs a runner may take: all (`restricted` false), or those of `projects`.
/// `false` if a project is listed twice or is not there: the caller drops the transaction.
pub async fn set_scope(
    c: &impl Conn,
    access: &Access,
    id: i64,
    restricted: bool,
    projects: &[i64],
) -> Result<bool> {
    access.require_admin()?;
    Sql::new("UPDATE runners SET restricted = ")
        .bind(restricted)
        .text(" WHERE id = ")
        .bind(id)
        .exec(c)
        .await?;
    Sql::new("DELETE FROM runner_projects WHERE runner_id = ")
        .bind(id)
        .exec(c)
        .await?;
    for project in projects {
        let added =
            Sql::new("INSERT OR IGNORE INTO runner_projects (runner_id, project_id) SELECT ")
                .bind(id)
                .text(", id FROM projects WHERE id = ")
                .bind(*project)
                .exec(c)
                .await?;
        if added == 0 {
            return Ok(false);
        }
    }
    Ok(true)
}
