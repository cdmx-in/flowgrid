//! Log shipping: the destination's settings, the checkpoints of the streams, and what the shipper
//! reads to build its documents (steps, run events, audit entries).
//!
//! The settings and the checkpoints are admin-only configuration (`require_admin`); the
//! background task asks as `Access::system()`. What the shipper reads of runs (`candidates`,
//! `run_events_after`) is project-owned data and takes the project rule like any other read.
//! Nothing here is held across the HTTP delivery: a function reads or writes and returns.

use super::entity::{
    log_shipping_destinations as destinations, log_shipping_step_offsets as offsets,
    log_shipping_streams as streams,
};
use super::{Access, Conn, Db, Raw, Result, Sql};
use crate::server::shipper::config::{AuthKind, Kinds, Rotation, Settings};
use sea_orm::sea_query::{Expr, ExprTrait, OnConflict};
use sea_orm::{ColumnTrait, DbErr, EntityTrait, FromQueryResult, QueryFilter, Set};

/// The one destination of this version.
pub const DESTINATION: i64 = 1;

/// The states in which a run is over: the ones of `runs.state` that are neither waiting nor
/// running. A test fails if the schema and this list differ.
pub const TERMINAL_STATES: [&str; 6] = [
    "success",
    "failure",
    "timed_out",
    "cancelled",
    "lost",
    "skipped",
];

/// Most that is counted when asking how many rows wait: counting a backlog of millions would
/// hold the one connection. The page says "100,000 or more".
pub const COUNT_CAP: i64 = 100_000;

/// The settings of the destination, with its progress counters.
pub async fn load(c: &impl Conn, access: &Access) -> Result<Settings> {
    access.require_admin()?;
    let r = destinations::Entity::find_by_id(DESTINATION)
        .one(c.raw())
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("log_shipping_destinations".into()))?;
    let n = |v: i64| u32::try_from(v).unwrap_or(1);
    Ok(Settings {
        enabled: r.enabled,
        paused: r.paused,
        url: r.url,
        auth_kind: AuthKind::parse(&r.auth_kind).unwrap_or(AuthKind::None),
        username: r.username,
        sealed_secret: r.sealed_secret,
        secret_hint: r.secret_hint,
        ca_pem: r.ca_pem,
        index_prefix: r.index_prefix,
        rotation: Rotation::parse(&r.rotation).unwrap_or(Rotation::Daily),
        instance: r.instance_name,
        kinds: Kinds {
            step_logs: r.ship_step_logs,
            audit_events: r.ship_audit_events,
            run_events: r.ship_run_events,
        },
        ship_existing: r.ship_existing,
        batch_documents: usize::try_from(r.batch_documents).unwrap_or(500),
        batch_bytes: usize::try_from(r.batch_bytes).unwrap_or(5 << 20),
        flush_seconds: u64::from(n(r.flush_seconds)),
        gzip: r.gzip,
        shards: n(r.index_shards),
        replicas: u32::try_from(r.index_replicas).unwrap_or(1),
        refresh_seconds: n(r.refresh_seconds),
        retention_days: n(r.retention_days),
        dashboards_url: r.dashboards_url,
        first_run_id: r.first_run_id,
        documents_shipped: r.documents_shipped,
        documents_skipped: r.documents_skipped,
        last_success_at: r.last_success_at,
    })
}

/// What happens to the stored secret when settings are saved.
pub enum SecretChange {
    Keep,
    Clear,
    Set { sealed: Vec<u8>, hint: String },
}

/// Writes everything an admin can set. The switches (`enabled`, `paused`) and the progress
/// counters are not touched: they have their own statements.
pub async fn save(
    c: &impl Conn,
    access: &Access,
    s: &Settings,
    secret: SecretChange,
    now: i64,
) -> Result<()> {
    access.require_admin()?;
    let mut row = destinations::ActiveModel {
        url: Set(s.url.clone()),
        auth_kind: Set(s.auth_kind.as_str().to_owned()),
        username: Set(s.username.clone()),
        ca_pem: Set(s.ca_pem.clone()),
        index_prefix: Set(s.index_prefix.clone()),
        rotation: Set(s.rotation.as_str().to_owned()),
        instance_name: Set(s.instance.clone()),
        ship_step_logs: Set(s.kinds.step_logs),
        ship_audit_events: Set(s.kinds.audit_events),
        ship_run_events: Set(s.kinds.run_events),
        ship_existing: Set(s.ship_existing),
        batch_documents: Set(s.batch_documents as i64),
        batch_bytes: Set(s.batch_bytes as i64),
        flush_seconds: Set(s.flush_seconds as i64),
        gzip: Set(s.gzip),
        index_shards: Set(i64::from(s.shards)),
        index_replicas: Set(i64::from(s.replicas)),
        refresh_seconds: Set(i64::from(s.refresh_seconds)),
        retention_days: Set(i64::from(s.retention_days)),
        dashboards_url: Set(s.dashboards_url.clone()),
        updated_at: Set(now),
        ..Default::default()
    };
    match secret {
        SecretChange::Keep => {}
        SecretChange::Clear => {
            row.sealed_secret = Set(None);
            row.secret_hint = Set(String::new());
        }
        SecretChange::Set { sealed, hint } => {
            row.sealed_secret = Set(Some(sealed));
            row.secret_hint = Set(hint);
        }
    }
    destinations::Entity::update_many()
        .set(row)
        .filter(destinations::Column::Id.eq(DESTINATION))
        .exec(c.raw())
        .await?;
    Ok(())
}

pub async fn set_switch(
    c: &impl Conn,
    access: &Access,
    enabled: bool,
    paused: bool,
    now: i64,
) -> Result<()> {
    access.require_admin()?;
    destinations::Entity::update_many()
        .set(destinations::ActiveModel {
            enabled: Set(enabled),
            paused: Set(paused),
            updated_at: Set(now),
            ..Default::default()
        })
        .filter(destinations::Column::Id.eq(DESTINATION))
        .exec(c.raw())
        .await?;
    Ok(())
}

/// The first time shipping is turned on: where each stream starts. Without `ship_existing` that is
/// the end of what is recorded now, with it the beginning. Later turns on resume, so what
/// happened while it was off is shipped.
pub async fn seed(c: &impl Conn, access: &Access, ship_existing: bool) -> Result<()> {
    access.require_admin()?;
    let from_beginning = ship_existing;
    let mut inserted = Sql::new(
        "INSERT OR IGNORE INTO log_shipping_streams (log_shipping_destination_id, stream, last_shipped_id) SELECT ",
    )
    .bind(DESTINATION)
    .text(", 'audit_events', CASE WHEN ")
    .bind(from_beginning)
    .text(" THEN 0 ELSE COALESCE(MAX(id), 0) END FROM audit_entries")
    .exec(c)
    .await?;
    inserted += Sql::new(
        "INSERT OR IGNORE INTO log_shipping_streams (log_shipping_destination_id, stream, last_shipped_id) SELECT ",
    )
    .bind(DESTINATION)
    .text(", 'run_events', CASE WHEN ")
    .bind(from_beginning)
    .text(" THEN 0 ELSE COALESCE(MAX(id), 0) END FROM events")
    .exec(c)
    .await?;
    if inserted > 0 {
        // Runs still going are shipped from their first line: nothing of them was shipped.
        Sql::new("UPDATE log_shipping_destinations SET first_run_id = CASE WHEN ")
            .bind(from_beginning)
            .text(
                " THEN 0 ELSE COALESCE((SELECT MIN(id) FROM runs WHERE state IN ('queued', 'running')),
                        (SELECT COALESCE(MAX(id), 0) + 1 FROM runs)) END WHERE id = ",
            )
            .bind(DESTINATION)
            .exec(c)
            .await?;
    }
    Ok(())
}

/// Forgets every checkpoint: the next round ships everything again.
pub async fn reset(c: &impl Conn, access: &Access) -> Result<()> {
    access.require_admin()?;
    offsets::Entity::delete_many()
        .filter(offsets::Column::LogShippingDestinationId.eq(DESTINATION))
        .exec(c.raw())
        .await?;
    streams::Entity::update_many()
        .col_expr(streams::Column::LastShippedId, Expr::value(0))
        .filter(streams::Column::LogShippingDestinationId.eq(DESTINATION))
        .exec(c.raw())
        .await?;
    destinations::Entity::update_many()
        .col_expr(destinations::Column::FirstRunId, Expr::value(0))
        .filter(destinations::Column::Id.eq(DESTINATION))
        .exec(c.raw())
        .await?;
    Ok(())
}

/// A step whose log may have lines not shipped yet.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Candidate {
    pub run_id: i64,
    pub step_index: i64,
    pub step_name: String,
    pub run_number: i64,
    pub run_created_at: i64,
    pub run_state: String,
    pub project_id: i64,
    pub project_name: String,
    pub offset: i64,
    /// When the run ended, 0 while it has not.
    pub finished_at: i64,
}

/// Steps of runs from `first_run_id` on that are not done, oldest first, after `cursor` (the run
/// and step looked at last: `(0, 0)` starts at the beginning), of the projects the access sees.
/// Paging with a cursor means that steps that have nothing to send, such as a hundred runs that
/// sit waiting, cannot keep the ones behind them from being looked at.
pub async fn candidates(
    c: &impl Conn,
    access: &Access,
    first_run_id: i64,
    cursor: (i64, i64),
    limit: i64,
) -> Result<Vec<Candidate>> {
    Sql::new(
        r#"SELECT s.run_id AS run_id, s.step_index AS step_index, s.name AS step_name,
                  r.number AS run_number, r.created_at AS run_created_at,
                  r.state AS run_state, r.project_id AS project_id, p.name AS project_name,
                  COALESCE(o.shipped_offset, 0) AS "offset",
                  COALESCE(r.finished_at, 0) AS finished_at
           FROM steps s
           JOIN runs r ON r.id = s.run_id
           JOIN projects p ON p.id = r.project_id
           LEFT JOIN log_shipping_step_offsets o
             ON o.log_shipping_destination_id = "#,
    )
    .bind(DESTINATION)
    .text(" AND o.run_id = s.run_id AND o.step_index = s.step_index WHERE r.id >= ")
    .bind(first_run_id)
    .text(" AND r.state <> 'queued' AND COALESCE(o.is_done, 0) = 0 AND (s.run_id > ")
    .bind(cursor.0)
    .text(" OR (s.run_id = ")
    .bind(cursor.0)
    .text(" AND s.step_index > ")
    .bind(cursor.1)
    .text("))")
    .within(access, "r.project_id")
    .text(" ORDER BY s.run_id, s.step_index LIMIT ")
    .bind(limit)
    .all(c)
    .await
}

/// The steps the status page counts a backlog from: `candidates` of every project, for an
/// admin. One count for the whole server, shared by every caller, never rows shown to anyone.
pub async fn backlog(
    c: &impl Conn,
    access: &Access,
    first_run_id: i64,
    limit: i64,
) -> Result<Vec<Candidate>> {
    access.require_admin()?;
    candidates(c, &Access::system(), first_run_id, (0, 0), limit).await
}

/// The id shipped last of a stream, `None` before the streams were seeded.
pub async fn high_water(c: &impl Conn, access: &Access, stream: &str) -> Result<Option<i64>> {
    access.require_admin()?;
    let row = streams::Entity::find_by_id((DESTINATION, stream.to_owned()))
        .one(c.raw())
        .await?;
    Ok(row.map(|r| r.last_shipped_id))
}

/// The id of the newest event of any kind, 0 for an empty log. Read before the run events are, so
/// that a pass which finds none can move its checkpoint here without skipping one that arrived in
/// between: whatever is at or below this id was committed before it was read, and is seen by the
/// read that follows.
pub async fn newest_event(c: &impl Conn, access: &Access) -> Result<i64> {
    access.require_admin()?;
    let newest: Option<Option<i64>> = Sql::new("SELECT MAX(id) FROM events").scalar(c).await?;
    Ok(newest.flatten().unwrap_or(0))
}

/// An entry of the audit log as it is shipped.
#[derive(Clone, Debug, FromQueryResult)]
pub struct AuditRow {
    pub id: i64,
    pub at: i64,
    pub actor_id: Option<i64>,
    pub actor: String,
    pub action: String,
    pub user_id: Option<i64>,
    pub project_id: Option<i64>,
    pub runner_id: Option<i64>,
    pub detail: String,
}

/// The audit log after the id `after`. The whole log is the admin's (and the shipper's, as the
/// system): entries of no project are in it, so there is no project rule to apply.
pub async fn audit_after(
    c: &impl Conn,
    access: &Access,
    after: i64,
    limit: i64,
) -> Result<Vec<AuditRow>> {
    access.require_admin()?;
    // What is shipped of an entry is who, what and to what, the note, and the NAMES of the fields
    // that changed. Never the values: those are for admins in the UI.
    Sql::new(
        r#"SELECT e.id AS id, e.created_at AS at, e.actor_id AS actor_id,
                  e.actor_name AS actor, e.action AS action,
                  CASE WHEN e.target_kind = 'user' THEN e.target_id END AS user_id,
                  e.project_id AS project_id,
                  CASE WHEN e.target_kind = 'runner' THEN e.target_id
                       WHEN e.actor_kind = 'runner' THEN e.actor_id END AS runner_id,
                  e.note || CASE
                    WHEN EXISTS (SELECT 1 FROM audit_changes c WHERE c.audit_entry_id = e.id)
                    THEN (CASE WHEN e.note = '' THEN '' ELSE '; ' END) || 'changed: ' ||
                         (SELECT group_concat(field, ', ') FROM
                           (SELECT c.field FROM audit_changes c WHERE c.audit_entry_id = e.id
                            ORDER BY c.position))
                    ELSE '' END AS detail
           FROM audit_entries e WHERE e.id > "#,
    )
    .bind(after)
    .text(" ORDER BY e.id LIMIT ")
    .bind(limit)
    .all(c)
    .await
}

/// A run event as it is shipped: one of `events`, with the run it is about.
#[derive(Clone, Debug, FromQueryResult)]
pub struct EventRow {
    pub id: i64,
    pub run_id: i64,
    pub event: String,
    pub state: String,
    pub at: i64,
    pub run_number: i64,
    pub project_id: i64,
    pub project_name: String,
    pub trigger: String,
    pub branch: String,
    pub commit_sha: String,
    pub runner_name: Option<String>,
    /// For `finished`: when the run last started, if it did.
    pub started_at: Option<i64>,
}

/// The run events of the event log (`audit::events`: created, started, ended) after the id
/// `after`, as the documents the shipper has always made: `created`, `started` and `finished`,
/// each with the state the run was in then, of the projects the access sees. The event log is
/// pruned by its retention, so ids may be missing: what is gone is not shipped. Events of
/// anything but runs are never read.
///
/// `NOT INDEXED`: walk the ids from the checkpoint on and stop at the limit. The planner would
/// otherwise take `events_target`, and read and sort every run event of the log at every pass.
pub async fn run_events_after(
    c: &impl Conn,
    access: &Access,
    after: i64,
    limit: i64,
) -> Result<Vec<EventRow>> {
    run_events_query(access, after, limit).all(c).await
}

fn run_events_query(access: &Access, after: i64, limit: i64) -> Sql {
    // A run refused at once is created and ended in the one transaction: the event that follows
    // straight after (`n`) says what it was made as.
    Sql::new(
        r#"SELECT e.id AS id, e.target_id AS run_id,
                  CASE e.action WHEN 'run.created' THEN 'created' WHEN 'run.started' THEN 'started'
                       ELSE 'finished' END AS event,
                  CASE e.action
                    WHEN 'run.created' THEN COALESCE((
                      SELECT CASE n.action WHEN 'run.failed' THEN 'failure' ELSE 'skipped' END
                      FROM events n WHERE n.id = e.id + 1 AND n.target_kind = 'run'
                        AND n.target_id = e.target_id
                        AND n.action IN ('run.failed', 'run.skipped')), 'queued')
                    WHEN 'run.started' THEN 'running'
                    WHEN 'run.succeeded' THEN 'success'
                    WHEN 'run.failed' THEN 'failure'
                    ELSE substr(e.action, 5) END AS state,
                  e.created_at AS at, r.number AS run_number,
                  r.project_id AS project_id, p.name AS project_name, r.kind AS "trigger",
                  r.branch AS branch, r.sha AS commit_sha,
                  ru.name AS runner_name, r.started_at AS started_at
           FROM events e NOT INDEXED
           JOIN runs r ON r.id = e.target_id
           JOIN projects p ON p.id = r.project_id
           LEFT JOIN runners ru ON ru.id = r.runner_id
           WHERE e.id > "#,
    )
    .bind(after)
    .text(
        " AND e.target_kind = 'run'
             AND e.action IN ('run.created', 'run.started', 'run.succeeded', 'run.failed',
                              'run.timed_out', 'run.cancelled', 'run.lost', 'run.skipped')",
    )
    .within(access, "r.project_id")
    .text(" ORDER BY e.id LIMIT ")
    .bind(limit)
}

pub struct StepProgress {
    pub run_id: i64,
    pub step_index: i64,
    pub offset: i64,
    pub done: bool,
}

/// What a batch moves forward once all its documents are delivered or given up on.
pub enum Advance {
    Steps(Vec<StepProgress>),
    Audit(i64),
    RunEvents(i64),
}

/// Moves the checkpoints and counts the documents in one transaction. `false`, with nothing
/// written, if `current()` says the checkpoints were reset while this batch was in the air and
/// what it knows is out of date. The check is made inside the transaction, which has the only
/// connection, so a reset cannot slip in between.
pub async fn commit(
    db: &Db,
    access: &Access,
    advance: &Advance,
    delivered: i64,
    skipped: i64,
    now: i64,
    current: impl Fn() -> bool,
) -> Result<bool> {
    access.require_admin()?;
    let tx = db.begin().await?;
    if !current() {
        return Ok(false);
    }
    match advance {
        Advance::Steps(steps) => {
            for p in steps {
                offsets::Entity::insert(offsets::ActiveModel {
                    log_shipping_destination_id: Set(DESTINATION),
                    run_id: Set(p.run_id),
                    step_index: Set(p.step_index),
                    shipped_offset: Set(p.offset),
                    is_done: Set(p.done),
                })
                .on_conflict(
                    OnConflict::columns([
                        offsets::Column::LogShippingDestinationId,
                        offsets::Column::RunId,
                        offsets::Column::StepIndex,
                    ])
                    .update_columns([offsets::Column::ShippedOffset, offsets::Column::IsDone])
                    .to_owned(),
                )
                .exec_without_returning(tx.raw())
                .await?;
            }
        }
        Advance::Audit(id) | Advance::RunEvents(id) => {
            let stream = if matches!(advance, Advance::Audit(_)) {
                "audit_events"
            } else {
                "run_events"
            };
            Sql::new(
                "INSERT INTO log_shipping_streams (log_shipping_destination_id, stream, last_shipped_id) VALUES (",
            )
            .bind(DESTINATION)
            .text(", ")
            .bind(stream)
            .text(", ")
            .bind(*id)
            .text(
                ") ON CONFLICT (log_shipping_destination_id, stream) DO UPDATE SET
                   last_shipped_id = MAX(last_shipped_id, excluded.last_shipped_id)",
            )
            .exec(&tx)
            .await?;
        }
    }
    if delivered > 0 {
        destinations::Entity::update_many()
            .col_expr(
                destinations::Column::DocumentsShipped,
                Expr::col(destinations::Column::DocumentsShipped).add(delivered),
            )
            .col_expr(
                destinations::Column::DocumentsSkipped,
                Expr::col(destinations::Column::DocumentsSkipped).add(skipped),
            )
            .col_expr(destinations::Column::LastSuccessAt, Expr::value(now))
            .filter(destinations::Column::Id.eq(DESTINATION))
            .exec(tx.raw())
            .await?;
    } else if skipped > 0 {
        destinations::Entity::update_many()
            .col_expr(
                destinations::Column::DocumentsSkipped,
                Expr::col(destinations::Column::DocumentsSkipped).add(skipped),
            )
            .filter(destinations::Column::Id.eq(DESTINATION))
            .exec(tx.raw())
            .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// How many rows of the audit log and of the run events are waiting, up to `COUNT_CAP`.
pub async fn pending_rows(c: &impl Conn, access: &Access) -> Result<(i64, i64)> {
    access.require_admin()?;
    let audit = Sql::new(
        "SELECT COUNT(*) FROM (SELECT 1 FROM audit_entries
             WHERE id > COALESCE((SELECT last_shipped_id FROM log_shipping_streams
                                  WHERE log_shipping_destination_id = ",
    )
    .bind(DESTINATION)
    .text(
        " AND stream = 'audit_events'),
                                 (SELECT COALESCE(MAX(id), 0) FROM audit_entries))
             LIMIT ",
    )
    .bind(COUNT_CAP)
    .text(")")
    .scalar::<i64>(c)
    .await?;
    let events = Sql::new(
        "SELECT COUNT(*) FROM (SELECT 1 FROM events NOT INDEXED
             WHERE id > COALESCE((SELECT last_shipped_id FROM log_shipping_streams
                                  WHERE log_shipping_destination_id = ",
    )
    .bind(DESTINATION)
    .text(
        " AND stream = 'run_events'),
                                 (SELECT COALESCE(MAX(id), 0) FROM events))
               AND target_kind = 'run' AND action IN ('run.created', 'run.started', 'run.succeeded',
                 'run.failed', 'run.timed_out', 'run.cancelled', 'run.lost', 'run.skipped')
             LIMIT ",
    )
    .bind(COUNT_CAP)
    .text(")")
    .scalar::<i64>(c)
    .await?;
    Ok((audit.unwrap_or(0), events.unwrap_or(0)))
}

/// Moves `first_run_id` up to the oldest run that still has a step to look at, or has not
/// started, and forgets the offsets of the steps below it: they are all done. Without this the
/// table of offsets would grow with every step ever run, and so would the scan for work.
pub async fn advance_watermark(c: &impl Conn, access: &Access) -> Result<()> {
    access.require_admin()?;
    Sql::new(
        "UPDATE log_shipping_destinations SET first_run_id = MAX(first_run_id, MIN(
           COALESCE((SELECT s.run_id FROM steps s
                       JOIN runs r ON r.id = s.run_id
                       LEFT JOIN log_shipping_step_offsets o
                         ON o.log_shipping_destination_id = ",
    )
    .bind(DESTINATION)
    .text(
        " AND o.run_id = s.run_id
                        AND o.step_index = s.step_index
                     WHERE s.run_id >= log_shipping_destinations.first_run_id
                       AND r.state <> 'queued' AND COALESCE(o.is_done, 0) = 0
                     ORDER BY s.run_id LIMIT 1), 9223372036854775807),
           COALESCE((SELECT MIN(id) FROM runs WHERE state = 'queued'
                       AND id >= log_shipping_destinations.first_run_id), 9223372036854775807),
           (SELECT COALESCE(MAX(id), 0) + 1 FROM runs))) WHERE id = ",
    )
    .bind(DESTINATION)
    .exec(c)
    .await?;
    Sql::new("DELETE FROM log_shipping_step_offsets WHERE log_shipping_destination_id = ")
        .bind(DESTINATION)
        .text(" AND run_id < (SELECT first_run_id FROM log_shipping_destinations WHERE id = ")
        .bind(DESTINATION)
        .text(")")
        .exec(c)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::db::leak_tests::{Fixture, Who};

    #[tokio::test]
    async fn the_destination_and_its_checkpoints_are_the_admins() -> anyhow::Result<()> {
        let f = Fixture::new().await?;
        let settings = load(&f.db, &Access::system()).await?;
        // An admin's token too: it sees every project, but it does no admin work.
        for who in [
            Who::MemberA,
            Who::NoProjects,
            Who::RunnerAny,
            Who::TokenAllAB,
            Who::TokenA,
            Who::TokenAdminAll,
            Who::TokenAdminA,
        ] {
            let a = f.access(who);
            let db = &f.db;
            let refused = [
                load(db, &a).await.is_err(),
                save(db, &a, &settings, SecretChange::Keep, 1)
                    .await
                    .is_err(),
                set_switch(db, &a, true, false, 1).await.is_err(),
                seed(db, &a, true).await.is_err(),
                reset(db, &a).await.is_err(),
                high_water(db, &a, "audit_events").await.is_err(),
                newest_event(db, &a).await.is_err(),
                audit_after(db, &a, 0, 10).await.is_err(),
                commit(db, &a, &Advance::Audit(1), 1, 0, 1, || true)
                    .await
                    .is_err(),
                pending_rows(db, &a).await.is_err(),
                advance_watermark(db, &a).await.is_err(),
                backlog(db, &a, 0, 10).await.is_err(),
            ];
            assert!(refused.iter().all(|r| *r), "{who:?}: {refused:?}");
        }
        for who in [Who::Admin, Who::System] {
            load(&f.db, &f.access(who)).await?;
        }
        Ok(())
    }

    /// Every table, column, index and trigger of the whole schema is snake_case.
    #[tokio::test]
    async fn every_name_in_the_schema_is_snake_case() -> anyhow::Result<()> {
        let f = Fixture::new().await?;
        let names: Vec<(String, String)> = sqlx::query_as(
            "SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'
               AND name NOT LIKE '\\_sqlx%' ESCAPE '\\'
             UNION
             SELECT 'column of ' || m.name, c.name FROM sqlite_master m, pragma_table_info(m.name) c
               WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%' AND m.name NOT LIKE '\\_sqlx%' ESCAPE '\\'",
        )
        .fetch_all(f.pool())
        .await?;
        assert!(names.len() > 60, "{} names read", names.len());
        let snake = |name: &str| {
            !name.is_empty()
                && name.split('_').all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                })
                && name.as_bytes()[0].is_ascii_lowercase()
        };
        let bad: Vec<_> = names.iter().filter(|(_, n)| !snake(n)).collect();
        assert!(bad.is_empty(), "not snake_case: {bad:?}");
        // The shipper's own tables are plural.
        for table in [
            "log_shipping_destinations",
            "log_shipping_step_offsets",
            "log_shipping_streams",
        ] {
            assert!(
                names.iter().any(|(t, n)| t == "table" && n == table),
                "{table}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn every_foreign_key_of_the_new_tables_has_an_index() -> anyhow::Result<()> {
        let f = Fixture::new().await?;
        for table in ["log_shipping_step_offsets", "log_shipping_streams"] {
            let keys: Vec<(i64, i64, String)> = sqlx::query_as(
                "SELECT id, seq, \"from\" FROM pragma_foreign_key_list(?) ORDER BY id, seq",
            )
            .bind(table)
            .fetch_all(f.pool())
            .await?;
            let mut groups: std::collections::BTreeMap<i64, Vec<String>> = Default::default();
            for (id, _, from) in keys {
                groups.entry(id).or_default().push(from);
            }
            let indexes: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_index_list(?)")
                .bind(table)
                .fetch_all(f.pool())
                .await?;
            for columns in groups.values() {
                let mut covered = false;
                for index in &indexes {
                    let first: Vec<String> =
                        sqlx::query_scalar("SELECT name FROM pragma_index_info(?) ORDER BY seqno")
                            .bind(index)
                            .fetch_all(f.pool())
                            .await?;
                    covered |=
                        first.len() >= columns.len() && first[..columns.len()] == columns[..];
                }
                assert!(covered, "{table}: no index starts with {columns:?}");
            }
        }
        Ok(())
    }

    /// The run events are walked by id from the checkpoint. The planner would take `events_target`
    /// otherwise, and read and sort every run event of the log at every pass.
    #[tokio::test]
    async fn the_run_event_read_walks_the_ids_and_takes_no_index_of_the_log() -> anyhow::Result<()>
    {
        let f = Fixture::new().await?;
        let q = run_events_query(&Access::system(), 0, 10);
        let mut explain = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(
            format!("EXPLAIN QUERY PLAN {}", q.sql()),
        ));
        for _ in 0..q.sql().matches('?').count() {
            explain = explain.bind(0_i64);
        }
        let plan: Vec<String> = explain
            .fetch_all(f.pool())
            .await?
            .into_iter()
            .map(|r| r.3)
            .collect();
        assert!(
            plan.iter()
                .any(|l| l.starts_with("SEARCH e USING INTEGER PRIMARY KEY (rowid>?)")),
            "{plan:#?}"
        );
        assert!(plan.iter().all(|l| !l.contains("events_")), "{plan:#?}");
        Ok(())
    }
}
