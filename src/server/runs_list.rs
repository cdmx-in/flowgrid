//! The Jobs list: every run the caller may see, newest first, with a count per state.
//!
//! This file parses the request and shapes the page; the SQL, with the caller's access in it,
//! is `db::runs_list`. Nothing is filtered afterwards in Rust, so a count, a search, a cursor or
//! an error cannot say anything about a project the caller may not see.

use super::api::bad;
use super::auth::{Caller, Role};
use super::db::Access;
use super::db::runs_list::{self as store, Filters};
use super::tokens::Via;
use super::{App, Fail, queue};
use axum::Extension;
use axum::extract::{Json, Query, State};
use axum::http::Uri;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

pub(super) use super::db::runs_list::STATES;
const KINDS: [&str; 4] = ["manual", "branch", "tag", "pr"];

pub(super) const DEFAULT_LIMIT: i64 = 25;
pub(super) const MAX_LIMIT: i64 = 50;
const MAX_TEXT: usize = 100;
const MESSAGE_CHARS: usize = 200;
const ERROR_CHARS: usize = 300;

/// Where the next page starts: the last run id of the page before. A search also carries the
/// newest run its first page showed, the `anchor`, so that every page of it looks at the same
/// window of runs even as new ones arrive. Both are plain numbers and mean nothing but a
/// position: access is applied in the SQL, whatever the cursor says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Cursor {
    last: i64,
    anchor: Option<i64>,
}

impl Cursor {
    fn text(self) -> String {
        match self.anchor {
            Some(anchor) => format!("{}.{anchor}", self.last),
            None => self.last.to_string(),
        }
    }

    /// `12` or `12.40`, digits only. Anything else is `None`.
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let last = id(parts.next()?)?;
        let anchor = parts.next().map(id);
        (parts.next().is_none() && anchor != Some(None)).then_some(Cursor {
            last,
            anchor: anchor.flatten(),
        })
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Request {
    pub(super) filters: Filters,
    limit: i64,
    before: Option<Cursor>,
    /// `counts=0` leaves the counts out: a list that has them elsewhere does not ask again.
    counts: bool,
}

/// A positive number, in digits.
fn id(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| *n > 0)
}

fn time(text: &str) -> Option<i64> {
    text.parse().ok().filter(|n| *n >= 0)
}

fn text(text: &str) -> Result<Option<String>, Fail> {
    let text = text.trim();
    if text.chars().count() > MAX_TEXT {
        return Err(bad("text filters take at most 100 characters"));
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// Query parameters into typed values. Anything unknown, repeated or malformed is a 400.
fn parse(pairs: Vec<(String, String)>) -> Result<Request, Fail> {
    let mut seen = Vec::new();
    let mut req = Request {
        filters: Filters::default(),
        limit: DEFAULT_LIMIT,
        before: None,
        counts: true,
    };
    for (key, value) in pairs {
        if seen.contains(&key) {
            return Err(bad("a parameter was given twice"));
        }
        let f = &mut req.filters;
        match key.as_str() {
            "state" => {
                for word in value.split(',').filter(|w| !w.is_empty()) {
                    let state = STATES.iter().find(|s| **s == word);
                    f.states.push(state.ok_or(bad("state: not a run state"))?);
                }
                f.states.sort_unstable();
                f.states.dedup();
            }
            "project" => f.project = Some(id(&value).ok_or(bad("project: a project number"))?),
            "runner" => f.runner = Some(id(&value).ok_or(bad("runner: a runner number"))?),
            "kind" => {
                let kind = KINDS.iter().find(|k| **k == value);
                f.kind = Some(kind.ok_or(bad("kind: manual, branch, tag or pr"))?);
            }
            "branch" => f.branch = text(&value)?,
            "q" => f.search = text(&value)?,
            "from" => f.from = Some(time(&value).ok_or(bad("from: seconds since 1970"))?),
            "to" => f.to = Some(time(&value).ok_or(bad("to: seconds since 1970"))?),
            "limit" => {
                let n: i64 = value
                    .parse()
                    .map_err(|_| bad("limit: a number from 1 to 50"))?;
                if n < 1 {
                    return Err(bad("limit: a number from 1 to 50"));
                }
                req.limit = n.min(MAX_LIMIT);
            }
            "before" => {
                req.before = Some(Cursor::parse(&value).ok_or(bad("before: not a cursor"))?);
            }
            "counts" => match value.as_str() {
                "0" => req.counts = false,
                "1" => req.counts = true,
                _ => return Err(bad("counts: 0 or 1")),
            },
            _ => return Err(bad("unknown parameter")),
        }
        seen.push(key);
    }
    if let (Some(from), Some(to)) = (req.filters.from, req.filters.to)
        && from > to
    {
        return Err(bad("from is after to"));
    }
    Ok(req)
}

#[derive(Serialize)]
pub struct Item {
    id: i64,
    number: i64,
    project_id: i64,
    project: String,
    state: String,
    kind: String,
    /// The branch, the tag, or the pull request number, as the forge named it.
    ref_name: String,
    branch: String,
    sha: String,
    /// First line, cut short.
    message: String,
    author: String,
    runner_id: Option<i64>,
    runner: Option<String>,
    created_at: i64,
    started_at: Option<i64>,
    finished_at: Option<i64>,
    /// Why a run that did not succeed ended, cut short. Empty while it waits.
    error: String,
    /// Why a queued run has not started. Only queued runs have one.
    waiting: Option<String>,
    cancelling: bool,
    /// What this caller may do now, by the same rule as the cancel route.
    can_cancel: bool,
    /// `''` for a build, `security` for the server's own check.
    gate: String,
}

#[derive(Serialize)]
pub struct Page {
    items: Vec<Item>,
    /// Pass as `before` for the next page. Absent on the last one.
    next: Option<String>,
    /// Runs per state. Left out (`null`) on any page after the first, and when `counts=0`.
    counts: Option<BTreeMap<String, i64>>,
    /// A search looked at the newest runs only.
    search_capped: bool,
}

/// First line, at most `max` characters, with `…` where it was cut.
fn first_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

pub async fn list(
    State(app): State<App>,
    Extension(user): Extension<Caller>,
    uri: Uri,
) -> Result<Json<Page>, Fail> {
    let pairs = Query::<Vec<(String, String)>>::try_from_uri(&uri)
        .map_err(|_| bad("the query string is not valid"))?;
    let req = parse(pairs.0)?;
    let before = req.before.map(|c| c.last);
    let anchor = req.before.and_then(|c| c.anchor);
    let f = &req.filters;

    let store::List {
        mut rows,
        counts,
        capped,
    } = store::list(
        &app.store,
        &Access::of(&user),
        f,
        before,
        anchor,
        req.limit,
        req.counts,
    )
    .await?;

    let limit = usize::try_from(req.limit).unwrap_or(1);
    let more = rows.len() > limit;
    rows.truncate(limit);
    // A search keeps the window it began with: its anchor is the newest run of its first page.
    let anchor = f
        .search
        .as_ref()
        .and_then(|_| anchor.or(rows.first().map(|r| r.id)));
    let next = match (more, rows.last()) {
        (true, Some(last)) => Some(
            Cursor {
                last: last.id,
                anchor,
            }
            .text(),
        ),
        _ => None,
    };

    // A reason per project and labels, not per run: at most one question for each of the
    // (at most 50) rows of this page, and none for a run that is not queued.
    let mut reasons: HashMap<(i64, String, String), String> = HashMap::new();
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let queued = r.state == "queued";
        let waiting = if !queued {
            None
        } else if !r.error.is_empty() {
            Some(first_line(&r.error, ERROR_CHARS))
        } else {
            let key = (r.project_id, r.pool.clone(), r.labels.clone());
            if !reasons.contains_key(&key) {
                let why = queue::waiting_reason(&app, r.project_id, &r.pool, &r.labels).await?;
                reasons.insert(key.clone(), why);
            }
            reasons.get(&key).cloned()
        };
        // A token acts with no more than its scope allows: a read token never cancels.
        let role = Role::parse(&r.role).unwrap_or(Role::Viewer);
        let role = match &user.via {
            Via::Token(t) => role.min(t.scope.cap()),
            Via::Session => role,
        };
        let live = queued || r.state == "running";
        items.push(Item {
            can_cancel: role >= Role::Operator && live && !r.cancelling,
            error: if queued {
                String::new()
            } else {
                first_line(&r.error, ERROR_CHARS)
            },
            message: first_line(&r.message, MESSAGE_CHARS),
            waiting,
            id: r.id,
            number: r.number,
            project_id: r.project_id,
            project: r.project,
            state: r.state,
            kind: r.kind,
            ref_name: r.ref_name,
            branch: r.branch,
            sha: r.sha,
            author: r.author,
            runner_id: r.runner_id,
            runner: r.runner,
            created_at: r.created_at,
            started_at: r.started_at,
            finished_at: r.finished_at,
            cancelling: r.cancelling,
            gate: r.gate,
        });
    }
    Ok(Json(Page {
        items,
        next,
        counts,
        search_capped: capped,
    }))
}

/// For the tests: a query string, parsed as a request would be.
#[cfg(test)]
pub(super) fn parse_query(query: &str) -> Request {
    let pairs = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    parse(pairs)
        .ok()
        .unwrap_or_else(|| panic!("{query} does not parse"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(query: &str) -> Vec<(String, String)> {
        query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (k.to_owned(), v.to_owned())
            })
            .collect()
    }

    #[test]
    fn parameters_become_typed_filters_or_a_400() {
        let req = parse(pairs(
            "state=running,queued,running&project=3&kind=pr&limit=500&from=5&to=9",
        ))
        .ok()
        .unwrap();
        assert_eq!(req.limit, MAX_LIMIT);
        assert_eq!(req.filters.states, ["queued", "running"]);
        assert_eq!(req.filters.project, Some(3));
        assert_eq!(parse(pairs("")).ok().unwrap().limit, DEFAULT_LIMIT);
        let long = "a".repeat(101);
        for case in [
            "state=nope",
            "state=running,x",
            "project=0",
            "project=-1",
            "project=a",
            "runner=0",
            "kind=push",
            "limit=0",
            "limit=x",
            "limit=-3",
            "from=-1",
            "from=9&to=5",
            "x=1",
            "state=running&state=queued",
            "counts=2",
            "counts=",
            "before=1.2.3",
            "before=",
            "before=-1",
            &format!("branch={long}"),
            &format!("q={long}"),
        ] {
            assert!(parse(pairs(case)).is_err(), "{case}");
        }
        // Empty or blank text filters mean none.
        let blank = parse(vec![
            ("q".into(), "  ".into()),
            ("branch".into(), String::new()),
        ]);
        assert_eq!(blank.ok().unwrap().filters, Filters::default());
    }

    #[test]
    fn a_cursor_is_one_or_two_plain_numbers() {
        let parse = |text| Cursor::parse(text);
        assert_eq!(
            parse("12"),
            Some(Cursor {
                last: 12,
                anchor: None
            })
        );
        assert_eq!(
            parse("12.40"),
            Some(Cursor {
                last: 12,
                anchor: Some(40)
            })
        );
        assert_eq!(
            parse("007"),
            Some(Cursor {
                last: 7,
                anchor: None
            })
        );
        assert_eq!(
            Cursor {
                last: 12,
                anchor: Some(40)
            }
            .text(),
            "12.40"
        );
        assert_eq!(
            Cursor {
                last: 12,
                anchor: None
            }
            .text(),
            "12"
        );
        for bad in [
            "",
            "0",
            "-5",
            "+5",
            "1.",
            ".5",
            "1.0",
            "1.2.3",
            " 5",
            "5 ",
            "a",
            "0x10",
            "1e3",
            "1,2",
            "99999999999999999999",
            "５",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
        let req = parse_query("before=9.30&counts=0");
        assert_eq!(
            req.before,
            Some(Cursor {
                last: 9,
                anchor: Some(30)
            })
        );
        assert!(!req.counts);
        assert!(parse_query("").counts);
    }

    #[test]
    fn wildcards_in_a_search_are_text() {
        let f = Filters {
            search: Some(r"50%_off\".into()),
            ..Filters::default()
        };
        assert_eq!(
            f.search_patterns(),
            Some((r"%50\%\_off\\%".into(), r"50\%\_off\\%".into()))
        );
    }

    #[test]
    fn long_text_is_cut_on_a_character_and_a_line() {
        assert_eq!(first_line("one\ntwo", 10), "one");
        assert_eq!(first_line("ééééé", 5), "ééééé");
        assert_eq!(first_line("éééééé", 5), "éééé…");
        assert_eq!(first_line("", 5), "");
    }
}
