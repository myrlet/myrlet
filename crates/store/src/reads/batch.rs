//! Batched derived Task read data keyed by one bounded Task-ID set.
//!
//! Every read model first loads its Task rows (already joined to the retained claim), then
//! collects the unique Task IDs and fetches all derived data in a fixed number of statements
//! per ID chunk: blocking dependencies, derived Round statistics, Activity counts, and subtree
//! counts. Query count therefore stays constant as the page grows, apart from explicit
//! parameter chunking at [`PARAM_CHUNK`].

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use rusqlite::{params_from_iter, Connection};

use protocol::{
    ArtifactMetadata, BlockingDependency, Deliverable, DeliverableResult, Dependency,
    DependencyCondition, ExecutorKind, LinkMetadata, RelatedTaskSummary, SlotId,
    SnapshotTaskSummary, SpaceId, SubtreeCounts, TaskId, TaskRecord, TaskState, TaskStatus,
    WorkerId,
};

use crate::error::{stored_id, StoreError};
use crate::reads::PARAM_CHUNK;
use crate::rounds::load_round_stats;
use crate::task_row::{summary_row, task_row, TaskRow, TASK_COLUMNS, TASK_SUMMARY_COLUMNS};

/// Every derived field one bounded page or tree needs, fetched in batch.
#[derive(Default)]
pub(crate) struct Derived {
    groups: HashMap<TaskId, protocol::CoordinationState>,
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

/// The shared Task projection every read shape is built from, derived once per row from its
/// stored columns and batched relations. The three wire DTOs keep their own shapes while
/// sharing these authoritative fields, ordering, and coordination state.
struct TaskProjection {
    id: TaskId,
    parent_task_id: Option<TaskId>,
    root_task_id: TaskId,
    depth: u8,
    source_task_id: Option<TaskId>,
    space_id: SpaceId,
    priority: protocol::TaskPriority,
    title: String,
    state: TaskState,
    dependencies: Vec<Dependency>,
    blocked_by: Vec<BlockingDependency>,
    claimed_worker_id: Option<WorkerId>,
    slot_id: Option<SlotId>,
    executor_kind: Option<ExecutorKind>,
    claim_released_at_ms: Option<i64>,
    created_at_ms: i64,
    updated_at_ms: i64,
    finished_at_ms: Option<i64>,
    archived_at_ms: Option<i64>,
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
        let is_related = matches!(projection, Projection::Related);
        Ok(Self {
            groups: coordination_states(conn, rows)?,
            dependencies: load_dependencies(conn, &ids)?,
            blocked_by: load_blocked_dependencies(conn, &ids)?,
            round_stats: if is_related {
                HashMap::new()
            } else {
                load_round_stats(conn, &ids)?
            },
            activity_counts: if is_related {
                HashMap::new()
            } else {
                load_activity_counts(conn, &ids)?
            },
            subtrees: if is_related {
                HashMap::new()
            } else {
                load_subtree_counts(conn, &ids)?
            },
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

    /// Project the shared fields of one stored Task row and its batched relations.
    fn project(&mut self, row: &TaskRow) -> TaskProjection {
        let id = &row.id;
        let state = state(row, &self.groups);
        let dependencies = self.dependencies.remove(id).unwrap_or_default();
        let blocked_by = self.blocked_by.remove(id).unwrap_or_default();
        TaskProjection {
            id: row.id.clone(),
            parent_task_id: row.parent_task_id.clone(),
            root_task_id: row.root_task_id.clone(),
            depth: row.depth,
            source_task_id: row.source_task_id.clone(),
            space_id: row.space_id.clone(),
            priority: row.priority,
            title: row.title.clone(),
            state,
            dependencies,
            blocked_by,
            claimed_worker_id: row.claimed_worker_id().cloned(),
            slot_id: row.slot_id().cloned(),
            executor_kind: row.executor_kind(),
            claim_released_at_ms: row.claim.as_ref().and_then(|claim| claim.released_at_ms),
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            finished_at_ms: row.finished_at_ms,
            archived_at_ms: row.archived_at_ms,
        }
    }

    fn summary(&mut self, row: &TaskRow) -> SnapshotTaskSummary {
        let id = &row.id;
        // An absent entry means the Task has no Rounds, which is a valid zero. Aggregation
        // errors are returned by `load` and are never converted into empty statistics here.
        let stats = self.round_stats.remove(id).unwrap_or_default();
        let activity_count = self.activity_counts.remove(id).unwrap_or(0);
        let subtree = self.subtrees.remove(id).unwrap_or_default();
        let TaskProjection {
            id,
            parent_task_id,
            root_task_id,
            depth,
            source_task_id,
            space_id,
            priority,
            title,
            state,
            dependencies,
            blocked_by,
            claimed_worker_id,
            slot_id,
            executor_kind,
            claim_released_at_ms,
            created_at_ms,
            updated_at_ms,
            finished_at_ms,
            archived_at_ms,
        } = self.project(row);
        SnapshotTaskSummary {
            id,
            parent_task_id,
            root_task_id,
            depth,
            source_task_id,
            dependencies,
            blocked_by,
            space_id,
            priority,
            title,
            state,
            created_at_ms,
            updated_at_ms,
            finished_at_ms,
            archived_at_ms,
            claimed_worker_id,
            slot_id,
            executor_kind,
            claim_released_at_ms,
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
        let definition = row.definition()?;
        let deliverable = Deliverable {
            result: result_projection(row)?,
            artifacts,
            links,
        };
        let TaskProjection {
            id,
            root_task_id,
            depth,
            state,
            dependencies,
            blocked_by,
            claimed_worker_id,
            slot_id,
            executor_kind,
            claim_released_at_ms,
            ..
        } = self.project(row);
        Ok(TaskRecord {
            id,
            root_task_id,
            depth,
            state,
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
            claimed_worker_id,
            slot_id,
            executor_kind,
            claimed_at_ms: row.claimed_at_ms(),
            claim_released_at_ms,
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
        let TaskProjection {
            id,
            parent_task_id,
            depth,
            title,
            state,
            dependencies,
            blocked_by,
            ..
        } = self.project(row);
        RelatedTaskSummary {
            id,
            parent_task_id,
            depth,
            dependencies,
            blocked_by,
            title,
            state,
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
    let mut derived = Derived::load(conn, &rows, Projection::Related)?;
    Ok(rows.iter().map(|row| derived.related(row)).collect())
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
            Projection::Summary | Projection::Related => (TASK_SUMMARY_COLUMNS, summary_row),
        };
    let claim_columns = match projection {
        Projection::Record => crate::task_row::CLAIM_FULL_COLUMNS,
        Projection::Summary | Projection::Related => crate::task_row::CLAIM_SUMMARY_COLUMNS,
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
            map.entry(stored_id::<TaskId>("task_dependencies.task_id", task_id)?)
                .or_default()
                .push(Dependency {
                    task_id: stored_id("task_dependencies.depends_on_task_id", depends_on)?,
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
                map.entry(stored_id::<TaskId>("task_dependencies.task_id", task_id)?)
                    .or_default()
                    .push(BlockingDependency {
                        task_id: stored_id("task_dependencies.depends_on_task_id", dependency)?,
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
            map.insert(
                stored_id("task_activity.task_id", task_id)?,
                u64::try_from(count).unwrap_or(0),
            );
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
        ) SELECT root, COALESCE(MAX(status IN ('starting','running','idle','closing')), 0), MIN(COALESCE(status IN ('finished','failed','cancelled'),0)) FROM branch b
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
            Ok((
                stored_id("coordination_states.root_id", r.get::<_, String>(0)?)?,
                state,
            ))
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
                    COALESCE(SUM(t.status = 'failed'), 0), \
                    COALESCE(SUM(t.status = 'cancelled'), 0) \
             FROM subtree s JOIN tasks t ON t.id = s.id GROUP BY s.root_id",
        );
        let mut stmt = conn.prepare(&sql)?;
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
