//! One append-only file per step.

use super::Inner;
use crate::protocol::LOG_CAP;
use std::io::SeekFrom;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

fn path(app: &Inner, run_id: i64, idx: i64) -> PathBuf {
    app.data_dir.join(format!("logs/{run_id}-{idx}.log"))
}

async fn len(path: &PathBuf) -> std::io::Result<u64> {
    match tokio::fs::metadata(path).await {
        Ok(meta) => Ok(meta.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e),
    }
}

/// Appends what the runner sent from `offset`, and returns the offset wanted next.
/// Resending is harmless: bytes already stored are skipped.
pub async fn append(
    app: &Inner,
    run_id: i64,
    idx: i64,
    offset: u64,
    data: &[u8],
) -> std::io::Result<u64> {
    let path = path(app, run_id, idx);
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
        .append(true)
        .open(&path)
        .await?;
    file.write_all(&new[..new.len().min(room)]).await?;
    if new.len() >= room {
        file.write_all(b"\n[log truncated]\n").await?;
    }
    file.flush().await?;
    Ok(end)
}

/// Text stored after `offset`, and the offset it ends at. A character that is still
/// incomplete is left for the next read.
pub async fn read(
    app: &Inner,
    run_id: i64,
    idx: i64,
    offset: u64,
) -> std::io::Result<(String, u64)> {
    let mut file = match tokio::fs::File::open(path(app, run_id, idx)).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((String::new(), offset)),
        Err(e) => return Err(e),
    };
    file.seek(SeekFrom::Start(offset)).await?;
    let mut bytes = Vec::new();
    file.take(LOG_CAP + 64).read_to_end(&mut bytes).await?;
    let keep = complete_utf8(&bytes);
    Ok((
        String::from_utf8_lossy(&bytes[..keep]).into_owned(),
        offset + keep as u64,
    ))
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
    #[test]
    fn holds_back_a_split_character() {
        let euro = "a€".as_bytes();
        assert_eq!(super::complete_utf8(&euro[..2]), 1);
        assert_eq!(super::complete_utf8(&euro[..3]), 1);
        assert_eq!(super::complete_utf8(euro), 4);
        assert_eq!(super::complete_utf8(b"ab\xff"), 3);
    }
}
