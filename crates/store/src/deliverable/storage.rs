//! Paths, private-directory checks, and one stored Artifact row.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use myrlet_protocol::{
    hex_lower, is_deliverable_id, ArtifactChunkRequest, ArtifactUploadReceipt, PathError, TaskId,
    MAX_ARTIFACT_BYTES, MAX_ARTIFACT_CHUNK_BYTES,
};

use crate::error::StoreError;

pub(super) struct StoredArtifact {
    pub(super) name: String,
    pub(super) media_type: Option<String>,
    pub(super) size_bytes: u64,
    pub(super) sha256: String,
    pub(super) received_bytes: u64,
    pub(super) confirmed: bool,
}

pub(super) fn stored_artifact(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredArtifact> {
    let size: i64 = row.get("size_bytes")?;
    let received: i64 = row.get("received_bytes")?;
    Ok(StoredArtifact {
        name: row.get("name")?,
        media_type: row.get("media_type")?,
        size_bytes: u64::try_from(size).unwrap_or(0),
        sha256: row.get("sha256")?,
        received_bytes: u64::try_from(received).unwrap_or(0),
        confirmed: row.get::<_, Option<i64>>("confirmed_at_ms")?.is_some(),
    })
}

pub(super) fn load_artifact(
    conn: &Connection,
    task_id: &TaskId,
    artifact_id: &str,
) -> Result<Option<StoredArtifact>, StoreError> {
    conn.query_row(
        "SELECT name, media_type, size_bytes, sha256, received_bytes, confirmed_at_ms \
         FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2",
        params![task_id.as_str(), artifact_id],
        stored_artifact,
    )
    .optional()
    .map_err(StoreError::from)
}

pub(super) fn artifact_dir(root: &Path, task_id: &TaskId) -> Result<PathBuf, StoreError> {
    if !task_id.is_valid_segment() {
        return Err(StoreError::NotFound);
    }
    Ok(root.join(task_id.as_str()))
}

pub(super) fn final_path(
    root: &Path,
    task_id: &TaskId,
    artifact_id: &str,
) -> Result<PathBuf, StoreError> {
    if !is_deliverable_id(artifact_id) {
        return Err(StoreError::NotFound);
    }
    Ok(artifact_dir(root, task_id)?.join(artifact_id))
}

pub(super) fn receiving_path(
    root: &Path,
    task_id: &TaskId,
    artifact_id: &str,
) -> Result<PathBuf, StoreError> {
    Ok(artifact_dir(root, task_id)?.join(format!(".receiving-{artifact_id}")))
}

pub(super) fn io_error(path: &Path, source: std::io::Error) -> StoreError {
    StoreError::Path(PathError::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub(super) fn ensure_task_dir(root: &Path, task_id: &TaskId) -> Result<PathBuf, StoreError> {
    ensure_artifact_root(root)?;
    let dir = artifact_dir(root, task_id)?;
    myrlet_protocol::ensure_private_dir(&dir)?;
    Ok(dir)
}

/// Create the Artifacts root when absent and verify it is private.
///
/// In a file-backed Hub the managed `hub/` parent already exists and is verified on store
/// open; when it is absent the Hub creates it `0700`. An existing parent is never re-moded,
/// matching the path-safety rule for the operator-supplied root.
fn ensure_artifact_root(root: &Path) -> Result<(), StoreError> {
    if let Some(parent) = root
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        match fs::symlink_metadata(parent) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(StoreError::Path(PathError::Symlink {
                    path: parent.to_path_buf(),
                }))
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(StoreError::Path(PathError::NotDirectory {
                    path: parent.to_path_buf(),
                }))
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                myrlet_protocol::ensure_private_dir(parent)?;
            }
            Err(source) => return Err(io_error(parent, source)),
        }
    }
    myrlet_protocol::ensure_private_dir(root)?;
    Ok(())
}

pub(super) fn sync_dir(path: &Path) -> Result<(), StoreError> {
    File::open(path)
        .and_then(|handle| handle.sync_all())
        .map_err(|source| io_error(path, source))
}

pub(super) fn receipt(
    task_id: &TaskId,
    artifact_id: &str,
    received_bytes: u64,
    confirmed: bool,
) -> ArtifactUploadReceipt {
    ArtifactUploadReceipt {
        task_id: task_id.clone(),
        artifact_id: artifact_id.to_string(),
        received_bytes,
        confirmed,
    }
}

/// Ensure the receiving file for a zero-byte Artifact exists and is empty.
///
/// The upload protocol sends no chunk for an empty file, but verification still reads a
/// real (empty) file before the atomic publish. Creating the private empty receiver here
/// keeps that one path uniform for every size.
pub(super) fn ensure_empty_receiving(
    root: &Path,
    task_id: &TaskId,
    artifact_id: &str,
) -> Result<(), StoreError> {
    let temp = receiving_path(root, task_id, artifact_id)?;
    if fs::symlink_metadata(&temp).is_ok() {
        myrlet_protocol::verify_private_file(&temp)?;
        return Ok(());
    }
    ensure_task_dir(root, task_id)?;
    myrlet_protocol::write_private_file_atomic(&temp, b"")?;
    Ok(())
}

/// Decode and bound one Artifact chunk.
pub(super) fn decode_chunk(request: &ArtifactChunkRequest) -> Result<Vec<u8>, StoreError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(request.data_base64.as_bytes())
        .map_err(|_| StoreError::invalid("Artifact chunk is not valid base64"))?;
    if bytes.len() > MAX_ARTIFACT_CHUNK_BYTES {
        return Err(StoreError::invalid(
            "Artifact chunk exceeds the maximum chunk size",
        ));
    }
    if bytes.is_empty() {
        return Err(StoreError::invalid("Artifact chunk is empty"));
    }
    Ok(bytes)
}

/// Stream one file's length and SHA-256.
fn file_digest(path: &Path) -> Result<(u64, String), StoreError> {
    let mut file = File::open(path).map_err(|source| io_error(path, source))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|source| io_error(path, source))?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > MAX_ARTIFACT_BYTES {
            return Err(StoreError::ArtifactTooLarge);
        }
        hasher.update(&buffer[..read]);
    }
    Ok((total, hex_lower(hasher.finalize())))
}

pub(super) fn verifies(path: &Path, size_bytes: u64, sha256: &str) -> Result<bool, StoreError> {
    match file_digest(path) {
        Ok((length, digest)) => Ok(length == size_bytes && digest == sha256),
        Err(StoreError::Path(PathError::Io { source, .. }))
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}
