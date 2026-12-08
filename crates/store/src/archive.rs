//! One losslessly compressed Harness stdout archive per Task.
//!
//! The Worker uploads a gzip stream in bounded, retry-safe chunks. Only a contiguous
//! compressed prefix is durable; a repeated chunk is verified against that prefix instead
//! of being duplicated. An offset-zero chunk that conflicts with an unconfirmed prefix
//! replaces it, so a changed or corrupted partial transfer converges instead of retrying
//! forever. Finalization decompresses the stored bytes within fixed size bounds and checks
//! the declared uncompressed length and SHA-256 before the archive becomes downloadable.
//! The Hub never expires or deletes Task-associated archive data.
//!
//! Appends use SQLite incremental BLOB I/O: `received_bytes` is the logical prefix length
//! and `data` is a geometric capacity buffer at least that long. A chunk writes only its new
//! bytes at their offset, and overlap verification reads only the overlapping bytes, so the
//! append cost stays linear in the archive size instead of copying the whole prefix per
//! chunk. Finalization trims the buffer to exactly the received prefix in one write.

use std::io::Read;

use flate2::read::GzDecoder;
use rusqlite::blob::Blob;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use myrlet_protocol::{
    hex_lower, ArchiveFinalizeReceipt, ArchiveFinalizeRequest, HubEventEnvelope, TaskId, WorkerId,
    MAX_ARCHIVE_COMPRESSED_BYTES, MAX_ARCHIVE_UNCOMPRESSED_BYTES,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::load_task;

mod upload;

pub use upload::record_archive_chunk;

pub const EVENT_ARCHIVE: &str = "task.archive";

/// Initial capacity of a receiving archive BLOB. It doubles as chunks append until the
/// compressed-size bound, so the number of whole-BLOB growth writes stays logarithmic.
const INITIAL_ARCHIVE_CAPACITY: u64 = 64 * 1024;

/// One confirmed archive read: the exact uncompressed stdout bytes and their metadata.
pub struct ArchiveDownload {
    pub raw_length: u64,
    pub raw_sha256: String,
    pub bytes: Vec<u8>,
}

/// One confirmed archive's compressed prefix and verified metadata.
///
/// Loading this touches only the received bytes, so it runs under the single-writer permit;
/// decompression and hashing happen outside it.
pub(crate) struct ConfirmedArchive {
    pub(crate) compressed: Vec<u8>,
    pub(crate) raw_length: u64,
    pub(crate) raw_sha256: String,
}

struct StoredArchive {
    rowid: i64,
    /// Physical BLOB length; at least `received_bytes` until finalization trims it.
    capacity: u64,
    /// Logical compressed prefix length acknowledged to the Worker.
    received_bytes: u64,
    raw_length: Option<i64>,
    raw_sha256: Option<String>,
    confirmed_at_ms: Option<i64>,
}

fn load_archive(conn: &Connection, task_id: &TaskId) -> Result<Option<StoredArchive>, StoreError> {
    let raw = conn
        .query_row(
            "SELECT rowid, length(data), received_bytes, raw_length, raw_sha256, confirmed_at_ms \
             FROM task_archives WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((rowid, capacity, received_bytes, raw_length, raw_sha256, confirmed_at_ms)) = raw
    else {
        return Ok(None);
    };
    let capacity = u64::try_from(capacity)
        .map_err(|_| StoreError::corrupt("stored archive capacity is negative"))?;
    let received_bytes = u64::try_from(received_bytes)
        .map_err(|_| StoreError::corrupt("stored archive received length is negative"))?;
    Ok(Some(StoredArchive {
        rowid,
        capacity,
        received_bytes,
        raw_length,
        raw_sha256,
        confirmed_at_ms,
    }))
}

fn archive_blob(conn: &Connection, rowid: i64, read_only: bool) -> Result<Blob<'_>, StoreError> {
    conn.blob_open(rusqlite::MAIN_DB, "task_archives", "data", rowid, read_only)
        .map_err(StoreError::from)
}

/// Read exactly the logical prefix through the BLOB handle, never the capacity tail.
fn read_prefix(conn: &Connection, stored: &StoredArchive) -> Result<Vec<u8>, StoreError> {
    if stored.received_bytes > MAX_ARCHIVE_COMPRESSED_BYTES
        || stored.received_bytes > stored.capacity
    {
        return Err(StoreError::corrupt(
            "stored archive prefix exceeds its capacity",
        ));
    }
    let length = usize::try_from(stored.received_bytes)
        .map_err(|_| StoreError::corrupt("stored archive prefix is out of range"))?;
    if length == 0 {
        return Ok(Vec::new());
    }
    let mut bytes = vec![0u8; length];
    let blob = archive_blob(conn, stored.rowid, true)?;
    if blob.len() < length {
        return Err(StoreError::corrupt(
            "stored archive BLOB is shorter than its received prefix",
        ));
    }
    blob.read_at_exact(&mut bytes, 0)?;
    Ok(bytes)
}

/// Compare only the bytes a chunk would overlap, without loading the accepted prefix.
fn overlap_matches(
    conn: &Connection,
    stored: &StoredArchive,
    offset: usize,
    expected: &[u8],
) -> Result<bool, StoreError> {
    if expected.is_empty() {
        return Ok(true);
    }
    let mut existing = vec![0u8; expected.len()];
    let blob = archive_blob(conn, stored.rowid, true)?;
    if blob.len() < offset.saturating_add(expected.len()) {
        return Err(StoreError::corrupt(
            "stored archive BLOB is shorter than its received prefix",
        ));
    }
    blob.read_at_exact(&mut existing, offset)?;
    Ok(existing == expected)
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
    if stored.received_bytes > MAX_ARCHIVE_COMPRESSED_BYTES {
        return Err(StoreError::ArchiveTooLarge);
    }
    if stored.received_bytes > stored.capacity {
        return Err(StoreError::corrupt(
            "stored archive prefix exceeds its capacity",
        ));
    }

    if stored.confirmed_at_ms.is_some() {
        let (Some(raw_length), Some(raw_sha256)) = (stored.raw_length, stored.raw_sha256.clone())
        else {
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
            },
            None,
        ));
    }

    // Verification stays inside the writer transaction on purpose: confirmation is itself a
    // write to this row, and the single-writer permit plus the transaction mean no chunk
    // can change the prefix between verification and the confirming UPDATE. Decompression
    // still reads only the logical prefix, never the capacity tail.
    let compressed = read_prefix(&tx, &stored)?;
    if let Err(error) = verify_declared(&compressed, request.raw_length, &request.raw_sha256) {
        // A mismatch throws away the receiving stream so a retry starts from an empty prefix
        // instead of re-verifying known-bad bytes forever.
        drop(compressed);
        tx.execute(
            "DELETE FROM task_archives WHERE task_id = ?1 AND confirmed_at_ms IS NULL",
            params![task_id.as_str()],
        )?;
        tx.commit()?;
        return Err(error);
    }
    drop(compressed);
    let raw_length = i64::try_from(request.raw_length)
        .map_err(|_| StoreError::invalid("archive raw length is out of range"))?;
    if stored.capacity != stored.received_bytes {
        // Trim the capacity buffer to exactly the confirmed stream in one write. A BLOB
        // already at exactly the received length keeps its bytes untouched.
        tx.execute(
            "UPDATE task_archives SET data = substr(data, 1, ?1), raw_length = ?2, \
             raw_sha256 = ?3, confirmed_at_ms = ?4, updated_at_ms = ?4 WHERE task_id = ?5",
            params![
                i64::try_from(stored.received_bytes)
                    .map_err(|_| StoreError::corrupt("archive prefix is out of range"))?,
                raw_length,
                request.raw_sha256,
                now_ms,
                task_id.as_str()
            ],
        )?;
    } else {
        tx.execute(
            "UPDATE task_archives SET raw_length = ?1, raw_sha256 = ?2, confirmed_at_ms = ?3, \
             updated_at_ms = ?3 WHERE task_id = ?4",
            params![raw_length, request.raw_sha256, now_ms, task_id.as_str()],
        )?;
    }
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

/// Load one confirmed archive's compressed prefix and verified metadata.
///
/// `None` when no confirmed archive is retained. Reading only `received_bytes` keeps a large
/// capacity tail out of the read path.
pub(crate) fn load_confirmed_archive(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<ConfirmedArchive>, StoreError> {
    let Some(stored) = load_archive(conn, task_id)? else {
        return Ok(None);
    };
    if stored.confirmed_at_ms.is_none() {
        return Ok(None);
    }
    let (Some(raw_length), Some(raw_sha256)) = (stored.raw_length, stored.raw_sha256.clone())
    else {
        return Ok(None);
    };
    let raw_length =
        u64::try_from(raw_length).map_err(|_| StoreError::corrupt("archive length is negative"))?;
    let compressed = read_prefix(conn, &stored)?;
    Ok(Some(ConfirmedArchive {
        compressed,
        raw_length,
        raw_sha256,
    }))
}

/// Re-verify and decompress one confirmed archive. Called outside the writer permit.
pub(crate) fn inflate_archive(archive: &ConfirmedArchive) -> Result<ArchiveDownload, StoreError> {
    let mut bytes = Vec::new();
    walk_declared(
        &archive.compressed,
        archive.raw_length,
        &archive.raw_sha256,
        |chunk| bytes.extend_from_slice(chunk),
    )
    .map_err(|_| {
        StoreError::corrupt("a stored archive no longer matches its confirmed checksum")
    })?;
    Ok(ArchiveDownload {
        raw_length: archive.raw_length,
        raw_sha256: archive.raw_sha256.clone(),
        bytes,
    })
}

/// Read and re-verify one confirmed archive. `None` when no confirmed archive is retained.
pub fn read_archive(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<ArchiveDownload>, StoreError> {
    match load_confirmed_archive(conn, task_id)? {
        Some(archive) => inflate_archive(&archive).map(Some),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests;
