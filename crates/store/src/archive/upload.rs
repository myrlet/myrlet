//! Archive chunk receiving: bounded decoding, geometric BLOB growth, and offset writes.
//!
//! A chunk at an already received offset must equal the stored bytes; a chunk that starts
//! within the accepted prefix may extend it. This makes a retried or interrupted transfer
//! idempotent. A conflicting chunk at offset zero replaces the unconfirmed prefix, which is
//! how a restart after a changed or corrupt partial stream recovers. Once confirmed, later
//! chunks are ignored and the archive is immutable.

use base64::Engine;
use rusqlite::{params, Connection, Transaction};

use myrlet_protocol::{
    ArchiveChunkReceipt, ArchiveChunkRequest, TaskId, WorkerId, ARCHIVE_COMPRESSION_GZIP,
    MAX_ARCHIVE_CHUNK_BYTES, MAX_ARCHIVE_COMPRESSED_BYTES,
};

use super::{archive_blob, load_archive, overlap_matches, StoredArchive, INITIAL_ARCHIVE_CAPACITY};
use crate::error::StoreError;
use crate::task_row::load_task;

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

/// Grow the capacity buffer geometrically until it can hold `required` bytes.
fn grow_capacity(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    stored: &StoredArchive,
    required: u64,
) -> Result<(), StoreError> {
    if required <= stored.capacity {
        return Ok(());
    }
    let mut target = stored.capacity.max(INITIAL_ARCHIVE_CAPACITY);
    while target < required {
        target = target.saturating_mul(2).min(MAX_ARCHIVE_COMPRESSED_BYTES);
    }
    let growth = target - stored.capacity;
    // `||` yields a TEXT value, whose `length()` counts characters up to the first NUL;
    // casting the concatenation keeps the capacity a byte-counted BLOB.
    tx.execute(
        "UPDATE task_archives SET data = CAST(data || zeroblob(?1) AS BLOB) WHERE task_id = ?2",
        params![
            i64::try_from(growth)
                .map_err(|_| StoreError::invalid("archive growth is out of range"))?,
            task_id.as_str()
        ],
    )?;
    Ok(())
}

/// Insert the first chunk of a receiving archive with a capacity buffer of its own.
fn insert_archive(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    chunk: &[u8],
    now_ms: i64,
) -> Result<(), StoreError> {
    let capacity =
        (chunk.len() as u64).clamp(INITIAL_ARCHIVE_CAPACITY, MAX_ARCHIVE_COMPRESSED_BYTES);
    tx.execute(
        "INSERT INTO task_archives \
         (task_id, compression, data, received_bytes, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, zeroblob(?3), 0, ?4, ?4)",
        params![
            task_id.as_str(),
            ARCHIVE_COMPRESSION_GZIP,
            i64::try_from(capacity)
                .map_err(|_| StoreError::invalid("archive capacity is out of range"))?,
            now_ms
        ],
    )?;
    if !chunk.is_empty() {
        let rowid: i64 = tx.query_row(
            "SELECT rowid FROM task_archives WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )?;
        let mut blob = archive_blob(tx, rowid, false)?;
        blob.write_at(chunk, 0)?;
    }
    tx.execute(
        "UPDATE task_archives SET received_bytes = ?1, updated_at_ms = ?2 WHERE task_id = ?3",
        params![
            i64::try_from(chunk.len())
                .map_err(|_| StoreError::invalid("archive length is out of range"))?,
            now_ms,
            task_id.as_str()
        ],
    )?;
    Ok(())
}

/// Store one archive chunk for a Task this Worker claimed.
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

    let Some(stored) = load_archive(&tx, task_id)? else {
        if request.offset != 0 {
            return Err(StoreError::ArchiveOffsetGap);
        }
        insert_archive(&tx, task_id, &chunk, now_ms)?;
        tx.commit()?;
        return Ok(chunk_receipt(task_id, chunk.len() as u64, false));
    };

    if stored.confirmed_at_ms.is_some() {
        // A confirmed archive is immutable; a replayed chunk is a harmless duplicate.
        let received_bytes = stored.received_bytes;
        tx.commit()?;
        return Ok(chunk_receipt(task_id, received_bytes, true));
    }
    if stored.received_bytes > stored.capacity {
        return Err(StoreError::corrupt(
            "stored archive prefix exceeds its capacity",
        ));
    }
    if request.offset > stored.received_bytes {
        return Err(StoreError::ArchiveOffsetGap);
    }
    let offset = usize::try_from(request.offset)
        .map_err(|_| StoreError::invalid("archive chunk offset is out of range"))?;
    let overlap = chunk
        .len()
        .min(usize::try_from(stored.received_bytes - request.offset).unwrap_or(usize::MAX));

    if !overlap_matches(&tx, &stored, offset, &chunk[..overlap])? {
        if request.offset != 0 {
            // The retry overlaps the accepted prefix but changes it: refusing before any
            // write keeps a conflicting chunk from corrupting the stored prefix.
            return Err(StoreError::ArchiveConflict);
        }
        // A fresh attempt may recompress a changed source stream. Replacing the unconfirmed
        // prefix makes the transfer converge instead of conflicting forever.
        if (chunk.len() as u64) > stored.capacity {
            grow_capacity(&tx, task_id, &stored, chunk.len() as u64)?;
        }
        if !chunk.is_empty() {
            let mut blob = archive_blob(&tx, stored.rowid, false)?;
            blob.write_at(&chunk, 0)?;
        }
        tx.execute(
            "UPDATE task_archives SET received_bytes = ?1, updated_at_ms = ?2 WHERE task_id = ?3",
            params![
                i64::try_from(chunk.len())
                    .map_err(|_| StoreError::invalid("archive length is out of range"))?,
                now_ms,
                task_id.as_str()
            ],
        )?;
        tx.commit()?;
        return Ok(chunk_receipt(task_id, chunk.len() as u64, false));
    }
    if end <= stored.received_bytes {
        // Entirely a replay of accepted bytes.
        let received_bytes = stored.received_bytes;
        tx.commit()?;
        return Ok(chunk_receipt(task_id, received_bytes, false));
    }
    // The retry overlaps the accepted prefix and extends it; the overlap matched above, so
    // only the new bytes are written at their offset.
    grow_capacity(&tx, task_id, &stored, end)?;
    if overlap < chunk.len() {
        let mut blob = archive_blob(&tx, stored.rowid, false)?;
        blob.write_at(&chunk[overlap..], offset + overlap)?;
    }
    tx.execute(
        "UPDATE task_archives SET received_bytes = ?1, updated_at_ms = ?2 WHERE task_id = ?3",
        params![
            i64::try_from(end)
                .map_err(|_| StoreError::invalid("archive length is out of range"))?,
            now_ms,
            task_id.as_str()
        ],
    )?;
    tx.commit()?;
    Ok(chunk_receipt(task_id, end, false))
}
