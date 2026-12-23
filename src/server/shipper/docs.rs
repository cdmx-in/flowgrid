//! Turning log files, audit rows and run events into documents. The only free text in any of
//! them is a log line, a name or a message written by someone else, and it reaches JSON through
//! serde and nowhere else.

use super::config::{LINE_MAX, Rotation, Settings, index_name, rfc3339};
use crate::server::db::shipping::{AuditRow, EventRow};
use serde_json::{Map, Value, json};
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

/// One document for a `_bulk` request.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub index: String,
    /// The two NDJSON lines, each ending in a newline.
    pub ndjson: Vec<u8>,
}

impl Item {
    pub fn new(index: String, id: String, doc: &Value) -> Self {
        let mut ndjson = serde_json::to_vec(&json!({"create": {"_index": index, "_id": id}}))
            .unwrap_or_default();
        ndjson.push(b'\n');
        ndjson.extend(serde_json::to_vec(doc).unwrap_or_default());
        ndjson.push(b'\n');
        Self { id, index, ndjson }
    }
}

/// One line of a step's log.
#[derive(Debug, PartialEq, Eq)]
pub struct Line {
    /// Byte offset of its first byte in the file.
    pub offset: u64,
    pub text: String,
    /// Bytes cut off the end because the line was too long.
    pub cut: u64,
}

pub struct Read {
    pub lines: Vec<Line>,
    /// Where the next read starts: after the last line looked at, blank ones included.
    pub next: u64,
    /// Whether the file has nothing more to give right now.
    pub at_end: bool,
}

const CHUNK: usize = 64 * 1024;

/// Text of a line: invalid UTF-8 replaced, NUL removed, a trailing carriage return dropped, a
/// cut made on a character boundary and marked.
fn text_of(mut bytes: Vec<u8>, total: u64) -> (String, u64) {
    let capped = total > bytes.len() as u64;
    if capped {
        // Do not leave half a character at the cut.
        if let Err(e) = std::str::from_utf8(&bytes)
            && e.error_len().is_none()
        {
            bytes.truncate(e.valid_up_to());
        }
    } else if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    let mut text = String::from_utf8_lossy(&bytes).replace('\0', "");
    let cut = if capped {
        total - bytes.len() as u64
    } else {
        0
    };
    if cut > 0 {
        text.push_str(&format!(" ... [line truncated, {cut} more bytes]"));
    }
    (text, cut)
}

/// Lines of the file from `from`, at most `max_lines` that are not blank and about `max_bytes`
/// of text. A last line without its newline is read only when `ended`: until then it may
/// still grow. Memory: one chunk, and one line up to `LINE_MAX`, however long the line is.
pub async fn read_lines(
    path: &Path,
    from: u64,
    ended: bool,
    max_lines: usize,
    max_bytes: usize,
) -> std::io::Result<Read> {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Read {
                lines: Vec::new(),
                next: from,
                at_end: true,
            });
        }
        Err(e) => return Err(e),
    };
    file.seek(std::io::SeekFrom::Start(from)).await?;
    let mut chunk = vec![0u8; CHUNK];
    let mut lines = Vec::new();
    let mut size = 0usize;
    let (mut start, mut done) = (from, from);
    let mut kept: Vec<u8> = Vec::new();
    let mut total = 0u64;
    let mut at_end = false;
    'read: loop {
        let n = file.read(&mut chunk).await?;
        if n == 0 {
            at_end = true;
            if total > 0 && ended {
                let (text, cut) = text_of(std::mem::take(&mut kept), total);
                done = start + total;
                if !text.is_empty() {
                    lines.push(Line {
                        offset: start,
                        text,
                        cut,
                    });
                }
            }
            break;
        }
        let mut from_here = 0;
        while let Some(at) = chunk[from_here..n].iter().position(|&b| b == b'\n') {
            let piece = &chunk[from_here..from_here + at];
            let room = LINE_MAX.saturating_sub(kept.len());
            kept.extend_from_slice(&piece[..piece.len().min(room)]);
            total += piece.len() as u64;
            from_here += at + 1;
            let (text, cut) = text_of(std::mem::take(&mut kept), total);
            let end = start + total + 1;
            if !text.is_empty() {
                size += text.len() + 160;
                lines.push(Line {
                    offset: start,
                    text,
                    cut,
                });
            }
            (start, done, total) = (end, end, 0);
            if lines.len() >= max_lines || size >= max_bytes {
                break 'read;
            }
        }
        let rest = &chunk[from_here..n];
        let room = LINE_MAX.saturating_sub(kept.len());
        kept.extend_from_slice(&rest[..rest.len().min(room)]);
        total += rest.len() as u64;
    }
    Ok(Read {
        lines,
        next: done,
        at_end,
    })
}

pub fn step_line(
    instance: &str,
    rotation: Rotation,
    prefix: &str,
    c: &crate::server::db::shipping::Candidate,
    line: &Line,
    now_millis: i64,
) -> Item {
    // `@timestamp` is the run's, so that the same line always makes the same document, whenever it
    // is read. `read_at` is when MillGate read it, and `line_offset` orders the lines of a step.
    let mut doc = json!({
        "@timestamp": rfc3339(c.run_created_at * 1000),
        "read_at": rfc3339(now_millis),
        "event_type": "step_log",
        "instance": instance,
        "run_id": c.run_id,
        "run_number": c.run_number,
        "step_index": c.step_index,
        "step_name": c.step_name,
        "project_id": c.project_id,
        "project_name": c.project_name,
        "line_offset": line.offset,
        "line": line.text,
    });
    if line.cut > 0 {
        doc["truncated"] = json!(true);
    }
    // The run's own time picks the index and is the `@timestamp`: a line has none of its own,
    // and a retry or a restart must make the same document in the same index as the first try.
    Item::new(
        index_name(prefix, rotation, c.run_created_at),
        format!("{instance}-{}-{}-{}", c.run_id, c.step_index, line.offset),
        &doc,
    )
}

pub fn audit_event(instance: &str, rotation: Rotation, prefix: &str, a: &AuditRow) -> Item {
    let mut doc = Map::new();
    doc.insert("@timestamp".into(), json!(rfc3339(a.at * 1000)));
    doc.insert("event_type".into(), json!("audit"));
    doc.insert("instance".into(), json!(instance));
    doc.insert("audit_id".into(), json!(a.id));
    doc.insert("actor".into(), json!(a.actor));
    doc.insert("action".into(), json!(a.action));
    doc.insert("detail".into(), json!(a.detail));
    for (key, value) in [
        ("actor_id", a.actor_id),
        ("user_id", a.user_id),
        ("project_id", a.project_id),
        ("runner_id", a.runner_id),
    ] {
        if let Some(value) = value {
            doc.insert(key.into(), json!(value));
        }
    }
    Item::new(
        index_name(prefix, rotation, a.at),
        format!("{instance}-audit-{}", a.id),
        &Value::Object(doc),
    )
}

pub fn run_event(instance: &str, rotation: Rotation, prefix: &str, e: &EventRow) -> Item {
    let mut doc = json!({
        "@timestamp": rfc3339(e.at * 1000),
        "event_type": "run_event",
        "instance": instance,
        "event": e.event,
        "state": e.state,
        "run_id": e.run_id,
        "run_number": e.run_number,
        "project_id": e.project_id,
        "project_name": e.project_name,
        "trigger": e.trigger,
        "branch": e.branch,
        "commit_sha": e.commit_sha,
    });
    if let Some(name) = &e.runner_name {
        doc["runner_name"] = json!(name);
    }
    if e.event == "finished"
        && let Some(started) = e.started_at
    {
        doc["duration_seconds"] = json!((e.at - started).max(0));
    }
    Item::new(
        index_name(prefix, rotation, e.at),
        format!("{instance}-run-{}", e.id),
        &doc,
    )
}

fn parts(item: &Item) -> Value {
    let doc: Value = item
        .ndjson
        .split(|b| *b == b'\n')
        .nth(1)
        .and_then(|line| serde_json::from_slice(line).ok())
        .unwrap_or_default();
    json!({"index": item.index, "id": item.id, "document": doc})
}

/// One document of each kind, made by the same code as a real one, for the wizard to show.
pub fn samples(s: &Settings, at: i64) -> Value {
    let (instance, rotation, prefix) = (&s.instance, s.rotation, &s.index_prefix);
    let step = step_line(
        instance,
        rotation,
        prefix,
        &crate::server::db::shipping::Candidate {
            run_id: 42,
            step_index: 2,
            step_name: "test".into(),
            run_number: 7,
            run_created_at: at,
            run_state: "running".into(),
            project_id: 3,
            project_name: "billing-api".into(),
            offset: 0,
            finished_at: 0,
        },
        &Line {
            offset: 1840,
            text: "test result: ok. 128 passed; 0 failed".into(),
            cut: 0,
        },
        at * 1000,
    );
    let audit = audit_event(
        instance,
        rotation,
        prefix,
        &AuditRow {
            id: 311,
            at,
            actor_id: Some(1),
            actor: "alice".into(),
            action: "project_added".into(),
            user_id: None,
            project_id: Some(3),
            runner_id: None,
            detail: "pipeline 3f2a9c".into(),
        },
    );
    let event = run_event(
        instance,
        rotation,
        prefix,
        &EventRow {
            id: 960,
            run_id: 42,
            event: "finished".into(),
            state: "success".into(),
            at,
            run_number: 7,
            project_id: 3,
            project_name: "billing-api".into(),
            trigger: "branch".into(),
            branch: "main".into(),
            commit_sha: "9fceb02d0ae598e95dc970b74767f19372d61af8".into(),
            runner_name: Some("builder-1".into()),
            started_at: Some(at - 94),
        },
    );
    json!({"step_log": parts(&step), "audit": parts(&audit), "run_event": parts(&event)})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of our own under `target`, not the system's temporary one.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-data");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{name}-{}", std::process::id()))
    }

    async fn read(content: &[u8], ended: bool) -> Read {
        let path = scratch(&format!("lines-{}", content.len()));
        std::fs::write(&path, content).unwrap();
        let out = read_lines(&path, 0, ended, 1000, usize::MAX).await.unwrap();
        std::fs::remove_file(path).unwrap();
        out
    }

    #[test]
    fn the_same_line_always_makes_the_same_document() {
        let c = crate::server::db::shipping::Candidate {
            run_id: 9,
            step_index: 1,
            step_name: "build".into(),
            run_number: 3,
            run_created_at: 1_767_225_599,
            run_state: "running".into(),
            project_id: 2,
            project_name: "p".into(),
            offset: 0,
            finished_at: 0,
        };
        let line = Line {
            offset: 40,
            text: "hello".into(),
            cut: 0,
        };
        let make = |read_at: i64| {
            let item = step_line("i", Rotation::Daily, "p", &c, &line, read_at);
            let mut doc: Value =
                serde_json::from_slice(item.ndjson.split(|b| *b == b'\n').nth(1).unwrap()).unwrap();
            let read = doc.as_object_mut().unwrap().remove("read_at").unwrap();
            (item.index, item.id, doc, read)
        };
        let (a, b) = (make(1_800_000_000_000), make(1_900_000_000_000));
        // Everything but the time it was read: the index, the `_id`, the `@timestamp`, the rest.
        assert_eq!((&a.0, &a.1, &a.2), (&b.0, &b.1, &b.2));
        assert_ne!(a.3, b.3);
        assert_eq!(a.2["@timestamp"], "2025-12-31T23:59:59.000Z");
        assert_eq!(a.2["line_offset"], 40);
    }

    #[tokio::test]
    async fn lines_split_on_newline_and_are_never_merged() {
        let r = read(b"one\ntwo\r\n\n\nthree\n", false).await;
        let got: Vec<_> = r
            .lines
            .iter()
            .map(|l| (l.offset, l.text.as_str()))
            .collect();
        assert_eq!(got, [(0, "one"), (4, "two"), (11, "three")]);
        assert_eq!(r.next, 17);
    }

    #[tokio::test]
    async fn a_line_still_being_written_waits_until_the_run_has_ended() {
        let r = read(b"done\npart", false).await;
        assert_eq!((r.lines.len(), r.next), (1, 5));
        let r = read(b"done\npart", true).await;
        assert_eq!((r.lines.len(), r.next), (2, 9));
    }

    #[tokio::test]
    async fn invalid_utf8_is_replaced_and_nul_removed() {
        let r = read(b"a\xffb\0c\xe2\x82\n", false).await;
        assert_eq!(r.lines[0].text, "a\u{fffd}bc\u{fffd}");
    }

    #[tokio::test]
    async fn a_giant_line_is_cut_with_a_marker_and_costs_one_line_of_memory() {
        let mut content = vec![b'x'; 5 * 1024 * 1024];
        content.extend(b"\nnext\n");
        let r = read(&content, false).await;
        assert_eq!(r.lines.len(), 2);
        let first = &r.lines[0];
        assert!(first.text.starts_with("xxxx") && first.text.contains("[line truncated"));
        assert!(first.text.len() < LINE_MAX + 100, "{}", first.text.len());
        assert_eq!(first.cut, 5 * 1024 * 1024 - LINE_MAX as u64);
        assert_eq!(
            r.lines[1],
            Line {
                offset: 5 * 1024 * 1024 + 1,
                text: "next".into(),
                cut: 0
            }
        );
    }

    #[tokio::test]
    async fn a_cut_never_leaves_half_a_character() {
        let mut content = "é".repeat(LINE_MAX).into_bytes();
        content.push(b'\n');
        let r = read(&content, false).await;
        let text = &r.lines[0].text;
        assert!(!text.contains('\u{fffd}'), "a character was split");
        assert!(text.contains("[line truncated"));
    }

    #[tokio::test]
    async fn reading_stops_at_the_batch_limit_and_resumes_there() {
        let path = scratch("lines-limit");
        std::fs::write(&path, b"a\nb\nc\nd\n").unwrap();
        let first = read_lines(&path, 0, false, 2, usize::MAX).await.unwrap();
        assert_eq!((first.lines.len(), first.next), (2, 4));
        let rest = read_lines(&path, first.next, false, 10, usize::MAX)
            .await
            .unwrap();
        let got: Vec<_> = rest.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(got, ["c", "d"]);
        std::fs::remove_file(path).unwrap();
    }
}
