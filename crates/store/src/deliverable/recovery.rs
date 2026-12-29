//! Only interrupted publications need startup inspection. Never discard confirmed evidence.
use super::storage::final_path;
use crate::error::{stored_id, StoreError};
use protocol::{verify_private_dir, TaskId};
use rusqlite::{params, Connection};
use std::path::Path;

/// Reconciliation phases. The async facade lists a bounded row batch under the writer
/// permit, hashes files with no connection held, then confirms only the matches.
pub mod reconcile_artifacts {
    use super::super::storage::{final_path, io_error, verifies};
    use super::stored_id;
    use crate::error::StoreError;
    use protocol::{is_deliverable_id, verify_private_dir, verify_private_file, TaskId};
    use rusqlite::{params, Connection};
    use std::path::Path;

    const RECONCILE_BATCH: usize = 32;

    /// One unconfirmed artifact row: identity plus the size and digest to verify.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct UnconfirmedArtifact {
        pub task_id: String,
        pub artifact_id: String,
        pub size_bytes: u64,
        pub sha256: String,
        pub created_at_ms: i64,
    }

    /// Read one bounded page of unconfirmed rows after the supplied ordering key.
    pub fn list_unconfirmed(
        conn: &Connection,
        after: Option<(i64, String, String)>,
    ) -> Result<Vec<UnconfirmedArtifact>, StoreError> {
        let (created_at_ms, task_id, artifact_id) =
            after.unwrap_or_else(|| (i64::MIN, String::new(), String::new()));
        let mut stmt = conn.prepare(
            "SELECT task_id, artifact_id, size_bytes, sha256, created_at_ms \
             FROM task_artifacts \
             WHERE confirmed_at_ms IS NULL \
               AND created_at_ms >= ?1 \
               AND (created_at_ms > ?1 \
                    OR task_id > ?2 \
                    OR (task_id = ?2 AND artifact_id > ?3)) \
             ORDER BY created_at_ms, task_id, artifact_id \
             LIMIT ?4",
        )?;
        let rows = stmt.query_map(
            params![created_at_ms, task_id, artifact_id, RECONCILE_BATCH as i64],
            |row| {
                Ok(UnconfirmedArtifact {
                    task_id: row.get(0)?,
                    artifact_id: row.get(1)?,
                    size_bytes: u64::from(row.get::<_, u32>(2)?),
                    sha256: row.get(3)?,
                    created_at_ms: row.get(4)?,
                })
            },
        )?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }

    /// Remove reserved upload temps while the exclusive-startup pass owns the root.
    pub fn cleanup_upload_temps(root: &Path) -> Result<(), StoreError> {
        if verify_private_dir(root).is_err() {
            return Ok(());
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
        Ok(())
    }

    /// Return the rows whose files still verify.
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

    /// One valid canonical Artifact path whose metadata will be checked under the gate.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct OrphanCandidate {
        pub task_id: TaskId,
        pub artifact_id: String,
    }

    /// List private canonical Artifact files while preserving every non-canonical path.
    pub fn orphan_candidates(root: &Path) -> Result<Vec<OrphanCandidate>, StoreError> {
        if verify_private_dir(root).is_err() {
            return Ok(Vec::new());
        }
        let mut candidates = Vec::new();
        for task_entry in std::fs::read_dir(root)
            .map_err(|error| io_error(root, error))?
            .flatten()
        {
            let name = task_entry.file_name();
            let Some(task_name) = name.to_str() else {
                continue;
            };
            let Ok(task_id) = TaskId::new(task_name) else {
                continue;
            };
            let task_dir = task_entry.path();
            if verify_private_dir(&task_dir).is_err() {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&task_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(artifact_id) = name.to_str() else {
                    continue;
                };
                if !is_deliverable_id(artifact_id) {
                    continue;
                }
                let path = entry.path();
                if verify_private_file(&path).is_err() {
                    continue;
                }
                candidates.push(OrphanCandidate {
                    task_id: task_id.clone(),
                    artifact_id: artifact_id.to_string(),
                });
            }
        }
        Ok(candidates)
    }

    /// Remove listed files only when no metadata row references them.
    ///
    /// Callers hold the Artifact publication write gate across this check and unlink.
    pub fn remove_orphans(
        conn: &Connection,
        root: &Path,
        candidates: &[OrphanCandidate],
    ) -> Result<usize, StoreError> {
        if verify_private_dir(root).is_err() {
            return Ok(0);
        }
        let mut removed = 0;
        for (raw_task_id, artifact_id) in unreferenced_artifacts(conn, candidates)? {
            let task_id: TaskId = stored_id("task_artifacts.task_id", raw_task_id)?;
            let path = final_path(root, &task_id, &artifact_id)?;
            if path
                .parent()
                .is_none_or(|dir| verify_private_dir(dir).is_err())
                || verify_private_file(&path).is_err()
            {
                continue;
            }
            if std::fs::remove_file(path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn unreferenced_sql(count: usize) -> String {
        let pairs = vec!["(?, ?)"; count].join(", ");
        format!(
            "WITH candidates(task_id, artifact_id) AS (VALUES {pairs}) \
             SELECT c.task_id, c.artifact_id FROM candidates c \
             LEFT JOIN task_artifacts a \
               ON a.task_id = c.task_id AND a.artifact_id = c.artifact_id \
             WHERE a.task_id IS NULL"
        )
    }

    fn unreferenced_artifacts(
        conn: &Connection,
        candidates: &[OrphanCandidate],
    ) -> Result<Vec<(String, String)>, StoreError> {
        let mut unreferenced = Vec::new();
        for chunk in candidates.chunks(crate::reads::PARAM_CHUNK / 2) {
            let sql = unreferenced_sql(chunk.len());
            let mut stmt = conn.prepare(&sql)?;
            let values = chunk
                .iter()
                .flat_map(|candidate| [candidate.task_id.as_str(), candidate.artifact_id.as_str()]);
            let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                unreferenced.push(row?);
            }
        }
        Ok(unreferenced)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn artifact_candidates(count: usize) -> Vec<OrphanCandidate> {
            let task_id = TaskId::new("0000000000000001").unwrap();
            (0..count)
                .map(|index| OrphanCandidate {
                    task_id: task_id.clone(),
                    artifact_id: format!("art_{index:03}"),
                })
                .collect()
        }

        #[test]
        fn orphan_reference_lookup_is_chunked_with_primary_key_searches() {
            let conn = Connection::open_in_memory().unwrap();
            crate::schema::initialize(&conn, false).unwrap();
            conn.execute(
                "INSERT INTO tasks \
                 (id, root_task_id, depth, space_id, title, definition_json, status, \
                  created_at_ms, updated_at_ms) \
                 VALUES ('0000000000000001', '0000000000000001', 0, 'general', 't', '{}', \
                         'queued', 1, 1)",
                [],
            )
            .unwrap();
            for artifact_id in ["art_000", "art_100"] {
                conn.execute(
                    "INSERT INTO task_artifacts \
                     (task_id, artifact_id, name, media_type, size_bytes, sha256, created_at_ms) \
                     VALUES ('0000000000000001', ?1, ?1, 'text/plain', 1, 'x', 1)",
                    [artifact_id],
                )
                .unwrap();
            }

            let plan = crate::query_plan::explain(
                &conn,
                &format!("EXPLAIN QUERY PLAN {}", unreferenced_sql(2)),
            )
            .unwrap()
            .join("\n");
            assert!(
                plan.contains(
                    "SEARCH a USING COVERING INDEX \
                     sqlite_autoindex_task_artifacts_1 (task_id=? AND artifact_id=?)"
                ),
                "{plan}"
            );
            assert!(!plan.contains("SCAN task_artifacts"), "{plan}");

            let candidates = artifact_candidates(251);
            let (unreferenced, statements) = crate::test_support::count_statements(&conn, |conn| {
                unreferenced_artifacts(conn, &candidates)
            })
            .unwrap();
            assert_eq!(statements, 2);
            assert_eq!(unreferenced.len(), 249);
            assert!(unreferenced
                .iter()
                .all(|(_, artifact_id)| artifact_id != "art_000" && artifact_id != "art_100"));
        }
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
