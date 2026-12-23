//! The shipper: reads what is new, sends it in batches, moves the checkpoints. It runs in a task
//! of its own, never holds the database across a network call, and holds at most one batch
//! in memory however far behind it is.

use super::client::{Body, Conn, Failure, Kind, Reply, clean, failure, stored_auth};
use super::config::Settings;
use super::docs::{self, Item};
use super::{Tuning, state_of};
use crate::server::db::Access;
use crate::server::db::shipping::{self, Advance, StepProgress};
use crate::server::{App, now};
use reqwest::Method;
use std::sync::Arc;
use std::time::Duration;

/// A finished run's logs are looked at for this long after it ended before the step is done.
const SETTLE_SECS: i64 = 30;
/// Steps looked at in one go, and pages of them in one batch.
const CANDIDATES: i64 = 200;
const MAX_PAGES: usize = 25;
/// Batches of one kind in one cycle, so that a long backlog does not starve the others.
const BATCHES_PER_KIND: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stream {
    RunEvents,
    Audit,
    StepLogs,
}

struct Batch {
    items: Vec<Item>,
    advance: Advance,
}

/// What the loop remembers between cycles.
#[derive(Default)]
pub struct Loop {
    conn: Option<(String, Arc<Conn>)>,
    /// The connection whose cluster was asked its name and version, for the status page.
    announced: Option<String>,
    failures: u32,
    /// The step looked at last, so that the next page starts after it.
    cursor: (i64, i64),
    /// The reset counter the cursor belongs to.
    seen: u64,
}

/// Why a batch was given up without being committed.
enum Aborted {
    /// Shipping was turned off or paused, or the checkpoints were reset.
    Stopped,
    /// The settings that make a batch (address, sign-in, prefix, rotation, name) were changed
    /// while it waited to be retried: make it again from the new ones, at once.
    Changed,
}

fn jitter(max: Duration) -> Duration {
    let mut bytes = [0u8; 8];
    let _ = aws_lc_rs::rand::fill(&mut bytes);
    let fraction = (u64::from_le_bytes(bytes) % 1000) as f64 / 1000.0;
    max.mul_f64(fraction)
}

/// Exponential, with a cap, and half of it random: never less than half the nominal delay, so
/// that a struggling cluster is not hammered, and never all clients at the same moment.
pub fn backoff(tuning: &Tuning, attempt: u32) -> Duration {
    let nominal = tuning
        .backoff_base
        .saturating_mul(1u32 << attempt.min(16))
        .min(tuning.backoff_cap);
    nominal / 2 + jitter(nominal / 2)
}

fn fingerprint(s: &Settings) -> String {
    format!(
        "{}|{}|{}|{}|{:?}",
        s.url,
        s.ca_pem,
        s.auth_kind.as_str(),
        s.username,
        s.sealed_secret
    )
}

/// What a batch is made from and sent with: a change of any of it ends the retries of the batch.
fn batch_fingerprint(s: &Settings) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        fingerprint(s),
        s.index_prefix,
        s.rotation.as_str(),
        s.instance,
        s.gzip
    )
}

/// The connection for these settings, built again only when what it depends on changed.
fn connection(app: &App, state: &mut Loop, s: &Settings) -> Result<Arc<Conn>, Failure> {
    let key = fingerprint(s);
    if let Some((have, conn)) = &state.conn
        && *have == key
    {
        return Ok(conn.clone());
    }
    let auth = stored_auth(app, s).map_err(|_| {
        failure(
            Kind::Other,
            None,
            "",
            "the stored credentials cannot be opened",
            &[],
        )
    })?;
    let conn = Arc::new(Conn::new(&s.url, &s.ca_pem, &auth, &app.shipping.tuning())?);
    state.conn = Some((key, conn.clone()));
    Ok(conn)
}

fn ready(s: &Settings) -> bool {
    s.enabled && !s.paused && !s.url.is_empty() && s.kinds.any()
}

fn is_final(state: &str) -> bool {
    shipping::TERMINAL_STATES.contains(&state)
}

/// Documents of one kind that have not been sent. `None` when there is nothing to do.
async fn collect(
    app: &App,
    s: &Settings,
    stream: Stream,
    cursor: &mut (i64, i64),
) -> anyhow::Result<Option<Batch>> {
    let access = Access::system();
    let (max_docs, max_bytes) = (s.batch_documents, s.batch_bytes);
    let mut items: Vec<Item> = Vec::new();
    let mut bytes = 0usize;
    let full = |items: &Vec<Item>, bytes: usize| items.len() >= max_docs || bytes >= max_bytes;
    match stream {
        Stream::Audit | Stream::RunEvents => {
            let name = if stream == Stream::Audit {
                "audit_events"
            } else {
                "run_events"
            };
            let Some(after) = shipping::high_water(&app.store, &access, name).await? else {
                return Ok(None);
            };
            let limit = i64::try_from(max_docs).unwrap_or(500);
            let mut last = after;
            // Before the read of the run events, never after: see `newest_event`.
            let newest = shipping::newest_event(&app.store, &access).await?;
            if stream == Stream::Audit {
                for row in shipping::audit_after(&app.store, &access, after, limit).await? {
                    if full(&items, bytes) {
                        break;
                    }
                    let item = docs::audit_event(&s.instance, s.rotation, &s.index_prefix, &row);
                    bytes += item.ndjson.len();
                    (last, items) = (row.id, push(items, item));
                }
            } else {
                for row in shipping::run_events_after(&app.store, &access, after, limit).await? {
                    if full(&items, bytes) {
                        break;
                    }
                    let item = docs::run_event(&s.instance, s.rotation, &s.index_prefix, &row);
                    bytes += item.ndjson.len();
                    (last, items) = (row.id, push(items, item));
                }
            }
            if items.is_empty() {
                // Run events are a few of the events: with none new, the others after the
                // checkpoint would be walked again at every pass until the next run. Move past
                // them instead; nothing is sent.
                if stream == Stream::RunEvents && newest > after {
                    return Ok(Some(Batch {
                        items,
                        advance: Advance::RunEvents(newest),
                    }));
                }
                return Ok(None);
            }
            let advance = if stream == Stream::Audit {
                Advance::Audit(last)
            } else {
                Advance::RunEvents(last)
            };
            Ok(Some(Batch { items, advance }))
        }
        Stream::StepLogs => {
            let at = now();
            let mut progress = Vec::new();
            'pages: for _ in 0..MAX_PAGES {
                if full(&items, bytes) {
                    break;
                }
                let page =
                    shipping::candidates(&app.store, &access, s.first_run_id, *cursor, CANDIDATES)
                        .await?;
                let short = i64::try_from(page.len()).is_ok_and(|n| n < CANDIDATES);
                for c in page {
                    // The cursor stays at the last step finished with: this one is looked at again.
                    if full(&items, bytes) {
                        break 'pages;
                    }
                    let ended = is_final(&c.run_state);
                    let path = app
                        .data_dir
                        .join(format!("logs/{}-{}.log", c.run_id, c.step_index));
                    let from = u64::try_from(c.offset).unwrap_or(0);
                    let read = docs::read_lines(
                        &path,
                        from,
                        ended,
                        max_docs - items.len(),
                        max_bytes.saturating_sub(bytes),
                    )
                    .await?;
                    let millis = at * 1000;
                    // What is not taken now is read again next time, from where it starts.
                    let (mut next, mut complete) = (read.next, read.at_end);
                    for line in &read.lines {
                        if full(&items, bytes) {
                            (next, complete) = (line.offset, false);
                            break;
                        }
                        let item = docs::step_line(
                            &s.instance,
                            s.rotation,
                            &s.index_prefix,
                            &c,
                            line,
                            millis,
                        );
                        bytes += item.ndjson.len();
                        items.push(item);
                    }
                    let settled = ended && complete && c.finished_at + SETTLE_SECS <= at;
                    if next != from || settled {
                        progress.push(StepProgress {
                            run_id: c.run_id,
                            step_index: c.step_index,
                            offset: i64::try_from(next).unwrap_or(i64::MAX),
                            done: settled,
                        });
                    }
                    if !complete {
                        break 'pages;
                    }
                    *cursor = (c.run_id, c.step_index);
                }
                if short {
                    // The end: the next pass begins again at the oldest.
                    *cursor = (0, 0);
                    break;
                }
            }
            if items.is_empty() && progress.is_empty() {
                return Ok(None);
            }
            Ok(Some(Batch {
                items,
                advance: Advance::Steps(progress),
            }))
        }
    }
}

fn push(mut items: Vec<Item>, item: Item) -> Vec<Item> {
    items.push(item);
    items
}

#[derive(Default)]
struct Tally {
    delivered: i64,
    skipped: i64,
}

/// Per-item answers of a bulk call, in request order. `Err` if the answer is not that.
fn item_statuses(reply: &Reply, expected: usize) -> Option<Vec<(u16, String)>> {
    let items = reply.json.as_ref()?.get("items")?.as_array()?;
    if items.len() != expected {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let result = item.as_object()?.values().next()?;
            let status = u16::try_from(result.get("status")?.as_i64()?).ok()?;
            let kind = result
                .get("error")
                .and_then(|e| e.get("type"))
                .and_then(|t| t.as_str())
                .unwrap_or_default();
            Some((status, clean(kind, &[])))
        })
        .collect()
}

/// A document the cluster will never take as it is: it is counted, logged without its content,
/// and left behind, so that it cannot hold the stream up for ever. **Only** a refusal of the
/// document itself: its fields do not fit the mapping, or it does not parse. Every other error,
/// a 400 too (a shard limit, a closed index, a bad index name, an alias with no write index, a
/// strict mapping in a template of someone else's), is about the cluster or how it is set up,
/// and is the same for every document after it: skipping those would throw the logs away. They
/// are retried with back-off, nothing moves, and the page shows the error.
fn skippable(status: u16, error_type: &str) -> bool {
    status == 400
        && matches!(
            error_type,
            "mapper_parsing_exception" | "document_parsing_exception"
        )
}

/// Sends the batch until every item is delivered or given up on. Only the items that failed are
/// sent again. `Err(Aborted)` if shipping was stopped meanwhile.
async fn deliver(
    app: &App,
    conn: &Conn,
    s: &Settings,
    items: &[Item],
    generation: u64,
) -> Result<Tally, Aborted> {
    let tuning = app.shipping.tuning();
    let made_from = batch_fingerprint(s);
    let mut tally = Tally::default();
    let mut pending: Vec<usize> = (0..items.len()).collect();
    // How many items one request carries. Halved when the cluster says 413.
    let mut chunk = items.len().max(1);
    let mut attempt = 0u32;
    while !pending.is_empty() {
        let now_state = shipping::load(&app.store, &Access::system())
            .await
            .map_err(|_| Aborted::Stopped)?;
        if !ready(&now_state) || app.shipping.generation() != generation {
            return Err(Aborted::Stopped);
        }
        if batch_fingerprint(&now_state) != made_from {
            return Err(Aborted::Changed);
        }
        let send: Vec<usize> = pending.iter().copied().take(chunk).collect();
        let body: Vec<u8> = send
            .iter()
            .flat_map(|&i| items[i].ndjson.iter().copied())
            .collect();
        let sent = conn
            .call(
                Method::POST,
                &["_bulk"],
                &[("filter_path", "errors,items.*.status,items.*.error.type")],
                Some(Body {
                    bytes: body,
                    content_type: "application/x-ndjson",
                    gzip: s.gzip,
                }),
            )
            .await;
        let problem = match sent {
            Err(failure) => Some(failure),
            Ok(reply) if reply.status == 413 && send.len() > 1 => {
                chunk = (send.len() / 2).max(1);
                None
            }
            Ok(reply) if reply.status != 200 => {
                let mut failure = conn.fail(&reply);
                // The hint is kept. The reason can quote the documents sent: log lines.
                failure.reason.clear();
                Some(failure)
            }
            Ok(reply) => match item_statuses(&reply, send.len()) {
                None => Some(failure(
                    Kind::NotOpensearch,
                    Some(200),
                    "",
                    "",
                    conn.secrets(),
                )),
                Some(results) => {
                    let mut retried = 0u64;
                    let mut first_error: Option<(u16, String)> = None;
                    for (&i, (status, error_type)) in send.iter().zip(results) {
                        match status {
                            200..=299 | 409 => {
                                // 409: this `_id` is already there. It is delivered.
                                tally.delivered += 1;
                                pending.retain(|&p| p != i);
                            }
                            status if skippable(status, &error_type) => {
                                tracing::warn!(id = %items[i].id, status, error_type, "document skipped: the cluster refuses it");
                                tally.skipped += 1;
                                pending.retain(|&p| p != i);
                                app.shipping.note_skip(status, &error_type);
                            }
                            status => {
                                retried += 1;
                                first_error.get_or_insert((status, error_type));
                            }
                        }
                    }
                    app.shipping.note_retried(retried);
                    first_error.map(|(status, error_type)| {
                        // Per item, the type only: its reason can quote the document.
                        let kind = match status {
                            429 => Kind::RateLimited,
                            403 => Kind::Forbidden,
                            401 => Kind::Unauthorized,
                            404 => Kind::NotFound,
                            400..=499 => Kind::BadRequest,
                            _ => Kind::ServerError,
                        };
                        failure(kind, Some(status), &error_type, "", conn.secrets())
                    })
                }
            },
        };
        match problem {
            None => {
                app.shipping.note_ok();
                if pending.is_empty() {
                    break;
                }
                attempt = 0;
                continue;
            }
            Some(failure) => {
                tracing::warn!(error = %failure, retrying = pending.len(), "bulk request failed");
                app.shipping.note_error(&failure);
            }
        }
        let wait = backoff(&tuning, attempt);
        attempt += 1;
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = app.shipping.wake.notified() => {}
        }
    }
    Ok(tally)
}

/// What one pass over the streams did.
pub enum Pass {
    /// Nothing was configured, or nothing was new.
    Idle,
    /// Documents were sent: look again at once.
    Busy,
    /// Could not even start: no usable connection.
    Failed,
}

/// One pass: every enabled stream, up to a bounded number of batches each.
pub async fn cycle(app: &App, state: &mut Loop) -> Pass {
    let access = Access::system();
    let s = match shipping::load(&app.store, &access).await {
        Ok(s) => s,
        Err(error) => {
            tracing::error!(error = %error, "shipper cannot read its settings");
            return Pass::Failed;
        }
    };
    app.shipping.set_state(state_of(&s));
    if !ready(&s) {
        state.conn = None;
        return Pass::Idle;
    }
    let conn = match connection(app, state, &s) {
        Ok(conn) => conn,
        Err(failure) => {
            app.shipping.note_error(&failure);
            return Pass::Failed;
        }
    };
    // Once per connection: which cluster this is. A failure here says nothing, the batches will.
    let key = fingerprint(&s);
    if state.announced.as_deref() != Some(key.as_str())
        && let Ok(reply) = conn.call(Method::GET, &[], &[], None).await
        && reply.status == 200
        && let Some(info) = reply.json
    {
        let name = info["cluster_name"].as_str().unwrap_or_default();
        let version = info
            .pointer("/version/number")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        app.shipping.note_cluster(format!("{name} {version}"));
        state.announced = Some(key);
    }
    if matches!(
        shipping::high_water(&app.store, &access, "audit_events").await,
        Ok(None)
    ) {
        let _ = seed(app, &s).await;
    }
    let generation = app.shipping.generation();
    if state.seen != generation {
        // A reset: start at the oldest step again.
        (state.seen, state.cursor) = (generation, (0, 0));
    }
    let mut busy = false;
    let streams = [
        (Stream::RunEvents, s.kinds.run_events),
        (Stream::Audit, s.kinds.audit_events),
        (Stream::StepLogs, s.kinds.step_logs),
    ];
    for (stream, wanted) in streams {
        if !wanted {
            continue;
        }
        for _ in 0..BATCHES_PER_KIND {
            let batch = match collect(app, &s, stream, &mut state.cursor).await {
                Ok(Some(batch)) => batch,
                Ok(None) => break,
                Err(error) => {
                    tracing::error!(
                        error = format!("{error:#}"),
                        "shipper cannot read what is new"
                    );
                    return Pass::Failed;
                }
            };
            app.shipping
                .note_buffered(batch.items.iter().map(|i| i.ndjson.len()).sum());
            let was_full = batch.items.len() >= s.batch_documents;
            let tally = if batch.items.is_empty() {
                Tally::default()
            } else {
                match deliver(app, &conn, &s, &batch.items, generation).await {
                    Ok(tally) => tally,
                    Err(Aborted::Stopped) => return Pass::Idle,
                    Err(Aborted::Changed) => return Pass::Busy,
                }
            };
            // A reset while the batch was in the air: its checkpoints are no longer true. The
            // commit asks again inside its transaction, which nothing can get in front of.
            let kept = shipping::commit(
                &app.store,
                &access,
                &batch.advance,
                tally.delivered,
                tally.skipped,
                now(),
                || app.shipping.generation() == generation,
            )
            .await;
            match kept {
                Ok(true) => {}
                Ok(false) => return Pass::Idle,
                Err(error) => {
                    tracing::error!(error = %error, "shipper cannot save its checkpoints");
                    return Pass::Failed;
                }
            }
            app.shipping.note_buffered(0);
            busy |= !batch.items.is_empty();
            if stream == Stream::StepLogs {
                let _ = shipping::advance_watermark(&app.store, &access).await;
            }
            if !was_full && !(stream == Stream::StepLogs && state.cursor != (0, 0)) {
                break;
            }
        }
    }
    if busy { Pass::Busy } else { Pass::Idle }
}

/// The streams of a destination start where the first turn-on put them.
pub async fn seed(app: &App, s: &Settings) -> crate::server::db::Result<()> {
    shipping::seed(&app.store, &Access::system(), s.ship_existing).await
}

/// The task. It is started once with the server, and sleeps while shipping is off.
pub fn start(app: App) {
    tokio::spawn(async move {
        let mut state = Loop::default();
        loop {
            let tuning = app.shipping.tuning();
            let wait = match cycle(&app, &mut state).await {
                Pass::Busy => Duration::ZERO,
                Pass::Idle => {
                    state.failures = 0;
                    match (
                        tuning.idle,
                        shipping::load(&app.store, &Access::system()).await,
                    ) {
                        (Some(idle), _) => idle,
                        (None, Ok(s)) => Duration::from_secs(s.flush_seconds.max(1)),
                        (None, Err(_)) => Duration::from_secs(2),
                    }
                }
                Pass::Failed => {
                    state.failures += 1;
                    backoff(&tuning, state.failures)
                }
            };
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = app.shipping.wake.notified() => {}
            }
        }
    });
}
