//! Paths, private-directory checks, and one stored Artifact row.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use protocol::{hex_lower, is_deliverable_id, PathError, TaskId, MAX_ARTIFACT_BYTES};

use crate::error::StoreError;

pub(super) struct StoredArtifact {
    pub(super) name: String,
    pub(super) media_type: Option<String>,
    pub(super) size_bytes: u64,
    pub(super) sha256: String,
    pub(super) source_round_number: Option<i64>,
    pub(super) confirmed: bool,
}

pub(super) fn stored_artifact(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredArtifact> {
    let size: i64 = row.get("size_bytes")?;
    Ok(StoredArtifact {
        name: row.get("name")?,
        media_type: row.get("media_type")?,
        size_bytes: u64::try_from(size).unwrap_or(0),
        sha256: row.get("sha256")?,
        source_round_number: row.get("source_round_number")?,
        confirmed: row.get::<_, Option<i64>>("confirmed_at_ms")?.is_some(),
    })
}

pub(super) fn load_artifact(
    conn: &Connection,
    task_id: &TaskId,
    artifact_id: &str,
) -> Result<Option<StoredArtifact>, StoreError> {
    conn.query_row(
        "SELECT name, media_type, size_bytes, sha256, source_round_number, confirmed_at_ms \
         FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2",
        params![task_id.as_str(), artifact_id],
        stored_artifact,
    )
    .optional()
    .map_err(StoreError::from)
}

pub(super) fn artifact_dir(root: &Path, task_id: &TaskId) -> Result<PathBuf, StoreError> {
    if !task_id.is_canonical() {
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

pub(super) fn io_error(path: &Path, source: std::io::Error) -> StoreError {
    StoreError::Path(PathError::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub(super) fn ensure_task_dir(root: &Path, task_id: &TaskId) -> Result<PathBuf, StoreError> {
    ensure_artifact_root(root)?;
    let dir = artifact_dir(root, task_id)?;
    protocol::ensure_private_dir(&dir)?;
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
                protocol::ensure_private_dir(parent)?;
            }
            Err(source) => return Err(io_error(parent, source)),
        }
    }
    protocol::ensure_private_dir(root)?;
    Ok(())
}

pub(super) fn sync_dir(path: &Path) -> Result<(), StoreError> {
    File::open(path)
        .and_then(|handle| handle.sync_all())
        .map_err(|source| io_error(path, source))
}

fn file_digest(path: &Path) -> Result<(u64, String), StoreError> {
    let mut file = protocol::open_private_read(path)?;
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
