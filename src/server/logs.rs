//! One append-only file per step.

use super::Inner;
use crate::mask::Masker;
use crate::protocol::LOG_CAP;
use std::io::SeekFrom;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// What a page load returns of one step's log, at most. A step may hold 10 MiB, and a run has up
/// to 33 steps: without a cap, one request for a run would build hundreds of MiB.
pub const STEP_VIEW: usize = 256 * 1024;
/// The same for all the steps of a run together: the steps share it, each up to `STEP_VIEW`.
pub const RUN_VIEW: usize = 2 * 1024 * 1024;
/// What the live stream sends of one step in one tick, and of all steps together.
pub const STREAM_STEP: usize = 64 * 1024;
pub const STREAM_TICK: usize = 256 * 1024;

fn path(app: &Inner, run_id: i64, step_index: i64) -> PathBuf {
    app.data_dir.join(format!("logs/{run_id}-{step_index}.log"))
}

async fn len(path: &PathBuf) -> std::io::Result<u64> {
    match tokio::fs::metadata(path).await {
        Ok(meta) => Ok(meta.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e),
    }
}

/// One append at a time. The length that decides what to skip and what to cap is read from the
/// file, so two requests that overlap would both see the old length and both write: more than
/// the cap, and the same bytes twice.
// ponytail: one lock for every step. An append is one chunk of at most 256 KiB; a lock for each
// file if the log traffic of many runners ever waits on it.
static APPEND: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Appends what the runner sent from `offset`, and returns the offset wanted next.
/// Resending is harmless: bytes already stored are skipped.
///
/// What `masker` knows is overwritten with `*` of the same length, so that the runner's offsets
/// still hold. The runner has masked already: this is for one that failed to.
pub async fn append(
    app: &Inner,
    run_id: i64,
    step_index: i64,
    offset: u64,
    data: &[u8],
    masker: &Masker,
) -> std::io::Result<u64> {
    let path = path(app, run_id, step_index);
    let _one_at_a_time = APPEND.lock().await;
    let stored = len(&path).await?;
    let end = offset.saturating_add(data.len() as u64);
    if stored >= LOG_CAP {
        return Ok(end);
    }
    if offset > stored {
        return Ok(stored);
    }
    let Some(new) = data.get(usize::try_from(stored - offset).unwrap_or(usize::MAX)..) else {
        return Ok(end);
    };
    let room = usize::try_from(LOG_CAP - stored).unwrap_or(usize::MAX);
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .await?;
    // A value may be split over two appends: the end of what is stored is looked at again with
    // the new bytes, and written back. All of `new` is masked before the cap cuts it.
    let back = stored.min(masker.longest().saturating_sub(1) as u64);
    let from = stored - back;
    let back = usize::try_from(back).unwrap_or_default();
    let mut joined = vec![0; back];
    file.seek(SeekFrom::Start(from)).await?;
    file.read_exact(&mut joined).await?;
    joined.extend_from_slice(new);
    masker.cover(&mut joined);
    file.seek(SeekFrom::Start(from)).await?;
    file.write_all(&joined[..back + new.len().min(room)])
        .await?;
    if new.len() >= room {
        file.write_all(b"\n[log truncated]\n").await?;
    }
    file.flush().await?;
    Ok(end)
}

/// What one read of a step's log found.
pub struct Piece {
    /// Plain text, never markup.
    pub text: String,
    /// Where the next read starts.
    pub end: u64,
    /// Bytes between the offset asked for and the start of `text` that were left out because
    /// more than the limit was waiting. Zero for a read that is not cut.
    pub skipped: u64,
}

/// Up to `limit` bytes of text stored after `offset`, oldest first, and where they end. A
/// character that is still incomplete is left for the next read. This is the read of a stream:
/// nothing is skipped, the rest comes on the next call.
pub async fn read(
    app: &Inner,
    run_id: i64,
    step_index: i64,
    offset: u64,
    limit: usize,
) -> std::io::Result<Piece> {
    piece(app, run_id, step_index, offset, limit, false).await
}

/// The same, but when more than `limit` bytes are waiting after `offset` it returns the newest
/// `limit` of them and says how many it left out. This is the read of a page: what is on screen
/// now matters more than what came first.
pub async fn read_newest(
    app: &Inner,
    run_id: i64,
    step_index: i64,
    offset: u64,
    limit: usize,
) -> std::io::Result<Piece> {
    piece(app, run_id, step_index, offset, limit, true).await
}

async fn piece(
    app: &Inner,
    run_id: i64,
    step_index: i64,
    offset: u64,
    limit: usize,
    newest: bool,
) -> std::io::Result<Piece> {
    let mut file = match tokio::fs::File::open(path(app, run_id, step_index)).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Piece {
                text: String::new(),
                end: offset,
                skipped: 0,
            });
        }
        Err(e) => return Err(e),
    };
    let mut start = offset;
    if newest {
        let size = file.metadata().await?.len();
        if size.saturating_sub(offset) > limit as u64 {
            start = size - limit as u64;
        }
    }
    file.seek(SeekFrom::Start(start)).await?;
    let mut bytes = Vec::new();
    // One more than a character can need, so that a cut in the middle of one can be skipped.
    file.take(limit as u64 + 4).read_to_end(&mut bytes).await?;
    // A cut can land inside a character: begin at the next whole one.
    let lead = if start == offset {
        0
    } else {
        bytes
            .iter()
            .take(3)
            .take_while(|b| (0x80..=0xBF).contains(*b))
            .count()
    };
    let bytes = &bytes[lead..];
    let bytes = &bytes[..bytes.len().min(limit)];
    let keep = complete_utf8(bytes);
    Ok(Piece {
        text: String::from_utf8_lossy(&bytes[..keep]).into_owned(),
        end: start + (lead + keep) as u64,
        skipped: start + lead as u64 - offset,
    })
}

/// The whole log of a step as a stream, read in chunks, so that nothing holds it all.
/// `None` for a step that has written nothing yet.
pub async fn open(
    app: &Inner,
    run_id: i64,
    step_index: i64,
) -> std::io::Result<Option<tokio::fs::File>> {
    match tokio::fs::File::open(path(app, run_id, step_index)).await {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A file as a response body, 64 KiB at a time, so that it is never in memory whole. `None`
/// is empty.
pub fn stream(file: Option<tokio::fs::File>) -> axum::body::Body {
    axum::body::Body::from_stream(futures_util::stream::unfold(file, |file| async {
        let mut file = file?;
        let mut buf = vec![0u8; 64 * 1024];
        match file.read(&mut buf).await {
            Ok(n) if n > 0 => {
                buf.truncate(n);
                Some((
                    Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)),
                    Some(file),
                ))
            }
            Ok(_) => None,
            // Said, so that the response breaks off instead of looking complete.
            Err(error) => Some((Err(error), None)),
        }
    }))
}

/// Length of `bytes` without a trailing, not yet complete character.
fn complete_utf8(bytes: &[u8]) -> usize {
    // A character is at most four bytes, so only the tail can be incomplete.
    for back in 1..=bytes.len().min(3) {
        let at = bytes.len() - back;
        let need = match bytes[at] {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            0x80..=0xBF => continue,
            _ => break,
        };
        return if back < need { at } else { bytes.len() };
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::LOG_CHUNK;
    use crate::server::tests::test_app;

    /// A runner that sends many chunks at once, each from the same offset, must not make the
    /// file longer than the one chunk that counts: the rest is "already stored", and the cap
    /// holds however many requests are in the air.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn parallel_posts_from_one_offset_store_it_once_and_never_pass_the_cap()
    -> anyhow::Result<()> {
        let (app, dir) = test_app().await?;
        let chunk = vec![b'x'; LOG_CHUNK];
        let mut tasks = Vec::new();
        for _ in 0..300 {
            let (app, chunk) = (app.clone(), chunk.clone());
            tasks.push(tokio::spawn(async move {
                append(&app, 1, 0, 0, &chunk, &Masker::default()).await
            }));
        }
        for task in tasks {
            task.await??;
        }
        let size = std::fs::metadata(path(&app, 1, 0))?.len();
        std::fs::remove_dir_all(dir)?;
        assert_eq!(size, LOG_CHUNK as u64);
        assert!(size <= LOG_CAP);
        Ok(())
    }

    #[test]
    fn holds_back_a_split_character() {
        let euro = "a€".as_bytes();
        assert_eq!(super::complete_utf8(&euro[..2]), 1);
        assert_eq!(super::complete_utf8(&euro[..3]), 1);
        assert_eq!(super::complete_utf8(euro), 4);
        assert_eq!(super::complete_utf8(b"ab\xff"), 3);
    }
}
