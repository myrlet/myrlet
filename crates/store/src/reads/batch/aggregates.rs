//! Batched Task-wide counts: Activity item totals and subtree status counts.

use std::collections::HashMap;

use rusqlite::{params_from_iter, Connection};

use protocol::{SubtreeCounts, TaskId};

use crate::error::{stored_id, StoreError};
use crate::reads::PARAM_CHUNK;

fn activity_count_sql(count: usize) -> String {
    format!(
        "SELECT task_id, COUNT(*) FROM task_activity WHERE task_id IN ({}) \
         GROUP BY task_id",
        super::placeholders(count)
    )
}

/// Stored Activity item count per Task; an absent count is zero.
pub(super) fn load_activity_counts(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, u64>, StoreError> {
    let mut map = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let mut stmt = conn.prepare(&activity_count_sql(chunk.len()))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (task_id, count) = row?;
            map.insert(
                stored_id("task_activity.task_id", task_id)?,
                u64::try_from(count).unwrap_or(0),
            );
        }
    }
    Ok(map)
}

fn subtree_sql(count: usize) -> String {
    format!(
        "WITH RECURSIVE seeds(root_id, id) AS ( \
             SELECT id, id FROM tasks WHERE id IN ({marks}) \
         ), subtree(root_id, id) AS ( \
             SELECT root_id, id FROM seeds \
             UNION \
             SELECT s.root_id, t.id FROM tasks t JOIN subtree s ON t.parent_task_id = s.id \
         ) \
         SELECT s.root_id, COUNT(t.status), \
                COALESCE(SUM(t.status = 'draft'), 0), \
                COALESCE(SUM(t.status = 'held'), 0), \
                COALESCE(SUM(t.status = 'queued'), 0), \
                COALESCE(SUM(t.status = 'starting'), 0), \
                COALESCE(SUM(t.status = 'running'), 0), \
                COALESCE(SUM(t.status = 'idle'), 0), \
                COALESCE(SUM(t.status = 'closing'), 0), \
                COALESCE(SUM(t.status = 'finished'), 0), \
                COALESCE(SUM(t.status = 'failed'), 0), \
                COALESCE(SUM(t.status = 'cancelled'), 0) \
         FROM subtree s JOIN tasks t ON t.id = s.id GROUP BY s.root_id",
        marks = super::placeholders(count)
    )
}

/// Subtree counts for every requested root in one recursive query per ID chunk.
///
/// The anchor seeds `(root_id, id)` pairs from the requested Task rows through the primary
/// key index. One traversal serves every root, `UNION` de-duplicates a descendant reached
/// under multiple roots (nested or overlapping selections), and `GROUP BY root_id` yields
/// each root's own counts.
pub(super) fn load_subtree_counts(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, SubtreeCounts>, StoreError> {
    let mut map = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let mut stmt = conn.prepare(&subtree_sql(chunk.len()))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            let mut counts = [0i64; 11];
            for (index, slot) in counts.iter_mut().enumerate() {
                *slot = row.get(index + 1)?;
            }
            Ok((row.get::<_, String>(0)?, counts))
        })?;
        for row in rows {
            let (root_id, counts) = row?;
            map.insert(
                stored_id("subtree.root_id", root_id)?,
                SubtreeCounts {
                    total: u64::try_from(counts[0]).unwrap_or(0),
                    draft: u64::try_from(counts[1]).unwrap_or(0),
                    held: u64::try_from(counts[2]).unwrap_or(0),
                    queued: u64::try_from(counts[3]).unwrap_or(0),
                    starting: u64::try_from(counts[4]).unwrap_or(0),
                    running: u64::try_from(counts[5]).unwrap_or(0),
                    idle: u64::try_from(counts[6]).unwrap_or(0),
                    closing: u64::try_from(counts[7]).unwrap_or(0),
                    finished: u64::try_from(counts[8]).unwrap_or(0),
                    failed: u64::try_from(counts[9]).unwrap_or(0),
                    cancelled: u64::try_from(counts[10]).unwrap_or(0),
                },
            );
        }
    }
    Ok(map)
}

/// `EXPLAIN QUERY PLAN` for the batched Activity-count statement.
#[cfg(test)]
pub(super) fn explain_activity_counts(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(
        conn,
        &format!("EXPLAIN QUERY PLAN {}", activity_count_sql(1)),
    )
}

/// `EXPLAIN QUERY PLAN` for the batched subtree-count statement.
#[cfg(test)]
pub(super) fn explain_subtree_counts(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {}", subtree_sql(1)))
}
