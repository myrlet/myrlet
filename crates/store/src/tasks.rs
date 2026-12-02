//! Durable Task rows: the shared row model, insert/transition helpers, and derived records.

use rusqlite::{params, Connection, Transaction};

use myrlet_protocol::{
    BlockingDependency, CancelState, TaskDefinition, TaskId, TaskRecord, TaskStatus,
    TaskValidationError, WorkerId,
};

use crate::error::StoreError;
use crate::reads;
use crate::task_row::{load_task, TaskRow};

pub const MAX_TREE_DEPTH: u8 = 5;

pub const EVENT_TASK_CREATED: &str = "task.created";
pub const EVENT_TASK_QUEUED: &str = "task.queued";
pub const EVENT_TASK_UPDATED: &str = "task.updated";
pub const EVENT_TASK_DISPATCHED: &str = "task.dispatched";
pub const EVENT_TASK_FINISHED: &str = "task.finished";
pub const EVENT_TASK_CANCELLED: &str = "task.cancelled";
pub const EVENT_TASK_OWNER_CHANGED: &str = "task.owner_changed";

/// Canonical wire token for a Task status.
pub fn status_str(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Held => "held",
        TaskStatus::Queued => "queued",
        TaskStatus::Dispatched => "dispatched",
        TaskStatus::Finished => "finished",
        TaskStatus::Cancelled => "cancelled",
    }
}

/// Canonical wire token for a Harness cancellation answer.
pub fn cancel_state_str(state: CancelState) -> &'static str {
    match state {
        CancelState::Confirmed => "confirmed",
        CancelState::Failed => "failed",
        CancelState::Uncertain => "uncertain",
        CancelState::Unsupported => "unsupported",
    }
}

pub fn generate_task_id() -> TaskId {
    TaskId::new(format!("task_{}", uuid::Uuid::new_v4().simple()))
}

/// Where a new Task sits in the tree, and the status submission gives it.
pub struct NewTask<'a> {
    pub id: &'a TaskId,
    pub root_task_id: &'a TaskId,
    pub depth: u8,
    pub owner_worker_id: Option<&'a WorkerId>,
    pub status: TaskStatus,
}

/// Insert one Task with the given submission status, owner, and sibling dependencies.
pub fn insert_task(
    tx: &Transaction<'_>,
    new: &NewTask<'_>,
    def: &TaskDefinition,
    now_ms: i64,
) -> Result<(), StoreError> {
    let (id, root_task_id, depth, owner_worker_id, status) = (
        new.id,
        new.root_task_id,
        new.depth,
        new.owner_worker_id,
        new.status,
    );
    tx.execute(
        "INSERT INTO tasks (id, parent_task_id, root_task_id, depth, source_task_id, workspace_id, \
         title, definition_json, status, owner_worker_id, created_at_ms, updated_at_ms, \
         finished_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, NULL)",
        params![
            id.as_str(),
            def.parent_task_id.as_ref().map(TaskId::as_str),
            root_task_id.as_str(),
            i64::from(depth),
            def.source_task_id.as_ref().map(TaskId::as_str),
            def.workspace_id.as_str(),
            def.title,
            serde_json::to_string(def)?,
            status_str(status),
            owner_worker_id.map(WorkerId::as_str),
            now_ms
        ],
    )?;
    for dependency in &def.dependencies {
        tx.execute(
            "INSERT INTO task_deps (task_id, depends_on_task_id) VALUES (?1, ?2)",
            params![id.as_str(), dependency.as_str()],
        )?;
    }
    Ok(())
}

fn write_task_state(
    tx: &Transaction<'_>,
    row: &TaskRow,
    next: TaskStatus,
    now_ms: i64,
) -> Result<(), StoreError> {
    let finished_at_ms = if next == TaskStatus::Finished {
        Some(now_ms)
    } else {
        row.finished_at_ms
    };
    tx.execute(
        "UPDATE tasks SET status = ?1, updated_at_ms = ?2, finished_at_ms = ?3 WHERE id = ?4",
        params![status_str(next), now_ms, finished_at_ms, row.id.as_str()],
    )?;
    Ok(())
}

/// Apply one legal Task transition.
pub fn transition_task(
    tx: &Transaction<'_>,
    row: &TaskRow,
    next: TaskStatus,
    now_ms: i64,
) -> Result<(), StoreError> {
    if !row.status.can_transition_to(next) {
        return Err(StoreError::InvalidTransition);
    }
    write_task_state(tx, row, next, now_ms)
}

/// Apply a contract-implied state outside the generic transition table: closing a
/// coordination-only Task an authorized principal finishes directly.
pub fn force_task_state(
    tx: &Transaction<'_>,
    row: &TaskRow,
    next: TaskStatus,
    now_ms: i64,
) -> Result<(), StoreError> {
    write_task_state(tx, row, next, now_ms)
}

/// Build the authoritative Task record: definition, claim, blocking dependencies, the
/// stored Result, the run record, and subtree counts.
pub fn build_record(conn: &Connection, row: &TaskRow) -> Result<TaskRecord, StoreError> {
    Ok(TaskRecord {
        id: row.id.clone(),
        root_task_id: row.root_task_id.clone(),
        depth: row.depth,
        status: row.status,
        owner_worker_id: row.owner_worker_id.clone(),
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
        finished_at_ms: row.finished_at_ms,
        task: row.definition()?,
        blocked_by: blocked_dependencies(conn, &row.id)?,
        claimed_worker_id: row.claimed_worker_id.clone(),
        slot_id: row.slot_id.clone(),
        executor_kind: row.executor_kind,
        claimed_at_ms: row.claimed_at_ms,
        cancel_state: row.cancel_state,
        cancel_reason: row.cancel_reason.clone(),
        result_markdown: row.result_markdown.clone(),
        result_sha256: row.result_sha256.clone(),
        result_recorded_at_ms: row.result_recorded_at_ms,
        harness_summary: row.harness_summary.clone(),
        progress: crate::progress::progress_steps(conn, &row.id)?,
        activity_count: crate::activity::activity_count(conn, &row.id)?,
        run: row.run.run_record(),
        subtree: reads::subtree_counts(conn, &row.id)?,
    })
}

fn parse_status(raw: &str) -> Result<TaskStatus, StoreError> {
    match raw {
        "held" => Ok(TaskStatus::Held),
        "queued" => Ok(TaskStatus::Queued),
        "dispatched" => Ok(TaskStatus::Dispatched),
        "finished" => Ok(TaskStatus::Finished),
        "cancelled" => Ok(TaskStatus::Cancelled),
        other => Err(StoreError::invalid(format!("unknown task status {other}"))),
    }
}

/// Declared dependencies whose status is not `finished`, with that status.
pub fn blocked_dependencies(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Vec<BlockingDependency>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.status FROM task_deps d JOIN tasks t ON t.id = d.depends_on_task_id \
         WHERE d.task_id = ?1 ORDER BY t.id ASC",
    )?;
    let rows = stmt.query_map(params![task_id.as_str()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut blocking = Vec::new();
    for row in rows {
        let (id, status) = row?;
        let status = parse_status(&status)?;
        if status != TaskStatus::Finished {
            blocking.push(BlockingDependency {
                task_id: TaskId::new(id),
                status,
            });
        }
    }
    Ok(blocking)
}

/// Deterministic submission gate: every declared dependency is already `finished`.
pub fn are_dependencies_satisfied(conn: &Connection, task_id: &TaskId) -> Result<bool, StoreError> {
    Ok(blocked_dependencies(conn, task_id)?.is_empty())
}

/// Resolve the status a Task should have given its dependencies and current claim.
///
/// `finished` and `cancelled` are terminal and never recomputed; a claimed Task keeps the
/// execution context it was claimed with.
pub fn recompute_readiness(
    tx: &Transaction<'_>,
    row: &TaskRow,
    now_ms: i64,
) -> Result<TaskRow, StoreError> {
    if row.status.is_terminal() || row.status == TaskStatus::Dispatched {
        return Ok(row.clone());
    }
    let satisfied = are_dependencies_satisfied(tx, &row.id)?;
    let target = TaskDefinition::submitted_status(&row.definition()?, satisfied);
    if target == row.status {
        return Ok(row.clone());
    }
    write_task_state(tx, row, target, now_ms)?;
    load_task(tx, &row.id)
}

/// Validate one client-supplied definition, keeping the message stable for clients.
pub fn validate_definition(def: &TaskDefinition) -> Result<(), StoreError> {
    def.validate()
        .map_err(|source: TaskValidationError| StoreError::invalid(source.to_string()))
}

/// Reject a `sourceTaskId` that does not name an already stored Task.
///
/// A business retry links a new Task to the Task it repeats; a dangling link would make
/// the provenance unreadable, so submission and bundle import refuse it as invalid input.
pub fn validate_source_task(conn: &Connection, def: &TaskDefinition) -> Result<(), StoreError> {
    let Some(source_id) = &def.source_task_id else {
        return Ok(());
    };
    load_task(conn, source_id)
        .map(|_| ())
        .map_err(|error| match error {
            StoreError::NotFound => {
                StoreError::invalid("sourceTaskId does not reference an existing Task")
            }
            other => other,
        })
}

/// The Worker's effective ownership of `task_id`: it owns the Task itself or any ancestor.
///
/// Authority inherits down the tree; a claim grants none. Only an unrevoked, `owner`-tier
/// Worker is an effective owner, so a revoked or demoted Worker keeps the stored
/// `ownerWorkerId` but never matches here. `None` is the Admin principal, which may perform
/// every coordination action.
pub fn effective_owner(
    conn: &Connection,
    task_id: &TaskId,
    worker_id: &WorkerId,
) -> Result<bool, StoreError> {
    let owned: i64 = conn.query_row(
        "WITH RECURSIVE ancestors(id, parent_task_id, owner_worker_id) AS ( \
             SELECT id, parent_task_id, owner_worker_id FROM tasks WHERE id = ?1 \
             UNION ALL \
             SELECT t.id, t.parent_task_id, t.owner_worker_id \
             FROM tasks t JOIN ancestors a ON t.id = a.parent_task_id \
         ) \
         SELECT COUNT(*) FROM ancestors a \
         JOIN workers w ON w.worker_id = a.owner_worker_id \
         WHERE a.owner_worker_id = ?2 AND w.revoked = 0 AND w.permission_tier = 'owner'",
        params![task_id.as_str(), worker_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(owned > 0)
}

/// Enforce Task authority for one coordination action.
pub fn require_authority(
    conn: &Connection,
    task_id: &TaskId,
    worker_id: Option<&WorkerId>,
) -> Result<(), StoreError> {
    let Some(worker_id) = worker_id else {
        return Ok(()); // the Admin principal may perform every coordination action
    };
    // Recheck the caller's current trust and tier with the write, not the earlier snapshot.
    crate::access::require_coordinator(conn, Some(worker_id))?;
    if effective_owner(conn, task_id, worker_id)? {
        return Ok(());
    }
    Err(StoreError::NotTaskOwner)
}
