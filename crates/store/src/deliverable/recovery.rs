//! Only interrupted publications need startup inspection. Never discard confirmed evidence.
use super::storage::final_path;
use crate::error::{stored_id, StoreError};
use protocol::{verify_private_dir, TaskId};
use rusqlite::{params, Connection};
use std::path::Path;

/// Startup reconciliation phases. The async facade lists rows under the writer permit,
/// hashes files with no connection held, then confirms only the matches.
pub mod reconcile_artifacts {
    use super::super::storage::{final_path, io_error, verifies};
    use super::stored_id;
    use crate::error::StoreError;
    use protocol::{verify_private_dir, verify_private_file, TaskId};
    use rusqlite::{params, Connection};
    use std::path::Path;

    /// One unconfirmed artifact row: identity plus the size and digest to verify.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct UnconfirmedArtifact {
        pub task_id: String,
        pub artifact_id: String,
        pub size_bytes: u64,
        pub sha256: String,
    }

    /// Read unconfirmed id/size/sha rows. Does not touch the filesystem.
    pub fn list_unconfirmed(conn: &Connection) -> Result<Vec<UnconfirmedArtifact>, StoreError> {
        let mut stmt = conn.prepare(
            "SELECT task_id, artifact_id, size_bytes, sha256 FROM task_artifacts \
             WHERE confirmed_at_ms IS NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(UnconfirmedArtifact {
                task_id: row.get(0)?,
                artifact_id: row.get(1)?,
                size_bytes: u64::from(row.get::<_, u32>(2)?),
                sha256: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }

    /// Drop reserved upload temps, then return the rows whose files verify.
    ///
    /// An unsafe or missing root confirms nothing and deletes nothing. Hash failures
    /// conceal that row, matching a missing file.
    pub fn matching_files(
        root: &Path,
        rows: Vec<UnconfirmedArtifact>,
    ) -> Result<Vec<UnconfirmedArtifact>, StoreError> {
        if verify_private_dir(root).is_err() {
            return Ok(Vec::new());
        }
        for item in std::fs::read_dir(root)
            .map_err(|error| io_error(root, error))?
            .flatten()
        {
            let name = item.file_name();
            if name
                .to_str()
                .and_then(|value| value.strip_prefix(".myrlet-upload-"))
                .is_some_and(|value| {
                    value.len() == 24 && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
                })
                && verify_private_file(&item.path()).is_ok()
            {
                let _ = std::fs::remove_file(item.path());
            }
        }
        let mut matched = Vec::new();
        for row in rows {
            let task_id: TaskId = stored_id("task_artifacts.task_id", row.task_id.clone())?;
            let path = final_path(root, &task_id, &row.artifact_id)?;
            if verifies(&path, row.size_bytes, &row.sha256).unwrap_or(false) {
                matched.push(row);
            }
        }
        Ok(matched)
    }

    /// Confirm rows whose id, size, and digest still match the hashed snapshot.
    pub fn confirm(
        conn: &Connection,
        rows: &[UnconfirmedArtifact],
        now_ms: i64,
    ) -> Result<(), StoreError> {
        for row in rows {
            conn.execute(
                "UPDATE task_artifacts SET confirmed_at_ms=?1 \
                 WHERE task_id=?2 AND artifact_id=?3 AND confirmed_at_ms IS NULL \
                 AND size_bytes=?4 AND sha256=?5",
                params![
                    now_ms,
                    row.task_id,
                    row.artifact_id,
                    row.size_bytes as i64,
                    row.sha256
                ],
            )?;
        }
        Ok(())
    }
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
