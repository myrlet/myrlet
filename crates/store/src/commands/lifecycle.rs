//! Task lifecycle: cancellation, coordination-only finish, and dependent promotion.

use rusqlite::{params, Connection, Transaction};

use myrlet_protocol::{
    CancelTaskRequest, FinishTaskRequest, HubEventEnvelope, TaskId, TaskRecord, TaskStatus,
};

use super::queue_event;
use crate::access::{authenticated_coordinator, CoordinationCredential};
use crate::error::StoreError;
use crate::events::insert_event;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::{
    are_dependencies_satisfied, build_record, require_authority, transition_task,
    EVENT_TASK_CANCELLED, EVENT_TASK_FINISHED,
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
    credential: Option<&CoordinationCredential>,
    now_ms: i64,
) -> Result<CancellationOutcome, StoreError> {
    request.validate().map_err(StoreError::invalid)?;
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    let caller = authenticated_coordinator(&tx, credential)?;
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
    tx.execute(
        "UPDATE tasks SET cancel_reason = ?1 WHERE id = ?2",
        params![request.reason, task_id.as_str()],
    )?;
    let event = insert_event(
        &tx,
        EVENT_TASK_CANCELLED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": TaskStatus::Cancelled.as_str(),
            "reason": request.reason,
        }),
        now_ms,
    )?;
    let record = build_record(&tx, &load_task(&tx, task_id)?)?;
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_CANCEL, caller, idempotency_key),
        &digest,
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
    credential: Option<&CoordinationCredential>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    let caller = authenticated_coordinator(&tx, credential)?;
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
    // (`queued`); either way it was never claimed, so the owner closes it directly through
    // the same transition table as every other lifecycle write.
    transition_task(&tx, &row, TaskStatus::Finished, now_ms)?;
    let mut events = vec![insert_event(
        &tx,
        EVENT_TASK_FINISHED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": TaskStatus::Finished.as_str(),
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
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, events, false))
}

/// Read the `held` Tasks that declare a dependency on one Task, oldest first.
const PROMOTE_CANDIDATES_SQL: &str =
    "SELECT d.task_id FROM task_deps d INDEXED BY idx_task_deps_depends_on \
     JOIN tasks t ON t.id = d.task_id \
     WHERE d.depends_on_task_id = ?1 AND t.status = 'held' \
     ORDER BY t.created_at_ms ASC, t.id ASC";

/// Promote the waiting dependents of `row` whose dependencies all finished, returning the
/// committed `task.queued` events in durable sequence order.
///
/// Only a `finished` Task releases its dependents; a `cancelled` prerequisite keeps them
/// `held` until the Owner edits dependencies or cancels them explicitly. The reverse
/// dependency index bounds the scan to actual dependents instead of every held sibling.
pub fn promote_siblings(
    tx: &Transaction<'_>,
    row: &crate::task_row::TaskRow,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let candidates: Vec<String> = {
        let mut stmt = tx.prepare(PROMOTE_CANDIDATES_SQL)?;
        let rows = stmt.query_map(params![row.id.as_str()], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotion_candidates_use_the_reverse_dependency_index() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let sql = format!("EXPLAIN QUERY PLAN {PROMOTE_CANDIDATES_SQL}");
        let mut stmt = conn.prepare(&sql).unwrap();
        let plan: Vec<String> = stmt
            .query_map(params!["task_1"], |row| row.get::<_, String>(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let plan = plan.join("\n");
        assert!(
            plan.contains("idx_task_deps_depends_on"),
            "promotion must use the reverse dependency index:\n{plan}"
        );
    }
}
