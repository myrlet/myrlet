//! Progress and Finish reporting: latest-value step snapshots and outcome-free finish.
//!
//! Every report is bound to the Task's claim: only the Worker that claimed the Task may
//! write it, and a stale report never moves a stored value backwards. The Hub stores one
//! latest report per Task as the canonical `ProgressFileDocument` JSON — its ordered steps —
//! and derives every read projection from it. There is no Progress history or whole-Task
//! estimate.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use protocol::{
    FinishReceipt, FinishReportRequest, HubEventEnvelope, ProgressReceipt, ProgressReportRequest,
    TaskId, TaskStatus, WorkerId,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::{load_task, TaskRow};
use crate::tasks::{self, EVENT_TASK_FINISHED};

pub const EVENT_PROGRESS: &str = "task.progress";

/// One stamp identifies one observation, including an explicit Result clear.
pub(crate) fn check_stamp(incoming: i64, stored: i64, identical: bool) -> Result<(), StoreError> {
    if incoming < stored || (incoming == stored && !identical) {
        return Err(StoreError::StaleWrite);
    }
    Ok(())
}

/// The write-side columns of the latest Progress row: stamps only, no report body.
struct ProgressMeta {
    identical: bool,
    observed_at_ms: i64,
    first_accepted_at_ms: i64,
    received_at_ms: i64,
}

/// The stored stamps needed to order one write against the latest accepted report.
fn load_meta(
    conn: &Connection,
    task_id: &TaskId,
    document: &str,
) -> Result<Option<ProgressMeta>, StoreError> {
    let raw = conn
        .query_row(
            "SELECT observed_at_ms, first_accepted_at_ms, received_at_ms, document_json = ?2 \
             FROM task_progress WHERE task_id = ?1",
            params![task_id.as_str(), document],
            |row| {
                Ok(ProgressMeta {
                    identical: row.get(3)?,
                    observed_at_ms: row.get(0)?,
                    first_accepted_at_ms: row.get(1)?,
                    received_at_ms: row.get(2)?,
                })
            },
        )
        .optional()?;
    Ok(raw)
}

/// Store one bounded latest-value Progress; never changes Task status, even after cancel.
pub fn record_progress(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ProgressReportRequest,
    now_ms: i64,
) -> Result<(ProgressReceipt, Option<HubEventEnvelope>), StoreError> {
    request
        .validate()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    // One canonical encoding of the whole document is stored verbatim, so no field is
    // re-serialized for comparison. It is also the value the canonical-size bound was
    // checked against.
    let document_json = String::from_utf8(
        request
            .report
            .canonical_bytes()
            .map_err(|source| StoreError::invalid(source.to_string()))?,
    )
    .map_err(|_| StoreError::invalid("progress report is not valid UTF-8"))?;
    let tx = conn.transaction()?;
    claimed_task(&tx, worker_id, task_id)?;
    let existing = load_meta(&tx, task_id, &document_json)?;

    let receipt = match existing {
        None => {
            tx.execute(
                "INSERT INTO task_progress (task_id, document_json, observed_at_ms, \
                 first_accepted_at_ms, received_at_ms) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![
                    task_id.as_str(),
                    document_json,
                    request.observed_at_ms,
                    now_ms
                ],
            )?;
            touch(&tx, task_id, now_ms)?;
            ProgressReceipt {
                task_id: task_id.clone(),
                accepted_at_ms: now_ms,
                first_accepted_at_ms: now_ms,
                duplicate: false,
            }
        }
        Some(row) => {
            check_stamp(request.observed_at_ms, row.observed_at_ms, row.identical)?;
            if request.observed_at_ms == row.observed_at_ms {
                return Ok((
                    ProgressReceipt {
                        task_id: task_id.clone(),
                        accepted_at_ms: row.received_at_ms,
                        first_accepted_at_ms: row.first_accepted_at_ms,
                        duplicate: true,
                    },
                    None,
                ));
            }
            tx.execute(
                "UPDATE task_progress SET document_json = ?1, observed_at_ms = ?2, \
                 received_at_ms = ?3 WHERE task_id = ?4",
                params![
                    document_json,
                    request.observed_at_ms,
                    now_ms,
                    task_id.as_str()
                ],
            )?;
            touch(&tx, task_id, now_ms)?;
            ProgressReceipt {
                task_id: task_id.clone(),
                accepted_at_ms: now_ms,
                first_accepted_at_ms: row.first_accepted_at_ms,
                duplicate: false,
            }
        }
    };

    let event = insert_event(
        &tx,
        EVENT_PROGRESS,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "observedAtMs": request.observed_at_ms,
            "receivedAtMs": now_ms,
        }),
        now_ms,
    )?;
    tx.commit()?;
    Ok((receipt, Some(event)))
}

/// Touch the Task row's audit timestamp for one accepted report.
fn touch(tx: &Transaction<'_>, task_id: &TaskId, now_ms: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE tasks SET updated_at_ms = ?1 WHERE id = ?2",
        params![now_ms, task_id.as_str()],
    )?;
    Ok(())
}

/// Load a Task only after verifying the authenticated Worker is still trusted and its claimant.
fn claimed_task(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<TaskRow, StoreError> {
    let task = load_task(conn, task_id)?;
    crate::access::require_claimant(conn, &task, worker_id)?;
    Ok(task)
}

/// Record the end of Worker handling; `cancelled` is never overwritten and replay is a no-op.
///
/// Returns every event the transaction committed in durable sequence order: the
/// `task.finished` transition followed by one `task.queued` per promoted dependent.
pub fn record_finish(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    _request: &FinishReportRequest,
    now_ms: i64,
) -> Result<(FinishReceipt, Vec<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    let task = claimed_task(&tx, worker_id, task_id)?;
    if task.status == Some(TaskStatus::Cancelled) {
        return Ok((
            FinishReceipt {
                task_id: task.id,
                task_status: TaskStatus::Cancelled,
                changed: false,
            },
            Vec::new(),
        ));
    }
    if task.status == Some(TaskStatus::Finished) {
        return Ok((
            FinishReceipt {
                task_id: task.id,
                task_status: TaskStatus::Finished,
                changed: false,
            },
            Vec::new(),
        ));
    }
    if task.status != Some(TaskStatus::Dispatched) {
        return Err(StoreError::InvalidTransition);
    }
    tasks::transition_task(&tx, &task, TaskStatus::Finished, now_ms)?;
    let mut events = vec![insert_event(
        &tx,
        EVENT_TASK_FINISHED,
        &serde_json::json!({
            "taskId": task.id.as_str(),
            "status": TaskStatus::Finished.as_str(),
        }),
        now_ms,
    )?];
    events.extend(crate::commands::promote_siblings(&tx, &task, now_ms)?);
    tx.commit()?;
    Ok((
        FinishReceipt {
            task_id: task.id,
            task_status: TaskStatus::Finished,
            changed: true,
        },
        events,
    ))
}
