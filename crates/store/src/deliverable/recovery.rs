//! Startup reconciliation and expired-upload pruning for Hub Artifact files.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use myrlet_protocol::TaskId;

use super::storage::{
    artifact_dir, final_path, io_error, receiving_path, stored_artifact, verifies,
};
use crate::error::StoreError;

/// Reconcile interrupted Artifact uploads and finalization against the metadata and files.
///
/// Runs once at Hub startup, before serving. A confirmed row whose published file is missing
/// or no longer verifies is removed, so a missing or unverified file is never exposed. An
/// unconfirmed row adopts a verified published file left by an interrupted finalization;
/// otherwise its receiving file is truncated to the acknowledged prefix (or reset to zero
/// when absent). Unreferenced files under an Artifact directory are removed.
pub fn reconcile_artifacts(
    conn: &mut Connection,
    root: &Path,
    now_ms: i64,
) -> Result<(), StoreError> {
    let dirs = match fs::read_dir(root) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect::<Vec<_>>(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(source) => return Err(io_error(root, source)),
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
        referenced
            .entry(dir.clone())
            .or_default()
            .push(artifact_id.clone());
        let published = final_path(root, &task, &artifact_id)?;
        let temp = receiving_path(root, &task, &artifact_id)?;

        if stored.confirmed {
            if !verifies(&published, stored.size_bytes, &stored.sha256)? {
                let _ = fs::remove_file(&published);
                let _ = fs::remove_file(&temp);
                conn.execute(
                    "DELETE FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2",
                    params![task.as_str(), artifact_id],
                )?;
            }
            continue;
        }

        if verifies(&published, stored.size_bytes, &stored.sha256)? {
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

        match fs::metadata(&temp) {
            Ok(metadata) => {
                let length = metadata.len();
                if length < stored.received_bytes {
                    let _ = fs::remove_file(&temp);
                    conn.execute(
                        "UPDATE task_artifacts SET received_bytes = 0 \
                         WHERE task_id = ?1 AND artifact_id = ?2",
                        params![task.as_str(), artifact_id],
                    )?;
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
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                conn.execute(
                    "UPDATE task_artifacts SET received_bytes = 0 \
                     WHERE task_id = ?1 AND artifact_id = ?2",
                    params![task.as_str(), artifact_id],
                )?;
            }
            Err(source) => return Err(io_error(&temp, source)),
        }
    }

    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let referenced = referenced.get(&dir).cloned().unwrap_or_default();
        for entry in fs::read_dir(&dir).map_err(|source| io_error(&dir, source))? {
            let entry = entry.map_err(|source| io_error(&dir, source))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let artifact_id = name.strip_prefix(".receiving-").unwrap_or(&name);
            if !referenced.iter().any(|known| known == artifact_id) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

/// Delete abandoned unconfirmed Artifact uploads and their receiving bytes.
pub fn prune_artifacts(
    conn: &mut Connection,
    root: &Path,
    now_ms: i64,
    retention_ms: i64,
) -> Result<usize, StoreError> {
    let cutoff = now_ms.saturating_sub(retention_ms);
    let expired = {
        let mut stmt = conn.prepare(
            "SELECT task_id, artifact_id FROM task_artifacts \
             WHERE confirmed_at_ms IS NULL AND created_at_ms <= ?1",
        )?;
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
