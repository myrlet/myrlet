//! Worker WSS reports: the Harness cancellation answer relayed by the Worker.
//!
//! The answer is keyed by `taskId` and never claims physical termination.

use rusqlite::{params, Connection};

use myrlet_protocol::{HubEventEnvelope, TaskCancelledPayload, TaskStatus, WorkerId};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::load_task;
use crate::tasks::cancel_state_str;

pub const EVENT_CANCEL_REPORTED: &str = "task.cancel_reported";

/// Record the Harness cancellation answer for one Task the Worker claimed.
///
/// Returns whether the requested state is durably stored (`recorded`) and the committed
/// event when the stored state actually changed.
///
/// `recorded` is **acknowledgement**, not change: a repeated report for a state the Hub
/// already stores is recorded (the Worker may clear its pending acknowledgement) but emits
/// no duplicate event. Conflating the two would make a lost acknowledgement replay forever,
/// because every replay would answer "not recorded" while the state is already present.
/// This is never proof that the Harness process terminated.
pub fn record_cancellation_report(
    conn: &mut Connection,
    worker_id: &WorkerId,
    payload: &TaskCancelledPayload,
    now_ms: i64,
) -> Result<(bool, Option<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    // A revoked credential cannot answer even a cancellation it once owned.
    crate::access::require_active_worker(&tx, worker_id)?;
    let Ok(task) = load_task(&tx, &payload.task_id) else {
        return Ok((false, None));
    };
    if task.claimed_worker_id.as_ref() != Some(worker_id) {
        return Err(StoreError::Unauthorized);
    }
    // An answer is only meaningful for a Task the Hub already holds as `cancelled`. Accepting
    // one for any other status would pollute `cancel_state`, and a later real cancel would then
    // replay the stale answer instead of signalling the Harness.
    if task.status != TaskStatus::Cancelled {
        return Ok((false, None));
    }
    // The requested state is already durably present: acknowledge it without a new event.
    if task.cancel_state == Some(payload.state) {
        return Ok((true, None));
    }
    tx.execute(
        "UPDATE tasks SET cancel_state = ?1, cancel_reason = COALESCE(?2, cancel_reason) \
         WHERE id = ?3",
        params![
            cancel_state_str(payload.state),
            payload.reason,
            task.id.as_str()
        ],
    )?;
    let event = insert_event(
        &tx,
        EVENT_CANCEL_REPORTED,
        &serde_json::json!({
            "taskId": task.id.as_str(),
            "state": cancel_state_str(payload.state),
            "reason": payload.reason,
        }),
        now_ms,
    )?;
    tx.commit()?;
    Ok((true, Some(event)))
}

/// Cancelled Tasks this Worker claimed whose cancellation the Harness has not answered.
///
/// `worker.hello` replays one `task.cancel` for each retained ID the Hub still holds as
/// cancelled and unacknowledged.
pub fn unacknowledged_cancels(
    conn: &Connection,
    worker_id: &WorkerId,
    retained_task_ids: &[myrlet_protocol::TaskId],
) -> Result<Vec<(myrlet_protocol::TaskId, Option<String>)>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, cancel_reason FROM tasks \
         WHERE claimed_worker_id = ?1 AND status = 'cancelled' AND cancel_state IS NULL \
         ORDER BY claimed_at_ms ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![worker_id.as_str()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    let mut cancels = Vec::new();
    for row in rows {
        let (id, reason) = row?;
        let task_id = myrlet_protocol::TaskId::new(id);
        if retained_task_ids
            .iter()
            .any(|retained| retained == &task_id)
        {
            cancels.push((task_id, reason));
        }
    }
    Ok(cancels)
}
