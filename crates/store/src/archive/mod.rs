//! A single verified gzip stream per Task. Compressed bytes live under `hub/archives/`;
//! SQLite keeps only bounded metadata and the optional retention stamp.

mod storage;

#[cfg(any(test, feature = "test-support"))]
pub use storage::explain_prune_archives;
pub(crate) use storage::{cleanup_partials, load_metadata, open_verified, prune_archives};

use crate::{events::invalidation, StoreError};
use protocol::{
    hex_lower, ArchiveMetadata, HubEventEnvelope, TaskId, WorkerId, MAX_ARCHIVE_COMPRESSED_BYTES,
    MAX_ARCHIVE_UNCOMPRESSED_BYTES,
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

/// Durable conflict-check result produced under the writer permit before file I/O.
pub(crate) struct PreparedArchive {
    pub(super) root: std::path::PathBuf,
    pub(super) id: TaskId,
    pub(super) path: Option<tempfile::TempPath>,
    pub(super) existing: Option<(u64, Option<i64>)>,
    pub(super) compressed_length: u64,
    pub(super) raw_length: u64,
    pub(super) raw_sha256: String,
    pub(super) now: i64,
    /// Whether the canonical file describes this prepared archive. Only consulted when
    /// inserting a first-time metadata row after a no-clobber install found a file.
    pub(super) file_matches: bool,
}

/// Phase 1: check claimant and conflicts, then release the writer permit. No file I/O.
pub(crate) fn prepare(
    conn: &mut rusqlite::Connection,
    root: &std::path::Path,
    worker: &WorkerId,
    id: &TaskId,
    archive: VerifiedArchive,
    now: i64,
) -> Result<PreparedArchive, StoreError> {
    use rusqlite::OptionalExtension;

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
    let existing = match existing {
        Some((length, ref digest, stored_length, pruned_at_ms)) => {
            if length != archive.raw_length as i64 || digest != &archive.raw_sha256 {
                return Err(StoreError::ArchiveConflict);
            }
            let stored_length = u64::try_from(stored_length)
                .map_err(|_| StoreError::corrupt("stored archive compressed length is invalid"))?;
            Some((stored_length, pruned_at_ms))
        }
        None => None,
    };
    tx.commit()?;
    Ok(PreparedArchive {
        root: root.to_path_buf(),
        id: id.clone(),
        path: Some(archive.path),
        existing,
        compressed_length: archive.compressed_length,
        raw_length: archive.raw_length,
        raw_sha256: archive.raw_sha256,
        now,
        file_matches: true,
    })
}

/// Phase 2: install the verified file and sync its directory, holding no connection.
///
/// Returns whether a new metadata row still needs confirmation.
pub(crate) fn install(prepared: PreparedArchive) -> Result<(PreparedArchive, bool), StoreError> {
    #[cfg(any(test, feature = "test-support"))]
    test_hooks::archive_io();
    let mut prepared = prepared;
    let path = prepared
        .path
        .take()
        .ok_or_else(|| StoreError::internal("archive staging path already consumed"))?;
    let needs_insert = match prepared.existing {
        Some((stored_length, pruned_at_ms)) => {
            if pruned_at_ms.is_none()
                && storage::existing_archive_len(
                    &prepared.root,
                    &prepared.id,
                    prepared.raw_length,
                    &prepared.raw_sha256,
                ) != Some(stored_length)
            {
                // Verify the compressed stream and decompressed content before treating a
                // same-length canonical file as healthy. Only a confirmed matching row
                // reaches this repair path, so replacing it cannot overwrite another
                // publication.
                storage::install_archive(&prepared.root, &prepared.id, path, true)?;
            }
            false
        }
        None => {
            if !storage::install_archive(&prepared.root, &prepared.id, path, false)? {
                match storage::existing_archive_len(
                    &prepared.root,
                    &prepared.id,
                    prepared.raw_length,
                    &prepared.raw_sha256,
                ) {
                    Some(compressed_length) => {
                        prepared.compressed_length = compressed_length;
                    }
                    None => prepared.file_matches = false,
                }
            }
            true
        }
    };
    Ok((prepared, needs_insert))
}

/// Phase 3: insert the metadata row under a short writer-permit transaction.
pub(crate) fn confirm(
    conn: &mut rusqlite::Connection,
    prepared: PreparedArchive,
    needs_insert: bool,
) -> Result<Option<HubEventEnvelope>, StoreError> {
    use rusqlite::{params, OptionalExtension};

    if !needs_insert {
        return Ok(None);
    }
    let tx = conn.transaction()?;
    let existing: Option<(i64, String)> = tx
        .query_row(
            "SELECT raw_length, raw_sha256 FROM task_archives WHERE task_id=?1",
            [prepared.id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((length, digest)) = existing {
        if length == prepared.raw_length as i64 && digest == prepared.raw_sha256 {
            tx.commit()?;
            return Ok(None);
        }
        return Err(StoreError::ArchiveConflict);
    }
    if !prepared.file_matches {
        // A canonical file with different bytes already exists (a stale orphan from a
        // crashed publisher or an in-flight concurrent publisher). Never replace it or
        // confirm metadata that does not describe it.
        return Err(StoreError::ArchiveConflict);
    }
    tx.execute(
        "INSERT INTO task_archives(task_id,storage_path,compressed_length,raw_length, \
         raw_sha256,confirmed_at_ms,updated_at_ms,pruned_at_ms) \
         VALUES (?1,?2,?3,?4,?5,?6,?6,NULL)",
        params![
            prepared.id.as_str(),
            storage::relative_name(&prepared.id),
            prepared.compressed_length as i64,
            prepared.raw_length as i64,
            prepared.raw_sha256,
            prepared.now
        ],
    )?;
    tx.commit()?;
    Ok(Some(invalidation(
        EVENT_ARCHIVE,
        serde_json::json!({"taskId": prepared.id}),
        prepared.now,
    )))
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::sync::{Arc, Mutex, PoisonError};

    pub type Hook = Arc<dyn Fn() + Send + Sync>;

    static ARCHIVE_IO: Mutex<Option<Hook>> = Mutex::new(None);

    /// Install a one-shot hook run inside the archive file-I/O phase.
    pub fn set_archive_io_hook(hook: Hook) {
        *ARCHIVE_IO.lock().unwrap_or_else(PoisonError::into_inner) = Some(hook);
    }

    pub(super) fn archive_io() {
        let hook = ARCHIVE_IO
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }
}
