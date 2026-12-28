//! A single verified gzip stream per Task. Compressed bytes live under `hub/archives/`;
//! SQLite keeps only bounded metadata and the optional retention stamp.

mod storage;

pub(crate) use storage::{cleanup_partials, load_metadata, open_verified, prune_archives};

use crate::{events::invalidation, StoreError};
use protocol::{
    hex_lower, ArchiveMetadata, ArchiveReceipt, HubEventEnvelope, TaskId, WorkerId,
    MAX_ARCHIVE_COMPRESSED_BYTES, MAX_ARCHIVE_UNCOMPRESSED_BYTES,
};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};

pub const EVENT_ARCHIVE: &str = "task.archive";

/// One confirmed archive read: the exact uncompressed stdout bytes and their metadata.
pub struct ArchiveDownload {
    pub raw_length: u64,
    pub raw_sha256: String,
    pub bytes: Vec<u8>,
}

/// One verified archive file open for streaming download.
pub struct ArchiveFile {
    pub raw_length: u64,
    pub raw_sha256: String,
    pub file: File,
}

/// One verified gzip stream held in a private temporary file until publication.
pub struct VerifiedArchive {
    pub(super) path: tempfile::TempPath,
    pub(super) compressed_length: u64,
    pub(super) raw_length: u64,
    pub(super) raw_sha256: String,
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
    let mut decoder = flate2::bufread::GzDecoder::new(stored);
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

/// Stream and verify one stored gzip file while keeping the file handle for a later rewind.
fn walk_file(
    file: &mut File,
    raw_length: u64,
    raw_sha256: &str,
    mut on_bytes: impl FnMut(&[u8]),
) -> Result<(), StoreError> {
    if raw_length > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
        return Err(StoreError::ArchiveVerificationFailed);
    }
    let mut decoder = flate2::bufread::GzDecoder::new(BufReader::new(&mut *file));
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
        if total > raw_length || total > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
            return Err(StoreError::ArchiveVerificationFailed);
        }
        hasher.update(&buffer[..read]);
        on_bytes(&buffer[..read]);
    }
    let mut inner = decoder.into_inner();
    let trailing = inner
        .fill_buf()
        .map_err(|_| StoreError::ArchiveVerificationFailed)?;
    if !trailing.is_empty() || total != raw_length || hex_lower(hasher.finalize()) != raw_sha256 {
        return Err(StoreError::ArchiveVerificationFailed);
    }
    Ok(())
}

/// Re-verify and decompress one already opened archive file.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn inflate_file(mut file: ArchiveFile) -> Result<ArchiveDownload, StoreError> {
    let mut bytes = Vec::new();
    walk_file(&mut file.file, file.raw_length, &file.raw_sha256, |chunk| {
        bytes.extend_from_slice(chunk)
    })
    .map_err(|_| {
        StoreError::corrupt("a stored archive no longer matches its confirmed checksum")
    })?;
    Ok(ArchiveDownload {
        raw_length: file.raw_length,
        raw_sha256: file.raw_sha256,
        bytes,
    })
}

impl VerifiedArchive {
    /// Verify one in-memory compressed stream, used by focused store tests.
    pub fn verify(compressed: Vec<u8>, meta: ArchiveMetadata) -> Result<Self, StoreError> {
        if compressed.len() as u64 > MAX_ARCHIVE_COMPRESSED_BYTES {
            return Err(StoreError::ArchiveTooLarge);
        }
        walk_declared(&compressed, meta.raw_length, &meta.raw_sha256, |_| {})?;
        let compressed_length = compressed.len() as u64;
        let mut temp = tempfile::Builder::new()
            .prefix(".myrlet-upload-")
            .suffix(".part")
            .tempfile()
            .map_err(|_| StoreError::internal("archive staging file failed"))?;
        std::io::Write::write_all(&mut temp, &compressed)
            .and_then(|()| temp.as_file().sync_all())
            .map_err(|_| StoreError::internal("archive staging write failed"))?;
        let path = temp.into_temp_path();
        Ok(Self {
            path,
            compressed_length,
            raw_length: meta.raw_length,
            raw_sha256: meta.raw_sha256,
        })
    }

    /// Verify one privately staged archive file without loading it into memory.
    pub fn verify_staged(
        path: tempfile::TempPath,
        meta: ArchiveMetadata,
    ) -> Result<Self, StoreError> {
        let mut file =
            File::open(&path).map_err(|_| StoreError::internal("archive staging read failed"))?;
        let compressed_length = file
            .metadata()
            .map_err(|_| StoreError::internal("archive staging metadata failed"))?
            .len();
        if compressed_length > MAX_ARCHIVE_COMPRESSED_BYTES {
            return Err(StoreError::ArchiveTooLarge);
        }
        if meta.raw_length > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
            return Err(StoreError::ArchiveTooLarge);
        }
        walk_file(&mut file, meta.raw_length, &meta.raw_sha256, |_| {})?;
        Ok(Self {
            path,
            compressed_length,
            raw_length: meta.raw_length,
            raw_sha256: meta.raw_sha256,
        })
    }
}

/// Confirm one verified archive into the metadata table and the private disk store.
pub(crate) fn publish(
    conn: &mut rusqlite::Connection,
    root: &std::path::Path,
    worker: &WorkerId,
    id: &TaskId,
    archive: VerifiedArchive,
    now: i64,
) -> Result<(ArchiveReceipt, Option<HubEventEnvelope>), StoreError> {
    use rusqlite::{params, OptionalExtension};

    // Read and conflict checks commit before any install. The single writer permit is
    // still held by the caller; only the SQLite transaction is released across the copy.
    let existing = {
        let tx = conn.transaction()?;
        crate::access::require_claimant(&tx, worker, id)?;
        let existing: Option<(i64, String, i64, Option<i64>)> = tx
            .query_row(
                "SELECT raw_length, raw_sha256, compressed_length, pruned_at_ms \
                 FROM task_archives WHERE task_id=?1",
                [id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((length, ref digest, _, _)) = existing {
            if length != archive.raw_length as i64 || digest != &archive.raw_sha256 {
                return Err(StoreError::ArchiveConflict);
            }
        }
        tx.commit()?;
        existing
    };
    let event = if let Some((_, _, stored_length, pruned_at_ms)) = existing {
        let stored_length = u64::try_from(stored_length)
            .map_err(|_| StoreError::corrupt("stored archive compressed length is invalid"))?;
        if pruned_at_ms.is_none()
            && !storage::private_file_has_len(&storage::final_path(root, id), stored_length)
        {
            storage::install_archive(root, id, archive.path)?;
        }
        None
    } else {
        storage::install_archive(root, id, archive.path)?;
        conn.execute(
            "INSERT INTO task_archives(task_id,storage_path,compressed_length,raw_length, \
             raw_sha256,confirmed_at_ms,updated_at_ms,pruned_at_ms) \
             VALUES (?1,?2,?3,?4,?5,?6,?6,NULL)",
            params![
                id.as_str(),
                storage::relative_name(id),
                archive.compressed_length as i64,
                archive.raw_length as i64,
                archive.raw_sha256,
                now
            ],
        )?;
        Some(invalidation(
            EVENT_ARCHIVE,
            serde_json::json!({"taskId": id}),
            now,
        ))
    };
    Ok((
        ArchiveReceipt {
            task_id: id.clone(),
            confirmed: true,
        },
        event,
    ))
}
