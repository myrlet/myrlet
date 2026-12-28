//! Publication of a privately staged, verified whole Artifact.
use std::fs;
use std::path::Path;
use tempfile::TempPath;

use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

use protocol::{
    hex_lower, is_deliverable_id, ArtifactRegistrationRequest, ArtifactUploadReceipt,
    ArtifactValidationError, HubEventEnvelope, TaskId, WorkerId, MAX_ARTIFACTS_PER_TASK,
    MAX_ARTIFACT_BYTES, MAX_ARTIFACT_TOTAL_BYTES,
};

use super::storage::{ensure_task_dir, final_path, io_error, load_artifact, sync_dir, verifies};
use super::{validate_source_round, ArtifactDownload, ArtifactMetadata, EVENT_DELIVERABLE};
use crate::error::StoreError;
use crate::events::invalidation;

pub struct VerifiedArtifact {
    path: TempPath,
    meta: ArtifactRegistrationRequest,
}
impl VerifiedArtifact {
    pub fn verify(path: TempPath, meta: ArtifactRegistrationRequest) -> Result<Self, StoreError> {
        meta.validate().map_err(|error| match error {
            ArtifactValidationError::TooLarge => StoreError::ArtifactTooLarge,
            other => StoreError::invalid(other.to_string()),
        })?;
        if !verifies(&path, meta.size_bytes, &meta.sha256)? {
            return Err(StoreError::ArtifactVerificationFailed);
        }
        Ok(Self { path, meta })
    }
}

pub(crate) fn publish(
    conn: &mut Connection,
    root: &Path,
    worker_id: &WorkerId,
    task_id: &TaskId,
    artifact_id: &str,
    upload: VerifiedArtifact,
    now_ms: i64,
) -> Result<(ArtifactUploadReceipt, Option<HubEventEnvelope>), StoreError> {
    if !is_deliverable_id(artifact_id) {
        return Err(StoreError::invalid("invalid Artifact ID"));
    }
    let VerifiedArtifact {
        path,
        meta: request,
    } = upload;
    let receipt = ArtifactUploadReceipt {
        task_id: task_id.clone(),
        artifact_id: artifact_id.into(),
        confirmed: true,
    };
    // Metadata only while the transaction is open. File replacement and directory
    // sync run after commit, same as the first-insert path.
    enum Prepared {
        Repair { confirmed: bool },
        Inserted,
    }
    let published = final_path(root, task_id, artifact_id)?;
    let (dir, prepared) = {
        let tx = conn.transaction()?;
        crate::access::require_claimant(&tx, worker_id, task_id)?;
        validate_source_round(&tx, task_id, request.source_round_number)?;
        let dir = ensure_task_dir(root, task_id)?;
        let prepared = if let Some(stored) = load_artifact(&tx, task_id, artifact_id)? {
            if stored.name != request.name
                || stored.media_type != request.media_type
                || stored.size_bytes != request.size_bytes
                || stored.sha256 != request.sha256
                || stored.source_round_number != request.source_round_number.map(i64::from)
            {
                return Err(StoreError::ArtifactConflict);
            }
            Prepared::Repair {
                confirmed: stored.confirmed,
            }
        } else {
            if published
                .try_exists()
                .map_err(|e| io_error(&published, e))?
            {
                return Err(StoreError::ArtifactConflict);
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

            tx.execute(
                "INSERT INTO task_artifacts(task_id, artifact_id, name, media_type, size_bytes, \
                 sha256, source_round_number, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    task_id.as_str(),
                    artifact_id,
                    request.name,
                    request.media_type,
                    request.size_bytes as i64,
                    request.sha256,
                    request.source_round_number.map(i64::from),
                    now_ms
                ],
            )?;
            Prepared::Inserted
        };
        // Commit intent first. A crash after rename is recoverable without scanning confirmed bytes.
        tx.commit()?;
        (dir, prepared)
    };
    match prepared {
        Prepared::Repair { confirmed } => {
            // Only replace a path already owned by this exact durable declaration.
            // A retry repairs lost confirmed content, including a damaged private file.
            protocol::verify_private_file(&published)?;
            path.persist(&published)
                .map_err(|e| io_error(&published, e.error))?;
            sync_dir(&dir)?;
            if confirmed {
                return Ok((receipt, None));
            }
            conn.execute(
                "UPDATE task_artifacts SET confirmed_at_ms=?1 WHERE task_id=?2 AND artifact_id=?3",
                params![now_ms, task_id.as_str(), artifact_id],
            )?;
            Ok((
                receipt,
                Some(invalidation(
                    EVENT_DELIVERABLE,
                    serde_json::json!({"taskId": task_id}),
                    now_ms,
                )),
            ))
        }
        Prepared::Inserted => {
            path.persist_noclobber(&published)
                .map_err(|e| io_error(&published, e.error))?;
            sync_dir(&dir)?;
            conn.execute(
                "UPDATE task_artifacts SET confirmed_at_ms=?1 WHERE task_id=?2 AND artifact_id=?3",
                params![now_ms, task_id.as_str(), artifact_id],
            )?;
            Ok((
                receipt,
                Some(invalidation(
                    EVENT_DELIVERABLE,
                    serde_json::json!({"taskId": task_id}),
                    now_ms,
                )),
            ))
        }
    }
}

pub fn delete_artifact(
    conn: &mut Connection,
    root: &Path,
    worker_id: &WorkerId,
    task_id: &TaskId,
    artifact_id: &str,
    now_ms: i64,
) -> Result<Option<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    crate::access::require_claimant(&tx, worker_id, task_id)?;
    let published = final_path(root, task_id, artifact_id)?;
    if load_artifact(&tx, task_id, artifact_id)?.is_none() {
        return Err(StoreError::NotFound);
    }
    // Commit the metadata deletion first. A database failure must not have removed the
    // file, and a later filesystem failure must not restore the deleted metadata.
    tx.execute(
        "DELETE FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2",
        params![task_id.as_str(), artifact_id],
    )?;
    let event = invalidation(
        EVENT_DELIVERABLE,
        serde_json::json!({ "taskId": task_id.as_str() }),
        now_ms,
    );
    tx.commit()?;

    if protocol::verify_private_dir(root).is_ok()
        && published
            .parent()
            .is_some_and(|dir| protocol::verify_private_dir(dir).is_ok())
        && protocol::verify_private_file(&published).is_ok()
    {
        let _ = fs::remove_file(&published);
    }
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
    if protocol::verify_private_dir(root).is_err() {
        return Ok(None);
    }
    let mut file = match protocol::open_private_read(&path) {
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
