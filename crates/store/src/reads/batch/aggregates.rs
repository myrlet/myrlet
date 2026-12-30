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
        "WITH RECURSIVE subtree(id) AS ( \
             SELECT id FROM tasks WHERE id IN ({marks}) \
             UNION \
             SELECT t.id FROM tasks t JOIN subtree s ON t.parent_task_id = s.id \
         ) \
         SELECT t.id, t.parent_task_id, t.status \
         FROM subtree s JOIN tasks t ON t.id = s.id",
        marks = super::placeholders(count)
    )
}

struct SubtreeNode {
    parent: Option<TaskId>,
    children: usize,
    counts: SubtreeCounts,
}

fn counts_for(status: &str) -> SubtreeCounts {
    let mut counts = SubtreeCounts {
        total: 1,
        ..SubtreeCounts::default()
    };
    match status {
        "draft" => counts.draft = 1,
        "held" => counts.held = 1,
        "queued" => counts.queued = 1,
        "starting" => counts.starting = 1,
        "running" => counts.running = 1,
        "idle" => counts.idle = 1,
        "closing" => counts.closing = 1,
        "finished" => counts.finished = 1,
        "failed" => counts.failed = 1,
        "cancelled" => counts.cancelled = 1,
        _ => {}
    }
    counts
}

fn add_counts(total: &mut SubtreeCounts, child: &SubtreeCounts) {
    total.total += child.total;
    total.draft += child.draft;
    total.held += child.held;
    total.queued += child.queued;
    total.starting += child.starting;
    total.running += child.running;
    total.idle += child.idle;
    total.closing += child.closing;
    total.finished += child.finished;
    total.failed += child.failed;
    total.cancelled += child.cancelled;
}

fn fold_subtrees(nodes: &mut HashMap<TaskId, SubtreeNode>) {
    let parents: Vec<Option<TaskId>> = nodes.values().map(|node| node.parent.clone()).collect();
    for parent in parents.into_iter().flatten() {
        if let Some(node) = nodes.get_mut(&parent) {
            node.children += 1;
        }
    }

    let mut ready: Vec<TaskId> = nodes
        .iter()
        .filter(|(_, node)| node.children == 0)
        .map(|(id, _)| id.clone())
        .collect();
    while let Some(id) = ready.pop() {
        let Some(node) = nodes.get(&id) else {
            continue;
        };
        let Some(parent_id) = node.parent.clone() else {
            continue;
        };
        let counts = node.counts.clone();
        let Some(parent) = nodes.get_mut(&parent_id) else {
            continue;
        };
        add_counts(&mut parent.counts, &counts);
        parent.children -= 1;
        if parent.children == 0 {
            ready.push(parent_id);
        }
    }
}

/// Subtree counts for every requested root in one recursive query per ID chunk.
///
/// The recursive CTE propagates only node IDs and `UNION` de-duplicates the reachable
/// subtree once, including nested or overlapping roots. The reached rows are then folded
/// bottom-up once in Rust so each requested root reads its own totals from that fold.
pub(super) fn load_subtree_counts(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, SubtreeCounts>, StoreError> {
    let mut map = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let mut nodes = HashMap::with_capacity(chunk.len());
        let mut stmt = conn.prepare(&subtree_sql(chunk.len()))?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            let id = stored_id("subtree.id", row.get::<_, String>(0)?)?;
            let parent = row
                .get::<_, Option<String>>(1)?
                .map(|raw| stored_id("subtree.parent_task_id", raw))
                .transpose()?;
            let status = row.get::<_, String>(2)?;
            Ok((id, parent, status))
        })?;
        for row in rows {
            let (id, parent, status) = row?;
            nodes.insert(
                id,
                SubtreeNode {
                    parent,
                    children: 0,
                    counts: counts_for(&status),
                },
            );
        }
        fold_subtrees(&mut nodes);
        for root_id in chunk {
            if let Some(node) = nodes.get(root_id) {
                map.insert(root_id.clone(), node.counts.clone());
            }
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
