//! Reading the two logs. Lists are keyset-paged by `(created_at, id)`: a page asks for what
//! comes after the last row of the one before, so rows added meanwhile move nothing.
//!
//! The audit log is for admins (`require_admin`). The event log is too, as a whole
//! ([`Scope::All`]); [`Scope::Project`] is what a member of that project may read, and the
//! access rule is part of the statement, so that no filter can reach another project's events.

use super::{EventRow, Stored, StoredChange};
use crate::server::audit::types::{ActorKind, Category, ErrorKind, Outcome, TargetKind, Via};
use crate::server::auth::Role;
use crate::server::db::{Access, Conn, Result, Sql};
use sea_orm::FromQueryResult;
use serde::Serialize;
use std::collections::HashMap;

/// A page ends here, and the next one starts after it.
pub type Cursor = (i64, i64);

/// What a reader may see of the events: all of them (admins), or one project's. The scope is
/// part of every statement: a query for a project's events cannot return another's, whatever
/// else it asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    Project(i64),
}

/// The fields a list may be narrowed by. Each is `AND`ed.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub category: Option<Category>,
    pub outcome: Option<Outcome>,
    pub action: Option<String>,
    pub actor: Option<(ActorKind, Option<i64>)>,
    pub target: Option<(TargetKind, i64)>,
    pub project: Option<i64>,
    pub error_kind: Option<ErrorKind>,
    pub via: Option<Via>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub q: Option<String>,
    /// Only what is newer than this id.
    pub newer_than: Option<i64>,
}

impl Filter {
    /// Nothing narrows it: it reaches every entry.
    pub fn is_empty(&self) -> bool {
        self.category.is_none()
            && self.outcome.is_none()
            && self.action.is_none()
            && self.actor.is_none()
            && self.target.is_none()
            && self.project.is_none()
            && self.error_kind.is_none()
            && self.via.is_none()
            && self.from.is_none()
            && self.to.is_none()
            && self.q.as_deref().is_none_or(str::is_empty)
            && self.newer_than.is_none()
    }
}

/// Most terms of a search, and longest one: a search is not a program.
const TERMS: usize = 6;
const TERM_LEN: usize = 64;

fn terms(q: &str) -> Vec<String> {
    q.split_whitespace()
        .take(TERMS)
        .map(|t| t.chars().take(TERM_LEN).collect::<String>().to_lowercase())
        .collect()
}

/// The filter, as `AND` clauses. `audit`: the columns only the audit log has.
fn narrow(q: &mut Sql, f: &Filter, audit: bool) {
    if let Some(c) = f.category {
        q.push(" AND category = ").push_bind(c.as_str());
    }
    if let Some(a) = &f.action {
        q.push(" AND action = ").push_bind(a.as_str());
    }
    if let Some((kind, id)) = f.actor {
        match id {
            Some(id) => q
                .push(" AND actor_kind = ")
                .push_bind(kind.as_str())
                .push(" AND actor_id = ")
                .push_bind(id),
            None => q.push(" AND actor_kind = ").push_bind(kind.as_str()),
        };
    }
    if let Some((kind, id)) = f.target {
        q.push(" AND target_kind = ")
            .push_bind(kind.as_str())
            .push(" AND target_id = ")
            .push_bind(id);
    }
    if let Some(p) = f.project {
        q.push(" AND project_id = ").push_bind(p);
    }
    if audit {
        if let Some(o) = f.outcome {
            q.push(" AND outcome = ").push_bind(o.as_str());
        }
        if let Some(e) = f.error_kind {
            q.push(" AND error_kind = ").push_bind(e.as_str());
        }
        if let Some(v) = f.via {
            q.push(" AND via = ").push_bind(v.as_str());
        }
    }
    if let Some(from) = f.from {
        q.push(" AND created_at >= ").push_bind(from);
    }
    if let Some(to) = f.to {
        q.push(" AND created_at < ").push_bind(to);
    }
    if let Some(id) = f.newer_than {
        q.push(" AND id > ").push_bind(id);
    }
    for term in f.q.as_deref().map(terms).unwrap_or_default() {
        // `instr`, not `LIKE`: nothing in a term means anything to the database.
        if audit {
            q.push(
                " AND instr(lower(actor_name || ' ' || target_name || ' ' || project_name || ' ' \
                 || replace(replace(action, '_', ' '), '.', ' ') || ' ' || note || ' ' \
                 || COALESCE(client_address, '') || ' ' || outcome), ",
            );
        } else {
            q.push(
                " AND instr(lower(actor_name || ' ' || target_name || ' ' || project_name || ' ' \
                 || replace(replace(action, '_', ' '), '.', ' ') || ' ' || value || ' ' \
                 || COALESCE(client_address, '')), ",
            );
        }
        q.push_bind(term).push(") > 0");
    }
}

/// Which way a list runs: newest first, or oldest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Newest,
    Oldest,
}

/// Where in the list a page starts.
#[derive(Clone, Copy, Debug)]
pub enum Seek {
    /// The first page, or, with an offset, a page counted from the first.
    Start,
    /// The rows that come after this one, in the order shown.
    After(Cursor),
    /// The rows that come before this one, in the order shown.
    Before(Cursor),
}

/// A page: how it is ordered, where it starts, how long it is, and how far into the list.
/// An offset counts rows from the start, and is bounded by whoever asks.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub sort: Sort,
    pub seek: Seek,
    pub limit: i64,
    pub offset: i64,
}

impl Window {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn first(limit: i64) -> Self {
        Window {
            sort: Sort::Newest,
            seek: Seek::Start,
            limit,
            offset: 0,
        }
    }
}

/// The page the window asks for, as it is shown, with whether there is more before and after
/// it. The statement asks for one row more than the page, to know.
pub struct Slice<T> {
    pub rows: Vec<T>,
    pub more_after: bool,
    pub more_before: bool,
}

/// The `WHERE` of the seek and the order of the statement. `true`: the rows come in the
/// opposite order to the one shown, and are turned round afterwards.
fn windowed(q: &mut Sql, w: &Window) -> bool {
    let (clause, cursor, backwards) = match (w.sort, w.seek) {
        (Sort::Newest, Seek::After(c)) => (Some(" AND (created_at, id) < ("), Some(c), false),
        (Sort::Newest, Seek::Before(c)) => (Some(" AND (created_at, id) > ("), Some(c), true),
        (Sort::Oldest, Seek::After(c)) => (Some(" AND (created_at, id) > ("), Some(c), false),
        (Sort::Oldest, Seek::Before(c)) => (Some(" AND (created_at, id) < ("), Some(c), true),
        (_, Seek::Start) => (None, None, false),
    };
    if let (Some(clause), Some((at, id))) = (clause, cursor) {
        q.push(clause)
            .push_bind(at)
            .push(", ")
            .push_bind(id)
            .push(")");
    }
    let newest_first = (w.sort == Sort::Newest) != backwards;
    q.push(if newest_first {
        " ORDER BY created_at DESC, id DESC LIMIT "
    } else {
        " ORDER BY created_at ASC, id ASC LIMIT "
    })
    .push_bind(w.limit + 1)
    .push(" OFFSET ")
    .push_bind(w.offset);
    backwards
}

fn sliced<T>(mut rows: Vec<T>, w: &Window, backwards: bool) -> Slice<T> {
    let limit = usize::try_from(w.limit).unwrap_or(0);
    let extra = rows.len() > limit;
    rows.truncate(limit);
    if backwards {
        rows.reverse();
    }
    // Rows that were read from the other side of the cursor are the ones before the page.
    if backwards {
        Slice {
            rows,
            more_after: true,
            more_before: extra,
        }
    } else {
        Slice {
            rows,
            more_after: extra,
            more_before: w.offset > 0 || matches!(w.seek, Seek::After(_)),
        }
    }
}

// ---- The audit log (admins).

fn audit_page_query(f: &Filter, w: &Window) -> (Sql, bool) {
    let mut q = Sql::new("SELECT * FROM audit_entries WHERE 1 = 1");
    narrow(&mut q, f, true);
    let backwards = windowed(&mut q, w);
    (q, backwards)
}

pub async fn audit_page(
    c: &impl Conn,
    access: &Access,
    f: &Filter,
    w: &Window,
) -> Result<Slice<Stored>> {
    access.require_admin()?;
    let (q, backwards) = audit_page_query(f, w);
    Ok(sliced(q.all(c).await?, w, backwards))
}

/// Entries in ascending order from `after_id`, for an export.
pub async fn audit_export(
    c: &impl Conn,
    access: &Access,
    f: &Filter,
    after_id: i64,
    limit: i64,
) -> Result<Vec<Stored>> {
    access.require_admin()?;
    let mut q = Sql::new("SELECT * FROM audit_entries WHERE 1 = 1");
    narrow(&mut q, f, true);
    q.push(" AND id > ").push_bind(after_id);
    q.push(" ORDER BY id ASC LIMIT ").push_bind(limit);
    q.all(c).await
}

/// How many entries match the filter, up to `cap`.
pub async fn audit_count(c: &impl Conn, access: &Access, f: &Filter, cap: i64) -> Result<i64> {
    access.require_admin()?;
    let mut q = Sql::new("SELECT COUNT(*) FROM (SELECT 1 FROM audit_entries WHERE 1 = 1");
    narrow(&mut q, f, true);
    q.push(" LIMIT ").push_bind(cap).push(")");
    Ok(q.scalar(c).await?.unwrap_or(0))
}

pub async fn audit_one(c: &impl Conn, access: &Access, id: i64) -> Result<Option<Stored>> {
    access.require_admin()?;
    Sql::new("SELECT * FROM audit_entries WHERE id = ")
        .bind(id)
        .one(c)
        .await
}

/// Every change of one entry, in order, with its whole values.
pub async fn changes_of(c: &impl Conn, access: &Access, entry: i64) -> Result<Vec<StoredChange>> {
    access.require_admin()?;
    Sql::new(
        "SELECT audit_entry_id, position, field, value_type, before_value, after_value,
                is_secret, before_truncated, after_truncated
         FROM audit_changes WHERE audit_entry_id = ",
    )
    .bind(entry)
    .text(" ORDER BY position")
    .all(c)
    .await
}

/// The changes of the entries from `first` to `last`, whole, by entry.
pub async fn changes_between(
    c: &impl Conn,
    access: &Access,
    first: i64,
    last: i64,
) -> Result<HashMap<i64, Vec<StoredChange>>> {
    access.require_admin()?;
    let found: Vec<StoredChange> = Sql::new(
        "SELECT audit_entry_id, position, field, value_type, before_value, after_value,
                is_secret, before_truncated, after_truncated
         FROM audit_changes WHERE audit_entry_id BETWEEN ",
    )
    .bind(first)
    .text(" AND ")
    .bind(last)
    .text(" ORDER BY audit_entry_id, position")
    .all(c)
    .await?;
    let mut by_entry: HashMap<i64, Vec<StoredChange>> = HashMap::new();
    for ch in found {
        by_entry.entry(ch.audit_entry_id).or_default().push(ch);
    }
    Ok(by_entry)
}

/// The changes of a page of entries, with short values: enough for a sentence.
pub async fn changes_brief(
    c: &impl Conn,
    access: &Access,
    entries: &[i64],
) -> Result<HashMap<i64, Vec<StoredChange>>> {
    access.require_admin()?;
    let mut out: HashMap<i64, Vec<StoredChange>> = HashMap::new();
    if entries.is_empty() {
        return Ok(out);
    }
    let rows: Vec<StoredChange> = Sql::new(
        "SELECT audit_entry_id, position, field, value_type, NULL AS before_value,
                substr(after_value, 1, 200) AS after_value, is_secret,
                0 AS before_truncated, 0 AS after_truncated
         FROM audit_changes WHERE audit_entry_id IN ",
    )
    .list(entries.iter().copied())
    .text(" ORDER BY audit_entry_id, position")
    .all(c)
    .await?;
    for ch in rows {
        out.entry(ch.audit_entry_id).or_default().push(ch);
    }
    Ok(out)
}

// ---- Events.

/// The scope of a statement on `events`, and whether the access may read it at all.
fn scoped(q: &mut Sql, access: &Access, scope: Scope) -> Result<()> {
    match scope {
        Scope::All => access.require_admin()?,
        Scope::Project(id) => {
            q.push(" AND project_id = ").push_bind(id);
            q.push_within_role(access, "project_id", Role::Viewer);
        }
    }
    Ok(())
}

fn event_page_query(access: &Access, scope: Scope, f: &Filter, w: &Window) -> Result<(Sql, bool)> {
    let mut q = Sql::new("SELECT * FROM events WHERE 1 = 1");
    scoped(&mut q, access, scope)?;
    narrow(&mut q, f, false);
    let backwards = windowed(&mut q, w);
    Ok((q, backwards))
}

pub async fn event_page(
    c: &impl Conn,
    access: &Access,
    scope: Scope,
    f: &Filter,
    w: &Window,
) -> Result<Slice<EventRow>> {
    let (q, backwards) = event_page_query(access, scope, f, w)?;
    Ok(sliced(q.all(c).await?, w, backwards))
}

pub async fn event_count(
    c: &impl Conn,
    access: &Access,
    scope: Scope,
    f: &Filter,
    cap: i64,
) -> Result<i64> {
    let mut q = Sql::new("SELECT COUNT(*) FROM (SELECT 1 FROM events WHERE 1 = 1");
    scoped(&mut q, access, scope)?;
    narrow(&mut q, f, false);
    q.push(" LIMIT ").push_bind(cap).push(")");
    Ok(q.scalar(c).await?.unwrap_or(0))
}

/// One event, if it is in `scope` and the access may read it: an id of another project's is
/// as good as none.
pub async fn event_one(
    c: &impl Conn,
    access: &Access,
    scope: Scope,
    id: i64,
) -> Result<Option<EventRow>> {
    let mut q = Sql::new("SELECT * FROM events WHERE 1 = 1");
    scoped(&mut q, access, scope)?;
    q.push(" AND id = ").push_bind(id);
    Ok(q.all::<EventRow>(c).await?.into_iter().next())
}

// ---- Has it happened lately: what keeps a flood from becoming a flood of entries.

/// How many entries of `action` name `target` and are not older than `since`.
pub async fn count_since(
    c: &impl Conn,
    access: &Access,
    action: &str,
    target_id: i64,
    since: i64,
) -> Result<i64> {
    access.require_admin()?;
    let n = Sql::new("SELECT COUNT(*) FROM audit_entries WHERE action = ")
        .bind(action)
        .text(" AND target_id = ")
        .bind(target_id)
        .text(" AND created_at >= ")
        .bind(since)
        .scalar(c)
        .await?;
    Ok(n.unwrap_or(0))
}

/// What an entry that was seen lately is asked for by. `IS`, so that a missing value matches a
/// missing value.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen<'a> {
    pub actor_id: Option<i64>,
    pub target_id: Option<i64>,
    pub address: Option<&'a str>,
    pub note: &'a str,
}

/// The statements of the questions below are built in one place, so that the test of their
/// plans reads what is run.
fn seen_since_query(action: &str, seen: &Seen<'_>, since: i64) -> Sql {
    Sql::new("SELECT EXISTS (SELECT 1 FROM audit_entries WHERE action = ")
        .bind(action)
        .text(" AND actor_id IS ")
        .bind(seen.actor_id)
        .text(" AND target_id IS ")
        .bind(seen.target_id)
        .text(" AND client_address IS ")
        .bind(seen.address.map(str::to_owned))
        .text(" AND note = ")
        .bind(seen.note)
        .text(" AND created_at >= ")
        .bind(since)
        .text(")")
}

/// Whether an entry of `action` by this actor, about this target, from this address, with
/// this note, was written since.
pub async fn seen_since(
    c: &impl Conn,
    access: &Access,
    action: &str,
    seen: &Seen<'_>,
    since: i64,
) -> Result<bool> {
    access.require_admin()?;
    let q = seen_since_query(action, seen, since);
    Ok(q.scalar::<bool>(c).await?.unwrap_or(false))
}

fn listed_since_query(action: &str, actor_id: Option<i64>, note: &str, since: i64) -> Sql {
    Sql::new("SELECT EXISTS (SELECT 1 FROM audit_entries WHERE action = ")
        .bind(action)
        .text(" AND actor_id IS ")
        .bind(actor_id)
        .text(" AND note = ")
        .bind(note)
        .text(" AND created_at >= ")
        .bind(since)
        .text(")")
}

/// Whether this person has an entry of `action` with this note since: the question put to every
/// refusal, so a seek on `audit_entries_recent` and never a scan of the window.
pub async fn listed_since(
    c: &impl Conn,
    access: &Access,
    action: &str,
    actor_id: Option<i64>,
    note: &str,
    since: i64,
) -> Result<bool> {
    access.require_admin()?;
    let q = listed_since_query(action, actor_id, note, since);
    Ok(q.scalar::<bool>(c).await?.unwrap_or(false))
}

fn recent_query(action: &str, actor_id: Option<i64>, since: i64, cap: i64) -> Sql {
    let q =
        Sql::new("SELECT COUNT(*) FROM (SELECT 1 FROM audit_entries WHERE action = ").bind(action);
    let q = match actor_id {
        Some(actor) => q.text(" AND actor_id = ").bind(actor),
        None => q,
    };
    q.text(" AND created_at >= ")
        .bind(since)
        .text(" LIMIT ")
        .bind(cap)
        .text(")")
}

/// How many entries of `action` by this actor (or by anyone, `None`) are not older than `since`,
/// counted to `cap` and no further: a seek on `audit_entries_recent` or `audit_entries_action`
/// and at most `cap` rows, however many there are.
pub async fn recent_count(
    c: &impl Conn,
    access: &Access,
    action: &str,
    actor_id: Option<i64>,
    since: i64,
    cap: i64,
) -> Result<i64> {
    access.require_admin()?;
    let q = recent_query(action, actor_id, since, cap);
    Ok(q.scalar(c).await?.unwrap_or(0))
}

// ---- What the filters can be set to.

/// Who appears in a log, newest first, and what a project was last called there.
#[derive(Debug, Serialize, FromQueryResult)]
pub struct ActorFacet {
    pub kind: String,
    pub id: Option<i64>,
    pub name: String,
    /// The name the account has given itself, if it has one. A user's only.
    pub display: Option<String>,
}

#[derive(Debug, Serialize, FromQueryResult)]
pub struct ProjectFacet {
    pub id: i64,
    pub name: String,
}

/// At most this many of each, the most recent first.
const FACETS: i64 = 300;

pub async fn actor_facets(c: &impl Conn, access: &Access, events: bool) -> Result<Vec<ActorFacet>> {
    access.require_admin()?;
    // The name is the one of the newest row: the one aggregate is a `MAX`, so SQLite takes
    // the other column from the row that has it.
    let q = if events {
        Sql::new(
            "SELECT actor_kind AS kind, actor_id AS id, actor_name AS name, MAX(id),
           (SELECT NULLIF(u.name, '') FROM users u
            WHERE u.id = actor_id AND actor_kind = 'user') AS display
         FROM events GROUP BY actor_kind, actor_id ORDER BY 4 DESC LIMIT ",
        )
    } else {
        Sql::new(
            "SELECT actor_kind AS kind, actor_id AS id, actor_name AS name, MAX(id),
           (SELECT NULLIF(u.name, '') FROM users u
            WHERE u.id = actor_id AND actor_kind = 'user') AS display
         FROM audit_entries GROUP BY actor_kind, actor_id ORDER BY 4 DESC LIMIT ",
        )
    };
    q.bind(FACETS).all(c).await
}

pub async fn project_facets(
    c: &impl Conn,
    access: &Access,
    events: bool,
) -> Result<Vec<ProjectFacet>> {
    access.require_admin()?;
    let q = if events {
        Sql::new(
            "SELECT project_id AS id, project_name AS name, MAX(id)
         FROM events WHERE project_id IS NOT NULL GROUP BY project_id ORDER BY 3 DESC LIMIT ",
        )
    } else {
        Sql::new(
            "SELECT project_id AS id, project_name AS name, MAX(id)
         FROM audit_entries WHERE project_id IS NOT NULL GROUP BY project_id ORDER BY 3 DESC LIMIT ",
        )
    };
    q.bind(FACETS).all(c).await
}

// ---- What the detectors saw last.

#[derive(FromQueryResult)]
struct State {
    state_key: String,
    state_value: String,
}

/// The states whose key starts so, by key: one statement for all of them.
pub async fn states(
    c: &impl Conn,
    access: &Access,
    prefix: &str,
) -> Result<HashMap<String, String>> {
    access.require_admin()?;
    let rows: Vec<State> =
        Sql::new("SELECT state_key, state_value FROM event_states WHERE state_key LIKE ")
            .bind(format!("{}%", prefix.replace(['%', '_'], "")))
            .all(c)
            .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.state_key, r.state_value))
        .collect())
}

#[derive(FromQueryResult)]
struct StateValue {
    state_value: String,
}

pub async fn state_of(c: &impl Conn, access: &Access, key: &str) -> Result<Option<String>> {
    access.require_admin()?;
    Ok(
        Sql::new("SELECT state_value FROM event_states WHERE state_key = ")
            .bind(key)
            .one::<StateValue>(c)
            .await?
            .map(|r| r.state_value),
    )
}

// ---- For the plan tests (test code ends what the repository scan reads).

/// The statement of [`audit_page`], for the plan tests.
#[cfg(test)]
pub fn audit_page_sql(f: &Filter, w: &Window) -> String {
    audit_page_query(f, w).0.sql().to_owned()
}

/// The statement of [`event_page`], for the plan tests.
#[cfg(test)]
pub fn event_page_sql(access: &Access, scope: Scope, f: &Filter, w: &Window) -> String {
    event_page_query(access, scope, f, w)
        .expect("a scope the access may read")
        .0
        .sql()
        .to_owned()
}

/// The four statements of the questions above, for the plan test: name, text, and how many
/// values it binds.
#[cfg(test)]
pub fn flood_questions_sql() -> Vec<(&'static str, String, usize)> {
    vec![
        (
            "listed since",
            listed_since_query("", Some(0), "", 0).sql().to_owned(),
            4,
        ),
        (
            "seen since",
            seen_since_query(
                "",
                &Seen {
                    actor_id: Some(0),
                    target_id: Some(0),
                    address: Some(""),
                    note: "",
                },
                0,
            )
            .sql()
            .to_owned(),
            6,
        ),
        (
            "count of a person",
            recent_query("", Some(0), 0, 0).sql().to_owned(),
            4,
        ),
        (
            "count of all",
            recent_query("", None, 0, 0).sql().to_owned(),
            3,
        ),
    ]
}
