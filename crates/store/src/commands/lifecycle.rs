//! Task lifecycle: cancellation, coordination-only finish, and dependent promotion.

use rusqlite::{params, Connection, Transaction};

use myrlet_protocol::{
    CancelTaskRequest, FinishTaskRequest, HubEventEnvelope, TaskId, TaskRecord, TaskStatus,
    WorkerId,
};

use super::queue_event;
use crate::error::StoreError;
use crate::events::insert_event;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::{
    are_dependencies_satisfied, build_record, force_task_state, require_authority, status_str,
    transition_task, EVENT_TASK_CANCELLED, EVENT_TASK_FINISHED,
};
use crate::{CancellationOutcome, TaskMutation};

const OP_CANCEL: &str = "tasks.cancel";
const OP_FINISH: &str = "tasks.finish";

/// Cancel any non-terminal Task and hand back the claimed Task so the Hub can send
/// `task.cancel` to its current connection.
///
/// Dependents are never touched: a `cancelled` prerequisite keeps them `held`.
pub fn cancel_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &CancelTaskRequest,
    caller: Option<&WorkerId>,
    now_ms: i64,
) -> Result<CancellationOutcome, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_CANCEL, caller, idempotency_key),
        &digest,
    )? {
        let record: TaskRecord = serde_json::from_str(&hit.response_json)?;
        return Ok((record, None, None, true));
    }
    require_authority(&tx, task_id, caller)?;
    let row = load_task(&tx, task_id)?;
    if row.status.is_terminal() {
        return Err(StoreError::InvalidTransition);
    }
    let claimed = row.claimed_worker_id.clone();
    transition_task(&tx, &row, TaskStatus::Cancelled, now_ms)?;
    if claimed.is_some() {
        tx.execute(
            "UPDATE tasks SET cancel_reason = ?1 WHERE id = ?2",
            params![request.reason, task_id.as_str()],
        )?;
    }
    let event = insert_event(
        &tx,
        EVENT_TASK_CANCELLED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status_str(TaskStatus::Cancelled),
            "reason": request.reason,
        }),
        now_ms,
    )?;
    let record = build_record(&tx, &load_task(&tx, task_id)?)?;
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_CANCEL, caller, idempotency_key),
        &digest,
        200,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, claimed, Some(event), false))
}

/// Finish a coordination-only Task that was never claimed, then promote its siblings.
pub fn finish_coordination_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &FinishTaskRequest,
    caller: Option<&WorkerId>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_FINISH, caller, idempotency_key),
        &digest,
    )? {
        let record: TaskRecord = serde_json::from_str(&hit.response_json)?;
        return Ok((record, Vec::new(), true));
    }
    require_authority(&tx, task_id, caller)?;
    let row = load_task(&tx, task_id)?;
    if row.status.is_terminal() || row.claimed_worker_id.is_some() {
        return Err(StoreError::InvalidTransition);
    }
    // A coordination-only Task may still be waiting (`held`) or already authorized
    // (`queued`); either way it was never claimed, so the owner closes it directly.
    force_task_state(&tx, &row, TaskStatus::Finished, now_ms)?;
    let mut events = vec![insert_event(
        &tx,
        EVENT_TASK_FINISHED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status_str(TaskStatus::Finished),
            "coordination": true,
        }),
        now_ms,
    )?];
    events.extend(promote_siblings(&tx, &row, now_ms)?);
    let record = build_record(&tx, &load_task(&tx, task_id)?)?;
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_FINISH, caller, idempotency_key),
        &digest,
        200,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, events, false))
}

/// Promote every waiting sibling of `row` whose dependencies all finished, returning the
/// committed `task.queued` events in durable sequence order.
///
/// Only a `finished` Task releases its dependents; a `cancelled` prerequisite keeps them
/// `held` until the Owner edits dependencies or cancels them explicitly.
pub fn promote_siblings(
    tx: &Transaction<'_>,
    row: &crate::task_row::TaskRow,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let candidates: Vec<String> = match &row.parent_task_id {
        Some(parent) => {
            let mut stmt = tx.prepare(
                "SELECT id FROM tasks WHERE parent_task_id = ?1 AND status = 'held' \
                 ORDER BY created_at_ms ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![parent.as_str()], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        }
        None => {
            let mut stmt = tx.prepare(
                "SELECT id FROM tasks WHERE parent_task_id IS NULL AND status = 'held' \
                 ORDER BY created_at_ms ASC, id ASC",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        }
    };
    let mut events = Vec::new();
    for raw_id in candidates {
        let task_id = TaskId::new(raw_id);
        if !are_dependencies_satisfied(tx, &task_id)? {
            continue;
        }
        let waiting = load_task(tx, &task_id)?;
        transition_task(tx, &waiting, TaskStatus::Queued, now_ms)?;
        events.push(queue_event(tx, &task_id, now_ms)?);
    }
    Ok(events)
}
