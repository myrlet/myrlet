//! Session reuse authorization at claim time (`authorization.md#task-ownership`).
//!
//! A preferred Session ID is a hint, not a grant. The claim transaction resolves at most one
//! authorized source Task from this Worker's own run records: the source must have run on
//! this Worker and the resolved Executor kind and reported exactly this Session ID. Reuse is
//! authorized only when the new Task is Admin-owned (`ownerWorkerId` NULL) or the new Task's
//! owner is an effective owner of the source Task. Nothing about a rejected preference is
//! disclosed: the caller sees no `sessionReuse` field at all.

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{ExecutorKind, TaskDefinition, TaskId, WorkerId};

use crate::error::StoreError;
use crate::tasks::effective_owner;

/// The authorized source of a preferred native Session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSource {
    pub session_id: String,
    pub session_source_task_id: TaskId,
}

/// Resolve the Session reuse authorization for a Task about to be claimed.
///
/// `task_id` is the Task being claimed (excluded from the search), `owner` is that Task's
/// stored owner (`None` for an Admin-owned Task), `claiming_worker` is the Worker committing
/// the claim, and `executor_kind` is the kind the claim resolved. The result is deterministic
/// for a replayed claim because it is recomputed from the same committed rows.
pub fn resolve_authorized_session(
    conn: &Connection,
    task_id: &TaskId,
    definition: &TaskDefinition,
    owner: Option<&WorkerId>,
    claiming_worker: &WorkerId,
    executor_kind: ExecutorKind,
) -> Result<Option<SessionSource>, StoreError> {
    let Some(session_id) = definition
        .execution
        .preferred_session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let Some(source_task_id) =
        latest_matching_run(conn, task_id, session_id, claiming_worker, executor_kind)?
    else {
        return Ok(None);
    };
    // Admin-owned Tasks may reuse any authorized matching run; a Worker-owned Task requires
    // that owner to be an effective owner of the source Task. An unrelated owner, a Worker
    // that never ran the Session, or a different Executor kind never authorizes reuse.
    let authorized = match owner {
        None => true,
        Some(owner) => effective_owner(conn, &source_task_id, owner)?,
    };
    if !authorized {
        return Ok(None);
    }
    Ok(Some(SessionSource {
        session_id: session_id.to_owned(),
        session_source_task_id: source_task_id,
    }))
}

/// The latest Task row whose reported run used `session_id` on this Worker and kind.
///
/// "Latest" is ordered by `(claimed_at_ms, updated_at_ms, id)` descending. `claimed_at_ms` is
/// the primary recency signal for a run; `updated_at_ms` breaks ties for rows that share a
/// claim stamp, and the Task ID makes the choice stable when both stamps are equal. The Task
/// being claimed, unclaimed Tasks, Tasks run elsewhere, and Tasks of another Executor kind
/// never match.
fn latest_matching_run(
    conn: &Connection,
    exclude_task_id: &TaskId,
    session_id: &str,
    claiming_worker: &WorkerId,
    executor_kind: ExecutorKind,
) -> Result<Option<TaskId>, StoreError> {
    conn.query_row(
        "SELECT id FROM tasks \
         WHERE run_session_id = ?1 \
           AND claimed_worker_id = ?2 \
           AND run_executor_kind = ?3 \
           AND id <> ?4 \
           AND claimed_at_ms IS NOT NULL \
         ORDER BY claimed_at_ms DESC, updated_at_ms DESC, id DESC \
         LIMIT 1",
        params![
            session_id,
            claiming_worker.as_str(),
            executor_kind.as_str(),
            exclude_task_id.as_str()
        ],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map(|row| row.map(TaskId::new))
    .map_err(StoreError::from)
}
