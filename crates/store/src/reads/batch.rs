//! Batched derived Task read data keyed by one bounded Task-ID set.
//!
//! Every read model first loads its Task rows (already joined to the retained claim), then
//! collects the unique Task IDs and fetches all derived data in a fixed number of statements
//! per ID chunk: blocking dependencies, Round rows (with their stored Progress), Activity
//! counts, and subtree counts. Query count therefore stays constant as the page grows, apart
//! from explicit parameter chunking at [`PARAM_CHUNK`].

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use rusqlite::{params_from_iter, Connection};

use protocol::{
    ArtifactMetadata, BlockingDependency, Deliverable, DeliverableResult, Dependency,
    DependencyCondition, LinkMetadata, RelatedTaskSummary, SnapshotTaskSummary, SubtreeCounts,
    TaskId, TaskRecord, TaskStatus,
};

use crate::error::StoreError;
use crate::reads::PARAM_CHUNK;
use crate::rounds::{load_round_rows, load_round_stats, round_stats, RoundRow};
use crate::task_row::{summary_row, task_row, TaskRow, TASK_COLUMNS, TASK_SUMMARY_COLUMNS};

/// Every derived field one bounded page or tree needs, fetched in batch.
#[derive(Default)]
pub(crate) struct Derived {
    groups: HashMap<TaskId, protocol::CoordinationState>,
    dependencies: HashMap<TaskId, Vec<Dependency>>,
    blocked_by: HashMap<TaskId, Vec<BlockingDependency>>,
    rounds: HashMap<TaskId, Vec<RoundRow>>,
    /// Aggregated Round totals for a Summary projection, which never reads Round histories.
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
        let is_record = matches!(projection, Projection::Record);
        Ok(Self {
            groups: coordination_states(conn, rows)?,
            dependencies: load_dependencies(conn, &ids)?,
            blocked_by: load_blocked_dependencies(conn, &ids)?,
            // A full record derives the same totals from its Round rows; a summary reads the
            // grouped aggregate so no Progress document is transferred for a list.
            rounds: if is_record {
                load_round_rows(conn, &ids)?
            } else {
                HashMap::new()
            },
            round_stats: if is_record {
                HashMap::new()
            } else {
                load_round_stats(conn, &ids)?
            },
            activity_counts: load_activity_counts(conn, &ids)?,
            subtrees: load_subtree_counts(conn, &ids)?,
            artifacts: if is_record {
                load_artifacts(conn, &ids)?
            } else {
                HashMap::new()
            },
            links: if is_record {
                load_links(conn, &ids)?
            } else {
                HashMap::new()
            },
        })
    }

    fn summary(
        &mut self,
        row: &TaskRow,
        freshness: Option<&crate::reads::Freshness>,
    ) -> SnapshotTaskSummary {
        let id = &row.id;
        // An absent entry means the Task has no Rounds, which is a valid zero. Aggregation
        // errors are returned by `load` and are never converted into empty statistics here.
        let stats = self.round_stats.remove(id).unwrap_or_default();
        SnapshotTaskSummary {
            id: row.id.clone(),
            parent_task_id: row.parent_task_id.clone(),
            root_task_id: row.root_task_id.clone(),
            depth: row.depth,
            source_task_id: row.source_task_id.clone(),
            dependencies: self.dependencies.remove(id).unwrap_or_default(),
            blocked_by: self.blocked_by.remove(id).unwrap_or_default(),
            space_id: row.space_id.clone(),
            title: row.title.clone(),
            trigger_at_ms: row.trigger_at_ms,
            repeat_every_seconds: row.repeat_every_seconds,
            state: state(row, &self.groups),
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            finished_at_ms: row.finished_at_ms,
            archived_at_ms: row.archived_at_ms,
            claimed_worker_id: row.claimed_worker_id().cloned(),
            slot_id: row.slot_id().cloned(),
            executor_kind: row.executor_kind(),
            claim_released_at_ms: row.claim.as_ref().and_then(|claim| claim.released_at_ms),
            worker_online: connectivity(row, freshness),
            control_available: row.status == Some(TaskStatus::Idle)
                && connectivity(row, freshness)
                && freshness.is_some_and(|freshness| freshness.is_live(row)),
            cancel_state: row.cancel_state,
            rounds: stats,
            activity_count: self.activity_counts.remove(id).unwrap_or(0),
            subtree: self.subtrees.remove(id).unwrap_or_default(),
        }
    }

    fn record(
        &mut self,
        row: &TaskRow,
        freshness: Option<&crate::reads::Freshness>,
    ) -> Result<TaskRecord, StoreError> {
        let id = &row.id;
        let rounds = self.rounds.remove(id).unwrap_or_default();
        let stats = round_stats(&rounds)?;
        Ok(TaskRecord {
            id: row.id.clone(),
            root_task_id: row.root_task_id.clone(),
            depth: row.depth,
            state: state(row, &self.groups),
            owner_worker_id: row.owner_worker_id.clone(),
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            terminal_at_ms: row.terminal_at_ms,
            archived_at_ms: row.archived_at_ms,
            finished_at_ms: row.finished_at_ms,
            task: protocol::TaskDefinition {
                dependencies: self.dependencies.remove(id).unwrap_or_default(),
                ..row.definition()?
            },
            blocked_by: self.blocked_by.remove(id).unwrap_or_default(),
            claimed_worker_id: row.claimed_worker_id().cloned(),
            slot_id: row.slot_id().cloned(),
            executor_kind: row.executor_kind(),
            claimed_at_ms: row.claimed_at_ms(),
            claim_released_at_ms: row.claim.as_ref().and_then(|claim| claim.released_at_ms),
            worker_online: connectivity(row, freshness),
            // Freshness only: an actionable idle exists when the *claiming* Worker's current
            // connection lists this Task among its live interactive executions. The lookup is
            // keyed by (workerId, taskId), so a live id reported by another Worker never
            // makes this Task controllable; it is never inferred from status or Activity.
            control_available: row.status == Some(TaskStatus::Idle)
                && connectivity(row, freshness)
                && freshness.is_some_and(|freshness| freshness.is_live(row)),
            cancel_state: row.cancel_state,
            cancel_reason: row.cancel_reason.clone(),
            last_rejected_request_id: row
                .claim
                .as_ref()
                .and_then(|claim| claim.last_rejected_request_id.clone()),
            deliverable: Deliverable {
                result: result_projection(row)?,
                artifacts: self.artifacts.remove(id).unwrap_or_default(),
                links: self.links.remove(id).unwrap_or_default(),
            },
            rounds: stats,
            activity_count: self.activity_counts.remove(id).unwrap_or(0),
            run: row.run().cloned(),
            subtree: self.subtrees.remove(id).unwrap_or_default(),
        })
    }
}

/// Whether the claiming Worker is a live connection.
fn connectivity(row: &TaskRow, freshness: Option<&crate::reads::Freshness>) -> bool {
    match (row.claimed_worker_id(), freshness) {
        (Some(worker), Some(freshness)) => freshness.is_online(worker),
        _ => false,
    }
}

/// Snapshot/list summaries for one bounded page of rows, in row order.
pub(crate) fn summaries(
    conn: &Connection,
    rows: &[TaskRow],
    online: &HashSet<protocol::WorkerId>,
) -> Result<Vec<SnapshotTaskSummary>, StoreError> {
    let freshness = crate::reads::Freshness {
        online: online.clone(),
        live: HashSet::new(),
    };
    let mut derived = Derived::load(conn, rows, Projection::Summary)?;
    Ok(rows
        .iter()
        .map(|row| derived.summary(row, Some(&freshness)))
        .collect())
}

/// Authoritative Task records for one bounded page of rows, in row order.
pub(crate) fn records(
    conn: &Connection,
    rows: &[TaskRow],
    freshness: Option<&crate::reads::Freshness>,
) -> Result<Vec<TaskRecord>, StoreError> {
    let mut derived = Derived::load(conn, rows, Projection::Record)?;
    rows.iter()
        .map(|row| derived.record(row, freshness))
        .collect()
}

/// One Task record assembled from batched derived data.
///
/// `freshness` carries the current-connection proof keyed by `(workerId, taskId)`: a live
/// control channel is only ever credited to the Worker that actually claims the Task, never
/// to a live id reported under an unrelated current Worker.
pub(crate) fn record(
    conn: &Connection,
    row: &TaskRow,
    freshness: Option<&crate::reads::Freshness>,
) -> Result<TaskRecord, StoreError> {
    let mut derived = Derived::load(conn, std::slice::from_ref(row), Projection::Record)?;
    derived.record(row, freshness)
}

/// Declared dependencies of `task_id` that are not yet satisfied, ordered by ID.
///
/// This is the one expression of the blocked-dependency rule; the batched reader above and
/// the scalar submission gate both project through it.
pub(crate) fn blocked_dependencies(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Vec<BlockingDependency>, StoreError> {
    let mut blocked = load_blocked_dependencies(conn, std::slice::from_ref(task_id))?;
    Ok(blocked.remove(task_id).unwrap_or_default())
}

/// One-hop related summaries for `ids`, in caller order, in a fixed number of chunked
/// statements rather than one Task at a time.
pub(crate) fn related_summaries(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<Vec<RelatedTaskSummary>, StoreError> {
    let rows = load_rows_by_ids(conn, ids, Projection::Summary)?;
    let groups = coordination_states(conn, &rows)?;
    let dependencies = load_dependencies(conn, ids)?;
    let blocked_by = load_blocked_dependencies(conn, ids)?;
    Ok(rows
        .into_iter()
        .map(|row| RelatedTaskSummary {
            parent_task_id: row.parent_task_id.clone(),
            depth: row.depth,
            dependencies: dependencies.get(&row.id).cloned().unwrap_or_default(),
            blocked_by: blocked_by.get(&row.id).cloned().unwrap_or_default(),
            state: state(&row, &groups),
            id: row.id,
            title: row.title,
        })
        .collect())
}

/// Load Task rows for `ids`, returned in the caller's order; a missing ID is `NotFound`.
pub(crate) fn load_rows_by_ids(
    conn: &Connection,
    ids: &[TaskId],
    projection: Projection,
) -> Result<Vec<TaskRow>, StoreError> {
    let (columns, decode): (_, fn(&rusqlite::Row<'_>) -> rusqlite::Result<TaskRow>) =
        match projection {
            Projection::Record => (TASK_COLUMNS, task_row),
            Projection::Summary => (TASK_SUMMARY_COLUMNS, summary_row),
        };
    let claim_columns = match projection {
        Projection::Record => crate::task_row::CLAIM_FULL_COLUMNS,
        Projection::Summary => crate::task_row::CLAIM_SUMMARY_COLUMNS,
    };
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_id = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = format!(
            "SELECT {columns}, {claim_columns} FROM tasks t \
             LEFT JOIN task_claims c ON c.task_id = t.id WHERE t.id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), decode)?;
        for row in rows {
            let row = row?;
            by_id.insert(row.id.clone(), row);
        }
    }
    ids.iter()
        .map(|id| by_id.remove(id).ok_or(StoreError::NotFound))
        .collect()
}

/// The unique Task IDs of `rows`, in first-seen order.
fn unique_task_ids(rows: &[TaskRow]) -> Vec<TaskId> {
    let mut seen = HashSet::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    for row in rows {
        if seen.insert(row.id.clone()) {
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

/// Declared dependency edges per Task, ascending by dependency Task ID.
pub(crate) fn load_dependencies(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, Vec<Dependency>>, StoreError> {
    let mut map: HashMap<TaskId, Vec<Dependency>> = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = format!(
            "SELECT task_id, depends_on_task_id, condition FROM task_dependencies \
             WHERE task_id IN ({}) ORDER BY task_id ASC, depends_on_task_id ASC",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (task_id, depends_on, raw_condition) = row?;
            let condition = DependencyCondition::parse(&raw_condition).ok_or_else(|| {
                StoreError::corrupt(format!(
                    "unknown stored dependency condition {raw_condition}"
                ))
            })?;
            map.entry(TaskId::new(task_id))
                .or_default()
                .push(Dependency {
                    task_id: TaskId::new(depends_on),
                    condition,
                });
        }
    }
    Ok(map)
}

/// Blocking dependencies per Task: every declared dependency whose condition is not
/// satisfied by the prerequisite's durable state.
fn load_blocked_dependencies(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, Vec<BlockingDependency>>, StoreError> {
    let mut map: HashMap<TaskId, Vec<BlockingDependency>> = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = format!(
            "SELECT d.task_id, t.id, t.status, d.condition, \
                    EXISTS(SELECT 1 FROM task_rounds r \
                           WHERE r.task_id = t.id AND r.reason = 'idle' AND r.ended_at_ms IS NOT NULL) \
             FROM task_dependencies d \
             JOIN tasks t ON t.id = d.depends_on_task_id \
             WHERE d.task_id IN ({}) ORDER BY d.task_id ASC, t.id ASC",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, bool>(4)?,
            ))
        })?;
        for row in rows {
            let (task_id, dependency, raw_status, raw_condition, idle_round) = row?;
            let status = raw_status
                .as_deref()
                .and_then(TaskStatus::parse)
                .ok_or_else(|| {
                    StoreError::corrupt(format!(
                        "unknown stored task status {}",
                        raw_status.as_deref().unwrap_or("NULL")
                    ))
                })?;
            let condition = DependencyCondition::parse(&raw_condition).ok_or_else(|| {
                StoreError::corrupt(format!(
                    "unknown stored dependency condition {raw_condition}"
                ))
            })?;
            let satisfied = match condition {
                DependencyCondition::Finished => status == TaskStatus::Finished,
                DependencyCondition::Idle => status == TaskStatus::Finished || idle_round,
            };
            if !satisfied {
                map.entry(TaskId::new(task_id))
                    .or_default()
                    .push(BlockingDependency {
                        task_id: TaskId::new(dependency),
                        status,
                        condition,
                    });
            }
        }
    }
    Ok(map)
}

/// Stored Activity item count per Task; an absent count is zero.
fn load_activity_counts(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, u64>, StoreError> {
    let mut map = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = format!(
            "SELECT task_id, COUNT(*) FROM task_activity WHERE task_id IN ({}) \
             GROUP BY task_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (task_id, count) = row?;
            map.insert(TaskId::new(task_id), u64::try_from(count).unwrap_or(0));
        }
    }
    Ok(map)
}

/// Build the Deliverable Result part, or `None` when the Task has no Result.
///
/// A stored Markdown body without its digest or observation time is a corrupt row, never a
/// half-populated wire value.
fn result_projection(row: &TaskRow) -> Result<Option<DeliverableResult>, StoreError> {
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

/// Confirmed Artifact metadata per Task, ordered by `artifact_id`.
fn load_artifacts(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, Vec<ArtifactMetadata>>, StoreError> {
    let mut map: HashMap<TaskId, Vec<ArtifactMetadata>> = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = format!(
            "SELECT task_id, artifact_id, name, media_type, size_bytes, sha256, \
             source_round_number FROM task_artifacts \
             WHERE task_id IN ({}) AND confirmed_at_ms IS NOT NULL \
             ORDER BY task_id ASC, artifact_id ASC",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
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
            map.entry(TaskId::new(task_id))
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

/// Link metadata per Task, ordered by `link_id`.
fn load_links(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, Vec<LinkMetadata>>, StoreError> {
    let mut map: HashMap<TaskId, Vec<LinkMetadata>> = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = format!(
            "SELECT task_id, link_id, title, url, source_round_number FROM task_links \
             WHERE task_id IN ({}) ORDER BY task_id ASC, link_id ASC",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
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
            map.entry(TaskId::new(task_id))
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

fn state(
    row: &TaskRow,
    groups: &HashMap<TaskId, protocol::CoordinationState>,
) -> protocol::TaskState {
    match row.status {
        Some(status) => protocol::TaskState::Execution(status),
        None => protocol::TaskState::Coordination(
            groups
                .get(&row.id)
                .copied()
                .unwrap_or(protocol::CoordinationState::Pending),
        ),
    }
}

/// Follow only coordination parents. An execution child contributes its own
/// lifecycle even when it has children. Empty nested groups block completion.
fn coordination_states(
    conn: &Connection,
    rows: &[TaskRow],
) -> Result<HashMap<TaskId, protocol::CoordinationState>, StoreError> {
    use protocol::CoordinationState;
    let ids: Vec<_> = rows
        .iter()
        .filter(|r| r.status.is_none())
        .map(|r| r.id.as_str())
        .collect();
    let mut groups = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let marks = placeholders(chunk.len());
        let mut stmt = conn.prepare(&format!("WITH RECURSIVE branch(root,id,status) AS (
            SELECT parent_task_id,id,status FROM tasks WHERE parent_task_id IN ({marks})
            UNION ALL SELECT b.root,t.id,t.status FROM branch b JOIN tasks t ON t.parent_task_id=b.id WHERE b.status IS NULL
        ) SELECT root, MAX(status IN ('starting','running','idle','closing')), MIN(COALESCE(status IN ('finished','cancelled'),0)) FROM branch b
          WHERE status IS NOT NULL OR NOT EXISTS (SELECT 1 FROM tasks t WHERE t.parent_task_id=b.id)
          GROUP BY root"))?;
        let values = stmt.query_map(params_from_iter(chunk), |r| {
            let state = if r.get::<_, bool>(1)? {
                CoordinationState::Active
            } else if r.get::<_, bool>(2)? {
                CoordinationState::Finished
            } else {
                CoordinationState::Pending
            };
            Ok((TaskId::new(r.get::<_, String>(0)?), state))
        })?;
        for item in values {
            let (id, state) = item?;
            groups.insert(id, state);
        }
    }
    Ok(groups)
}

/// Subtree counts for every requested root in one recursive query per ID chunk.
///
/// The anchor seeds `(root_id, id)` pairs, so one traversal serves every root. `UNION`
/// de-duplicates a descendant reached under multiple roots (nested or overlapping
/// selections), and `GROUP BY root_id` yields each root's own counts.
fn load_subtree_counts(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, SubtreeCounts>, StoreError> {
    let mut map = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let mut sql = String::from("WITH RECURSIVE seeds(root_id, id) AS (");
        for index in 1..=chunk.len() {
            if index > 1 {
                sql.push_str(" UNION ALL");
            }
            let _ = write!(sql, " SELECT ?{index}, ?{index}");
        }
        sql.push_str(
            "), subtree(root_id, id) AS ( \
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
                    COALESCE(SUM(t.status = 'cancelled'), 0) \
             FROM subtree s JOIN tasks t ON t.id = s.id GROUP BY s.root_id",
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            let mut counts = [0i64; 10];
            for (index, slot) in counts.iter_mut().enumerate() {
                *slot = row.get(index + 1)?;
            }
            Ok((row.get::<_, String>(0)?, counts))
        })?;
        for row in rows {
            let (root_id, counts) = row?;
            map.insert(
                TaskId::new(root_id),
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
                    cancelled: u64::try_from(counts[9]).unwrap_or(0),
                },
            );
        }
    }
    Ok(map)
}
