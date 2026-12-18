//! Durable Task rows: the shared row model, insert/transition helpers, and derived records.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use protocol::{
    BlockingDependency, SpaceId, TaskDefinition, TaskHandle, TaskId, TaskStatus,
    TaskValidationError, WorkerId, MAX_TREE_DEPTH,
};

pub use crate::capability::validate_required_capabilities as validate_capabilities;
use crate::error::StoreError;
use crate::reads;
use crate::task_row::{definition_payload, load_task, TaskRow};

pub const EVENT_TASK_CREATED: &str = "task.created";
pub const EVENT_TASK_QUEUED: &str = "task.queued";
pub const EVENT_TASK_UPDATED: &str = "task.updated";
pub const EVENT_TASK_LIFECYCLE: &str = "task.lifecycle";
pub const EVENT_TASK_FINISHED: &str = "task.finished";
pub const EVENT_TASK_CANCELLED: &str = "task.cancelled";
pub const EVENT_TASK_OWNER_CHANGED: &str = "task.owner_changed";

/// Bound on how many times a colliding candidate is regenerated before failing closed.
const MAX_TASK_ID_ATTEMPTS: u8 = 8;

/// Allocate a Task ID that no stored Task and no ID in `taken` already uses, recording it
/// in `taken`. A bundle passes one `taken` set for its whole transaction so IDs allocated
/// in the same import can never collide either.
pub fn allocate_task_id(
    conn: &Connection,
    taken: &mut HashSet<TaskId>,
) -> Result<TaskId, StoreError> {
    allocate_task_id_with(TaskId::generate, taken, |id| task_exists(conn, id))
}

/// The allocation loop, with the candidate source and existence check injected for tests.
fn allocate_task_id_with(
    mut candidate: impl FnMut() -> TaskId,
    taken: &mut HashSet<TaskId>,
    mut exists: impl FnMut(&TaskId) -> Result<bool, StoreError>,
) -> Result<TaskId, StoreError> {
    for _ in 0..MAX_TASK_ID_ATTEMPTS {
        let id = candidate();
        if taken.contains(&id) || exists(&id)? {
            continue;
        }
        taken.insert(id.clone());
        return Ok(id);
    }
    Err(StoreError::internal(
        "could not allocate a Task ID that is unused",
    ))
}

fn task_exists(conn: &Connection, id: &TaskId) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM tasks WHERE id = ?1",
            params![id.as_str()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Resolve a new Task's tree position and validate its dependency siblings.
///
/// A child must name an existing parent and may not exceed the tree depth. Task Tree
/// ancestry is organizational structure, not an authorization inheritance mechanism.
/// Every declared dependency must belong to the same parent.
pub fn place_new_task(
    tx: &Transaction<'_>,
    def: &TaskDefinition,
    id: &TaskId,
) -> Result<(TaskId, u8), StoreError> {
    let (root_task_id, depth) = match &def.parent_task_id {
        Some(parent_id) => {
            let parent = load_task(tx, parent_id)?;
            if parent.depth >= MAX_TREE_DEPTH {
                return Err(StoreError::invalid(format!(
                    "task tree cannot exceed {MAX_TREE_DEPTH} levels"
                )));
            }
            (parent.root_task_id, parent.depth + 1)
        }
        None => (id.clone(), 1),
    };
    for dependency in &def.dependencies {
        let dep = load_task(tx, &dependency.task_id)?;
        if dep.status.is_none() || dep.parent_task_id != def.parent_task_id {
            return Err(StoreError::invalid(
                "dependencies must be execution siblings",
            ));
        }
        if dep.space_id != def.space_id {
            return Err(StoreError::invalid(
                "dependencies must be in the same Space",
            ));
        }
    }
    Ok((root_task_id, depth))
}

/// Where a new Task sits in the tree.
pub struct NewTask<'a> {
    pub id: &'a TaskId,
    pub root_task_id: &'a TaskId,
    pub depth: u8,
    pub owner_worker_id: Option<&'a WorkerId>,
    /// Immutable audit provenance: the Worker that created the Task, or `None` for Admin.
    pub created_by_worker_id: Option<&'a WorkerId>,
}

/// Insert one Task as `held` with the given owner and sibling dependencies.
pub fn insert_task(
    tx: &Transaction<'_>,
    new: &NewTask<'_>,
    def: &TaskDefinition,
    now_ms: i64,
) -> Result<(), StoreError> {
    insert_task_with_status(tx, new, def, TaskStatus::Held, now_ms)
}

/// Insert one Task with an explicit initial status.
///
/// Submission inserts `held` and then recomputes readiness; a draft is inserted directly as
/// `draft` and is never released by submission.
pub fn insert_task_with_status(
    tx: &Transaction<'_>,
    new: &NewTask<'_>,
    def: &TaskDefinition,
    status: TaskStatus,
    now_ms: i64,
) -> Result<(), StoreError> {
    insert_task_row(tx, new, def, status, now_ms)?;
    insert_task_dependencies(tx, new.id, &def.dependencies)
}

/// Insert one Task row without its dependency edges.
///
/// Bundle import uses this for its first pass so every row exists before any edge FK is
/// checked; ordinary single-Task insertion goes through [`insert_task_with_status`].
pub(crate) fn insert_task_row(
    tx: &Transaction<'_>,
    new: &NewTask<'_>,
    def: &TaskDefinition,
    status: TaskStatus,
    now_ms: i64,
) -> Result<(), StoreError> {
    ensure_handle_available(tx, &def.space_id, def.handle.as_ref(), None)?;
    let (id, root_task_id, depth, owner_worker_id, created_by_worker_id) = (
        new.id,
        new.root_task_id,
        new.depth,
        new.owner_worker_id,
        new.created_by_worker_id,
    );
    tx.execute(
        "INSERT INTO tasks (id, parent_task_id, root_task_id, depth, source_task_id, space_id, \
         handle, priority, title, definition_json, status, owner_worker_id, created_by_worker_id, \
         created_at_ms, updated_at_ms, finished_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14, NULL)",
        params![
            id.as_str(),
            def.parent_task_id.as_ref().map(TaskId::as_str),
            root_task_id.as_str(),
            i64::from(depth),
            def.source_task_id.as_ref().map(TaskId::as_str),
            def.space_id.as_str(),
            def.handle.as_ref().map(TaskHandle::as_str),
            def.priority.rank(),
            def.title,
            definition_payload(def)?,
            (def.kind == protocol::TaskKind::Execution).then(|| status.as_str()),
            owner_worker_id.map(WorkerId::as_str),
            created_by_worker_id.map(WorkerId::as_str),
            now_ms
        ],
    )?;
    Ok(())
}

/// Reject a handle that is still held by another non-terminal Task in the same Space.
pub(crate) fn ensure_handle_available(
    conn: &Connection,
    space_id: &SpaceId,
    handle: Option<&TaskHandle>,
    excluding: Option<&TaskId>,
) -> Result<(), StoreError> {
    let Some(handle) = handle else {
        return Ok(());
    };
    let conflict: Option<String> = conn
        .query_row(
            "SELECT id FROM tasks WHERE space_id = ?1 AND handle = ?2 \
             AND status NOT IN ('finished', 'failed', 'cancelled') \
             AND (?3 IS NULL OR id != ?3) LIMIT 1",
            params![
                space_id.as_str(),
                handle.as_str(),
                excluding.map(TaskId::as_str)
            ],
            |row| row.get(0),
        )
        .optional()?;
    if conflict.is_some() {
        return Err(StoreError::invalid(format!(
            "handle {:?} is already in use in Space {:?}",
            handle.as_str(),
            space_id.as_str()
        )));
    }
    Ok(())
}

/// Insert one Task's dependency edges after all referenced Task rows exist.
pub(crate) fn insert_task_dependencies(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    dependencies: &[protocol::Dependency],
) -> Result<(), StoreError> {
    for dependency in dependencies {
        tx.execute(
            "INSERT INTO task_dependencies (task_id, depends_on_task_id, condition) \
             VALUES (?1, ?2, ?3)",
            params![
                task_id.as_str(),
                dependency.task_id.as_str(),
                dependency.condition.as_str()
            ],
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
    // Terminal time is recorded exactly once, on the first transition into `finished`,
    // `failed`, or `cancelled`. It is never derived from `updated_at_ms`, and a legacy row that already
    // reached a terminal status without this stamp stays unarchived.
    let terminal_at_ms = if next.is_terminal() {
        Some(row.terminal_at_ms.unwrap_or(now_ms))
    } else {
        row.terminal_at_ms
    };
    tx.execute(
        "UPDATE tasks SET status = ?1, updated_at_ms = ?2, finished_at_ms = ?3, \
         terminal_at_ms = ?4 WHERE id = ?5",
        params![
            next.as_str(),
            now_ms,
            finished_at_ms,
            terminal_at_ms,
            row.id.as_str()
        ],
    )?;
    Ok(())
}

/// Mark terminal Tasks Archived once they have been terminal for the fixed period.
///
/// Only the first sweep that observes a Task this old writes `archived_at_ms`, so repeated
/// sweeps keep the original stamp. Rows without a `terminal_at_ms` (legacy data) are never
/// archived: inferring one from `updated_at_ms` would archive them prematurely.
pub fn archive_terminal_tasks(conn: &Connection, now_ms: i64) -> Result<usize, StoreError> {
    let cutoff = now_ms.saturating_sub(protocol::TASK_ARCHIVE_AFTER_TERMINAL_MS);
    let archived = conn.execute(ARCHIVE_SWEEP_SQL, params![now_ms, cutoff])?;
    Ok(archived)
}

/// The archival sweep statement; the partial `idx_tasks_archive_sweep` index matches it.
const ARCHIVE_SWEEP_SQL: &str = "UPDATE tasks SET archived_at_ms = ?1 \
     WHERE archived_at_ms IS NULL AND terminal_at_ms IS NOT NULL AND terminal_at_ms <= ?2";

/// `EXPLAIN QUERY PLAN` for the archival sweep.
///
/// Test-only performance guard: the partial index must serve the not-yet-archived terminal
/// predicate so the periodic sweep never scans every Task.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_archive_sweep(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {ARCHIVE_SWEEP_SQL}"))
}

/// Apply one legal Task transition.
pub fn transition_task(
    tx: &Transaction<'_>,
    row: &TaskRow,
    next: TaskStatus,
    now_ms: i64,
) -> Result<(), StoreError> {
    if !row
        .status
        .is_some_and(|status| status.can_transition_to(next))
    {
        return Err(StoreError::InvalidTransition);
    }
    write_task_state(tx, row, next, now_ms)
}

/// Release the Task's retained claim so its Slot may be used again.
///
/// This is the only place a claim becomes inactive. It is called when handling is proven
/// ended (a `Finish` report) or a start definitely never launched; cancellation alone keeps
/// the claim because it is not proof of stop.
pub fn release_claim(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    now_ms: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE task_claims SET released_at_ms = ?1 \
         WHERE task_id = ?2 AND released_at_ms IS NULL",
        params![now_ms, task_id.as_str()],
    )?;
    Ok(())
}

/// Whether the Task's claim is still occupying its Slot.
pub fn claim_is_active(conn: &Connection, task_id: &TaskId) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM task_claims WHERE task_id = ?1 AND released_at_ms IS NULL)",
            params![task_id.as_str()],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// Declared dependencies whose condition is not yet satisfied, with status and condition.
///
/// Delegates to the batched reader so this rule has exactly one implementation.
pub fn blocked_dependencies(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Vec<BlockingDependency>, StoreError> {
    reads::blocked_dependencies(conn, task_id)
}

/// Deterministic submission gate: every declared dependency's condition is satisfied.
pub fn are_dependencies_satisfied(conn: &Connection, task_id: &TaskId) -> Result<bool, StoreError> {
    Ok(blocked_dependencies(conn, task_id)?.is_empty())
}

/// The status a released Task takes under the readiness rule: `queued` once every declared
/// dependency is satisfied, otherwise `held`.
///
/// This is the single expression of the readiness mapping; submission, a draft
/// trigger, and a readiness recompute all resolve through it.
pub fn released_status(conn: &Connection, task_id: &TaskId) -> Result<TaskStatus, StoreError> {
    Ok(if are_dependencies_satisfied(conn, task_id)? {
        TaskStatus::Queued
    } else {
        TaskStatus::Held
    })
}

/// Resolve the status a Task should have given its dependencies and current claim.
///
/// `finished`, `failed`, and `cancelled` are terminal and never recomputed; a claimed Task keeps the
/// execution context it was claimed with. A `draft` is never released implicitly: only an
/// authorized manual or scheduled trigger moves it to `held` or `queued`.
pub fn recompute_readiness(
    tx: &Transaction<'_>,
    row: &TaskRow,
    now_ms: i64,
) -> Result<TaskRow, StoreError> {
    if !matches!(row.status, Some(TaskStatus::Held | TaskStatus::Queued)) {
        return Ok(row.clone());
    }
    let target = released_status(tx, &row.id)?;
    if Some(target) == row.status {
        return Ok(row.clone());
    }
    // Readiness is a lifecycle transition like any other, so it must pass the same
    // validated state machine. `queued -> held` is legal when an edit reintroduces an
    // unfinished dependency.
    transition_task(tx, row, target, now_ms)?;
    load_task(tx, &row.id)
}

/// Validate one client-supplied definition, keeping the message stable for clients.
pub fn validate_definition(def: &TaskDefinition) -> Result<(), StoreError> {
    def.validate()
        .map_err(|source: TaskValidationError| StoreError::invalid(source.to_string()))
}

/// Only unscheduled drafts may omit the executable prompt.
pub fn validate_draft_definition(def: &TaskDefinition) -> Result<(), StoreError> {
    def.validate_draft()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocation_skips_taken_and_stored_ids() {
        let taken = TaskId::generate();
        let stored = TaskId::generate();
        let free = TaskId::generate();
        let mut candidates = [taken.clone(), stored.clone(), free.clone()].into_iter();
        let mut used = HashSet::from([taken]);
        let id = allocate_task_id_with(
            || candidates.next().expect("candidate"),
            &mut used,
            |candidate| Ok(*candidate == stored),
        )
        .expect("a free candidate is available");
        assert_eq!(id, free);
        assert!(used.contains(&free));
    }

    #[test]
    fn allocation_fails_closed_when_no_candidate_is_free() {
        let blocked = TaskId::generate();
        let mut used = HashSet::new();
        let error = allocate_task_id_with(|| blocked.clone(), &mut used, |_| Ok(true))
            .expect_err("every candidate is stored");
        assert!(matches!(error, StoreError::Internal(_)));
        assert!(used.is_empty());
    }
}
