//! The Jobs list: every run the access may see, newest first, with a count per state.
//!
//! **All SQL that reads runs across projects is in this file**, so that it can move to another
//! data layer as one piece. The access is part of that SQL: [`Scope`] picks the `FROM` clause, and
//! no function here reaches `runs` without one. Nothing is filtered afterwards in Rust, so a
//! count, a search, a cursor or an error cannot say anything about a project the access may not
//! see.
//!
//! The query varies with the filters, so it is assembled, but only from `&'static str` fragments
//! and bound values ([`Sql`] takes nothing else): no user text becomes SQL.
//!
//! The statements are the ones the plan tests of `runs_list_tests.rs` check (`plans` below): an
//! index finds the newest runs and the page stops after its own length. Change them with that
//! test open.

use super::{Access, Db, Result, Sql};
use sea_orm::FromQueryResult;
use std::collections::BTreeMap;

/// Every state a run can be in, for the filter and for the counts. `awaiting_approval` is
/// planned (fork pull requests, deploys): no run is in it yet.
pub const STATES: [&str; 9] = [
    "queued",
    "awaiting_approval",
    "running",
    "success",
    "failure",
    "timed_out",
    "cancelled",
    "lost",
    "skipped",
];
/// States of runs that have not ended: few at any time, as the queue and the runners are bounded.
const LIVE: [&str; 3] = ["queued", "awaiting_approval", "running"];

/// One request of a search looks at this many of the newest runs the access may see below its
/// anchor, and no further back.
pub const SEARCH_WINDOW: i64 = 5000;

/// What the access may see, as the shape of the `FROM` clause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// Every project.
    All,
    /// The projects this user is a member of.
    Member(i64),
    /// An API token that names its projects: those, and for a user who is not an admin only the
    /// ones they are a member of as well. (A token of all projects is its user's scope.)
    Token { user: i64, token: i64, admin: bool },
    /// A runner: the projects it serves.
    Runner(i64),
}

impl Scope {
    fn of(access: &Access) -> Self {
        match *access {
            Access::Admin { .. } | Access::System => Scope::All,
            Access::Member { user } => Scope::Member(user),
            Access::Token {
                user,
                token,
                all_projects: false,
                admin,
                ..
            } => Scope::Token { user, token, admin },
            Access::Token { admin: true, .. } => Scope::All,
            Access::Token { user, .. } => Scope::Member(user),
            Access::Runner { runner } => Scope::Runner(runner),
        }
    }
}

/// The filters of a request, checked. Texts are the caller's own, states and kinds are ours.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Filters {
    pub states: Vec<&'static str>,
    pub project: Option<i64>,
    pub kind: Option<&'static str>,
    pub branch: Option<String>,
    pub runner: Option<i64>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub search: Option<String>,
}

impl Filters {
    /// `LIKE` takes the text literally: its own wildcards are escaped.
    pub fn search_patterns(&self) -> Option<(String, String)> {
        let text = self.search.as_deref()?;
        let mut escaped = String::new();
        for c in text.chars() {
            if matches!(c, '%' | '_' | '\\') {
                escaped.push('\\');
            }
            escaped.push(c);
        }
        Some((format!("%{escaped}%"), format!("{escaped}%")))
    }
}

/// `FROM runs`, joined to what the access may see, and to whatever else the query needs.
fn from(q: &mut Sql, scope: Scope, projects: bool, runners: bool) {
    q.push(" FROM runs r");
    match scope {
        // A runner has no join: its projects are a condition of the `WHERE` (`scoped`).
        Scope::All | Scope::Runner(_) => {}
        Scope::Member(user) => {
            q.push(" JOIN members m ON m.project_id = r.project_id AND m.user_id = ")
                .push_bind(user);
        }
        Scope::Token { user, token, admin } => {
            q.push(" JOIN api_token_projects tp ON tp.project_id = r.project_id AND tp.api_token_id = ")
                .push_bind(token);
            if !admin {
                q.push(" JOIN members m ON m.project_id = r.project_id AND m.user_id = ")
                    .push_bind(user);
            }
        }
    }
    if projects {
        q.push(" JOIN projects p ON p.id = r.project_id");
    }
    if runners {
        q.push(" LEFT JOIN runners n ON n.id = r.runner_id");
    }
}

/// The part of the rule that is a condition and not a join, right after a `WHERE`.
fn scoped(q: &mut Sql, scope: Scope) {
    if let Scope::Runner(runner) = scope {
        q.push_within(&Access::runner(runner), "r.project_id");
    }
}

/// The `WHERE` of every query here. `states` is left out of the counts, which the state chips
/// show for the other filters as they are.
fn filter(
    q: &mut Sql,
    scope: Scope,
    f: &Filters,
    states: bool,
    before: Option<i64>,
    floor: Option<i64>,
) {
    q.push(" WHERE 1 = 1");
    scoped(q, scope);
    if let Some(last) = before {
        q.push(" AND r.id < ").push_bind(last);
    }
    if let Some(oldest) = floor {
        q.push(" AND r.id >= ").push_bind(oldest);
    }
    if states && !f.states.is_empty() {
        // An index on the state finds a few runs at once, but for a state that most runs end
        // in it means reading them all and sorting them by id. The unary `+` keeps the
        // state out of the plan, so that these walk the ids from the newest and stop at a page.
        q.push(if f.states.iter().all(|s| LIVE.contains(s)) {
            " AND r.state IN ("
        } else {
            " AND +r.state IN ("
        });
        for (i, state) in f.states.iter().enumerate() {
            if i > 0 {
                q.push(", ");
            }
            q.push_bind(*state);
        }
        q.push(")");
    }
    if let Some(project) = f.project {
        q.push(" AND r.project_id = ").push_bind(project);
    }
    if let Some(kind) = f.kind {
        q.push(" AND r.kind = ").push_bind(kind);
    }
    if let Some(name) = &f.branch {
        q.push(" AND (r.branch = ").push_bind(name.clone());
        q.push(" OR r.ref_name = ")
            .push_bind(name.clone())
            .push(")");
    }
    if let Some(runner) = f.runner {
        q.push(" AND r.runner_id = ").push_bind(runner);
    }
    if let Some(from) = f.from {
        q.push(" AND r.created_at >= ").push_bind(from);
    }
    if let Some(to) = f.to {
        q.push(" AND r.created_at < ").push_bind(to);
    }
    if let Some((anywhere, prefix)) = f.search_patterns() {
        q.push(" AND (p.name LIKE ").push_bind(anywhere.clone());
        q.push(" ESCAPE '\\' OR r.branch LIKE ")
            .push_bind(anywhere.clone());
        q.push(" ESCAPE '\\' OR r.message LIKE ")
            .push_bind(anywhere.clone());
        q.push(" ESCAPE '\\' OR r.author LIKE ").push_bind(anywhere);
        q.push(" ESCAPE '\\' OR r.sha LIKE ").push_bind(prefix);
        q.push(" ESCAPE '\\')");
    }
}

/// A run of the list, as the page shows it. `message` and `error` are cut to 512 characters by
/// the statement; the handler cuts them to a line.
#[derive(Clone, Debug, FromQueryResult)]
pub struct Row {
    pub id: i64,
    pub number: i64,
    pub project_id: i64,
    pub project: String,
    pub labels: String,
    pub state: String,
    pub kind: String,
    pub ref_name: String,
    pub branch: String,
    pub sha: String,
    pub author: String,
    pub message: String,
    pub error: String,
    pub runner_id: Option<i64>,
    pub runner: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub cancelling: bool,
    /// The role of the access in the run's project: what the cancel button needs.
    pub role: String,
    /// `''` for a build, else the gate the server made it for.
    pub gate: String,
    pub pool: String,
}

/// `prefix` is empty, or `EXPLAIN QUERY PLAN ` for the test that checks the plan.
fn page_query(
    prefix: &'static str,
    scope: Scope,
    f: &Filters,
    before: Option<i64>,
    floor: Option<i64>,
    limit: i64,
) -> Sql {
    let mut q = Sql::new(prefix);
    q.push(
        "SELECT r.id, r.number, r.project_id, p.name AS project, \
         COALESCE((SELECT group_concat(label, ',' ORDER BY label) FROM project_labels \
                   WHERE project_id = p.id), '') AS labels, r.state, r.kind, \
         r.ref_name, r.branch, r.sha, r.author, substr(r.message, 1, 512) AS message, \
         substr(r.error, 1, 512) AS error, r.runner_id, n.name AS runner, r.created_at, \
         r.gate, r.pool, ",
    );
    q.push("r.started_at, r.finished_at, ");
    q.push("(r.cancel_requested AND r.state = 'running') AS cancelling, ");
    q.push(match scope {
        Scope::All | Scope::Token { admin: true, .. } => "'admin'",
        // A runner has no role: it never cancels.
        Scope::Runner(_) => "'viewer'",
        Scope::Member(_) | Scope::Token { .. } => "m.role",
    });
    q.push(" AS role");
    from(&mut q, scope, true, true);
    // Always bounded, so that the first page and the others share one plan: newest ids first.
    filter(
        &mut q,
        scope,
        f,
        true,
        Some(before.unwrap_or(i64::MAX)),
        floor,
    );
    q.push(" ORDER BY r.id DESC LIMIT ").push_bind(limit + 1);
    q
}

/// Runs per state, over what the access sees with every filter but the state one applied.
// ponytail: this reads every visible run that passes the filters. With no filter, a state or a
// project it reads an index alone (covering `runs_state` or `runs_project_state`); with a
// runner, kind, branch, time range or search it also reads each run. Linear in the runs
// either way, and asked once per first page, not per page. Upgrade: per-state counters kept by
// `queue::end`, or retention of old runs.
fn counts_query(prefix: &'static str, scope: Scope, f: &Filters, floor: Option<i64>) -> Sql {
    let mut q = Sql::new(prefix);
    q.push("SELECT r.state AS state, COUNT(*) AS n");
    from(&mut q, scope, f.search.is_some(), false);
    filter(&mut q, scope, f, false, None, floor);
    q.push(" GROUP BY r.state");
    q
}

/// The ids of the newest runs at or below `anchor` that the access may see, for finding where a
/// search stops looking. At most one more than the window, so that "there are more" is known.
fn floor_query(prefix: &'static str, scope: Scope, project: Option<i64>, anchor: i64) -> Sql {
    let mut q = Sql::new(prefix);
    q.push("SELECT r.id");
    from(&mut q, scope, false, false);
    q.push(" WHERE r.id <= ").push_bind(anchor);
    scoped(&mut q, scope);
    if let Some(project) = project {
        q.push(" AND r.project_id = ").push_bind(project);
    }
    q.push(" ORDER BY r.id DESC LIMIT ")
        .push_bind(SEARCH_WINDOW + 1);
    q
}

/// The project numbers an access that does not see everything reads runs from, read first and
/// few. `only` is the project filter, if any.
fn member_projects_query(scope: Scope, only: Option<i64>) -> Option<Sql> {
    let mut q;
    match scope {
        // One walk over all runs (a runner's projects are a condition of it).
        Scope::All | Scope::Runner(_) => return None,
        Scope::Member(user) => {
            q = Sql::new("SELECT project_id FROM members WHERE user_id = ");
            q.push_bind(user);
            if let Some(project) = only {
                q.push(" AND project_id = ").push_bind(project);
            }
        }
        Scope::Token { user, token, admin } => {
            q = Sql::new("SELECT tp.project_id FROM api_token_projects tp");
            if !admin {
                q.push(" JOIN members m ON m.project_id = tp.project_id AND m.user_id = ")
                    .push_bind(user);
            }
            q.push(" WHERE tp.api_token_id = ").push_bind(token);
            if let Some(project) = only {
                q.push(" AND tp.project_id = ").push_bind(project);
            }
        }
    }
    Some(q)
}

/// The projects a limited access's runs are read from, one at a time: a page then walks each
/// project's own index from the newest run and stops after a page of it. `None` for one that
/// sees all, which has one walk over all runs.
async fn member_projects(
    c: &impl super::Conn,
    scope: Scope,
    only: Option<i64>,
) -> Result<Option<Vec<i64>>> {
    let Some(q) = member_projects_query(scope, only) else {
        return Ok(None);
    };
    Ok(Some(q.column(c).await?))
}

#[derive(FromQueryResult)]
struct CountRow {
    state: String,
    n: i64,
}

async fn fetch_counts(
    c: &impl super::Conn,
    scope: Scope,
    f: &Filters,
    floor: Option<i64>,
) -> Result<BTreeMap<String, i64>> {
    let rows: Vec<CountRow> = counts_query("", scope, f, floor).all(c).await?;
    let mut counts: BTreeMap<String, i64> = STATES.iter().map(|s| ((*s).to_owned(), 0)).collect();
    counts.extend(rows.into_iter().map(|r| (r.state, r.n)));
    Ok(counts)
}

/// The id of the oldest run a search looks at, if the access sees more runs than the window
/// holds at or below `anchor`.
// ponytail: for a member this reads up to a window of ids from each of their projects, then
// merges, so it costs projects times 5,000 ids. Fine for a few projects. Upgrade: a window per
// project, or counting runs per project.
async fn fetch_floor(
    c: &impl super::Conn,
    scope: Scope,
    projects: &Option<Vec<i64>>,
    only: Option<i64>,
    anchor: i64,
) -> Result<Option<i64>> {
    let mut ids: Vec<i64> = Vec::new();
    match projects {
        None => ids = floor_query("", scope, only, anchor).column(c).await?,
        Some(projects) => {
            for &project in projects {
                ids.extend(
                    floor_query("", scope, Some(project), anchor)
                        .column::<i64>(c)
                        .await?,
                );
            }
            ids.sort_unstable_by_key(|id| std::cmp::Reverse(*id));
        }
    }
    let window = usize::try_from(SEARCH_WINDOW).unwrap_or(0);
    Ok((ids.len() > window).then(|| ids[window - 1]))
}

/// One page, and one run more to know whether there is another. An access that sees all has one
/// query. A member's is one per project, each stopping after a page of its own newest runs,
/// merged: a member of one project that holds most of the runs sorts nothing, and a member of a
/// few reads a few pages.
async fn fetch_rows(
    c: &impl super::Conn,
    scope: Scope,
    projects: &Option<Vec<i64>>,
    f: &Filters,
    before: Option<i64>,
    floor: Option<i64>,
    limit: i64,
) -> Result<Vec<Row>> {
    let Some(projects) = projects else {
        return page_query("", scope, f, before, floor, limit).all(c).await;
    };
    let mut rows: Vec<Row> = Vec::new();
    for &project in projects {
        let one = Filters {
            project: Some(project),
            ..f.clone()
        };
        rows.extend(
            page_query("", scope, &one, before, floor, limit)
                .all::<Row>(c)
                .await?,
        );
    }
    rows.sort_unstable_by_key(|r| std::cmp::Reverse(r.id));
    rows.truncate(usize::try_from(limit + 1).unwrap_or(1));
    Ok(rows)
}

/// What one request of the list reads.
pub struct List {
    /// The page, and one run more when there is another page.
    pub rows: Vec<Row>,
    /// Runs per state; only when asked for.
    pub counts: Option<BTreeMap<String, i64>>,
    /// A search looked at the newest runs only.
    pub capped: bool,
}

/// A page of the runs the access sees. `before` is the id of the last run of the page before and
/// `anchor` the newest run the first page of a search showed. One short read: the counts and the
/// page agree, and the one connection is let go before anything else is asked.
pub async fn list(
    db: &Db,
    access: &Access,
    f: &Filters,
    before: Option<i64>,
    anchor: Option<i64>,
    limit: i64,
    with_counts: bool,
) -> Result<List> {
    let scope = Scope::of(access);
    let tx = db.begin().await?;
    let projects = member_projects(&tx, scope, f.project).await?;
    let floor = match f.search {
        Some(_) => {
            let at = anchor.unwrap_or(i64::MAX);
            fetch_floor(&tx, scope, &projects, f.project, at).await?
        }
        None => None,
    };
    let counts = match (with_counts, before) {
        (true, None) => Some(fetch_counts(&tx, scope, f, floor).await?),
        _ => None,
    };
    let rows = fetch_rows(&tx, scope, &projects, f, before, floor, limit).await?;
    tx.commit().await?;
    Ok(List {
        rows,
        counts,
        capped: floor.is_some(),
    })
}

/// The plans of the statements above, for the tests that assert them.
#[cfg(test)]
pub mod plans {
    use super::*;

    const EXPLAIN: &str = "EXPLAIN QUERY PLAN ";

    async fn text(q: Sql, c: &impl super::super::Conn) -> Result<String> {
        Ok(q.rows_as_text(c).await?.join("\n"))
    }

    pub async fn page(
        c: &impl super::super::Conn,
        access: &Access,
        f: &Filters,
        before: Option<i64>,
        floor: Option<i64>,
        limit: i64,
    ) -> Result<String> {
        text(
            page_query(EXPLAIN, Scope::of(access), f, before, floor, limit),
            c,
        )
        .await
    }

    pub async fn counts(
        c: &impl super::super::Conn,
        access: &Access,
        f: &Filters,
        floor: Option<i64>,
    ) -> Result<String> {
        text(counts_query(EXPLAIN, Scope::of(access), f, floor), c).await
    }

    pub async fn floor(
        c: &impl super::super::Conn,
        access: &Access,
        project: Option<i64>,
        anchor: i64,
    ) -> Result<String> {
        text(floor_query(EXPLAIN, Scope::of(access), project, anchor), c).await
    }
}
