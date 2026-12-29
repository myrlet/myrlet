//! Batched dependency-edge reads shared by declared dependencies and blocking reasons.
//!
//! One chunked statement returns every declared edge together with its prerequisite's
//! status and settled-idle-round flag, so a page reads `task_dependencies` once instead of
//! twice. Ordering by `(task_id, depends_on_task_id)` matches the table primary key and
//! keeps the result deterministic without a temporary ORDER BY sort.

use std::collections::HashMap;

use rusqlite::{params_from_iter, Connection};

use protocol::{BlockingDependency, Dependency, DependencyCondition, TaskId, TaskStatus};

use crate::error::{stored_id, StoreError};
use crate::reads::PARAM_CHUNK;

/// Every declared dependency edge and the unsatisfied subset, keyed by dependent Task.
pub(super) struct DependencyEdges {
    pub dependencies: HashMap<TaskId, Vec<Dependency>>,
    pub blocked_by: HashMap<TaskId, Vec<BlockingDependency>>,
}

fn edge_sql(count: usize) -> String {
    format!(
        "SELECT d.task_id, d.depends_on_task_id, d.condition, t.id, t.status, \
                EXISTS(SELECT 1 FROM task_rounds r \
                       WHERE r.task_id = d.depends_on_task_id AND r.reason = 'idle' \
                         AND r.ended_at_ms IS NOT NULL) \
         FROM task_dependencies d \
         LEFT JOIN tasks t ON t.id = d.depends_on_task_id \
         WHERE d.task_id IN ({}) ORDER BY d.task_id ASC, d.depends_on_task_id ASC",
        super::placeholders(count)
    )
}

/// Declared dependency edges and blocking dependencies for `ids`, ordered by task ID then
/// dependency ID.
pub(super) fn load_edges(conn: &Connection, ids: &[TaskId]) -> Result<DependencyEdges, StoreError> {
    let mut edges = DependencyEdges {
        dependencies: HashMap::new(),
        blocked_by: HashMap::new(),
    };
    for chunk in ids.chunks(PARAM_CHUNK) {
        let mut stmt = conn.prepare(&edge_sql(chunk.len()))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, bool>(5)?,
            ))
        })?;
        for row in rows {
            let (raw_task_id, raw_dependency_id, raw_condition, task_present, raw_status, idle) =
                row?;
            let condition = DependencyCondition::parse(&raw_condition).ok_or_else(|| {
                StoreError::corrupt(format!(
                    "unknown stored dependency condition {raw_condition}"
                ))
            })?;
            let task_id = stored_id::<TaskId>("task_dependencies.task_id", raw_task_id)?;
            let dependency_id =
                stored_id::<TaskId>("task_dependencies.depends_on_task_id", raw_dependency_id)?;
            let dependency = Dependency {
                task_id: dependency_id.clone(),
                condition,
            };
            if let Some(dependencies) = edges.dependencies.get_mut(&task_id) {
                dependencies.push(dependency);
            } else {
                edges.dependencies.insert(task_id.clone(), vec![dependency]);
            }
            // The LEFT JOIN keeps a declared edge whose prerequisite row is absent; such an
            // edge can never contribute a blocking reason (matching the former inner join).
            if task_present.is_none() {
                continue;
            }
            let status = raw_status
                .as_deref()
                .and_then(TaskStatus::parse)
                .ok_or_else(|| {
                    StoreError::corrupt(format!(
                        "unknown stored task status {}",
                        raw_status.as_deref().unwrap_or("NULL")
                    ))
                })?;
            let satisfied = match condition {
                DependencyCondition::Finished => status == TaskStatus::Finished,
                DependencyCondition::Idle => status == TaskStatus::Finished || idle,
            };
            if !satisfied {
                let blocked = BlockingDependency {
                    task_id: dependency_id,
                    status,
                    condition,
                };
                if let Some(blocked_by) = edges.blocked_by.get_mut(&task_id) {
                    blocked_by.push(blocked);
                } else {
                    edges.blocked_by.insert(task_id, vec![blocked]);
                }
            }
        }
    }
    Ok(edges)
}

/// `EXPLAIN QUERY PLAN` for the batched dependency-edge statement.
#[cfg(test)]
pub(super) fn explain_edges(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {}", edge_sql(1)))
}
