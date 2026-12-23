//! The audit log and the event log.
//!
//! **Audit log:** who changed what. Append-only, hash-chained, admin-only, kept until an admin
//! sets a retention. A change and its entry are written in one transaction, with the before
//! and after of each field in `audit_changes`. **Event log:** what happened in the system, as
//! transitions. Prunable, visible to admins and, for their own projects, to members.
//!
//! Every mutating route writes one entry through [`change`] (or [`record`], below) and one
//! line in the table of routes in `tests.rs` says which. How to add one:
//!
//! ```ignore
//! let tx = app.store.begin().await?;
//! let old = /* SELECT the fields as they are, inside the transaction */;
//! let mut changes = audit::Changes::default();
//! changes.text("name", Some(&old.name), form.name.as_deref());
//! changes.bool("disabled", Some(old.disabled), Some(disabled));
//! /* the UPDATE */
//! audit::change(
//!     &tx,
//!     audit::Entry::new("user.disabled", audit::Actor::user(&by))
//!         .target(audit::Subject::user(id, &old.username))
//!         .changes(changes),
//! ).await?;
//! tx.commit().await?;
//! ```
//!
//! Secrets are never given to it: [`Changes::secret`] records that a field changed and
//! nothing else. All SQL of both logs is in `db::audit`.

pub mod api;
pub(crate) mod chain;
pub mod events;
mod maintain;
mod prepare;
pub mod redact;
pub mod registry;
pub mod types;

#[cfg(test)]
mod tests;

use super::auth::{Caller, Role};
use super::db::audit::{Atomic, names, write};
use super::db::{self, Access};
use super::now;
use types::{ActorKind, ErrorKind, Outcome, TargetKind, ValueType, Via};

// ---- The request an entry belongs to.

/// What is known of the request being served, whatever deep the entry is written. Set once
/// at the edge (`mod.rs::guard`), read by every entry and event written under it.
#[derive(Clone, Debug, Default)]
pub struct Req {
    pub id: String,
    pub address: Option<String>,
    pub user_agent: String,
}

tokio::task_local! {
    static REQ: Req;
}

/// The request this task is serving, or an empty one in a background task.
pub fn current() -> Req {
    REQ.try_with(Clone::clone).unwrap_or_default()
}

/// Runs `work` as part of `req`.
pub async fn scoped<F: Future>(req: Req, work: F) -> F::Output {
    REQ.scope(req, work).await
}

/// `tokio::spawn`, for work that must outlive a client that hangs up and still belongs to
/// its request.
pub fn spawn<F>(work: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(REQ.scope(current(), work))
}

/// A short random id, for `x-request-id` and the log line of the request.
pub fn new_request_id() -> String {
    let mut bytes = [0u8; 8];
    if aws_lc_rs::rand::fill(&mut bytes).is_err() {
        return "0000000000000000".to_owned();
    }
    crate::hash::hex(&bytes)
}

// ---- Who, to what, what changed.

#[derive(Clone, Debug)]
pub struct Actor {
    pub kind: ActorKind,
    pub id: Option<i64>,
    pub name: String,
    pub role: &'static str,
    pub is_admin: bool,
    pub via: Via,
    pub credential_id: Option<i64>,
}

pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::Viewer => "viewer",
        Role::Operator => "operator",
        Role::Maintainer => "maintainer",
        Role::Admin => "admin",
    }
}

impl Actor {
    /// A signed-in user, by the way the request proved who it is (`Caller::via`).
    pub fn user(by: &Caller) -> Self {
        // A request made with an API token says so: the entry names the token, never its secret.
        let (via, credential_id) = match &by.via {
            super::tokens::Via::Token(token) => (Via::ApiToken, Some(token.id)),
            super::tokens::Via::Session => (Via::Session, None),
        };
        Actor {
            kind: ActorKind::User,
            id: Some(by.id),
            name: by.username.clone(),
            role: if by.admin { "admin" } else { "member" },
            is_admin: by.admin,
            via,
            credential_id,
        }
    }

    /// A user who has just signed in: no `Caller` exists yet.
    pub fn signed_in(id: i64, name: &str, is_admin: bool) -> Self {
        Actor {
            kind: ActorKind::User,
            id: Some(id),
            name: name.to_owned(),
            role: if is_admin { "admin" } else { "member" },
            is_admin,
            via: Via::Session,
            credential_id: None,
        }
    }

    /// The same, acting in a project, where they hold `role`.
    pub fn user_in(by: &Caller, role: Role) -> Self {
        Actor {
            role: role_name(role),
            ..Actor::user(by)
        }
    }

    pub fn runner(id: i64, name: &str) -> Self {
        Actor {
            kind: ActorKind::Runner,
            id: Some(id),
            name: name.to_owned(),
            role: "",
            is_admin: false,
            via: Via::Runner,
            credential_id: None,
        }
    }

    pub fn system() -> Self {
        Actor {
            kind: ActorKind::System,
            id: None,
            name: String::new(),
            role: "",
            is_admin: false,
            via: Via::System,
            credential_id: None,
        }
    }

    /// Nobody is signed in: a failed login, the first setup.
    pub fn anonymous() -> Self {
        Actor {
            kind: ActorKind::Anonymous,
            id: None,
            name: String::new(),
            role: "",
            is_admin: false,
            via: Via::None,
            credential_id: None,
        }
    }
}

/// What an action was done to, by the name it had.
#[derive(Clone, Debug)]
pub struct Subject {
    pub kind: TargetKind,
    pub id: Option<i64>,
    pub name: String,
}

impl Subject {
    pub fn new(kind: TargetKind, id: Option<i64>, name: &str) -> Self {
        Subject {
            kind,
            id,
            name: name.to_owned(),
        }
    }
    pub fn user(id: i64, name: &str) -> Self {
        Self::new(TargetKind::User, Some(id), name)
    }
    pub fn project(id: i64, name: &str) -> Self {
        Self::new(TargetKind::Project, Some(id), name)
    }
    pub fn runner(id: i64, name: &str) -> Self {
        Self::new(TargetKind::Runner, Some(id), name)
    }
    /// A run is named by its number in its project.
    pub fn run(id: i64, number: i64) -> Self {
        Self::new(TargetKind::Run, Some(id), &format!("#{number}"))
    }
}

/// One changed field: its name, how it is shown, and what it was and became. `None` is
/// "there was none", as at creation, and "there is none", as at removal.
#[derive(Clone, Debug)]
pub struct Change {
    pub field: String,
    pub value_type: ValueType,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// The changes of one entry. Each method adds a field only if its value differs, so that a
/// save that changes nothing leaves nothing to record.
#[derive(Clone, Debug, Default)]
pub struct Changes(pub Vec<Change>);

impl Changes {
    fn push(
        &mut self,
        field: &str,
        value_type: ValueType,
        before: Option<String>,
        after: Option<String>,
    ) -> &mut Self {
        if before != after {
            self.0.push(Change {
                field: field.to_owned(),
                value_type,
                before,
                after,
            });
        }
        self
    }

    pub fn text(&mut self, field: &str, before: Option<&str>, after: Option<&str>) -> &mut Self {
        self.push(
            field,
            ValueType::Text,
            before.map(str::to_owned),
            after.map(str::to_owned),
        )
    }

    /// A long text, a pipeline: never recorded whole, since people paste credentials into
    /// scripts and the log keeps what it is given for ever. It is recorded as the SHA-256 of
    /// each side (`{field}_sha256`) and a line diff in which what looks like a secret is
    /// hidden (`{field}`, kept to 8 KiB).
    pub fn long_text(
        &mut self,
        field: &str,
        before: Option<&str>,
        after: Option<&str>,
    ) -> &mut Self {
        if before == after {
            return self;
        }
        self.push(
            field,
            ValueType::Diff,
            None,
            Some(redact::line_diff(before.unwrap_or(""), after.unwrap_or(""))),
        );
        let hash = |t: Option<&str>| t.map(|t| crate::hash::sha256_hex(t.as_bytes()));
        self.push(
            &format!("{field}_sha256"),
            ValueType::Text,
            hash(before),
            hash(after),
        )
    }

    pub fn role(&mut self, field: &str, before: Option<&str>, after: Option<&str>) -> &mut Self {
        self.push(
            field,
            ValueType::Role,
            before.map(str::to_owned),
            after.map(str::to_owned),
        )
    }

    pub fn bool(&mut self, field: &str, before: Option<bool>, after: Option<bool>) -> &mut Self {
        self.push(
            field,
            ValueType::Bool,
            before.map(|b| b.to_string()),
            after.map(|b| b.to_string()),
        )
    }

    pub fn number(&mut self, field: &str, before: Option<i64>, after: Option<i64>) -> &mut Self {
        self.push(
            field,
            ValueType::Number,
            before.map(|n| n.to_string()),
            after.map(|n| n.to_string()),
        )
    }

    /// A list of short items, kept one to a line. Order is not a change.
    pub fn list(
        &mut self,
        field: &str,
        before: Option<&[String]>,
        after: Option<&[String]>,
    ) -> &mut Self {
        let join = |items: &[String]| {
            let mut sorted: Vec<&str> = items.iter().map(String::as_str).collect();
            sorted.sort_unstable();
            sorted.join("\n")
        };
        self.push(field, ValueType::List, before.map(join), after.map(join))
    }

    /// A comma-separated list, as labels are kept in the database.
    pub fn csv(&mut self, field: &str, before: Option<&str>, after: Option<&str>) -> &mut Self {
        let items = |s: &str| -> Vec<String> {
            s.split(',')
                .filter(|i| !i.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let (b, a) = (before.map(items), after.map(items));
        self.list(field, b.as_deref(), a.as_deref())
    }

    /// A secret changed. Neither value is given, so neither can be stored.
    pub fn secret(&mut self, field: &str) -> &mut Self {
        self.0.push(Change {
            field: field.to_owned(),
            value_type: ValueType::Secret,
            before: None,
            after: None,
        });
        self
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One entry of the audit log, before it is written.
#[derive(Clone, Debug)]
pub struct Entry {
    pub action: String,
    pub actor: Actor,
    pub target: Option<Subject>,
    pub project: Option<(i64, String)>,
    pub outcome: Outcome,
    pub error_kind: ErrorKind,
    pub note: String,
    pub changes: Changes,
    pub req: Req,
}

impl Entry {
    pub fn new(action: &str, actor: Actor) -> Self {
        Entry {
            action: registry::canonical(action).to_owned(),
            actor,
            target: None,
            project: None,
            outcome: Outcome::Success,
            error_kind: ErrorKind::None,
            note: String::new(),
            changes: Changes::default(),
            req: current(),
        }
    }
    pub fn target(mut self, target: Subject) -> Self {
        self.target = Some(target);
        self
    }
    pub fn project(mut self, id: i64, name: &str) -> Self {
        self.project = Some((id, name.to_owned()));
        self
    }
    pub fn outcome(mut self, outcome: Outcome, kind: ErrorKind) -> Self {
        self.outcome = outcome;
        self.error_kind = kind;
        self
    }
    pub fn note(mut self, note: &str) -> Self {
        self.note = note.chars().take(500).collect();
        self
    }
    pub fn changes(mut self, changes: Changes) -> Self {
        self.changes = changes;
        self
    }
}

/// Writes the entry and its changes, chained to the one before. Call it inside the
/// transaction of the change, so that both happen or neither. `None`, and nothing written,
/// if the action is one that records changes and there were none.
pub async fn change(db: &impl Atomic, entry: Entry) -> db::Result<Option<i64>> {
    let needs =
        registry::find(types::Stream::Audit, &entry.action).is_some_and(|d| d.needs_changes);
    if needs && entry.changes.is_empty() {
        return Ok(None);
    }
    insert_in(db, entry, now()).await.map(Some)
}

/// The same, with the time of the entry given: for the tests that need a log with a past.
#[cfg(test)]
pub async fn insert_at(db: &impl Atomic, entry: Entry, created_at: i64) -> db::Result<i64> {
    insert_in(db, entry, created_at).await
}

async fn insert_in(db: &impl Atomic, entry: Entry, created_at: i64) -> db::Result<i64> {
    let (stored, changes) = prepare::entry(&entry, created_at);
    let id = write::insert_entry(db, &stored, &changes).await?;
    // The same fact, on stdout, for a shipper. Names and ids, never a value.
    tracing::info!(
        audit = %stored.action,
        outcome = %stored.outcome,
        actor = %stored.actor_name,
        actor_id = stored.actor_id,
        target_kind = stored.target_kind.as_deref(),
        target_id = stored.target_id,
        project_id = stored.project_id,
        request_id = %stored.request_id,
        entry = id,
    );
    Ok(id)
}

// ---- The first interface, kept as it was.

/// What an action was done to. The first, thin way of saying so: [`record`] takes it, and the
/// routes that have no before and after to show (sign-ins, token use, webhook deliveries) still
/// call it. [`Entry`] and [`change`] are for a change of something.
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

/// A runner's own changes are written through [`change`]; this is for a test of the old way.
#[cfg(test)]
pub fn runner(id: i64) -> Target {
    Target {
        runner: Some(id),
        ..Target::default()
    }
}

/// Call inside the transaction of the change, so that both happen or neither. It writes an
/// entry without a before and after: `detail` goes into the entry as a note. For an entry
/// that says what changed, use [`change`].
pub async fn record(
    db: &impl Atomic,
    actor: Option<(i64, &str)>,
    action: &str,
    target: Target,
    detail: &str,
) -> db::Result<()> {
    let actor = match actor {
        Some((id, name)) => {
            let admin = names::user_is_admin(db, id).await?;
            Actor {
                kind: ActorKind::User,
                id: Some(id),
                name: name.to_owned(),
                role: if admin { "admin" } else { "member" },
                is_admin: admin,
                via: Via::Session,
                credential_id: None,
            }
        }
        None => Actor::anonymous(),
    };
    let (subject, project) = resolve_target(db, target).await?;
    let mut entry = Entry::new(action, actor).note(detail);
    entry.target = subject;
    entry.project = project;
    if action.contains("failed") {
        entry.outcome = Outcome::Failed;
    } else if action.contains("denied") {
        entry.outcome = Outcome::Denied;
    }
    insert_in(db, entry, now()).await?;
    Ok(())
}

/// What a caller of the first interface pointed at, with the names it has now.
async fn resolve_target(
    db: &impl Atomic,
    target: Target,
) -> db::Result<(Option<Subject>, Option<(i64, String)>)> {
    let system = Access::system();
    let project = match target.project {
        Some(id) => Some((
            id,
            names::name_of(db, &system, TargetKind::Project, id).await?,
        )),
        None => None,
    };
    let subject = if let Some(id) = target.runner {
        let name = names::name_of(db, &system, TargetKind::Runner, id).await?;
        Some(Subject::runner(id, &name))
    } else if let Some(id) = target.user {
        let name = names::name_of(db, &system, TargetKind::User, id).await?;
        Some(Subject::user(id, &name))
    } else {
        project
            .as_ref()
            .map(|(id, name)| Subject::project(*id, name))
    };
    Ok((subject, project))
}

pub fn by(user: &Caller) -> Option<(i64, &str)> {
    Some((user.id, &user.username))
}
