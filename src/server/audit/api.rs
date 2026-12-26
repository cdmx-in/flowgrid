//! What the UI and the exports read: both logs as sentences with their facts. The routes are
//! in `routes()`: the audit log and its settings, check and export are for admins; the event
//! log is for admins everywhere and for a project's members in their own project.

use super::chain::{Stored, StoredChange};
use super::maintain::{self, Verdict};
use super::registry::{self, Def, Facts, Part, Party};
use super::types::{
    ActorKind, Category, ErrorKind, Icon, Outcome, Stream, TargetKind, Tone, ValueType, Via,
};
use super::{Actor, Changes, Entry, Subject, change};
use crate::server::api::bad;
use crate::server::auth::{Caller, ProjectAccess};
use crate::server::db::audit::read::{self, Filter, Scope};
use crate::server::db::audit::{Chain, EventRow, Settings, maintain as repo, names};
use crate::server::db::{self, Access};
use crate::server::geoip::GeoIp;
use crate::server::{App, Fail, now};
use axum::Extension;
use axum::body::{Body, Bytes};
use axum::extract::{Json, Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 100;
/// A list is numbered into pages up to this many rows; beyond it, it has Previous and Next.
pub const NUMBERED: i64 = 10_000;
/// Most entries one export carries. The next starts after the last one, with `after`.
pub const EXPORT_CAP: i64 = 50_000;
const EXPORT_PAGE: i64 = 500;
/// How many new entries the "N new" pill counts, at most.
const NEW_CAP: i64 = 100;

fn missing() -> Fail {
    Fail::Status(StatusCode::NOT_FOUND, "not found")
}

// ---- Time.

/// `2026-12-22T09:30:00Z`, from seconds since the epoch.
pub fn iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    // Civil date from a day count (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

// ---- The question.

/// What the list routes take. Everything is optional.
#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct ListQuery {
    /// Rows to a page: 1 to 100.
    pub limit: Option<i64>,
    /// Counted from the first page, from 1. For the lists short enough to number.
    pub page: Option<i64>,
    /// `desc` (newest first, the default) or `asc`.
    pub sort: Option<String>,
    pub cursor: Option<String>,
    /// With a cursor: `next` (the rows after it, the default) or `prev` (the rows before it).
    pub direction: Option<String>,
    pub q: Option<String>,
    pub category: Option<String>,
    pub outcome: Option<String>,
    pub action: Option<String>,
    /// `user:3`, `runner:2`, `system`, `anonymous`.
    pub actor: Option<String>,
    /// `project:3`.
    pub target: Option<String>,
    pub project: Option<i64>,
    pub error_kind: Option<String>,
    pub via: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Count what is newer than this id, instead of listing.
    pub newer_than: Option<i64>,
}

fn parse<T>(value: &Option<String>, f: impl Fn(&str) -> Option<T>) -> Result<Option<T>, Fail> {
    value
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(|v| f(v).ok_or_else(|| bad("a filter has a value that does not exist")))
        .transpose()
}

impl ListQuery {
    pub fn filter(&self) -> Result<Filter, Fail> {
        let actor = parse(&self.actor, |v| {
            let (kind, id) = v.split_once(':').map_or((v, None), |(k, i)| (k, Some(i)));
            let id = match id {
                Some(i) => Some(i.parse().ok()?),
                None => None,
            };
            Some((ActorKind::parse(kind)?, id))
        })?;
        let target = parse(&self.target, |v| {
            let (kind, id) = v.split_once(':')?;
            Some((TargetKind::parse(kind)?, id.parse().ok()?))
        })?;
        if let (Some(from), Some(to)) = (self.from, self.to)
            && from >= to
        {
            return Err(bad("time range: it must end after it starts"));
        }
        Ok(Filter {
            category: parse(&self.category, Category::parse)?,
            outcome: parse(&self.outcome, Outcome::parse)?,
            action: self
                .action
                .clone()
                .filter(|a| !a.is_empty() && a.len() <= 100),
            actor,
            target,
            project: self.project,
            error_kind: parse(&self.error_kind, ErrorKind::parse)?,
            via: parse(&self.via, Via::parse)?,
            from: self.from,
            to: self.to,
            q: self.q.clone().filter(|q| !q.trim().is_empty()),
            newer_than: self.newer_than,
        })
    }

    fn size(&self) -> i64 {
        self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
    }

    /// The window of the list this asks for.
    fn window(&self) -> Result<(read::Window, i64), Fail> {
        let size = self.size();
        let sort = match self.sort.as_deref() {
            None | Some("" | "desc") => read::Sort::Newest,
            Some("asc") => read::Sort::Oldest,
            Some(_) => return Err(bad("sort: asc or desc")),
        };
        let cursor = self
            .cursor
            .as_deref()
            .filter(|c| !c.is_empty())
            .map(|c| {
                let (at, id) = c.split_once('.')?;
                Some((at.parse().ok()?, id.parse().ok()?))
            })
            .map(|c| c.ok_or_else(|| bad("cursor: not one this server gave")))
            .transpose()?;
        let (seek, page) = match (cursor, self.direction.as_deref()) {
            (None, _) => (read::Seek::Start, self.page.unwrap_or(1).max(1)),
            (Some(c), None | Some("" | "next")) => (read::Seek::After(c), 1),
            (Some(c), Some("prev")) => (read::Seek::Before(c), 1),
            _ => return Err(bad("direction: next or prev")),
        };
        let offset = (page - 1).saturating_mul(size);
        if offset >= NUMBERED {
            return Err(bad(
                "page: too far in to count: narrow the filter, or use Previous and Next",
            ));
        }
        Ok((
            read::Window {
                sort,
                seek,
                limit: size,
                offset,
            },
            page,
        ))
    }
}

// ---- What the reader sees.

/// Who or what, with whether it is still there and what it is called now.
#[derive(Serialize)]
pub struct PartyView {
    kind: &'static str,
    id: Option<i64>,
    name: String,
    exists: bool,
    current: Option<String>,
    /// The name the account has given itself. `name` stays the address the log recorded.
    display: Option<String>,
}

#[derive(Serialize)]
pub struct ActorView {
    #[serde(flatten)]
    party: PartyView,
    role: String,
    is_admin: bool,
    via: String,
    credential_id: Option<i64>,
}

#[derive(Serialize)]
pub struct AuditView {
    id: i64,
    at: i64,
    at_iso: String,
    action: String,
    /// The action is in the registry. Otherwise its sentence is made from its id.
    known: bool,
    category: String,
    tone: Tone,
    icon: Icon,
    outcome: String,
    error_kind: String,
    actor: ActorView,
    target: Option<PartyView>,
    project: Option<PartyView>,
    client_address: Option<String>,
    /// Where `client_address` is, looked up now: not part of the entry.
    location: Option<String>,
    user_agent: String,
    request_id: String,
    note: String,
    change_count: i64,
    changes_omitted: i64,
    /// The labels of the fields that changed.
    fields: Vec<String>,
    message_parts: Vec<Part>,
    message: String,
}

#[derive(Serialize)]
pub struct EventView {
    id: i64,
    at: i64,
    at_iso: String,
    last_at: i64,
    action: String,
    known: bool,
    category: String,
    tone: Tone,
    icon: Icon,
    count: i64,
    actor: ActorView,
    target: Option<PartyView>,
    project: Option<PartyView>,
    value: String,
    duration_secs: Option<i64>,
    client_address: Option<String>,
    location: Option<String>,
    request_id: String,
    message_parts: Vec<Part>,
    message: String,
}

#[derive(Serialize)]
pub struct ChangeView {
    field: String,
    label: String,
    /// How to show it: the registry's word for the field, else the stored one.
    format: ValueType,
    before: Option<String>,
    after: Option<String>,
    is_secret: bool,
    before_truncated: bool,
    after_truncated: bool,
}

#[derive(Serialize)]
pub struct AuditDetail {
    entry: AuditView,
    changes: Vec<ChangeView>,
    prev_hash: String,
    entry_hash: String,
    /// The stored rows, as they are.
    raw: serde_json::Value,
}

#[derive(Serialize)]
pub struct Page<T> {
    entries: Vec<T>,
    /// The cursor of the page after this one, if there is one.
    next: Option<String>,
    /// The cursor of the page before this one, if there is one.
    prev: Option<String>,
    /// How many rows the filter reaches, to 10,000, when the page was asked for by number.
    total: Option<i64>,
    /// There are more than `total`: the list is not numbered.
    total_capped: bool,
    page: i64,
    size: i64,
    /// With `newer_than`: how many there are, up to a cap.
    new_count: Option<i64>,
}

/// What is looked up as a page is read and never stored: the current names of what it points
/// at, and where its addresses are.
#[derive(Default)]
struct Names {
    found: HashMap<(&'static str, i64), String>,
    geoip: GeoIp,
}

impl Names {
    async fn load(app: &App, access: &Access, wanted: &[(&'static str, i64)]) -> db::Result<Names> {
        let mut out = HashMap::new();
        for kind in ["user", "project", "runner", "run"] {
            let mut ids: Vec<i64> = wanted
                .iter()
                .filter(|(k, _)| *k == kind)
                .map(|(_, id)| *id)
                .collect();
            ids.sort_unstable();
            ids.dedup();
            for (id, name) in names::current_names(&app.store, access, kind, &ids).await? {
                out.insert((kind, id), name);
            }
            if kind == "user" {
                for (id, name) in
                    names::current_names(&app.store, access, "user_name", &ids).await?
                {
                    out.insert(("user_name", id), name);
                }
            }
        }
        Ok(Names {
            found: out,
            geoip: app.geoip.clone(),
        })
    }

    fn party(&self, kind: &str, id: Option<i64>, name: &str) -> Party {
        let mut p = Party::new(kind, id, name);
        if let Some(id) = id
            && matches!(p.kind, "user" | "project" | "runner" | "run")
        {
            let now = self.found.get(&(p.kind, id));
            p.exists = now.is_some();
            p.current = now.filter(|n| n.as_str() != name).cloned();
            if p.kind == "user" {
                p.display = self.found.get(&("user_name", id)).cloned();
            }
        }
        p
    }
}

fn view_of(p: &Party) -> PartyView {
    PartyView {
        kind: p.kind,
        id: p.id,
        name: p.name.clone(),
        exists: p.exists,
        current: p.current.clone(),
        display: p.display.clone(),
    }
}

/// What an id is, in the registry or, when it is not there, by guess.
struct Described {
    def: Option<&'static Def>,
    category: String,
    tone: Tone,
    icon: Icon,
}

fn describe(stream: Stream, action: &str, stored_category: &str) -> Described {
    registry::find(stream, action).map_or_else(
        || Described {
            def: None,
            category: stored_category.to_owned(),
            tone: Tone::Neutral,
            icon: Icon::Circle,
        },
        |d| Described {
            def: Some(d),
            category: d.category.as_str().to_owned(),
            tone: d.tone,
            icon: d.icon,
        },
    )
}

fn label_of(def: Option<&Def>, field: &str) -> String {
    def.and_then(|d| d.fields.iter().find(|f| f.name == field))
        .map_or_else(|| registry::humanize(field), |f| f.label.to_owned())
}

fn format_of(def: Option<&Def>, field: &str, stored: &str) -> ValueType {
    def.and_then(|d| d.fields.iter().find(|f| f.name == field))
        .map(|f| f.format)
        .or_else(|| ValueType::parse(stored))
        .unwrap_or(ValueType::Text)
}

/// The fields of a stored actor that the views carry.
struct Who<'a> {
    kind: &'a str,
    id: Option<i64>,
    name: &'a str,
    role: &'a str,
    is_admin: bool,
    via: &'a str,
    credential: Option<i64>,
}

fn actor_view(names: &Names, who: &Who<'_>) -> (ActorView, Party) {
    let party = names.party(who.kind, who.id, who.name);
    (
        ActorView {
            party: view_of(&party),
            role: who.role.to_owned(),
            is_admin: who.is_admin,
            via: who.via.to_owned(),
            credential_id: who.credential,
        },
        party,
    )
}

fn optional_party(names: &Names, kind: Option<&str>, id: Option<i64>, name: &str) -> Option<Party> {
    match (kind, id) {
        (Some(k), _) => Some(names.party(k, id, name)),
        _ => None,
    }
}

fn pairs(rows: &[(&str, Option<i64>)]) -> Vec<(&'static str, i64)> {
    rows.iter()
        .filter_map(|(k, id)| {
            let kind = match *k {
                "user" => "user",
                "project" => "project",
                "runner" => "runner",
                "run" => "run",
                _ => return None,
            };
            Some((kind, (*id)?))
        })
        .collect()
}

/// An audit row as the reader sees it. `brief`: its changes, short.
fn audit_view(row: &Stored, brief: &[StoredChange], names: &Names, admin: bool) -> AuditView {
    let d = describe(Stream::Audit, &row.action, &row.category);
    let (actor, actor_party) = actor_view(
        names,
        &Who {
            kind: &row.actor_kind,
            id: row.actor_id,
            name: &row.actor_name,
            role: &row.actor_role,
            is_admin: row.actor_is_admin,
            via: &row.via,
            credential: row.credential_id,
        },
    );
    let target = optional_party(
        names,
        row.target_kind.as_deref(),
        row.target_id,
        &row.target_name,
    );
    let project = row
        .project_id
        .map(|id| names.party("project", Some(id), &row.project_name));
    let after_of = |field: &str| {
        brief
            .iter()
            .find(|c| c.field == field && !c.is_secret)
            .and_then(|c| c.after_value.clone())
    };
    let def = d.def;
    let value_field = def.and_then(|d| d.value_field);
    let value = value_field
        .and_then(after_of)
        .map(|v| {
            let kind = format_of(def, value_field.unwrap_or(""), "text");
            registry::format_value(kind, Some(&v))
        })
        .unwrap_or_else(|| row.note.clone());
    let value_kind = match def
        .and_then(|d| d.value_field)
        .map(|f| format_of(def, f, "text"))
    {
        Some(ValueType::Role) => "role",
        Some(ValueType::Bool) => "bool",
        _ => "text",
    };
    let fields: Vec<String> = brief.iter().map(|c| label_of(def, &c.field)).collect();
    let facts = Facts {
        actor: Some(actor_party),
        target,
        project,
        value,
        value_kind,
        count: def
            .and_then(|d| d.count_field)
            .and_then(after_of)
            .and_then(|n| n.parse().ok()),
        duration: None,
        address: row.client_address.clone(),
        fields: fields.clone(),
    };
    let parts = def.map_or_else(
        || registry::render_fallback(&row.action, &facts, admin),
        |d| registry::render(d.text, &facts, admin),
    );
    AuditView {
        id: row.id,
        at: row.created_at,
        at_iso: iso(row.created_at),
        action: row.action.clone(),
        known: def.is_some(),
        category: d.category,
        tone: d.tone,
        icon: d.icon,
        outcome: row.outcome.clone(),
        error_kind: row.error_kind.clone(),
        actor,
        target: facts.target.as_ref().map(view_of),
        project: facts.project.as_ref().map(view_of),
        client_address: row.client_address.clone(),
        location: row
            .client_address
            .as_deref()
            .and_then(|a| names.geoip.location(a)),
        user_agent: row.user_agent.clone(),
        request_id: row.request_id.clone(),
        note: row.note.clone(),
        change_count: row.change_count,
        changes_omitted: row.changes_omitted,
        fields,
        message: registry::plain(&parts),
        message_parts: parts,
    }
}

fn event_view(row: &EventRow, names: &Names, admin: bool) -> EventView {
    let d = describe(Stream::Event, &row.action, &row.category);
    let (actor, actor_party) = actor_view(
        names,
        &Who {
            kind: &row.actor_kind,
            id: row.actor_id,
            name: &row.actor_name,
            role: "",
            is_admin: false,
            via: "",
            credential: None,
        },
    );
    let target = optional_party(
        names,
        row.target_kind.as_deref(),
        row.target_id,
        &row.target_name,
    );
    let project = row
        .project_id
        .map(|id| names.party("project", Some(id), &row.project_name));
    let facts = Facts {
        actor: Some(actor_party),
        target,
        project,
        value: row.value.clone(),
        value_kind: "text",
        count: Some(row.count),
        duration: row.duration_secs,
        address: row.client_address.clone().filter(|_| admin),
        fields: Vec::new(),
    };
    let mut parts = d.def.map_or_else(
        || registry::render_fallback(&row.action, &facts, admin),
        |d| registry::render(d.text, &facts, admin),
    );
    // A row that stands for many says how many, unless the sentence already does.
    if row.count > 1 && !d.def.is_some_and(|d| d.text.contains("{count")) {
        parts.push(Part::Value {
            kind: "count",
            text: format!(" ×{}", row.count),
        });
    }
    EventView {
        id: row.id,
        at: row.created_at,
        at_iso: iso(row.created_at),
        last_at: row.last_at,
        action: row.action.clone(),
        known: d.def.is_some(),
        category: d.category,
        tone: d.tone,
        icon: d.icon,
        count: row.count,
        actor,
        target: facts.target.as_ref().map(view_of),
        project: facts.project.as_ref().map(view_of),
        value: row.value.clone(),
        duration_secs: row.duration_secs,
        client_address: facts.address.clone(),
        location: facts
            .address
            .as_deref()
            .and_then(|a| names.geoip.location(a)),
        request_id: if admin {
            row.request_id.clone()
        } else {
            String::new()
        },
        message: registry::plain(&parts),
        message_parts: parts,
    }
}

fn cursor_of(at: i64, id: i64) -> String {
    format!("{at}.{id}")
}

// ---- The audit log.

pub async fn list(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<AuditView>>, Fail> {
    let access = Access::of(&by);
    let filter = query.filter()?;
    let (window, page) = query.window()?;
    if let Some(newer) = query.newer_than {
        let mut f = filter;
        f.newer_than = Some(newer);
        let n = read::audit_count(&app.store, &access, &f, NEW_CAP).await?;
        return Ok(Json(Page {
            entries: Vec::new(),
            next: None,
            prev: None,
            total: None,
            total_capped: false,
            page,
            size: window.limit,
            new_count: Some(n),
        }));
    }
    let slice = read::audit_page(&app.store, &access, &filter, &window).await?;
    // A count costs a pass over what the filter reaches, so it is made for a page counted
    // from the first, and not for one that follows a cursor.
    let counted = if matches!(window.seek, read::Seek::Start) {
        Some(read::audit_count(&app.store, &access, &filter, NUMBERED + 1).await?)
    } else {
        None
    };
    let rows = slice.rows;
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let mut brief = read::changes_brief(&app.store, &access, &ids).await?;
    let mut wanted = Vec::new();
    for r in &rows {
        wanted.extend(pairs(&[
            (&r.actor_kind, r.actor_id),
            (r.target_kind.as_deref().unwrap_or(""), r.target_id),
            ("project", r.project_id),
        ]));
    }
    let names = Names::load(&app, &access, &wanted).await?;
    let next = slice
        .more_after
        .then(|| rows.last().map(|r| cursor_of(r.created_at, r.id)))
        .flatten();
    let prev = slice
        .more_before
        .then(|| rows.first().map(|r| cursor_of(r.created_at, r.id)))
        .flatten();
    let entries = rows
        .iter()
        .map(|r| audit_view(r, &brief.remove(&r.id).unwrap_or_default(), &names, true))
        .collect();
    Ok(Json(Page {
        entries,
        next,
        prev,
        total: counted.map(|n| n.min(NUMBERED)),
        total_capped: counted.is_some_and(|n| n > NUMBERED),
        page,
        size: window.limit,
        new_count: None,
    }))
}

pub async fn entry(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Json<AuditDetail>, Fail> {
    let access = Access::of(&by);
    let row = read::audit_one(&app.store, &access, id)
        .await?
        .ok_or_else(missing)?;
    let changes = read::changes_of(&app.store, &access, id).await?;
    let wanted = pairs(&[
        (&row.actor_kind, row.actor_id),
        (row.target_kind.as_deref().unwrap_or(""), row.target_id),
        ("project", row.project_id),
    ]);
    let names = Names::load(&app, &access, &wanted).await?;
    let def = registry::find(Stream::Audit, &row.action);
    let shown = changes
        .iter()
        .map(|c| ChangeView {
            field: c.field.clone(),
            label: label_of(def, &c.field),
            format: format_of(def, &c.field, &c.value_type),
            before: c.before_value.clone(),
            after: c.after_value.clone(),
            is_secret: c.is_secret,
            before_truncated: c.before_truncated,
            after_truncated: c.after_truncated,
        })
        .collect();
    let raw = serde_json::json!({ "entry": row, "changes": changes });
    Ok(Json(AuditDetail {
        entry: audit_view(&row, &changes, &names, true),
        changes: shown,
        prev_hash: row.prev_hash.clone(),
        entry_hash: row.entry_hash.clone(),
        raw,
    }))
}

// ---- The check of the chain, and the settings.

#[derive(Serialize)]
pub struct Integrity {
    #[serde(flatten)]
    chain: Chain,
    settings: Settings,
    /// What a check that was just run found.
    checked: Option<Verdict>,
}

async fn integrity_of(
    app: &App,
    access: &Access,
    checked: Option<Verdict>,
) -> Result<Integrity, Fail> {
    Ok(Integrity {
        chain: repo::chain_state(&app.store, access).await?,
        settings: repo::settings(&app.store, access).await?,
        checked,
    })
}

pub async fn integrity(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
) -> Result<Json<Integrity>, Fail> {
    Ok(Json(integrity_of(&app, &Access::of(&by), None).await?))
}

/// Walks the whole chain, from the oldest entry kept.
pub async fn verify(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
) -> Result<Json<Integrity>, Fail> {
    let access = Access::of(&by);
    let verdict = maintain::verify(&app, &access, true, true).await?;
    Ok(Json(integrity_of(&app, &access, Some(verdict)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSettings {
    event_retention_days: i64,
    event_max_rows: i64,
    audit_retention_days: i64,
}

pub async fn set_settings(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Json(form): Json<NewSettings>,
) -> Result<Json<Integrity>, Fail> {
    if !(1..=3650).contains(&form.event_retention_days) {
        return Err(bad("event retention: 1 to 3650 days"));
    }
    if !(1000..=100_000_000).contains(&form.event_max_rows) {
        return Err(bad("most events kept: 1000 to 100000000"));
    }
    if form.audit_retention_days != 0 && !(30..=36_500).contains(&form.audit_retention_days) {
        return Err(bad(
            "audit retention: 0 to keep it for ever, or 30 days or more",
        ));
    }
    let access = Access::of(&by);
    let tx = app.store.begin().await?;
    let old = repo::settings(&tx, &access).await?;
    let chain = repo::chain_state(&tx, &access).await?;
    if form.audit_retention_days > 0 && chain.exported_through_id == 0 {
        return Err(Fail::Status(
            StatusCode::CONFLICT,
            "Export the audit log first: pruning removes only what an export has reached.",
        ));
    }
    let new = Settings {
        event_retention_days: form.event_retention_days,
        event_max_rows: form.event_max_rows,
        audit_retention_days: form.audit_retention_days,
    };
    let mut changes = Changes::default();
    changes.number(
        "event_retention_days",
        Some(old.event_retention_days),
        Some(new.event_retention_days),
    );
    changes.number(
        "event_max_rows",
        Some(old.event_max_rows),
        Some(new.event_max_rows),
    );
    changes.number(
        "audit_retention_days",
        Some(old.audit_retention_days),
        Some(new.audit_retention_days),
    );
    repo::set_settings(&tx, &access, &new).await?;
    let entry = Entry::new("settings.log_retention_changed", Actor::user(&by))
        .target(Subject::new(TargetKind::Setting, None, "Log retention"))
        .changes(changes);
    change(&tx, entry).await?;
    tx.commit().await?;
    Ok(Json(integrity_of(&app, &access, None).await?))
}

// ---- Export.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportForm {
    format: String,
    /// Entries after this id: how a log longer than one export is taken in pieces.
    #[serde(default)]
    after: i64,
    #[serde(flatten)]
    filter: ListQuery,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Csv,
    Json,
}

/// A cell of a spreadsheet that begins with one of these is a formula to the program that
/// opens it. A quote in front makes it text.
pub fn csv_cell(value: &str) -> String {
    let danger = value
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'));
    let text = if danger {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

fn changes_text(def: Option<&Def>, changes: &[StoredChange]) -> String {
    changes
        .iter()
        .map(|c| {
            let kind = format_of(def, &c.field, &c.value_type);
            let label = label_of(def, &c.field);
            if c.is_secret {
                format!("{label}: changed")
            } else {
                format!(
                    "{label}: {} -> {}",
                    registry::format_value(kind, c.before_value.as_deref()),
                    registry::format_value(kind, c.after_value.as_deref())
                )
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn export_csv_row(row: &Stored, changes: &[StoredChange]) -> String {
    let def = registry::find(Stream::Audit, &row.action);
    let view = audit_view(row, changes, &Names::default(), true);
    let cells = [
        row.id.to_string(),
        iso(row.created_at),
        row.action.clone(),
        row.category.clone(),
        row.outcome.clone(),
        row.error_kind.clone(),
        row.actor_name.clone(),
        row.actor_role.clone(),
        row.via.clone(),
        row.target_kind.clone().unwrap_or_default(),
        row.target_name.clone(),
        row.project_name.clone(),
        row.client_address.clone().unwrap_or_default(),
        row.request_id.clone(),
        view.message,
        changes_text(def, changes),
        row.entry_hash.clone(),
    ];
    let mut line = cells
        .iter()
        .map(|c| csv_cell(c))
        .collect::<Vec<_>>()
        .join(",");
    line.push_str("\r\n");
    line
}

const CSV_HEAD: &str = "id,time_utc,action,category,outcome,error_kind,actor,actor_role,via,\
target_kind,target,project,client_address,request_id,message,changes,entry_hash\r\n";

fn export_json_item(row: &Stored, changes: &[StoredChange]) -> serde_json::Value {
    let view = audit_view(row, changes, &Names::default(), true);
    serde_json::json!({
        "id": row.id,
        "time": iso(row.created_at),
        "message": view.message,
        "entry": row,
        "changes": changes,
    })
}

struct Export {
    app: App,
    access: Access,
    filter: Filter,
    format: Format,
    start: i64,
    after: i64,
    sent: i64,
    started: bool,
    finished: bool,
    /// The last chunk was handed over. What the export reached counts as archived only when the
    /// connection has taken it and asks for more, not when it was made: a client that goes
    /// away half way has archived nothing.
    closing: bool,
    mark: Option<i64>,
}

async fn export_step(mut s: Export) -> Option<(Result<Bytes, std::io::Error>, Export)> {
    let other = |e: db::Error| std::io::Error::other(e.to_string());
    if s.closing {
        if let Some(through) = s.mark.take() {
            let _ = repo::mark_exported(&s.app.store, &s.access, through, now()).await;
        }
        return None;
    }
    if s.finished {
        return None;
    }
    if !s.started {
        s.started = true;
        let head = match s.format {
            Format::Csv => CSV_HEAD.to_owned(),
            Format::Json => "{\"entries\":[".to_owned(),
        };
        return Some((Ok(Bytes::from(head)), s));
    }
    let want = (EXPORT_CAP - s.sent).min(EXPORT_PAGE);
    let rows = if want > 0 {
        match read::audit_export(&s.app.store, &s.access, &s.filter, s.after, want).await {
            Ok(rows) => rows,
            Err(e) => {
                s.finished = true;
                return Some((Err(other(e)), s));
            }
        }
    } else {
        Vec::new()
    };
    if rows.is_empty() {
        s.closing = true;
        let tail = match s.format {
            Format::Csv => String::new(),
            Format::Json => format!("],\"complete\":{}}}", s.sent < EXPORT_CAP),
        };
        // What a JSON export without a filter reached, started inside what was already
        // exported, is archived once the client has it: the log may be pruned that far. A CSV
        // has no hashes to check it by, and counts for nothing.
        let eligible = s.format == Format::Json
            && s.filter.is_empty()
            && s.start <= exported_through(&s.app, &s.access).await
            && s.after > s.start;
        s.mark = eligible.then_some(s.after);
        return Some((Ok(Bytes::from(tail)), s));
    }
    let changes =
        match read::changes_between(&s.app.store, &s.access, rows[0].id, rows[rows.len() - 1].id)
            .await
        {
            Ok(c) => c,
            Err(e) => {
                s.finished = true;
                return Some((Err(other(e)), s));
            }
        };
    let mut out = String::new();
    for row in &rows {
        let mine = changes.get(&row.id).map_or(&[][..], Vec::as_slice);
        match s.format {
            Format::Csv => out.push_str(&export_csv_row(row, mine)),
            Format::Json => {
                if s.sent > 0 || !out.is_empty() {
                    out.push(',');
                }
                out.push_str(&export_json_item(row, mine).to_string());
            }
        }
    }
    s.sent += i64::try_from(rows.len()).unwrap_or(0);
    s.after = rows[rows.len() - 1].id;
    Some((Ok(Bytes::from(out)), s))
}

async fn exported_through(app: &App, access: &Access) -> i64 {
    repo::chain_state(&app.store, access)
        .await
        .map_or(0, |c| c.exported_through_id)
}

fn describe_filter(q: &ListQuery) -> String {
    let mut parts = Vec::new();
    for (name, value) in [
        ("category", &q.category),
        ("outcome", &q.outcome),
        ("action", &q.action),
        ("actor", &q.actor),
        ("target", &q.target),
        ("error_kind", &q.error_kind),
        ("via", &q.via),
        ("search", &q.q),
    ] {
        if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
            parts.push(format!("{name}={v}"));
        }
    }
    for (name, value) in [("project", q.project), ("from", q.from), ("to", q.to)] {
        if let Some(v) = value {
            parts.push(format!("{name}={v}"));
        }
    }
    if parts.is_empty() {
        "no filter".to_owned()
    } else {
        parts.join(" ")
    }
}

/// A POST, so that the origin check applies, and an entry of the log itself. The body
/// streams: no page is held while the next is read.
pub async fn export(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Json(form): Json<ExportForm>,
) -> Result<Response, Fail> {
    let format = match form.format.as_str() {
        "csv" => Format::Csv,
        "json" => Format::Json,
        _ => return Err(bad("format: csv or json")),
    };
    let filter = form.filter.filter()?;
    let mut changes = Changes::default();
    changes.text("format", None, Some(&form.format));
    let entry = Entry::new("audit.exported", Actor::user(&by))
        .target(Subject::new(TargetKind::AuditLog, None, "Audit log"))
        .note(&describe_filter(&form.filter))
        .changes(changes);
    let access = Access::of(&by);
    change(&app.store, entry).await?;
    let (kind, extension) = match format {
        Format::Csv => ("text/csv; charset=utf-8", "csv"),
        Format::Json => ("application/json", "json"),
    };
    let stamp = iso(now()).replace([':', '-'], "");
    let disposition = format!(
        "attachment; filename=\"flowgrid-audit-{}.{extension}\"",
        &stamp[..8]
    );
    let state = Export {
        app,
        access,
        filter,
        format,
        start: form.after.max(0),
        after: form.after.max(0),
        sent: 0,
        started: false,
        finished: false,
        closing: false,
        mark: None,
    };
    let body = Body::from_stream(futures_util::stream::unfold(state, export_step));
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    if let Ok(v) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(response)
}

// ---- The event log.

async fn events_page(
    app: &App,
    access: &Access,
    scope: Scope,
    query: &ListQuery,
    admin: bool,
) -> Result<Page<EventView>, Fail> {
    let filter = query.filter()?;
    let (window, page) = query.window()?;
    if let Some(newer) = query.newer_than {
        let mut f = filter;
        f.newer_than = Some(newer);
        let n = read::event_count(&app.store, access, scope, &f, NEW_CAP).await?;
        return Ok(Page {
            entries: Vec::new(),
            next: None,
            prev: None,
            total: None,
            total_capped: false,
            page,
            size: window.limit,
            new_count: Some(n),
        });
    }
    let slice = read::event_page(&app.store, access, scope, &filter, &window).await?;
    let counted = if matches!(window.seek, read::Seek::Start) {
        Some(read::event_count(&app.store, access, scope, &filter, NUMBERED + 1).await?)
    } else {
        None
    };
    let rows = slice.rows;
    let mut wanted = Vec::new();
    for r in &rows {
        wanted.extend(pairs(&[
            (&r.actor_kind, r.actor_id),
            (r.target_kind.as_deref().unwrap_or(""), r.target_id),
            ("project", r.project_id),
        ]));
    }
    let names = Names::load(app, access, &wanted).await?;
    let next = slice
        .more_after
        .then(|| rows.last().map(|r| cursor_of(r.created_at, r.id)))
        .flatten();
    let prev = slice
        .more_before
        .then(|| rows.first().map(|r| cursor_of(r.created_at, r.id)))
        .flatten();
    Ok(Page {
        entries: rows.iter().map(|r| event_view(r, &names, admin)).collect(),
        next,
        prev,
        total: counted.map(|n| n.min(NUMBERED)),
        total_capped: counted.is_some_and(|n| n > NUMBERED),
        page,
        size: window.limit,
        new_count: None,
    })
}

async fn event_detail(
    app: &App,
    access: &Access,
    scope: Scope,
    id: i64,
    admin: bool,
) -> Result<Json<EventView>, Fail> {
    let row = read::event_one(&app.store, access, scope, id)
        .await?
        .ok_or_else(missing)?;
    let wanted = pairs(&[
        (&row.actor_kind, row.actor_id),
        (row.target_kind.as_deref().unwrap_or(""), row.target_id),
        ("project", row.project_id),
    ]);
    let names = Names::load(app, access, &wanted).await?;
    Ok(Json(event_view(&row, &names, admin)))
}

/// Admins: every event.
pub async fn events(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<EventView>>, Fail> {
    let access = Access::of(&by);
    Ok(Json(
        events_page(&app, &access, Scope::All, &query, true).await?,
    ))
}

pub async fn event(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Path(id): Path<i64>,
) -> Result<Json<EventView>, Fail> {
    event_detail(&app, &Access::of(&by), Scope::All, id, true).await
}

/// A project's members: the events of that project, and no other. The project is the one
/// the gate proved, not one the query names.
pub async fn project_events(
    State(app): State<App>,
    Extension(access): Extension<ProjectAccess>,
    Extension(by): Extension<Caller>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<EventView>>, Fail> {
    let scope = Scope::Project(access.project_id);
    let who = Access::of(&by);
    Ok(Json(
        events_page(&app, &who, scope, &query, by.admin).await?,
    ))
}

pub async fn project_event(
    State(app): State<App>,
    Extension(access): Extension<ProjectAccess>,
    Extension(by): Extension<Caller>,
    Path((_, id)): Path<(i64, i64)>,
) -> Result<Json<EventView>, Fail> {
    let who = Access::of(&by);
    event_detail(&app, &who, Scope::Project(access.project_id), id, by.admin).await
}

// ---- What the filters can be set to.

#[derive(Serialize)]
pub struct ActionFacet {
    id: &'static str,
    category: &'static str,
    tone: Tone,
    icon: Icon,
    /// The action in words, with nobody and nothing in it.
    label: String,
}

#[derive(Serialize)]
pub struct Facets {
    actions: Vec<ActionFacet>,
    categories: Vec<&'static str>,
    outcomes: Vec<&'static str>,
    vias: Vec<&'static str>,
    error_kinds: Vec<&'static str>,
    actors: Vec<read::ActorFacet>,
    projects: Vec<read::ProjectFacet>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct FacetQuery {
    /// `events` for the event log; the audit log otherwise.
    log: Option<String>,
}

pub async fn facets(
    State(app): State<App>,
    Extension(by): Extension<Caller>,
    Query(query): Query<FacetQuery>,
) -> Result<Json<Facets>, Fail> {
    let access = Access::of(&by);
    let (stream, events) = match query.log.as_deref() {
        None | Some("" | "audit") => (Stream::Audit, false),
        Some("events") => (Stream::Event, true),
        Some(_) => return Err(bad("log: audit or events")),
    };
    let mut actions: Vec<ActionFacet> = registry::DEFS
        .iter()
        .filter(|d| d.stream == stream)
        .map(|d| ActionFacet {
            id: d.id,
            category: d.category.as_str(),
            tone: d.tone,
            icon: d.icon,
            label: d.title.to_owned(),
        })
        .collect();
    actions.sort_by(|a, b| (a.category, a.id).cmp(&(b.category, b.id)));
    Ok(Json(Facets {
        actions,
        categories: Category::ALL.iter().map(|c| c.as_str()).collect(),
        outcomes: Outcome::ALL.iter().map(|o| o.as_str()).collect(),
        vias: Via::ALL.iter().map(|v| v.as_str()).collect(),
        error_kinds: ErrorKind::ALL
            .iter()
            .map(|e| e.as_str())
            .filter(|e| !e.is_empty())
            .collect(),
        actors: read::actor_facets(&app.store, &access, events).await?,
        projects: read::project_facets(&app.store, &access, events).await?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_utc_and_rfc_3339() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso(1_782_126_600), "2026-06-22T11:10:00Z");
        assert_eq!(iso(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn a_cell_that_starts_like_a_formula_is_made_text() {
        for bad in ["=1+1", "+1", "-1", "@SUM(A1)", "\tx", "\rx"] {
            assert!(csv_cell(bad).trim_matches('"').starts_with('\''), "{bad}");
        }
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_cell("=cmd|' /C calc'!A0"), "'=cmd|' /C calc'!A0");
    }
}
