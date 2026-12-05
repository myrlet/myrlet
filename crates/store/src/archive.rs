//! One losslessly compressed Harness stdout archive per Task.
//!
//! The Worker uploads a gzip stream in bounded, retry-safe chunks. Only a contiguous
//! compressed prefix is durable; a repeated chunk is verified against that prefix instead
//! of being duplicated. An offset-zero chunk that conflicts with an unconfirmed prefix
//! replaces it, so a changed or corrupted partial transfer converges instead of retrying
//! forever. Finalization decompresses the stored bytes within fixed size bounds and checks
//! the declared uncompressed length and SHA-256 before the archive becomes downloadable.
//! Expiry removes the archive row only; the Task row is untouched.

use std::io::Read;

use base64::Engine;
use flate2::read::GzDecoder;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use myrlet_protocol::{
    hex_lower, ArchiveChunkReceipt, ArchiveChunkRequest, ArchiveFinalizeReceipt,
    ArchiveFinalizeRequest, HubEventEnvelope, TaskId, WorkerId, ARCHIVE_COMPRESSION_GZIP,
    MAX_ARCHIVE_CHUNK_BYTES, MAX_ARCHIVE_COMPRESSED_BYTES, MAX_ARCHIVE_UNCOMPRESSED_BYTES,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::load_task;

pub const EVENT_ARCHIVE: &str = "task.archive";

/// One confirmed archive read: the exact uncompressed stdout bytes and their metadata.
pub struct ArchiveDownload {
    pub raw_length: u64,
    pub raw_sha256: String,
    pub bytes: Vec<u8>,
}

struct StoredArchive {
    data: Vec<u8>,
    raw_length: Option<i64>,
    raw_sha256: Option<String>,
    confirmed_at_ms: Option<i64>,
    expires_at_ms: Option<i64>,
}

fn load_archive(conn: &Connection, task_id: &TaskId) -> Result<Option<StoredArchive>, StoreError> {
    conn.query_row(
        "SELECT data, raw_length, raw_sha256, confirmed_at_ms, expires_at_ms \
         FROM task_archives WHERE task_id = ?1",
        params![task_id.as_str()],
        |row| {
            Ok(StoredArchive {
                data: row.get(0)?,
                raw_length: row.get(1)?,
                raw_sha256: row.get(2)?,
                confirmed_at_ms: row.get(3)?,
                expires_at_ms: row.get(4)?,
            })
        },
    )
    .optional()
    .map_err(StoreError::from)
}

/// Decompress one stored gzip stream within fixed bounds, handing each chunk to `on_bytes`.
///
/// The declared uncompressed length is bounded by a fixed maximum *before* decompression
/// starts, so a forged `rawLength` cannot drive unbounded expansion. The stream is hashed as
/// it is read; a real length or digest that differs from the declared values is rejected.
fn walk_declared(
    stored: &[u8],
    raw_length: u64,
    raw_sha256: &str,
    mut on_bytes: impl FnMut(&[u8]),
) -> Result<(), StoreError> {
    if raw_length > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
        return Err(StoreError::ArchiveTooLarge);
    }
    let mut decoder = GzDecoder::new(stored);
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = decoder
            .read(&mut buffer)
            .map_err(|_| StoreError::ArchiveVerificationFailed)?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        // The fixed maximum bounds the memory this loop can touch even if the compressed
        // stream is a decompression bomb: exceeding the declared length fails immediately.
        if total > raw_length || total > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
            return Err(StoreError::ArchiveVerificationFailed);
        }
        hasher.update(&buffer[..read]);
        on_bytes(&buffer[..read]);
    }
    if total != raw_length || hex_lower(hasher.finalize()) != raw_sha256 {
        return Err(StoreError::ArchiveVerificationFailed);
    }
    Ok(())
}

/// Verify one stored gzip stream without buffering the uncompressed bytes.
fn verify_declared(stored: &[u8], raw_length: u64, raw_sha256: &str) -> Result<(), StoreError> {
    walk_declared(stored, raw_length, raw_sha256, |_| {})
}

/// Decode and bound one wire chunk.
fn decode_chunk(request: &ArchiveChunkRequest) -> Result<Vec<u8>, StoreError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(request.data_base64.as_bytes())
        .map_err(|_| StoreError::invalid("archive chunk is not valid base64"))?;
    if bytes.len() > MAX_ARCHIVE_CHUNK_BYTES {
        return Err(StoreError::invalid(
            "archive chunk exceeds the maximum chunk size",
        ));
    }
    Ok(bytes)
}

fn chunk_receipt(task_id: &TaskId, received_bytes: u64, confirmed: bool) -> ArchiveChunkReceipt {
    ArchiveChunkReceipt {
        task_id: task_id.clone(),
        received_bytes,
        confirmed,
    }
}

/// Store one archive chunk for a Task this Worker claimed.
///
/// A chunk at an already received offset must equal the stored bytes; a chunk that starts
/// within the accepted prefix may extend it. This makes a retried or interrupted transfer
/// idempotent. A conflicting chunk at offset zero replaces the unconfirmed prefix, which is
/// how a restart after a changed or corrupt partial stream recovers. Once confirmed, later
/// chunks are ignored and the archive is immutable.
pub fn record_archive_chunk(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ArchiveChunkRequest,
    now_ms: i64,
) -> Result<ArchiveChunkReceipt, StoreError> {
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let chunk = decode_chunk(request)?;
    let end = request
        .offset
        .checked_add(chunk.len() as u64)
        .ok_or(StoreError::ArchiveTooLarge)?;
    if end > MAX_ARCHIVE_COMPRESSED_BYTES {
        return Err(StoreError::ArchiveTooLarge);
    }

    let stored = load_archive(&tx, task_id)?;
    let Some(stored) = stored else {
        if request.offset != 0 {
            return Err(StoreError::ArchiveOffsetGap);
        }
        tx.execute(
            "INSERT INTO task_archives \
             (task_id, compression, data, created_at_ms, updated_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![task_id.as_str(), ARCHIVE_COMPRESSION_GZIP, chunk, now_ms],
        )?;
        tx.commit()?;
        return Ok(chunk_receipt(task_id, chunk.len() as u64, false));
    };

    if stored.confirmed_at_ms.is_some() {
        // A confirmed archive is immutable; a replayed chunk is a harmless duplicate.
        let received_bytes = stored.data.len() as u64;
        tx.commit()?;
        return Ok(chunk_receipt(task_id, received_bytes, true));
    }

    let accepted_bytes = stored.data.len();
    let offset = usize::try_from(request.offset)
        .map_err(|_| StoreError::invalid("archive chunk offset is out of range"))?;
    if offset > accepted_bytes {
        return Err(StoreError::ArchiveOffsetGap);
    }

    let prefix_matches = if offset + chunk.len() <= accepted_bytes {
        stored.data[offset..offset + chunk.len()] == chunk[..]
    } else {
        stored.data[offset..] == chunk[..accepted_bytes - offset]
    };
    if offset == 0 && accepted_bytes > 0 && !prefix_matches {
        // A fresh attempt may recompress a changed source stream. Replacing the
        // unconfirmed prefix makes the transfer converge instead of conflicting forever.
        tx.execute(
            "UPDATE task_archives SET data = ?1, updated_at_ms = ?2 WHERE task_id = ?3",
            params![chunk, now_ms, task_id.as_str()],
        )?;
        tx.commit()?;
        return Ok(chunk_receipt(task_id, chunk.len() as u64, false));
    }
    if offset + chunk.len() <= accepted_bytes {
        if !prefix_matches {
            return Err(StoreError::ArchiveConflict);
        }
        tx.commit()?;
        return Ok(chunk_receipt(task_id, accepted_bytes as u64, false));
    }
    // The retry overlaps the accepted prefix and extends it; the overlap must match before
    // any new bytes are appended, or a conflicting chunk could corrupt the stored prefix.
    if !prefix_matches {
        return Err(StoreError::ArchiveConflict);
    }
    let overlap = accepted_bytes - offset;
    let mut combined = stored.data;
    combined.extend_from_slice(&chunk[overlap..]);
    let received_bytes = combined.len() as u64;
    tx.execute(
        "UPDATE task_archives SET data = ?1, updated_at_ms = ?2 WHERE task_id = ?3",
        params![combined, now_ms, task_id.as_str()],
    )?;
    tx.commit()?;
    Ok(chunk_receipt(task_id, received_bytes, false))
}

/// Verify the declared uncompressed length and digest, then confirm the one archive.
///
/// A repeated finalization with the same declaration is an idempotent duplicate. A
/// declaration beyond the fixed bounds, or one that does not match the stream, leaves the
/// archive unconfirmed; a verification mismatch also discards the receiving bytes so the
/// Worker can upload a clean stream again.
pub fn finalize_archive(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ArchiveFinalizeRequest,
    now_ms: i64,
    retention_ms: i64,
) -> Result<(ArchiveFinalizeReceipt, Option<HubEventEnvelope>), StoreError> {
    if !is_lowercase_sha256(&request.raw_sha256) {
        return Err(StoreError::invalid(
            "archive rawSha256 must be 64 lowercase hex characters",
        ));
    }
    if request.raw_length > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
        return Err(StoreError::ArchiveTooLarge);
    }
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let stored = load_archive(&tx, task_id)?.ok_or(StoreError::NotFound)?;
    if stored.data.len() as u64 > MAX_ARCHIVE_COMPRESSED_BYTES {
        return Err(StoreError::ArchiveTooLarge);
    }

    if stored.confirmed_at_ms.is_some() {
        let (Some(raw_length), Some(raw_sha256), Some(expires_at_ms)) = (
            stored.raw_length,
            stored.raw_sha256.clone(),
            stored.expires_at_ms,
        ) else {
            return Err(StoreError::corrupt(
                "a confirmed archive is missing its verified metadata",
            ));
        };
        let raw_length = u64::try_from(raw_length)
            .map_err(|_| StoreError::corrupt("archive length is negative"))?;
        if raw_length != request.raw_length || raw_sha256 != request.raw_sha256 {
            return Err(StoreError::ArchiveConflict);
        }
        tx.commit()?;
        return Ok((
            ArchiveFinalizeReceipt {
                task_id: task_id.clone(),
                confirmed: true,
                expires_at_ms,
            },
            None,
        ));
    }

    // Verify before confirmation. A mismatch throws away the receiving stream so a retry
    // starts from an empty prefix instead of re-verifying known-bad bytes forever.
    if let Err(error) = verify_declared(&stored.data, request.raw_length, &request.raw_sha256) {
        tx.execute(
            "DELETE FROM task_archives WHERE task_id = ?1 AND confirmed_at_ms IS NULL",
            params![task_id.as_str()],
        )?;
        tx.commit()?;
        return Err(error);
    }
    let expires_at_ms = now_ms.saturating_add(retention_ms);
    tx.execute(
        "UPDATE task_archives SET raw_length = ?1, raw_sha256 = ?2, confirmed_at_ms = ?3, \
         expires_at_ms = ?4, updated_at_ms = ?3 WHERE task_id = ?5",
        params![
            i64::try_from(request.raw_length)
                .map_err(|_| StoreError::invalid("archive raw length is out of range"))?,
            request.raw_sha256,
            now_ms,
            expires_at_ms,
            task_id.as_str()
        ],
    )?;
    let event = insert_event(
        &tx,
        EVENT_ARCHIVE,
        &serde_json::json!({ "taskId": task_id.as_str() }),
        now_ms,
    )?;
    tx.commit()?;
    Ok((
        ArchiveFinalizeReceipt {
            task_id: task_id.clone(),
            confirmed: true,
            expires_at_ms,
        },
        Some(event),
    ))
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Read and re-verify one confirmed archive. `None` when no confirmed archive is retained.
pub fn read_archive(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<ArchiveDownload>, StoreError> {
    let Some(stored) = load_archive(conn, task_id)? else {
        return Ok(None);
    };
    let (Some(raw_length), Some(raw_sha256)) = (stored.raw_length, stored.raw_sha256) else {
        return Ok(None);
    };
    if stored.confirmed_at_ms.is_none() {
        return Ok(None);
    }
    let raw_length =
        u64::try_from(raw_length).map_err(|_| StoreError::corrupt("archive length is negative"))?;
    let mut bytes = Vec::new();
    walk_declared(&stored.data, raw_length, &raw_sha256, |chunk| {
        bytes.extend_from_slice(chunk)
    })
    .map_err(|_| {
        StoreError::corrupt("a stored archive no longer matches its confirmed checksum")
    })?;
    Ok(Some(ArchiveDownload {
        raw_length,
        raw_sha256,
        bytes,
    }))
}

/// Delete expired confirmed archives and abandoned partial uploads; never touches Tasks.
pub fn prune_archives(
    conn: &Connection,
    now_ms: i64,
    retention_ms: i64,
) -> Result<usize, StoreError> {
    let abandoned_before = now_ms.saturating_sub(retention_ms);
    let deleted = conn.execute(
        "DELETE FROM task_archives WHERE \
         (confirmed_at_ms IS NOT NULL AND expires_at_ms IS NOT NULL AND expires_at_ms <= ?1) \
         OR (confirmed_at_ms IS NULL AND updated_at_ms <= ?2)",
        params![now_ms, abandoned_before],
    )?;
    Ok(deleted)
}

#[cfg(test)]
mod tests;
