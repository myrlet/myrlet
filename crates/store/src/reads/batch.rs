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
pub(crate) struct Derived {
    dependencies: HashMap<TaskId, Vec<Dependency>>,
    blocked_by: HashMap<TaskId, Vec<BlockingDependency>>,
    /// Aggregated Round totals, never the Round Progress or Result documents.
    round_stats: HashMap<TaskId, protocol::RoundStats>,
    activity_counts: HashMap<TaskId, u64>,
    subtrees: HashMap<TaskId, SubtreeCounts>,
    artifacts: HashMap<TaskId, Vec<ArtifactMetadata>>,
    links: HashMap<TaskId, Vec<LinkMetadata>>,
}

/// Which projection [`Derived::load`] is enriching.
#[derive(Clone, Copy)]
pub(crate) enum Projection {
    Summary,
    Record,
    Related,
}

impl Derived {
    /// Fetch every derived field for the unique IDs of `rows`.
    pub(crate) fn load(
        conn: &Connection,
        rows: &[TaskRow],
        projection: Projection,
    ) -> Result<Self, StoreError> {
        let ids = unique_task_ids(rows);
        if ids.is_empty() {
            return Ok(Self::default());
        }
        // One edge statement per chunk supplies both declared and blocking dependency views.
        let edge_sets = edges::load_edges(conn, &ids)?;
        let mut derived = Self {
            dependencies: edge_sets.dependencies,
            blocked_by: edge_sets.blocked_by,
            ..Self::default()
        };
        if !matches!(projection, Projection::Related) {
            derived.round_stats = load_round_stats(conn, &ids)?;
            derived.activity_counts = aggregates::load_activity_counts(conn, &ids)?;
            derived.subtrees = aggregates::load_subtree_counts(conn, &ids)?;
        }
        if matches!(projection, Projection::Record) {
            derived.artifacts = deliverable::load_artifacts(conn, &ids)?;
            derived.links = deliverable::load_links(conn, &ids)?;
        }
        Ok(derived)
    }

    /// Snapshot/list summary for one stored Task row and its batched relations.
    ///
    /// All three wire projections (summary, record, related) read the same authoritative
    /// columns from the stored row and the same batched relation maps.
    fn summary(&mut self, row: &TaskRow) -> SnapshotTaskSummary {
        let id = &row.id;
        // An absent entry means the Task has no Rounds, which is a valid zero. Aggregation
        // errors are returned by `load` and are never converted into empty statistics here.
        let stats = self.round_stats.remove(id).unwrap_or_default();
        let activity_count = self.activity_counts.remove(id).unwrap_or(0);
        let subtree = self.subtrees.remove(id).unwrap_or_default();
        let dependencies = self.dependencies.remove(id).unwrap_or_default();
        let blocked_by = self.blocked_by.remove(id).unwrap_or_default();
        SnapshotTaskSummary {
            id: row.id.clone(),
            parent_task_id: row.parent_task_id.clone(),
            root_task_id: row.root_task_id.clone(),
            depth: row.depth,
            source_task_id: row.source_task_id.clone(),
            dependencies,
            blocked_by,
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
            rounds: stats,
            activity_count,
            subtree,
        }
    }

    fn record(&mut self, row: &TaskRow) -> Result<TaskRecord, StoreError> {
        let id = &row.id;
        let stats = self.round_stats.remove(id).unwrap_or_default();
        let activity_count = self.activity_counts.remove(id).unwrap_or(0);
        let subtree = self.subtrees.remove(id).unwrap_or_default();
        let artifacts = self.artifacts.remove(id).unwrap_or_default();
        let links = self.links.remove(id).unwrap_or_default();
        let dependencies = self.dependencies.remove(id).unwrap_or_default();
        let blocked_by = self.blocked_by.remove(id).unwrap_or_default();
        let definition = row.definition()?;
        let deliverable = Deliverable {
            result: deliverable::result_projection(row)?,
            artifacts,
            links,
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
                dependencies,
                ..definition
            },
            blocked_by,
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
            rounds: stats,
            activity_count,
            run: row.run().cloned(),
            subtree,
        })
    }

    fn related(&mut self, row: &TaskRow) -> RelatedTaskSummary {
        let id = &row.id;
        let dependencies = self.dependencies.remove(id).unwrap_or_default();
        let blocked_by = self.blocked_by.remove(id).unwrap_or_default();
        RelatedTaskSummary {
            id: row.id.clone(),
            parent_task_id: row.parent_task_id.clone(),
            depth: row.depth,
            dependencies,
            blocked_by,
            title: row.title.clone(),
            status: row.status,
        }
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
    let mut derived = Derived::load(conn, &rows, Projection::Related)?;
    Ok(rows.iter().map(|row| derived.related(row)).collect())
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
        let sql = format!("{select} WHERE t.id IN ({})", placeholders(chunk.len()));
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

/// `EXPLAIN QUERY PLAN` for the batched dependency-edge statement.
#[cfg(test)]
pub(super) fn explain_dependency_edges(conn: &Connection) -> Result<Vec<String>, StoreError> {
    edges::explain_edges(conn)
}

/// `EXPLAIN QUERY PLAN` for the batched subtree-count statement.
#[cfg(test)]
pub(super) fn explain_subtree_counts(conn: &Connection) -> Result<Vec<String>, StoreError> {
    aggregates::explain_subtree_counts(conn)
}

/// `EXPLAIN QUERY PLAN` for the batched Activity-count statement.
#[cfg(test)]
pub(super) fn explain_activity_counts(conn: &Connection) -> Result<Vec<String>, StoreError> {
    aggregates::explain_activity_counts(conn)
}

/// `EXPLAIN QUERY PLAN` for the batched Artifact metadata statement.
#[cfg(test)]
pub(super) fn explain_artifacts(conn: &Connection) -> Result<Vec<String>, StoreError> {
    deliverable::explain_artifacts(conn)
}

/// `EXPLAIN QUERY PLAN` for the batched Link metadata statement.
#[cfg(test)]
pub(super) fn explain_links(conn: &Connection) -> Result<Vec<String>, StoreError> {
    deliverable::explain_links(conn)
}
