//! Artifact registration, chunked upload, finalization, download, and deletion.

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

use myrlet_protocol::{
    hex_lower, is_deliverable_id, ArtifactChunkRequest, ArtifactRegistrationRequest,
    ArtifactUploadReceipt, ArtifactValidationError, HubEventEnvelope, TaskId, WorkerId,
    MAX_ARTIFACTS_PER_TASK, MAX_ARTIFACT_BYTES, MAX_ARTIFACT_TOTAL_BYTES,
};

use super::storage::{
    decode_chunk, ensure_empty_receiving, ensure_task_dir, final_path, io_error, load_artifact,
    receipt, receiving_path, sync_dir, verifies,
};
use super::{ArtifactDownload, ArtifactMetadata, EVENT_DELIVERABLE};
use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::load_task;

/// Register Artifact metadata and begin or resume its upload.
///
/// Repeating the same ID and metadata is idempotent and reports the acknowledged prefix.
/// Reusing an ID with different metadata is `ArtifactConflict`.
pub fn register_artifact(
    conn: &mut Connection,
    root: &Path,
    worker_id: &WorkerId,
    task_id: &TaskId,
    artifact_id: &str,
    request: &ArtifactRegistrationRequest,
    now_ms: i64,
) -> Result<(ArtifactUploadReceipt, Option<HubEventEnvelope>), StoreError> {
    request.validate().map_err(|error| match error {
        ArtifactValidationError::TooLarge => StoreError::ArtifactTooLarge,
        other => StoreError::invalid(other.to_string()),
    })?;
    if !is_deliverable_id(artifact_id) {
        return Err(StoreError::invalid("Artifact ID is not valid"));
    }
    if !task_id.is_valid_segment() {
        return Err(StoreError::NotFound);
    }
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;

    if let Some(stored) = load_artifact(&tx, task_id, artifact_id)? {
        if stored.name != request.name
            || stored.media_type != request.media_type
            || stored.size_bytes != request.size_bytes
            || stored.sha256 != request.sha256
        {
            return Err(StoreError::ArtifactConflict);
        }
        if stored.size_bytes == 0 && !stored.confirmed {
            ensure_empty_receiving(root, task_id, artifact_id)?;
        }
        tx.commit()?;
        return Ok((
            receipt(
                task_id,
                artifact_id,
                stored.received_bytes,
                stored.confirmed,
            ),
            None,
        ));
    }

    let (count, total): (i64, i64) = tx.query_row(
        "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM task_artifacts WHERE task_id = ?1",
        params![task_id.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let count = u64::try_from(count).unwrap_or(u64::MAX);
    let total = u64::try_from(total).unwrap_or(u64::MAX);
    if count >= MAX_ARTIFACTS_PER_TASK as u64 {
        return Err(StoreError::ArtifactLimitExceeded);
    }
    let new_total = total.saturating_add(request.size_bytes);
    if request.size_bytes > MAX_ARTIFACT_BYTES || new_total > MAX_ARTIFACT_TOTAL_BYTES {
        return Err(StoreError::ArtifactTooLarge);
    }

    // A stale receiving file for an ID that has no row is unreferenced; discard it so the
    // acknowledged prefix starts at zero.
    let temp = receiving_path(root, task_id, artifact_id)?;
    let _ = fs::remove_file(&temp);

    tx.execute(
        "INSERT INTO task_artifacts \
         (task_id, artifact_id, name, media_type, size_bytes, sha256, received_bytes, \
          created_at_ms, confirmed_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, NULL)",
        params![
            task_id.as_str(),
            artifact_id,
            request.name,
            request.media_type,
            i64::try_from(request.size_bytes)
                .map_err(|_| StoreError::invalid("Artifact size is out of range"))?,
            request.sha256,
            now_ms
        ],
    )?;
    if request.size_bytes == 0 {
        // No chunk will follow, so the verifier needs the real empty receiver now.
        ensure_empty_receiving(root, task_id, artifact_id)?;
    }
    let event = insert_event(
        &tx,
        EVENT_DELIVERABLE,
        &serde_json::json!({ "taskId": task_id.as_str() }),
        now_ms,
    )?;
    tx.commit()?;
    Ok((receipt(task_id, artifact_id, 0, false), Some(event)))
}

/// Append one bounded Artifact chunk, acknowledging only durable bytes.
///
/// A repeated or overlapping chunk must match the bytes already stored: a gap is
/// `ArtifactOffsetGap` and a conflicting byte is `ArtifactConflict`.
pub fn record_artifact_chunk(
    conn: &mut Connection,
    root: &Path,
    worker_id: &WorkerId,
    task_id: &TaskId,
    artifact_id: &str,
    request: &ArtifactChunkRequest,
    _now_ms: i64,
) -> Result<ArtifactUploadReceipt, StoreError> {
    let chunk = decode_chunk(request)?;
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let stored = load_artifact(&tx, task_id, artifact_id)?.ok_or(StoreError::NotFound)?;
    if stored.confirmed {
        tx.commit()?;
        return Ok(receipt(task_id, artifact_id, stored.size_bytes, true));
    }

    let accepted = usize::try_from(stored.received_bytes)
        .map_err(|_| StoreError::corrupt("stored Artifact offset is out of range"))?;
    let offset = usize::try_from(request.offset)
        .map_err(|_| StoreError::invalid("Artifact chunk offset is out of range"))?;
    if offset > accepted {
        return Err(StoreError::ArtifactOffsetGap);
    }
    let end = offset
        .checked_add(chunk.len())
        .ok_or(StoreError::ArtifactTooLarge)?;
    if end as u64 > stored.size_bytes {
        return Err(StoreError::ArtifactTooLarge);
    }

    let temp = receiving_path(root, task_id, artifact_id)?;
    ensure_task_dir(root, task_id)?;
    myrlet_protocol::verify_private_file(&temp)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|source| io_error(&temp, source))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|source| io_error(&temp, source))?;
    }
    // The receiving file must never be shorter than the acknowledged prefix.
    let file_len = file
        .metadata()
        .map_err(|source| io_error(&temp, source))?
        .len();
    if file_len < stored.received_bytes {
        file.set_len(0).map_err(|source| io_error(&temp, source))?;
        tx.execute(
            "UPDATE task_artifacts SET received_bytes = 0 WHERE task_id = ?1 AND artifact_id = ?2",
            params![task_id.as_str(), artifact_id],
        )?;
        tx.commit()?;
        return Err(StoreError::ArtifactOffsetGap);
    }
    if file_len > stored.received_bytes {
        // Bytes written before a crash without their acknowledgement are not accepted.
        file.set_len(stored.received_bytes)
            .map_err(|source| io_error(&temp, source))?;
    }

    // Compare the overlap with already accepted bytes before extending the file.
    let overlap = chunk.len().min(accepted.saturating_sub(offset));
    if overlap > 0 {
        let mut existing = vec![0u8; overlap];
        file.seek(SeekFrom::Start(offset as u64))
            .map_err(|source| io_error(&temp, source))?;
        std::io::Read::read_exact(&mut file, &mut existing)
            .map_err(|source| io_error(&temp, source))?;
        if existing != chunk[..overlap] {
            return Err(StoreError::ArtifactConflict);
        }
    }
    if end <= accepted {
        // Entirely a replay of accepted bytes.
        tx.commit()?;
        return Ok(receipt(task_id, artifact_id, stored.received_bytes, false));
    }

    let write_at = accepted.max(offset);
    let from = write_at - offset;
    file.seek(SeekFrom::Start(write_at as u64))
        .map_err(|source| io_error(&temp, source))?;
    file.write_all(&chunk[from..])
        .and_then(|()| file.sync_all())
        .map_err(|source| io_error(&temp, source))?;
    let received_bytes = write_at as u64 + (chunk.len() - from) as u64;
    tx.execute(
        "UPDATE task_artifacts SET received_bytes = ?1 WHERE task_id = ?2 AND artifact_id = ?3",
        params![
            i64::try_from(received_bytes)
                .map_err(|_| StoreError::invalid("Artifact length is out of range"))?,
            task_id.as_str(),
            artifact_id
        ],
    )?;
    tx.commit()?;
    Ok(receipt(task_id, artifact_id, received_bytes, false))
}

/// Verify the exact declared length and SHA-256, then atomically publish the Artifact.
///
/// A verification failure discards the receiving bytes; repeating finalization for an
/// already confirmed Artifact is idempotent.
pub fn finalize_artifact(
    conn: &mut Connection,
    root: &Path,
    worker_id: &WorkerId,
    task_id: &TaskId,
    artifact_id: &str,
    now_ms: i64,
) -> Result<(ArtifactUploadReceipt, Option<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let stored = load_artifact(&tx, task_id, artifact_id)?.ok_or(StoreError::NotFound)?;
    if stored.confirmed {
        tx.commit()?;
        return Ok((receipt(task_id, artifact_id, stored.size_bytes, true), None));
    }

    let temp = receiving_path(root, task_id, artifact_id)?;
    if stored.size_bytes == 0 {
        // A zero-byte upload sends no chunk; ensure the verifier has an empty receiver.
        ensure_empty_receiving(root, task_id, artifact_id)?;
    }
    let verified = stored.received_bytes == stored.size_bytes
        && verifies(&temp, stored.size_bytes, &stored.sha256)?;
    if !verified {
        let _ = fs::remove_file(&temp);
        tx.execute(
            "UPDATE task_artifacts SET received_bytes = 0 WHERE task_id = ?1 AND artifact_id = ?2",
            params![task_id.as_str(), artifact_id],
        )?;
        tx.commit()?;
        return Err(StoreError::ArtifactVerificationFailed);
    }

    let dir = ensure_task_dir(root, task_id)?;
    let published = final_path(root, task_id, artifact_id)?;
    myrlet_protocol::verify_private_file(&published)?;
    fs::rename(&temp, &published).map_err(|source| io_error(&published, source))?;
    sync_dir(&dir)?;
    tx.execute(
        "UPDATE task_artifacts SET confirmed_at_ms = ?1, received_bytes = size_bytes \
         WHERE task_id = ?2 AND artifact_id = ?3",
        params![now_ms, task_id.as_str(), artifact_id],
    )?;
    let event = insert_event(
        &tx,
        EVENT_DELIVERABLE,
        &serde_json::json!({ "taskId": task_id.as_str() }),
        now_ms,
    )?;
    tx.commit()?;
    Ok((
        receipt(task_id, artifact_id, stored.size_bytes, true),
        Some(event),
    ))
}

/// Remove one pending or confirmed Artifact and its bytes; affects nothing else.
pub fn delete_artifact(
    conn: &mut Connection,
    root: &Path,
    worker_id: &WorkerId,
    task_id: &TaskId,
    artifact_id: &str,
    now_ms: i64,
) -> Result<Option<HubEventEnvelope>, StoreError> {
    let receiving = receiving_path(root, task_id, artifact_id)?;
    let published = final_path(root, task_id, artifact_id)?;
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    if load_artifact(&tx, task_id, artifact_id)?.is_none() {
        return Err(StoreError::NotFound);
    }
    // Commit the metadata deletion first. A database failure must not have removed the
    // file, and a later filesystem failure must not restore the deleted metadata.
    tx.execute(
        "DELETE FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2",
        params![task_id.as_str(), artifact_id],
    )?;
    let event = insert_event(
        &tx,
        EVENT_DELIVERABLE,
        &serde_json::json!({ "taskId": task_id.as_str() }),
        now_ms,
    )?;
    tx.commit()?;

    // The row is gone, so these files are unreferenced. Cleanup is best effort; startup
    // reconciliation removes any orphan left by a failure here.
    let _ = fs::remove_file(&receiving);
    let _ = fs::remove_file(&published);
    Ok(Some(event))
}

/// Load one confirmed Artifact's verified metadata.
///
/// This is the only database work a download needs; the file read and hash run separately,
/// outside the single-writer permit.
pub fn load_confirmed_artifact_metadata(
    conn: &Connection,
    task_id: &TaskId,
    artifact_id: &str,
) -> Result<Option<ArtifactMetadata>, StoreError> {
    let Some(stored) = load_artifact(conn, task_id, artifact_id)? else {
        return Ok(None);
    };
    if !stored.confirmed {
        return Ok(None);
    }
    Ok(Some(ArtifactMetadata {
        name: stored.name,
        media_type: stored.media_type,
        size_bytes: stored.size_bytes,
        sha256: stored.sha256,
    }))
}

/// Read and re-verify one confirmed Artifact file against its metadata.
///
/// `None` when the file is absent, is not private, or no longer matches the metadata; the
/// same private-path checks and fixed size bound apply as when the upload was confirmed.
pub fn read_artifact_file(
    root: &Path,
    task_id: &TaskId,
    artifact_id: &str,
    metadata: ArtifactMetadata,
) -> Result<Option<ArtifactDownload>, StoreError> {
    let path = final_path(root, task_id, artifact_id)?;
    let mut file = match myrlet_protocol::open_private_read(&path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let mut hasher = Sha256::new();
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer)
            .map_err(|source| io_error(&path, source))?;
        if read == 0 {
            break;
        }
        if bytes.len() as u64 + read as u64 > MAX_ARTIFACT_BYTES {
            return Ok(None);
        }
        hasher.update(&buffer[..read]);
        bytes.extend_from_slice(&buffer[..read]);
    }
    if bytes.len() as u64 != metadata.size_bytes || hex_lower(hasher.finalize()) != metadata.sha256
    {
        return Ok(None);
    }
    Ok(Some(ArtifactDownload {
        name: metadata.name,
        media_type: metadata.media_type,
        size_bytes: metadata.size_bytes,
        sha256: metadata.sha256,
        bytes,
    }))
}
