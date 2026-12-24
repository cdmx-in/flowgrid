//! Notification channels (Google Chat, email, WhatsApp), subscriptions and the outbox.
//!
//! Channels, their settings and the worker's queue belong to no project: they are the admin's (or
//! the notifier's, as the system), and each of those functions starts with `require_admin`. What
//! a project chose (its subscriptions, the channels it may use) and the outbox rows a run made
//! belong to the project, and go through the access rule like any other project's data.

use super::entity::{notify_channels, notify_outbox};
use super::{Access, Conn, Result, Sql};
use crate::protocol::Job;
use crate::server::auth::Role;
use crate::server::notify::{Config, Event, MAX_PENDING, Outcome, Rule, Tls, clean};
use sea_orm::{ColumnTrait, DbErr, EntityTrait, FromQueryResult, QueryFilter};
use std::fmt;

#[derive(FromQueryResult)]
struct Subscription {
    channel_id: i64,
    rule: String,
}

#[derive(FromQueryResult)]
struct Previous {
    state: String,
}

#[derive(FromQueryResult)]
struct RunFacts {
    number: i64,
    kind: String,
    ref_name: String,
    branch: String,
    sha: String,
    message: String,
    started_at: Option<i64>,
    finished_at: Option<i64>,
    project: String,
    runner: String,
    /// The resolved pipeline, to tell a step the run stopped at from one `on_failure: ignore`
    /// let it past.
    job: String,
}

#[derive(FromQueryResult)]
struct StepFacts {
    step_index: i64,
    name: String,
    exit_code: Option<i64>,
    state: String,
}

/// Whether a step at this index (0 is the checkout, never ignored) was told to go unnoticed.
fn ignored(job: &str, step_index: i64) -> bool {
    let steps = serde_json::from_str::<Job>(job)
        .map(|j| j.steps)
        .unwrap_or_default();
    usize::try_from(step_index - 1)
        .ok()
        .and_then(|i| steps.get(i))
        .is_some_and(|s| s.on_failure == "ignore")
}

/// Restricts a statement to the projects whose run the access may end: a runner of the project,
/// or a user who may operate it (the system: any).
fn run_ender(q: &mut Sql, access: &Access, project: &'static str) {
    if matches!(access, Access::Runner { .. }) {
        q.push_within(access, project);
    } else {
        q.push_within_role(access, project, Role::Operator);
    }
}

/// The run that ended, as the outbox row for each subscribed channel. Called in the transaction
/// that ends the run, so that a run that ended has its messages queued and one that did not has
/// none. A run the access may not end queues nothing, as if nobody subscribed.
pub async fn enqueue(c: &impl Conn, access: &Access, run_id: i64, state: &str) -> Result<()> {
    let Some(outcome) = Outcome::parse(state) else {
        return Ok(());
    };
    let mut q = Sql::new(
        "SELECT s.notify_channel_id AS channel_id, s.rule
         FROM runs r
           JOIN notify_subscriptions s ON s.project_id = r.project_id
           JOIN notify_channels c ON c.id = s.notify_channel_id
         WHERE r.id = ",
    )
    .bind(run_id)
    .text(" AND c.enabled = 1");
    run_ender(&mut q, access, "r.project_id");
    let subs: Vec<Subscription> = q.all(c).await?;
    if subs.is_empty() {
        return Ok(());
    }
    // The run before this one, of the same branch, tag or pull request. A cancelled run says
    // nothing about whether the code works.
    let previous = if outcome == Outcome::Success {
        let previous = Sql::new(
            "SELECT p.state FROM runs r JOIN runs p
               ON p.project_id = r.project_id AND p.kind = r.kind AND p.ref_name = r.ref_name
                  AND p.gate = r.gate AND p.pool = r.pool AND p.id < r.id
                  AND p.state IN ('success', 'failure', 'timed_out', 'lost')
             WHERE r.id = ",
        )
        .bind(run_id)
        .text(" ORDER BY p.id DESC LIMIT 1")
        .one::<Previous>(c)
        .await?
        .and_then(|row| Outcome::parse(&row.state));
        // Runs are compared by number, and two that overlap may end in either order. Once a
        // later run has passed, this one is not the first success after the failure.
        let later = Sql::new(
            "SELECT n.id FROM runs r JOIN runs n
               ON n.project_id = r.project_id AND n.kind = r.kind AND n.ref_name = r.ref_name
                  AND n.gate = r.gate AND n.pool = r.pool AND n.id > r.id AND n.state = 'success'
             WHERE r.id = ",
        )
        .bind(run_id)
        .text(" LIMIT 1")
        .scalar::<i64>(c)
        .await?
        .is_some();
        if later { None } else { previous }
    } else {
        None
    };
    let mut event = snapshot(c, run_id, outcome).await?;
    event.recovered = outcome == Outcome::Success && previous.is_some_and(Outcome::bad);
    let json = serde_json::to_string(&event).map_err(|e| DbErr::Json(e.to_string()))?;
    let time = crate::server::now();
    for sub in subs {
        if !Rule::parse(&sub.rule).is_some_and(|rule| rule.wants(outcome, previous)) {
            continue;
        }
        let waiting = Sql::new("SELECT COUNT(*) FROM notify_outbox WHERE notify_channel_id = ")
            .bind(sub.channel_id)
            .text(" AND state = 'pending'")
            .scalar::<i64>(c)
            .await?
            .unwrap_or(0);
        if waiting >= MAX_PENDING {
            // Counted, so that the channel's page can say so. Other channels are not affected.
            Sql::new("UPDATE notify_channels SET dropped = dropped + 1 WHERE id = ")
                .bind(sub.channel_id)
                .exec(c)
                .await?;
            tracing::warn!(
                run_id,
                channel = sub.channel_id,
                "channel queue is full, message dropped"
            );
            continue;
        }
        Sql::new(
            "INSERT OR IGNORE INTO notify_outbox
               (run_id, notify_channel_id, event, created_at, next_attempt_at)
             VALUES (",
        )
        .bind(run_id)
        .text(", ")
        .bind(sub.channel_id)
        .text(", ")
        .bind(json.as_str())
        .text(", ")
        .bind(time)
        .text(", 0)")
        .exec(c)
        .await?;
    }
    Ok(())
}

async fn snapshot(c: &impl Conn, run_id: i64, outcome: Outcome) -> Result<Event> {
    let run = Sql::new(
        "SELECT r.number, r.kind, r.ref_name, r.branch, r.sha, r.message, r.started_at, r.finished_at,
                p.name AS project, COALESCE(u.name, '') AS runner, r.job
         FROM runs r JOIN projects p ON p.id = r.project_id
           LEFT JOIN runners u ON u.id = r.runner_id
         WHERE r.id = ",
    )
    .bind(run_id)
    .one::<RunFacts>(c)
    .await?
    .ok_or_else(|| DbErr::RecordNotFound(format!("run {run_id}")))?;
    // A run that passed stopped at nothing, however a step beside it was marked. Of a run that
    // did not, the first step that ends it: a cancel or a lost runner always does, whatever
    // `on_failure` says (the runner never read it, having never decided the step's outcome);
    // a failure or a timeout only when its own step was not told to go unnoticed.
    let step = if outcome == Outcome::Success {
        None
    } else {
        Sql::new(
            "SELECT step_index, name, exit_code, state FROM steps
             WHERE run_id = ",
        )
        .bind(run_id)
        .text(
            " AND state IN ('failure', 'timed_out', 'lost', 'cancelled')
             ORDER BY step_index",
        )
        .all::<StepFacts>(c)
        .await?
        .into_iter()
        .find(|s| {
            matches!(s.state.as_str(), "cancelled" | "lost") || !ignored(&run.job, s.step_index)
        })
    };
    // From the server's own clock, and not for a run whose runner went silent: the time until
    // the server noticed says nothing about the build.
    let duration = match (run.started_at, run.finished_at) {
        (Some(from), Some(to)) if outcome != Outcome::Lost => Some((to - from).max(0)),
        _ => None,
    };
    Ok(Event {
        sample: false,
        run_id,
        number: run.number,
        outcome,
        recovered: false,
        project: clean(&run.project, 80),
        kind: run.kind,
        reference: clean(&run.ref_name, 100),
        branch: clean(&run.branch, 100),
        sha: run.sha.chars().take(12).collect(),
        subject: clean(&run.message, 140),
        duration_secs: duration,
        runner: clean(&run.runner, 64),
        step: step
            .as_ref()
            .map_or_else(String::new, |s| clean(&s.name, 80)),
        step_exit: step.and_then(|s| s.exit_code),
    })
}

// ---- Channels: the admin's ------------------------------------------------------------------

#[derive(FromQueryResult)]
struct ChannelColumns {
    kind: String,
    chat_hint: Option<String>,
    mail_host: Option<String>,
    mail_port: Option<i64>,
    mail_tls: Option<String>,
    mail_username: Option<String>,
    mail_from: Option<String>,
    mail_reply_to: String,
    mail_ca_pem: String,
    whatsapp_phone_number_id: Option<String>,
    whatsapp_template: Option<String>,
    whatsapp_language: Option<String>,
}

fn broken(what: &str) -> DbErr {
    DbErr::Custom(what.to_owned())
}

/// The settings of channel `id`, from its columns and its recipients. `None`: no such channel.
/// The table's CHECK keeps a row whole, so an error here means a database someone edited.
pub async fn load_config(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Config>> {
    access.require_admin()?;
    let Some(ch) = Sql::new(
        "SELECT kind, chat_hint, mail_host, mail_port, mail_tls, mail_username, mail_from,
                mail_reply_to, mail_ca_pem, whatsapp_phone_number_id, whatsapp_template,
                whatsapp_language
         FROM notify_channels WHERE id = ",
    )
    .bind(id)
    .one::<ChannelColumns>(c)
    .await?
    else {
        return Ok(None);
    };
    if ch.kind == "chat" {
        return Ok(Some(Config::Chat {
            hint: ch
                .chat_hint
                .ok_or_else(|| broken("a chat channel without its hint"))?,
        }));
    }
    let to = Sql::new("SELECT address FROM notify_channel_recipients WHERE notify_channel_id = ")
        .bind(id)
        .text(" ORDER BY position")
        .column::<String>(c)
        .await?;
    if ch.kind == "whatsapp" {
        let missing = || broken("a WhatsApp channel without its settings");
        return Ok(Some(Config::Whatsapp {
            phone_number_id: ch.whatsapp_phone_number_id.ok_or_else(missing)?,
            template: ch.whatsapp_template.ok_or_else(missing)?,
            language: ch.whatsapp_language.ok_or_else(missing)?,
            to,
        }));
    }
    let missing = || broken("a mail channel without its settings");
    Ok(Some(Config::Email {
        host: ch.mail_host.ok_or_else(missing)?,
        port: u16::try_from(ch.mail_port.ok_or_else(missing)?)
            .map_err(|_| broken("a mail channel with a port out of range"))?,
        tls: ch
            .mail_tls
            .as_deref()
            .and_then(Tls::parse)
            .ok_or_else(missing)?,
        username: ch.mail_username.ok_or_else(missing)?,
        from: ch.mail_from.ok_or_else(missing)?,
        reply_to: ch.mail_reply_to,
        to,
        ca_pem: ch.mail_ca_pem,
    }))
}

/// Writes `config` into the columns of channel `id` and replaces its recipients, in the
/// caller's transaction. The columns of the other kind are cleared in the same statement, which
/// is what the table's CHECK wants.
pub async fn store_config(c: &impl Conn, access: &Access, id: i64, config: &Config) -> Result<()> {
    access.require_admin()?;
    match config {
        Config::Chat { hint } => {
            Sql::new(
                "UPDATE notify_channels SET kind = 'chat', mail_host = NULL, mail_port = NULL,
                    mail_tls = NULL, mail_username = NULL, mail_from = NULL,
                    mail_reply_to = '', mail_ca_pem = '', whatsapp_phone_number_id = NULL,
                    whatsapp_template = NULL, whatsapp_language = NULL, chat_hint = ",
            )
            .bind(hint.as_str())
            .text(" WHERE id = ")
            .bind(id)
            .exec(c)
            .await?;
        }
        Config::Email {
            host,
            port,
            tls,
            username,
            from,
            reply_to,
            ca_pem,
            ..
        } => {
            Sql::new(
                "UPDATE notify_channels SET kind = 'email', chat_hint = NULL,
                    whatsapp_phone_number_id = NULL, whatsapp_template = NULL,
                    whatsapp_language = NULL, mail_host = ",
            )
            .bind(host.as_str())
            .text(", mail_port = ")
            .bind(i64::from(*port))
            .text(", mail_tls = ")
            .bind(tls.as_str())
            .text(", mail_username = ")
            .bind(username.as_str())
            .text(", mail_from = ")
            .bind(from.as_str())
            .text(", mail_reply_to = ")
            .bind(reply_to.as_str())
            .text(", mail_ca_pem = ")
            .bind(ca_pem.as_str())
            .text(" WHERE id = ")
            .bind(id)
            .exec(c)
            .await?;
        }
        Config::Whatsapp {
            phone_number_id,
            template,
            language,
            ..
        } => {
            Sql::new(
                "UPDATE notify_channels SET kind = 'whatsapp', chat_hint = NULL, mail_host = NULL,
                    mail_port = NULL, mail_tls = NULL, mail_username = NULL, mail_from = NULL,
                    mail_reply_to = '', mail_ca_pem = '', whatsapp_phone_number_id = ",
            )
            .bind(phone_number_id.as_str())
            .text(", whatsapp_template = ")
            .bind(template.as_str())
            .text(", whatsapp_language = ")
            .bind(language.as_str())
            .text(" WHERE id = ")
            .bind(id)
            .exec(c)
            .await?;
        }
    }
    Sql::new("DELETE FROM notify_channel_recipients WHERE notify_channel_id = ")
        .bind(id)
        .exec(c)
        .await?;
    if let Config::Email { to, .. } | Config::Whatsapp { to, .. } = config {
        for (position, address) in (0_i64..).zip(to) {
            Sql::new("INSERT INTO notify_channel_recipients (notify_channel_id, position, address) VALUES (")
                .bind(id)
                .text(", ")
                .bind(position)
                .text(", ")
                .bind(address.as_str())
                .text(")")
                .exec(c)
                .await?;
        }
    }
    Ok(())
}

/// A channel as the list page shows it, without its settings (`load_config`) or its grants.
#[derive(Clone, Debug)]
pub struct Channel {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub all_projects: bool,
    pub dropped: i64,
    /// Messages waiting, messages given up on, and the last reason, so that a broken channel
    /// shows itself.
    pub pending: i64,
    pub failed: i64,
    pub last_error: String,
}

#[derive(FromQueryResult)]
struct ChannelHead {
    id: i64,
    name: String,
    enabled: bool,
    all_projects: bool,
    dropped: i64,
}

#[derive(FromQueryResult)]
struct QueueStat {
    channel_id: i64,
    pending: i64,
    failed: i64,
    last_error: String,
}

/// Every channel, by name, with the state of its queue.
pub async fn channels(c: &impl Conn, access: &Access) -> Result<Vec<Channel>> {
    access.require_admin()?;
    let heads: Vec<ChannelHead> = Sql::new(
        "SELECT id, name, enabled, all_projects, dropped FROM notify_channels ORDER BY lower(name)",
    )
    .all(c)
    .await?;
    let queue: Vec<QueueStat> = Sql::new(
        "SELECT notify_channel_id AS channel_id,
                COALESCE(SUM(state = 'pending'), 0) AS pending,
                COALESCE(SUM(state = 'failed'), 0) AS failed,
                COALESCE((SELECT error FROM notify_outbox e
                          WHERE e.notify_channel_id = o.notify_channel_id AND e.error != ''
                          ORDER BY e.id DESC LIMIT 1), '') AS last_error
         FROM notify_outbox o GROUP BY notify_channel_id",
    )
    .all(c)
    .await?;
    Ok(heads
        .into_iter()
        .map(|h| {
            let q = queue.iter().find(|q| q.channel_id == h.id);
            Channel {
                id: h.id,
                name: h.name,
                enabled: h.enabled,
                all_projects: h.all_projects,
                dropped: h.dropped,
                pending: q.map_or(0, |q| q.pending),
                failed: q.map_or(0, |q| q.failed),
                last_error: q.map_or_else(String::new, |q| q.last_error.clone()),
            }
        })
        .collect())
}

/// A channel with its sealed secret, for the one who sends and the one who changes it. The
/// secret is sealed and never leaves the server, but it stays out of a log all the same.
#[derive(Clone)]
pub struct Sealed {
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub all_projects: bool,
    pub secret: Vec<u8>,
}

impl fmt::Debug for Sealed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sealed")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("secret", &"[sealed]")
            .finish_non_exhaustive()
    }
}

pub async fn channel(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Sealed>> {
    access.require_admin()?;
    let row = notify_channels::Entity::find_by_id(id).one(c.raw()).await?;
    Ok(row.map(|m| Sealed {
        name: m.name,
        kind: m.kind,
        enabled: m.enabled,
        all_projects: m.all_projects,
        secret: m.secret,
    }))
}

pub async fn channel_count(c: &impl Conn, access: &Access) -> Result<i64> {
    access.require_admin()?;
    Ok(Sql::new("SELECT COUNT(*) FROM notify_channels")
        .scalar::<i64>(c)
        .await?
        .unwrap_or(0))
}

/// Whether another channel has this name, whatever the case.
pub async fn name_taken(c: &impl Conn, access: &Access, name: &str, except: i64) -> Result<bool> {
    access.require_admin()?;
    Ok(
        Sql::new("SELECT id FROM notify_channels WHERE lower(name) = lower(")
            .bind(name)
            .text(") AND id != ")
            .bind(except)
            .scalar::<i64>(c)
            .await?
            .is_some(),
    )
}

/// The row of a new channel, an empty chat channel, for its id: the secret is sealed with the id
/// and the settings come with `store_config` in the same transaction. `None`: the name is taken.
pub async fn insert_channel(
    c: &impl Conn,
    access: &Access,
    name: &str,
    enabled: bool,
    all_projects: bool,
) -> Result<Option<i64>> {
    access.require_admin()?;
    Sql::new(
        "INSERT OR IGNORE INTO notify_channels (name, kind, enabled, all_projects, chat_hint, secret)
         VALUES (",
    )
    .bind(name)
    .text(", 'chat', ")
    .bind(enabled)
    .text(", ")
    .bind(all_projects)
    .text(", '', x'') RETURNING id")
    .scalar::<i64>(c)
    .await
}

pub async fn set_secret(c: &impl Conn, access: &Access, id: i64, sealed: Vec<u8>) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE notify_channels SET secret = ")
        .bind(sealed)
        .text(" WHERE id = ")
        .bind(id)
        .exec(c)
        .await?;
    Ok(())
}

/// A change of name, of whether it sends, of who may connect it. It starts counting what it
/// dropped from 0 again.
pub async fn update_channel(
    c: &impl Conn,
    access: &Access,
    id: i64,
    name: &str,
    enabled: bool,
    all_projects: bool,
) -> Result<()> {
    access.require_admin()?;
    Sql::new("UPDATE notify_channels SET dropped = 0, name = ")
        .bind(name)
        .text(", enabled = ")
        .bind(enabled)
        .text(", all_projects = ")
        .bind(all_projects)
        .text(" WHERE id = ")
        .bind(id)
        .exec(c)
        .await?;
    Ok(())
}

#[derive(FromQueryResult)]
pub struct Removed {
    pub kind: String,
    pub name: String,
}

/// Deletes the channel; its recipients, grants, subscriptions and queue go with it.
pub async fn delete_channel(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Removed>> {
    access.require_admin()?;
    Sql::new("DELETE FROM notify_channels WHERE id = ")
        .bind(id)
        .text(" RETURNING name, kind")
        .one::<Removed>(c)
        .await
}

// ---- Grants and subscriptions: the projects' ------------------------------------------------

/// A project and a channel it is tied to.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Link {
    pub channel_id: i64,
    pub project_id: i64,
}

/// Which projects may connect which channel (of `channel` alone, when given), by project, of the
/// projects the access sees.
pub async fn grants(c: &impl Conn, access: &Access, channel: Option<i64>) -> Result<Vec<Link>> {
    let mut q = Sql::new(
        "SELECT notify_channel_id AS channel_id, project_id FROM notify_channel_projects WHERE 1 = 1",
    );
    if let Some(channel) = channel {
        q.push(" AND notify_channel_id = ").push_bind(channel);
    }
    q.push_within(access, "project_id");
    q.push(" ORDER BY project_id");
    q.all(c).await
}

/// Which projects report to which channel, of the projects the access sees.
pub async fn subscribed(c: &impl Conn, access: &Access) -> Result<Vec<Link>> {
    let mut q = Sql::new(
        "SELECT notify_channel_id AS channel_id, project_id FROM notify_subscriptions WHERE 1 = 1",
    );
    q.push_within(access, "project_id");
    q.all(c).await
}

/// Replaces the projects that may connect the channel. Only projects the access administers are
/// touched, and only projects that exist are added.
pub async fn set_grants(c: &impl Conn, access: &Access, channel: i64, ids: &[i64]) -> Result<()> {
    let mut q =
        Sql::new("DELETE FROM notify_channel_projects WHERE notify_channel_id = ").bind(channel);
    q.push_within_role(access, "project_id", Role::Admin);
    q.exec(c).await?;
    for id in ids {
        let mut q =
            Sql::new("INSERT INTO notify_channel_projects (notify_channel_id, project_id) SELECT ")
                .bind(channel)
                .text(", p.id FROM projects p WHERE p.id = ")
                .bind(*id);
        q.push_within_role(access, "p.id", Role::Admin);
        q.exec(c).await?;
    }
    Ok(())
}

/// A project that may no longer use the channel stops using it: its commit text does not keep
/// going to people the admin has not chosen for it. How many subscriptions went.
pub async fn drop_ungranted(c: &impl Conn, access: &Access, channel: i64) -> Result<u64> {
    let mut q = Sql::new("DELETE FROM notify_subscriptions WHERE notify_channel_id = ")
        .bind(channel)
        .text(
            " AND project_id NOT IN (SELECT project_id FROM notify_channel_projects
                                      WHERE notify_channel_id = ",
        )
        .bind(channel)
        .text(")");
    q.push_within_role(access, "project_id", Role::Admin);
    q.exec(c).await
}

/// A channel as a project sees it.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Choice {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    /// `all`, `failures`, `recovery`, or none.
    pub rule: Option<String>,
}

/// ` AND` the project `project` is one the access sees (with at least `min`): for a statement
/// that has a project id as a value, not as a column.
fn project_is_open(q: &mut Sql, access: &Access, project: i64, min: Option<Role>) {
    q.push(" AND EXISTS (SELECT 1 FROM projects v WHERE v.id = ")
        .push_bind(project);
    match min {
        Some(min) => q.push_within_role(access, "v.id", min),
        None => q.push_within(access, "v.id"),
    };
    q.push(")");
}

/// The channels project `project` may use, and what it uses of them: all of them for an admin,
/// for anyone else those that are open to every project or to this one. A project the access
/// does not see has none.
pub async fn project_channels(c: &impl Conn, access: &Access, project: i64) -> Result<Vec<Choice>> {
    let mut q = Sql::new(
        "SELECT c.id, c.name, c.kind, c.enabled, s.rule
         FROM notify_channels c
           LEFT JOIN notify_subscriptions s ON s.notify_channel_id = c.id AND s.project_id = ",
    )
    .bind(project)
    .text(" WHERE (")
    .bind(access.is_admin())
    .text(
        " OR c.all_projects = 1
           OR EXISTS (SELECT 1 FROM notify_channel_projects a
                      WHERE a.notify_channel_id = c.id AND a.project_id = ",
    )
    .bind(project)
    .text("))");
    project_is_open(&mut q, access, project, None);
    q.push(" ORDER BY lower(c.name)");
    q.all(c).await
}

/// What `set_subscription` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subscribed {
    /// No such channel, or one this project may not use: the same answer.
    NoChannel,
    /// It already was so.
    Unchanged,
    /// The project now reports to the channel (by this name) with this rule.
    Set(String, Rule),
    /// The project no longer does.
    Removed(String),
}

/// A maintainer's choice for project `project`: report to the channel with `rule`, or (`None`)
/// stop. The project must be one the access maintains, and the channel one it may use.
pub async fn set_subscription(
    c: &impl Conn,
    access: &Access,
    project: i64,
    channel: i64,
    rule: Option<Rule>,
) -> Result<Subscribed> {
    let mut q = Sql::new("SELECT c.name FROM notify_channels c WHERE c.id = ")
        .bind(channel)
        .text(" AND (")
        .bind(access.is_admin())
        .text(
            " OR c.all_projects = 1
               OR EXISTS (SELECT 1 FROM notify_channel_projects a
                          WHERE a.notify_channel_id = c.id AND a.project_id = ",
        )
        .bind(project)
        .text("))");
    project_is_open(&mut q, access, project, Some(Role::Maintainer));
    let Some(name) = q.scalar::<String>(c).await? else {
        return Ok(Subscribed::NoChannel);
    };
    let old = Sql::new("SELECT rule FROM notify_subscriptions WHERE project_id = ")
        .bind(project)
        .text(" AND notify_channel_id = ")
        .bind(channel)
        .scalar::<String>(c)
        .await?;
    if old.as_deref() == rule.map(Rule::as_str) {
        return Ok(Subscribed::Unchanged);
    }
    if let Some(rule) = rule {
        Sql::new("INSERT INTO notify_subscriptions (project_id, notify_channel_id, rule) VALUES (")
            .bind(project)
            .text(", ")
            .bind(channel)
            .text(", ")
            .bind(rule.as_str())
            .text(
                ") ON CONFLICT (project_id, notify_channel_id) DO UPDATE SET rule = excluded.rule",
            )
            .exec(c)
            .await?;
        Ok(Subscribed::Set(name, rule))
    } else {
        Sql::new("DELETE FROM notify_subscriptions WHERE project_id = ")
            .bind(project)
            .text(" AND notify_channel_id = ")
            .bind(channel)
            .exec(c)
            .await?;
        Ok(Subscribed::Removed(name))
    }
}

// ---- The outbox: the notifier's -------------------------------------------------------------

/// Drops sent and failed messages older than `before`.
pub async fn prune_outbox(c: &impl Conn, access: &Access, before: i64) -> Result<u64> {
    access.require_admin()?;
    let done = notify_outbox::Entity::delete_many()
        .filter(notify_outbox::Column::State.ne("pending"))
        .filter(notify_outbox::Column::CreatedAt.lt(before))
        .exec(c.raw())
        .await?;
    Ok(done.rows_affected)
}

/// The channels that have a message due at `now`.
pub async fn due_channels(c: &impl Conn, access: &Access, now: i64) -> Result<Vec<i64>> {
    access.require_admin()?;
    Sql::new("SELECT DISTINCT notify_channel_id FROM notify_outbox WHERE state = 'pending' AND next_attempt_at <= ")
        .bind(now)
        .column::<i64>(c)
        .await
}

/// A message to send.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Due {
    pub id: i64,
    pub event: String,
    pub attempts: i64,
}

/// The oldest message of the channel that is due at `now`.
pub async fn next_due(
    c: &impl Conn,
    access: &Access,
    channel: i64,
    now: i64,
) -> Result<Option<Due>> {
    access.require_admin()?;
    Sql::new("SELECT id, event, attempts FROM notify_outbox WHERE notify_channel_id = ")
        .bind(channel)
        .text(" AND state = 'pending' AND next_attempt_at <= ")
        .bind(now)
        .text(" ORDER BY id LIMIT 1")
        .one::<Due>(c)
        .await
}

/// How a send went, after `tries` tries.
#[derive(Clone, Copy, Debug)]
pub enum Attempt<'a> {
    Sent {
        tries: i64,
    },
    /// Try again at `next`; `why` is shown on the channel's page.
    Retry {
        tries: i64,
        next: i64,
        why: &'a str,
    },
    Failed {
        tries: i64,
        why: &'a str,
    },
}

pub async fn record_attempt(
    c: &impl Conn,
    access: &Access,
    id: i64,
    attempt: Attempt<'_>,
) -> Result<()> {
    access.require_admin()?;
    match attempt {
        Attempt::Sent { tries } => {
            Sql::new("UPDATE notify_outbox SET state = 'sent', error = '', attempts = ")
                .bind(tries)
                .text(" WHERE id = ")
                .bind(id)
                .exec(c)
                .await?;
        }
        Attempt::Retry { tries, next, why } => {
            Sql::new("UPDATE notify_outbox SET attempts = ")
                .bind(tries)
                .text(", next_attempt_at = ")
                .bind(next)
                .text(", error = ")
                .bind(why)
                .text(" WHERE id = ")
                .bind(id)
                .exec(c)
                .await?;
        }
        Attempt::Failed { tries, why } => {
            Sql::new("UPDATE notify_outbox SET state = 'failed', attempts = ")
                .bind(tries)
                .text(", error = ")
                .bind(why)
                .text(" WHERE id = ")
                .bind(id)
                .exec(c)
                .await?;
        }
    }
    Ok(())
}

/// Who message `id` was already sent to (the SHA-256 of each phone number), for a channel that
/// sends one message per recipient: a retry sends only to the others.
pub async fn delivered_to(c: &impl Conn, access: &Access, id: i64) -> Result<Vec<String>> {
    access.require_admin()?;
    Sql::new("SELECT recipient_hash FROM notify_outbox_deliveries WHERE notify_outbox_id = ")
        .bind(id)
        .column::<String>(c)
        .await
}

/// Message `id` was sent to the recipient with this hash. Written as soon as that one is sent, so
/// that a crash or a later failure does not send it again.
pub async fn mark_delivered(
    c: &impl Conn,
    access: &Access,
    id: i64,
    recipient: &str,
) -> Result<()> {
    access.require_admin()?;
    Sql::new("INSERT OR IGNORE INTO notify_outbox_deliveries (notify_outbox_id, recipient_hash) VALUES (")
        .bind(id)
        .text(", ")
        .bind(recipient)
        .text(")")
        .exec(c)
        .await?;
    Ok(())
}

#[cfg(test)]
mod ignored_tests {
    use super::ignored;

    fn job(on_failure: &[&str]) -> String {
        let steps: Vec<_> = on_failure
            .iter()
            .map(|f| {
                format!(
                    r#"{{"image":"x","script":"x","timeout_secs":null,"on_failure":"{f}","uses":"","with":{{}},"headers":{{}}}}"#
                )
            })
            .collect();
        format!(
            r#"{{"run_id":1,"project_id":1,"repo_url":"","commit":"","depth":0,"clone_token":"",
                "cache":[],"env":[],"steps":[{}]}}"#,
            steps.join(",")
        )
    }

    #[test]
    fn a_step_is_ignored_only_when_its_own_entry_says_so() {
        let j = job(&["", "ignore", "continue"]);
        assert!(!ignored(&j, 0), "the checkout, index 0, is never ignored");
        assert!(!ignored(&j, 1));
        assert!(ignored(&j, 2));
        assert!(!ignored(&j, 3));
        assert!(!ignored(&j, 99), "past the end: not ignored");
        assert!(!ignored("not json", 1));
    }
}
