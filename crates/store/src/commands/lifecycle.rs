//! Task lifecycle: cancellation, and dependent promotion.

use rusqlite::{params, Connection, Transaction};

use protocol::{CancelTaskRequest, HubEventEnvelope, TaskId, TaskReceipt, TaskStatus};

use super::queue_event;
use crate::access::Coordinator;
use crate::error::StoreError;
use crate::events::invalidation;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::{
    are_dependencies_satisfied, require_authority, transition_task, EVENT_TASK_CANCELLED,
};
use crate::CancellationOutcome;

const OP_CANCEL: &str = "tasks.cancel";

/// Cancel any non-terminal Task and hand back the claimed Task so the Hub can send
/// `task.cancel` to its current connection.
///
/// Dependents are never touched: a `cancelled` prerequisite keeps them `held`.
pub fn cancel_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &CancelTaskRequest,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<CancellationOutcome, StoreError> {
    request.validate().map_err(StoreError::invalid)?;
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    credential.authenticate(&tx)?;
    let caller = credential.owner();
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_CANCEL, caller, idempotency_key),
        &digest,
    )? {
        let record: TaskReceipt = serde_json::from_str(&hit.response_json)?;
        return Ok((record, None, None, true));
    }
    require_authority(&tx, task_id, credential)?;
    let row = load_task(&tx, task_id)?;
    if row.status.is_some_and(|s| s.is_terminal()) {
        return Err(StoreError::InvalidTransition);
    }
    let claimed = row.claimed_worker_id().cloned();
    transition_task(&tx, &row, TaskStatus::Cancelled, now_ms)?;
    if row.trigger_at_ms.is_some() {
        super::scheduling::clear_task_schedule(&tx, task_id, now_ms)?;
    }
    tx.execute(
        "UPDATE tasks SET cancel_reason = ?1 WHERE id = ?2",
        params![request.reason, task_id.as_str()],
    )?;
    crate::task_inputs::fail_pending_for_terminal(&tx, task_id, "taskCancelled", now_ms)?;
    let event = invalidation(
        EVENT_TASK_CANCELLED,
        serde_json::json!({
            "taskId": task_id.as_str(),
            "status": TaskStatus::Cancelled.as_str(),
            "reason": request.reason,
        }),
        now_ms,
    );
    let record = TaskReceipt {
        status: Some(TaskStatus::Cancelled),
        ..row.receipt()
    };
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

/// Read the `held` Tasks that declare a dependency on one Task, oldest first.
const PROMOTE_CANDIDATES_SQL: &str =
    "SELECT d.task_id FROM task_dependencies d INDEXED BY idx_task_dependencies_depends_on \
     JOIN tasks t ON t.id = d.task_id \
     WHERE d.depends_on_task_id = ?1 AND t.status = 'held' \
     ORDER BY t.created_at_ms ASC, t.id ASC";

/// Promote the waiting dependents of `row` whose dependency conditions are all satisfied,
/// returning the committed `task.queued` events.
///
/// Promotion runs when a prerequisite finishes and when a manual Round settles with reason
/// `idle`. A `cancelled` prerequisite releases no new dependent; an already-settled `idle`
/// Round or a prior `finished` status keeps that dependency satisfied monotonically. The
/// reverse dependency index bounds the scan to actual dependents instead of every held
/// sibling.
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
        events.push(queue_event(&task_id, now_ms));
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
            plan.contains("idx_task_dependencies_depends_on"),
            "promotion must use the reverse dependency index:\n{plan}"
        );
    }
}
