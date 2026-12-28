//! Batched Deliverable metadata and Result projection for full Task records.

use std::collections::HashMap;

use rusqlite::{params_from_iter, Connection};

use protocol::{ArtifactMetadata, DeliverableResult, LinkMetadata, TaskId};

use crate::error::{stored_id, StoreError};
use crate::reads::PARAM_CHUNK;
use crate::task_row::TaskRow;

/// Build the Deliverable Result part, or `None` when the Task has no Result.
///
/// A stored Markdown body without its digest or observation time is a corrupt row, never a
/// half-populated wire value.
pub(super) fn result_projection(row: &TaskRow) -> Result<Option<DeliverableResult>, StoreError> {
    let Some(markdown) = &row.deliverable_result_markdown else {
        return Ok(None);
    };
    let (Some(sha256), Some(recorded_at_ms)) = (
        row.deliverable_result_sha256.clone(),
        row.deliverable_result_recorded_at_ms,
    ) else {
        return Err(StoreError::corrupt(
            "a stored Result is missing its digest or observation time",
        ));
    };
    Ok(Some(DeliverableResult {
        markdown: markdown.clone(),
        sha256,
        recorded_at_ms,
    }))
}

fn artifact_sql(count: usize) -> String {
    format!(
        "SELECT task_id, artifact_id, name, media_type, size_bytes, sha256, \
                source_round_number FROM task_artifacts \
         WHERE task_id IN ({}) AND confirmed_at_ms IS NOT NULL \
         ORDER BY task_id ASC, artifact_id ASC",
        super::placeholders(count)
    )
}

/// Confirmed Artifact metadata per Task, ordered by `artifact_id`.
pub(super) fn load_artifacts(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, Vec<ArtifactMetadata>>, StoreError> {
    let mut map: HashMap<TaskId, Vec<ArtifactMetadata>> = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let mut stmt = conn.prepare(&artifact_sql(chunk.len()))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<i64>>(6)?,
            ))
        })?;
        for row in rows {
            let (task_id, id, name, media_type, size_bytes, sha256, source_round_number) = row?;
            let size_bytes = u64::try_from(size_bytes)
                .map_err(|_| StoreError::corrupt("stored Artifact size is negative"))?;
            let source_round_number = source_round_number
                .map(|number| {
                    u32::try_from(number)
                        .map_err(|_| StoreError::corrupt("stored Artifact source Round is invalid"))
                })
                .transpose()?;
            map.entry(stored_id::<TaskId>("task_artifacts.task_id", task_id)?)
                .or_default()
                .push(ArtifactMetadata {
                    id,
                    name,
                    media_type,
                    size_bytes,
                    sha256,
                    source_round_number,
                });
        }
    }
    Ok(map)
}

fn link_sql(count: usize) -> String {
    format!(
        "SELECT task_id, link_id, title, url, source_round_number FROM task_links \
         WHERE task_id IN ({}) ORDER BY task_id ASC, link_id ASC",
        super::placeholders(count)
    )
}

/// Link metadata per Task, ordered by `link_id`.
pub(super) fn load_links(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, Vec<LinkMetadata>>, StoreError> {
    let mut map: HashMap<TaskId, Vec<LinkMetadata>> = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let mut stmt = conn.prepare(&link_sql(chunk.len()))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<i64>>(4)?,
            ))
        })?;
        for row in rows {
            let (task_id, id, title, url, source_round_number) = row?;
            let source_round_number = source_round_number
                .map(|number| {
                    u32::try_from(number)
                        .map_err(|_| StoreError::corrupt("stored Link source Round is invalid"))
                })
                .transpose()?;
            map.entry(stored_id::<TaskId>("task_links.task_id", task_id)?)
                .or_default()
                .push(LinkMetadata {
                    id,
                    title,
                    url,
                    source_round_number,
                });
        }
    }
    Ok(map)
}

/// `EXPLAIN QUERY PLAN` for the batched Artifact metadata statement.
#[cfg(test)]
pub(super) fn explain_artifacts(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {}", artifact_sql(1)))
}

/// `EXPLAIN QUERY PLAN` for the batched Link metadata statement.
#[cfg(test)]
pub(super) fn explain_links(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {}", link_sql(1)))
}
