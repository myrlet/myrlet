//! Only interrupted publications need startup inspection. Never discard confirmed evidence.
use super::storage::{final_path, verifies};
use crate::error::{stored_id, StoreError};
use protocol::{verify_private_dir, TaskId};
use rusqlite::{params, Connection};
use std::path::Path;

pub fn reconcile_artifacts(
    conn: &mut Connection,
    root: &Path,
    now_ms: i64,
) -> Result<(), StoreError> {
    if verify_private_dir(root).is_err() {
        return Ok(());
    }
    // Only the private, reserved tempfile namespace belongs to this receiver.
    for item in std::fs::read_dir(root)
        .map_err(|e| super::storage::io_error(root, e))?
        .flatten()
    {
        let name = item.file_name();
        if name
            .to_str()
            .and_then(|s| s.strip_prefix(".myrlet-upload-"))
            .is_some_and(|s| s.len() == 24 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            && protocol::verify_private_file(&item.path()).is_ok()
        {
            let _ = std::fs::remove_file(item.path());
        }
    }
    let mut stmt=conn.prepare("SELECT task_id,artifact_id,size_bytes,sha256 FROM task_artifacts WHERE confirmed_at_ms IS NULL")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            u64::from(row.get::<_, u32>(2)?),
            row.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (task, id, size, digest) = row?;
        let task_id: TaskId = stored_id("task_artifacts.task_id", task.clone())?;
        let path = final_path(root, &task_id, &id)?;
        if verifies(&path, size, &digest).unwrap_or(false) {
            conn.execute(
                "UPDATE task_artifacts SET confirmed_at_ms=?1 WHERE task_id=?2 AND artifact_id=?3",
                params![now_ms, task, id],
            )?;
        }
    }
    Ok(())
}

pub(super) const PRUNE_ARTIFACTS_SQL: &str = "SELECT task_id, artifact_id FROM task_artifacts \
     WHERE confirmed_at_ms IS NULL AND created_at_ms <= ?1";

/// Expire abandoned intents only when no content exists.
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
    let mut removed = 0;
    for (task_id, artifact_id) in &expired {
        let task_id: TaskId = stored_id("task_artifacts.task_id", task_id.clone())?;
        let path = final_path(root, &task_id, artifact_id)?;
        if verify_private_dir(root).is_err()
            || !matches!(std::fs::symlink_metadata(path), Err(error) if error.kind()==std::io::ErrorKind::NotFound)
        {
            continue;
        }
        removed += conn.execute(
            "DELETE FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2",
            params![task_id.as_str(), artifact_id],
        )?;
    }
    Ok(removed)
}
