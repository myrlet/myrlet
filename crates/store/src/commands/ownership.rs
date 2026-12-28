//! Task ownership: unconditional takeover, recorded as one `task.owner_changed` event.
//!
//! `ownerWorkerId` is ownership and attribution metadata only. Changing the Task Owner
//! grants or revokes no access; authorization comes from the Admin / Owner tier or a Space
//! grant.

use rusqlite::{params, Connection};

use protocol::{TaskId, TaskOwnerChangedPayload, TaskReceipt, WorkerId};

use crate::access::Coordinator;
use crate::error::StoreError;
use crate::events::invalidation;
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
    credential: &Coordinator,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({ "taskId": task_id.as_str() }))?;
    let tx = conn.transaction()?;
    credential.authenticate(&tx)?;
    let caller = credential.owner();
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(
            OP_TAKEOVER,
            credential.idempotency_caller(),
            idempotency_key,
        ),
        &digest,
    )? {
        let record: TaskReceipt = serde_json::from_str(&hit.response_json)?;
        return Ok((record, Vec::new(), true));
    }
    let row = load_task(&tx, task_id)?;
    let previous = row.owner_worker_id.clone();
    if previous.as_ref() != caller {
        tx.execute(
            "UPDATE tasks SET owner_worker_id = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![caller.map(WorkerId::as_str), now_ms, task_id.as_str()],
        )?;
    }
    let event = invalidation(
        EVENT_TASK_OWNER_CHANGED,
        serde_json::to_value(TaskOwnerChangedPayload {
            task_id: task_id.clone(),
            previous_owner_worker_id: previous,
            owner_worker_id: caller.cloned(),
            by_admin: caller.is_none(),
        })?,
        now_ms,
    );
    let record = TaskReceipt {
        owner_worker_id: caller.cloned(),
        ..row.receipt()
    };
    record_idempotency(
        &tx,
        IdempotencyScope::new(
            OP_TAKEOVER,
            credential.idempotency_caller(),
            idempotency_key,
        ),
        &digest,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, vec![event], false))
}
