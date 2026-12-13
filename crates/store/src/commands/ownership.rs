//! Task ownership: unconditional takeover, recorded as one `task.owner_changed` event.

use rusqlite::{params, Connection};

use protocol::{TaskId, TaskOwnerChangedPayload, TaskReceipt, WorkerId};

use crate::access::{authenticated_coordinator, CoordinationCredential};
use crate::error::StoreError;
use crate::events::insert_event;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::EVENT_TASK_OWNER_CHANGED;
use crate::TaskMutation;

const OP_TAKEOVER: &str = "tasks.take_ownership";

/// Take ownership of a Task: unconditional by design, and only an owner-tier Worker (or
/// the Admin principal) may do it. Each takeover appends one `task.owner_changed` event.
pub fn take_ownership(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    credential: Option<&CoordinationCredential>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({ "taskId": task_id.as_str() }))?;
    let tx = conn.transaction()?;
    let caller = authenticated_coordinator(&tx, credential)?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_TAKEOVER, caller, idempotency_key),
        &digest,
    )? {
        let record: TaskReceipt = serde_json::from_str(&hit.response_json)?;
        return Ok((record, Vec::new(), true));
    }
    // Takeover is itself an authority grant: only a currently trusted owner-tier Worker may
    // perform it.
    crate::access::require_coordinator(&tx, caller)?;
    let row = load_task(&tx, task_id)?;
    let previous = row.owner_worker_id.clone();
    if previous.as_ref() != caller {
        tx.execute(
            "UPDATE tasks SET owner_worker_id = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![caller.map(WorkerId::as_str), now_ms, task_id.as_str()],
        )?;
    }
    let event = insert_event(
        &tx,
        EVENT_TASK_OWNER_CHANGED,
        &serde_json::to_value(TaskOwnerChangedPayload {
            task_id: task_id.clone(),
            previous_owner_worker_id: previous,
            owner_worker_id: caller.cloned(),
            by_admin: caller.is_none(),
        })?,
        now_ms,
    )?;
    let record = TaskReceipt {
        owner_worker_id: caller.cloned(),
        ..row.receipt()
    };
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_TAKEOVER, caller, idempotency_key),
        &digest,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, vec![event], false))
}
