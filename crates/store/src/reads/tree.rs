//! Bounded ancestor and descendant Task-tree traversal.
//!
//! Each direction is one bounded recursive CTE that walks the parent links in index order;
//! the derived fields of the reached Tasks are then loaded in the usual bounded record
//! batches. There is no view-fingerprint cursor: the tree is clipped by `max_depth`, `limit`,
//! and the shared Task page byte bound.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{TaskId, TaskTreeDirection, TaskTreeResponse};

use crate::error::{stored_id, StoreError};
use crate::reads::{batch, bounded_page, RECORD_BATCH};

const ANCESTORS_SQL: &str = "WITH RECURSIVE chain(id, parent_task_id, depth) AS ( \
         SELECT id, parent_task_id, 0 FROM tasks WHERE id = ?1 \
         UNION ALL \
         SELECT t.id, t.parent_task_id, c.depth + 1 \
         FROM tasks t JOIN chain c ON t.id = c.parent_task_id \
         WHERE c.depth < ?2 \
     ) \
     SELECT id, parent_task_id, depth FROM chain ORDER BY depth ASC";

const DESCENDANTS_SQL: &str = "WITH RECURSIVE subtree(id, depth) AS ( \
         SELECT id, 0 FROM tasks WHERE id = ?1 \
         UNION ALL \
         SELECT t.id, s.depth + 1 FROM tasks t JOIN subtree s ON t.parent_task_id = s.id \
         WHERE s.depth <= ?2 \
     ) \
     SELECT id, depth FROM subtree ORDER BY depth ASC, id ASC LIMIT ?3";

/// The root Task ID of `task_id`, or `NotFound` when the Task row is absent.
///
/// Only the one column the response needs is read: loading the whole Task would materialize
/// its definition and Result body just to discard them.
fn root_task_id(conn: &Connection, task_id: &TaskId) -> Result<TaskId, StoreError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT root_task_id FROM tasks WHERE id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    let raw = raw.ok_or(StoreError::NotFound)?;
    Ok(stored_id("tasks.root_task_id", raw)?)
}

/// Bounded ancestor or descendant traversal; there is no view-fingerprint cursor.
pub fn get_task_tree(
    conn: &Connection,
    task_id: &TaskId,
    direction: TaskTreeDirection,
    max_depth: u8,
    limit: usize,
) -> Result<TaskTreeResponse, StoreError> {
    // The narrow root lookup preserves `NotFound` for a missing anchor without loading the
    // anchor's definition and Result text twice.
    let root_task_id = root_task_id(conn, task_id)?;
    let mut ids: Vec<TaskId> = Vec::new();
    let mut truncated = false;
    match direction {
        TaskTreeDirection::Ancestors => {
            // One recursive walk collects the whole ancestor chain; no per-level reload.
            let mut stmt = conn.prepare(ANCESTORS_SQL)?;
            let rows = stmt.query_map(params![task_id.as_str(), i64::from(max_depth)], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (raw_id, parent_id, depth) = row?;
                if ids.len() >= limit {
                    truncated = true;
                    break;
                }
                ids.push(stored_id("tasks.id", raw_id)?);
                if parent_id.is_none() {
                    break;
                }
                if depth >= i64::from(max_depth) {
                    truncated = true;
                    break;
                }
            }
        }
        TaskTreeDirection::Descendants => {
            let mut stmt = conn.prepare(DESCENDANTS_SQL)?;
            let rows = stmt.query_map(
                params![
                    task_id.as_str(),
                    i64::from(max_depth),
                    i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1)
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )?;
            for row in rows {
                let (raw_id, depth) = row?;
                if depth > i64::from(max_depth) || ids.len() >= limit {
                    truncated = true;
                    continue;
                }
                ids.push(stored_id("tasks.id", raw_id)?);
            }
        }
    }
    // A full Task may include large Result and Deliverable bodies. Only materialize a
    // small batch at a time, stopping as soon as the page is full.
    let tasks = bounded_page(&ids, RECORD_BATCH, |ids| {
        let rows = batch::load_rows_by_ids(conn, ids, batch::Projection::Record)?;
        batch::records(conn, &rows)
    })?;
    truncated |= tasks.len() < ids.len();
    Ok(TaskTreeResponse {
        root_task_id,
        tasks,
        related: Vec::new(),
        related_truncated: false,
        truncated,
    })
}

/// `EXPLAIN QUERY PLAN` for one tree-traversal direction.
#[cfg(test)]
pub(super) fn explain_tree(
    conn: &Connection,
    direction: TaskTreeDirection,
) -> Result<Vec<String>, StoreError> {
    let sql = match direction {
        TaskTreeDirection::Ancestors => ANCESTORS_SQL,
        TaskTreeDirection::Descendants => DESCENDANTS_SQL,
    };
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {sql}"))
}
