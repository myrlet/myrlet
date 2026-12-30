//! Worker WSS reports: the Harness cancellation answer relayed by the Worker.
//!
//! The answer is keyed by `taskId` and never claims physical termination.

use std::collections::HashSet;

use rusqlite::{params, Connection};

use protocol::{HubEventEnvelope, TaskCancelledPayload, TaskStatus, WorkerId};

use crate::error::{stored_id, StoreError};
use crate::events::invalidation;
use crate::task_row::load_task;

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
///
/// `Ok((false, None))` is an **authoritative** refusal: the Task is missing or is not
/// cancelled (including an already terminal `finished`/`failed` Task from a Cancel race),
/// and no later replay can change that outcome. Authorization failures are likewise
/// authoritative at the frame layer; other Store errors stay `Err` and send no ACK so the
/// Worker retries after a transient failure. This is never proof that the Harness process
/// terminated.
pub fn record_cancellation_report(
    conn: &mut Connection,
    worker_id: &WorkerId,
    payload: &TaskCancelledPayload,
    now_ms: i64,
) -> Result<(bool, Option<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    // A revoked credential cannot answer even a cancellation it once owned, and a fresh
    // pending re-pairing does not inherit that old claim authority.
    let worker = crate::access::require_active_worker(&tx, worker_id)?;
    if worker.approval != protocol::WorkerApprovalStatus::Approved {
        return Err(StoreError::Unauthorized);
    }
    let task = match load_task(&tx, &payload.task_id) {
        Ok(task) => task,
        // A missing Task is simply not recorded, but a corrupt or failing read must
        // surface instead of being reported as "never requested".
        Err(StoreError::NotFound) => return Ok((false, None)),
        Err(error) => return Err(error),
    };
    if task.claimed_worker_id() != Some(worker_id) {
        return Err(StoreError::Unauthorized);
    }
    // An answer is only meaningful for a Task the Hub already holds as `cancelled`. Accepting
    // one for any other status would pollute `cancel_state`, and a later real cancel would then
    // replay the stale answer instead of signalling the Harness. `finished` and `failed` are
    // authoritative already-terminal outcomes: the answer is declined without mutation and
    // acknowledged as not recorded so the Worker retires it instead of retrying forever.
    if task.status != TaskStatus::Cancelled {
        return Ok((false, None));
    }
    // The requested state is already durably present: acknowledge it without a new event.
    if let Some(original) = task.cancel_state {
        return Ok((original == payload.state, None));
    }
    tx.execute(
        "UPDATE tasks SET cancel_state = ?1, cancel_reason = COALESCE(?2, cancel_reason) \
         WHERE id = ?3",
        params![payload.state.as_str(), payload.reason, task.id.as_str()],
    )?;
    let event = invalidation(
        EVENT_CANCEL_REPORTED,
        serde_json::json!({
            "taskId": task.id.as_str(),
            "state": payload.state.as_str(),
            "reason": payload.reason,
        }),
        now_ms,
    );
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
    retained_task_ids: &HashSet<protocol::TaskId>,
) -> Result<Vec<(protocol::TaskId, Option<String>)>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.cancel_reason FROM tasks t JOIN task_claims c ON c.task_id = t.id \
         WHERE c.worker_id = ?1 AND t.status = 'cancelled' AND t.cancel_state IS NULL \
         ORDER BY c.claimed_at_ms ASC, t.id ASC",
    )?;
    let rows = stmt.query_map(params![worker_id.as_str()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    let mut cancels = Vec::new();
    for row in rows {
        let (id, reason) = row?;
        let task_id: protocol::TaskId = stored_id("tasks.id", id)?;
        if retained_task_ids.contains(&task_id) {
            cancels.push((task_id, reason));
        }
    }
    Ok(cancels)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::schema;
    use protocol::CancelState;

    fn connection_with_worker() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::initialize(&conn, false).unwrap();
        conn.execute(
            "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, \
             created_at_ms) VALUES (?1, 'deadbeef', 0, 'approved', 'worker', 1)",
            params![worker_id().as_str()],
        )
        .unwrap();
        conn
    }

    fn worker_id() -> WorkerId {
        WorkerId::new("0000000000000000").unwrap()
    }

    fn insert_task(conn: &Connection, task_id: &protocol::TaskId, status: &str) {
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms) VALUES (?1, ?1, 1, 'general', 't', '{}', ?2, 1, 1)",
            params![task_id.as_str(), status],
        )
        .unwrap();
    }

    fn insert_claim(
        conn: &Connection,
        task_id: &protocol::TaskId,
        worker_id: &WorkerId,
        slot: &str,
        claimed_at_ms: i64,
    ) {
        conn.execute(
            "INSERT INTO task_claims (task_id, worker_id, slot_id, executor_kind, \
             claimed_at_ms, claimed_context_json) VALUES (?1, ?2, ?3, 'process', ?4, '{}')",
            params![task_id.as_str(), worker_id.as_str(), slot, claimed_at_ms],
        )
        .unwrap();
    }

    fn report(task_id: protocol::TaskId) -> TaskCancelledPayload {
        TaskCancelledPayload {
            task_id,
            state: CancelState::Confirmed,
            reason: None,
        }
    }

    #[test]
    fn a_missing_task_is_not_recorded() {
        let mut conn = connection_with_worker();
        let payload = report(protocol::TaskId::new("DDDD000000000001").unwrap());
        assert_eq!(
            record_cancellation_report(&mut conn, &worker_id(), &payload, 1).unwrap(),
            (false, None)
        );
    }

    #[test]
    fn a_corrupt_task_row_surfaces_instead_of_reading_as_absent() {
        let mut conn = connection_with_worker();
        let task_id = protocol::TaskId::new("DDDD000000000002").unwrap();
        insert_task(&conn, &task_id, "not-a-status");
        let error = record_cancellation_report(&mut conn, &worker_id(), &report(task_id), 1)
            .expect_err("a corrupt stored status must propagate");
        assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
    }

    #[test]
    fn unacknowledged_cancels_filter_by_retained_set_in_claim_order() {
        let conn = connection_with_worker();
        let worker = worker_id();
        let first = protocol::TaskId::new("EEEE000000000001").unwrap();
        let second = protocol::TaskId::new("EEEE000000000002").unwrap();
        let third = protocol::TaskId::new("EEEE000000000003").unwrap();
        let acknowledged = protocol::TaskId::new("EEEE000000000004").unwrap();
        let running = protocol::TaskId::new("EEEE000000000005").unwrap();

        for task_id in [&first, &second, &third, &acknowledged] {
            insert_task(&conn, task_id, "cancelled");
        }
        insert_task(&conn, &running, "running");
        conn.execute(
            "UPDATE tasks SET cancel_reason = 'first reason' WHERE id = ?1",
            params![first.as_str()],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET cancel_state = 'confirmed' WHERE id = ?1",
            params![acknowledged.as_str()],
        )
        .unwrap();
        for (task_id, slot, claimed_at_ms) in [
            (&third, "slot-3", 30),
            (&first, "slot-1", 10),
            (&second, "slot-2", 20),
            (&acknowledged, "slot-4", 40),
            (&running, "slot-5", 50),
        ] {
            insert_claim(&conn, task_id, &worker, slot, claimed_at_ms);
        }

        let retained = HashSet::from([second.clone(), first.clone(), running.clone()]);
        assert_eq!(
            unacknowledged_cancels(&conn, &worker, &retained).unwrap(),
            vec![(first, Some("first reason".to_string())), (second, None),]
        );
    }
}
