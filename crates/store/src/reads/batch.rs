//! Batched derived Task read data keyed by one bounded Task-ID set.
//!
//! Every read model first loads its Task rows (already joined to the retained claim), then
//! collects the unique Task IDs and fetches all derived data in a fixed number of statements
//! per ID chunk: blocking dependencies, derived Round statistics, Activity counts, and subtree
//! counts. Query count therefore stays constant as the page grows, apart from explicit
//! parameter chunking at [`PARAM_CHUNK`].
//!
//! The per-relation loaders live in [`aggregates`], [`deliverable`], and [`edges`]; this
//! module owns the shared `Derived` view and its wire projections.

mod aggregates;
mod deliverable;
mod edges;

#[cfg(test)]
pub(super) use {
    aggregates::{activity_count_sql, subtree_sql},
    deliverable::{artifact_sql, link_sql},
    edges::edge_sql,
};

use std::collections::{HashMap, HashSet};

use rusqlite::{params_from_iter, Connection};

use protocol::{
    ArtifactMetadata, BlockingDependency, Deliverable, Dependency, LinkMetadata,
    RelatedTaskSummary, SnapshotTaskSummary, SubtreeCounts, TaskId, TaskRecord,
};

use crate::error::StoreError;
use crate::reads::PARAM_CHUNK;
use crate::rounds::load_round_stats;
use crate::task_row::{
    full_select, related_row, related_select, summary_row, summary_select, task_row, TaskRow,
};

/// Every derived field one bounded page or tree needs, fetched in batch.
#[derive(Default)]
struct Derived {
    dependencies: HashMap<TaskId, Vec<Dependency>>,
    blocked_by: HashMap<TaskId, Vec<BlockingDependency>>,
    /// Aggregated Round totals, never the Round Progress or Result documents.
    round_stats: HashMap<TaskId, protocol::RoundStats>,
    activity_counts: HashMap<TaskId, u64>,
    subtrees: HashMap<TaskId, SubtreeCounts>,
    artifacts: HashMap<TaskId, Vec<ArtifactMetadata>>,
    links: HashMap<TaskId, Vec<LinkMetadata>>,
}

/// Columns to select for a batch of Task rows.
#[derive(Clone, Copy)]
pub(crate) enum Projection {
    Summary,
    Record,
    Related,
}

impl Derived {
    /// Fetch every derived field for the unique IDs of `rows`.
    fn load(
        conn: &Connection,
        rows: &[TaskRow],
        projection: Projection,
    ) -> Result<Self, StoreError> {
        let ids = unique_task_ids(rows);
        let edges = edges::load_edges(conn, &ids)?;
        let mut derived = Self {
            dependencies: edges.dependencies,
            blocked_by: edges.blocked_by,
            round_stats: load_round_stats(conn, &ids)?,
            activity_counts: aggregates::load_activity_counts(conn, &ids)?,
            subtrees: aggregates::load_subtree_counts(conn, &ids)?,
            ..Self::default()
        };
        if matches!(projection, Projection::Record) {
            derived.artifacts = deliverable::load_artifacts(conn, &ids)?;
            derived.links = deliverable::load_links(conn, &ids)?;
        }
        Ok(derived)
    }

    /// Snapshot/list summary for one stored Task row and its batched relations.
    fn summary(&mut self, row: &TaskRow) -> SnapshotTaskSummary {
        let id = &row.id;
        // An absent entry means the Task has no Rounds, which is a valid zero. Aggregation
        // errors are returned by `load` and are never converted into empty statistics here.
        SnapshotTaskSummary {
            id: row.id.clone(),
            parent_task_id: row.parent_task_id.clone(),
            root_task_id: row.root_task_id.clone(),
            depth: row.depth,
            source_task_id: row.source_task_id.clone(),
            dependencies: self.dependencies.remove(id).unwrap_or_default(),
            blocked_by: self.blocked_by.remove(id).unwrap_or_default(),
            space_id: row.space_id.clone(),
            priority: row.priority,
            role: row.role.clone(),
            title: row.title.clone(),
            status: row.status,
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            finished_at_ms: row.finished_at_ms,
            archived_at_ms: row.archived_at_ms,
            claimed_worker_id: row.claimed_worker_id().cloned(),
            slot_id: row.slot_id().cloned(),
            executor_kind: row.executor_kind(),
            claim_released_at_ms: row.claim.as_ref().and_then(|claim| claim.released_at_ms),
            // Hub freshness is overlaid once per response from live Hub state.
            worker_online: false,
            control_available: false,
            cancel_state: row.cancel_state,
            rounds: self.round_stats.remove(id).unwrap_or_default(),
            activity_count: self.activity_counts.remove(id).unwrap_or(0),
            subtree: self.subtrees.remove(id).unwrap_or_default(),
        }
    }

    fn record(&mut self, row: &TaskRow) -> Result<TaskRecord, StoreError> {
        let id = &row.id;
        let definition = row.definition()?;
        let deliverable = Deliverable {
            result: deliverable::result_projection(row)?,
            artifacts: self.artifacts.remove(id).unwrap_or_default(),
            links: self.links.remove(id).unwrap_or_default(),
        };
        Ok(TaskRecord {
            id: row.id.clone(),
            root_task_id: row.root_task_id.clone(),
            depth: row.depth,
            status: row.status,
            owner_worker_id: row.owner_worker_id.clone(),
            created_by_worker_id: row.created_by_worker_id.clone(),
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            terminal_at_ms: row.terminal_at_ms,
            archived_at_ms: row.archived_at_ms,
            finished_at_ms: row.finished_at_ms,
            failure_diagnostic: row.failure_diagnostic.clone(),
            task: protocol::TaskDefinition {
                dependencies: self.dependencies.remove(id).unwrap_or_default(),
                ..definition
            },
            blocked_by: self.blocked_by.remove(id).unwrap_or_default(),
            claimed_worker_id: row.claimed_worker_id().cloned(),
            slot_id: row.slot_id().cloned(),
            executor_kind: row.executor_kind(),
            claimed_at_ms: row.claimed_at_ms(),
            claim_released_at_ms: row.claim.as_ref().and_then(|claim| claim.released_at_ms),
            // Hub freshness is overlaid once per response from live Hub state.
            worker_online: false,
            control_available: false,
            cancel_state: row.cancel_state,
            cancel_reason: row.cancel_reason.clone(),
            last_rejected_request_id: row
                .claim
                .as_ref()
                .and_then(|claim| claim.last_rejected_request_id.clone()),
            deliverable,
            rounds: self.round_stats.remove(id).unwrap_or_default(),
            activity_count: self.activity_counts.remove(id).unwrap_or(0),
            run: row.run().cloned(),
            subtree: self.subtrees.remove(id).unwrap_or_default(),
        })
    }
}

/// Snapshot/list summaries for one bounded page of rows, in row order.
pub(crate) fn summaries(
    conn: &Connection,
    rows: &[TaskRow],
) -> Result<Vec<SnapshotTaskSummary>, StoreError> {
    let mut derived = Derived::load(conn, rows, Projection::Summary)?;
    Ok(rows.iter().map(|row| derived.summary(row)).collect())
}

/// Authoritative Task records for one bounded page of rows, in row order.
pub(crate) fn records(conn: &Connection, rows: &[TaskRow]) -> Result<Vec<TaskRecord>, StoreError> {
    let mut derived = Derived::load(conn, rows, Projection::Record)?;
    rows.iter().map(|row| derived.record(row)).collect()
}

/// One Task record assembled from batched derived data.
pub(crate) fn record(conn: &Connection, row: &TaskRow) -> Result<TaskRecord, StoreError> {
    let mut derived = Derived::load(conn, std::slice::from_ref(row), Projection::Record)?;
    derived.record(row)
}

/// Declared dependencies of `task_id` alone, ordered by dependency Task ID.
pub(crate) fn dependencies(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Vec<Dependency>, StoreError> {
    let mut edge_sets = edges::load_edges(conn, std::slice::from_ref(task_id))?;
    Ok(edge_sets.dependencies.remove(task_id).unwrap_or_default())
}

/// Declared dependencies of `task_id` that are not yet satisfied, ordered by ID.
///
/// This is the one expression of the blocked-dependency rule; the batched reader above and
/// the scalar submission gate both project through it.
pub(crate) fn blocked_dependencies(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Vec<BlockingDependency>, StoreError> {
    let mut edge_sets = edges::load_edges(conn, std::slice::from_ref(task_id))?;
    Ok(edge_sets.blocked_by.remove(task_id).unwrap_or_default())
}

/// One-hop related summaries for `ids`, in caller order, in a fixed number of chunked
/// statements rather than one Task at a time.
pub(crate) fn related_summaries(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<Vec<RelatedTaskSummary>, StoreError> {
    let rows = load_rows_by_ids(conn, ids, Projection::Related)?;
    let mut edges = edges::load_edges(conn, ids)?;
    Ok(rows
        .into_iter()
        .map(|row| RelatedTaskSummary {
            dependencies: edges.dependencies.remove(&row.id).unwrap_or_default(),
            blocked_by: edges.blocked_by.remove(&row.id).unwrap_or_default(),
            id: row.id,
            parent_task_id: row.parent_task_id,
            depth: row.depth,
            title: row.title,
            status: row.status,
        })
        .collect())
}

/// Load Task rows for `ids`, returned in the caller's order; a missing ID is `NotFound`.
pub(crate) fn load_rows_by_ids(
    conn: &Connection,
    ids: &[TaskId],
    projection: Projection,
) -> Result<Vec<TaskRow>, StoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let (select, decode): (_, fn(&rusqlite::Row<'_>) -> rusqlite::Result<TaskRow>) =
        match projection {
            Projection::Record => (full_select(), task_row),
            Projection::Summary => (summary_select(), summary_row),
            Projection::Related => (related_select(), related_row),
        };
    // Position map borrowed from `ids` avoids cloning each row's TaskId just to insert it
    // into a second map. Duplicate requested IDs leave an unfilled slot and therefore still
    // report `NotFound`, matching the prior map-removal behavior.
    let positions: HashMap<&str, usize> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect();
    let mut slots: Vec<Option<TaskRow>> = (0..ids.len()).map(|_| None).collect();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = rows_sql(&select, chunk.len());
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), decode)?;
        for row in rows {
            let row = row?;
            if let Some(&index) = positions.get(row.id.as_str()) {
                slots[index] = Some(row);
            }
        }
    }
    slots
        .into_iter()
        .map(|slot| slot.ok_or(StoreError::NotFound))
        .collect()
}

pub(super) fn rows_sql(select: &str, count: usize) -> String {
    format!("{select} WHERE t.id IN ({})", placeholders(count))
}

/// The unique Task IDs of `rows`, in first-seen order.
fn unique_task_ids(rows: &[TaskRow]) -> Vec<TaskId> {
    let mut seen = HashSet::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    for row in rows {
        if seen.insert(row.id.as_str()) {
            ids.push(row.id.clone());
        }
    }
    ids
}

/// `?,?,?` for one `IN (...)` clause.
pub(crate) fn placeholders(count: usize) -> String {
    let mut clause = String::with_capacity(count * 2);
    for index in 0..count {
        if index > 0 {
            clause.push(',');
        }
        clause.push('?');
    }
    clause
}
