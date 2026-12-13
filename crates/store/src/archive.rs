//! A single verified gzip stream per Task. Compression checks run outside the writer.
use crate::{events::invalidation, StoreError};
use flate2::bufread::GzDecoder;
use protocol::{
    hex_lower, ArchiveMetadata, ArchiveReceipt, HubEventEnvelope, TaskId, WorkerId,
    MAX_ARCHIVE_COMPRESSED_BYTES, MAX_ARCHIVE_UNCOMPRESSED_BYTES,
};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::io::Read;

pub const EVENT_ARCHIVE: &str = "task.archive";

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
pub struct VerifiedArchive {
    compressed: Vec<u8>,
    raw_length: u64,
    raw_sha256: String,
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
    if !decoder.into_inner().is_empty()
        || total != raw_length
        || hex_lower(hasher.finalize()) != raw_sha256
    {
        return Err(StoreError::ArchiveVerificationFailed);
    }
    Ok(())
}

impl VerifiedArchive {
    pub fn verify(compressed: Vec<u8>, meta: ArchiveMetadata) -> Result<Self, StoreError> {
        if compressed.len() as u64 > MAX_ARCHIVE_COMPRESSED_BYTES {
            return Err(StoreError::ArchiveTooLarge);
        }
        walk_declared(&compressed, meta.raw_length, &meta.raw_sha256, |_| {})?;
        Ok(Self {
            compressed,
            raw_length: meta.raw_length,
            raw_sha256: meta.raw_sha256,
        })
    }
}

pub(crate) fn publish(
    conn: &mut Connection,
    worker: &WorkerId,
    id: &TaskId,
    archive: VerifiedArchive,
    now: i64,
) -> Result<(ArchiveReceipt, Option<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    crate::access::require_upload(&tx, worker, id)?;
    let existing: Option<(i64, String)> = tx
        .query_row(
            "SELECT raw_length, raw_sha256 FROM task_archives WHERE task_id=?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let event = if let Some((length, digest)) = existing {
        if length != archive.raw_length as i64 || digest != archive.raw_sha256 {
            return Err(StoreError::ArchiveConflict);
        }
        None
    } else {
        tx.execute("INSERT INTO task_archives(task_id,data,raw_length,raw_sha256,confirmed_at_ms) VALUES (?1,?2,?3,?4,?5)",params![id.as_str(),archive.compressed,archive.raw_length as i64,archive.raw_sha256,now])?;
        Some(invalidation(
            EVENT_ARCHIVE,
            serde_json::json!({"taskId":id}),
            now,
        ))
    };
    tx.commit()?;
    Ok((
        ArchiveReceipt {
            task_id: id.clone(),
            confirmed: true,
        },
        event,
    ))
}

pub(crate) fn load_confirmed_archive(
    conn: &Connection,
    id: &TaskId,
) -> Result<Option<VerifiedArchive>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT data,raw_length,raw_sha256 FROM task_archives WHERE task_id=?1",
            [id.as_str()],
            |r| {
                Ok(VerifiedArchive {
                    compressed: r.get(0)?,
                    raw_length: u64::from(r.get::<_, u32>(1)?),
                    raw_sha256: r.get(2)?,
                })
            },
        )
        .optional()?)
}

/// Re-verify and decompress one confirmed archive. Called outside the writer permit.
pub(crate) fn inflate_archive(archive: &VerifiedArchive) -> Result<ArchiveDownload, StoreError> {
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
