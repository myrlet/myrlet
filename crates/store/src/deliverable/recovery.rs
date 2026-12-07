//! Startup reconciliation and expired-upload pruning for Hub Artifact files.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use myrlet_protocol::{verify_private_dir, PathError, TaskId};

use super::storage::{
    artifact_dir, final_path, io_error, receiving_path, stored_artifact, verifies,
};
use crate::error::StoreError;

/// Whether a managed Artifact directory may be entered.
enum ManagedDir {
    /// Exists and is a private (`0700`), non-symlink directory.
    Verified,
    /// Does not exist, so there is no entry to read or remove.
    Missing,
    /// Exists but is symlinked, not a directory, or group/world-accessible.
    Unsafe,
}

/// Reconcile interrupted Artifact uploads and finalization against the metadata and files.
///
/// Runs once at Hub startup, before serving. A confirmed row whose published file is missing
/// or no longer verifies is removed, so a missing or unverified file is never exposed. An
/// unconfirmed row adopts a verified published file left by an interrupted finalization;
/// otherwise its receiving file is truncated to the acknowledged prefix (or reset to zero
/// when absent). Unreferenced files under an Artifact directory are removed.
///
/// Every path is checked as a managed entry before use: a symlinked, non-directory, or
/// non-private directory is never traversed, and a receiving or published path that is a
/// symlink or non-regular file is never opened. Such an entry is unlinked (the link itself
/// only): a published link is never adopted, and a receiving link's acknowledged prefix is
/// reset.
pub fn reconcile_artifacts(
    conn: &mut Connection,
    root: &Path,
    now_ms: i64,
) -> Result<(), StoreError> {
    let root_state = managed_dir(root);
    if matches!(root_state, ManagedDir::Unsafe) {
        // Never traverse an unsafe root. A missing root is fine: there is nothing on disk,
        // and the rows are still reconciled against the absent files below.
        return Ok(());
    }
    let dirs = if matches!(root_state, ManagedDir::Missing) {
        Vec::new()
    } else {
        match fs::read_dir(root) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .collect::<Vec<_>>(),
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(source) => return Err(io_error(root, source)),
        }
    };

    let rows = {
        let mut stmt = conn.prepare(
            "SELECT task_id, artifact_id, name, media_type, size_bytes, sha256, \
             received_bytes, confirmed_at_ms FROM task_artifacts \
             ORDER BY task_id ASC, artifact_id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                stored_artifact(row)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let mut referenced: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for (task_id, artifact_id, stored) in rows {
        let task = TaskId::new(task_id);
        let dir = match artifact_dir(root, &task) {
            Ok(dir) => dir,
            Err(_) => continue,
        };
        if matches!(managed_dir(&dir), ManagedDir::Unsafe) {
            // The per-Task directory is not a private real directory, so none of its
            // files may be opened, truncated, or removed.
            continue;
        }
        referenced
            .entry(dir.clone())
            .or_default()
            .push(artifact_id.clone());
        let published = final_path(root, &task, &artifact_id)?;
        let temp = receiving_path(root, &task, &artifact_id)?;

        if stored.confirmed {
            if !(is_regular_file(&published)?
                && verifies(&published, stored.size_bytes, &stored.sha256)?)
            {
                // `remove_file` unlinks a symlink itself and never follows it.
                let _ = fs::remove_file(&published);
                let _ = fs::remove_file(&temp);
                conn.execute(
                    "DELETE FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2",
                    params![task.as_str(), artifact_id],
                )?;
            }
            continue;
        }

        if is_regular_file(&published)? && verifies(&published, stored.size_bytes, &stored.sha256)?
        {
            // An interrupted finalization: the bytes are verified and published, so the
            // only missing fact is the confirmation.
            let _ = fs::remove_file(&temp);
            conn.execute(
                "UPDATE task_artifacts SET confirmed_at_ms = ?1, received_bytes = size_bytes \
                 WHERE task_id = ?2 AND artifact_id = ?3",
                params![now_ms, task.as_str(), artifact_id],
            )?;
            continue;
        }
        if fs::symlink_metadata(&published).is_ok() {
            let _ = fs::remove_file(&published);
        }

        match fs::symlink_metadata(&temp) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                // Unlink the link itself; never open or truncate its target.
                let _ = fs::remove_file(&temp);
                reset_received_bytes(conn, &task, &artifact_id)?;
            }
            Ok(metadata) if !metadata.is_file() => {
                // A non-regular receiving entry is not ours to open; forget the prefix it
                // can no longer provide without touching the entry.
                reset_received_bytes(conn, &task, &artifact_id)?;
            }
            Ok(metadata) => {
                let length = metadata.len();
                if length < stored.received_bytes {
                    let _ = fs::remove_file(&temp);
                    reset_received_bytes(conn, &task, &artifact_id)?;
                } else if length > stored.received_bytes {
                    let file = OpenOptions::new()
                        .write(true)
                        .open(&temp)
                        .map_err(|source| io_error(&temp, source))?;
                    file.set_len(stored.received_bytes)
                        .map_err(|source| io_error(&temp, source))?;
                    file.sync_all().map_err(|source| io_error(&temp, source))?;
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                reset_received_bytes(conn, &task, &artifact_id)?;
            }
            Err(source) => return Err(io_error(&temp, source)),
        }
    }

    for dir in dirs {
        if !matches!(managed_dir(&dir), ManagedDir::Verified) {
            continue;
        }
        let referenced = referenced.get(&dir).cloned().unwrap_or_default();
        for entry in fs::read_dir(&dir).map_err(|source| io_error(&dir, source))? {
            let entry = entry.map_err(|source| io_error(&dir, source))?;
            let file_type = entry
                .file_type()
                .map_err(|source| io_error(&entry.path(), source))?;
            // Only remove real files: a symlink is unlinked by path, and a directory is
            // never entered or deleted here.
            if !file_type.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let artifact_id = name.strip_prefix(".receiving-").unwrap_or(&name);
            if !referenced.iter().any(|known| known == artifact_id) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

/// Classify a managed directory before any traversal.
fn managed_dir(path: &Path) -> ManagedDir {
    match verify_private_dir(path) {
        Ok(()) => ManagedDir::Verified,
        Err(PathError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            ManagedDir::Missing
        }
        Err(_) => ManagedDir::Unsafe,
    }
}

/// Whether `path` is a regular file, checked with `symlink_metadata` so a symlink is never
/// followed. A missing path is `false`; other metadata errors are reported.
fn is_regular_file(path: &Path) -> Result<bool, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.file_type().is_file()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(source) => Err(io_error(path, source)),
    }
}

/// Forget an acknowledged prefix the receiving file can no longer provide.
fn reset_received_bytes(
    conn: &Connection,
    task: &TaskId,
    artifact_id: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE task_artifacts SET received_bytes = 0 \
         WHERE task_id = ?1 AND artifact_id = ?2",
        params![task.as_str(), artifact_id],
    )?;
    Ok(())
}

/// The abandoned-upload sweep statement; the partial receiving index serves its age bound.
pub(super) const PRUNE_ARTIFACTS_SQL: &str = "SELECT task_id, artifact_id FROM task_artifacts \
     WHERE confirmed_at_ms IS NULL AND created_at_ms <= ?1";

/// Delete abandoned unconfirmed Artifact uploads and their receiving bytes.
pub fn prune_artifacts(
    conn: &mut Connection,
    root: &Path,
    now_ms: i64,
    retention_ms: i64,
) -> Result<usize, StoreError> {
    let cutoff = now_ms.saturating_sub(retention_ms);
    let expired = {
        let mut stmt = conn.prepare(PRUNE_ARTIFACTS_SQL)?;
        let rows = stmt.query_map(params![cutoff], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (task_id, artifact_id) in &expired {
        let task = TaskId::new(task_id.clone());
        if let Ok(temp) = receiving_path(root, &task, artifact_id) {
            let _ = fs::remove_file(temp);
        }
        conn.execute(
            "DELETE FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2",
            params![task_id, artifact_id],
        )?;
    }
    Ok(expired.len())
}
