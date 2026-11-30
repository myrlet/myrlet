//! Progress and Finish reporting: latest-value Progress and outcome-free finish.
//!
//! Every report is bound to the Task's claim: only the Worker that claimed the Task may
//! write it, and a stale report never moves a stored value backwards.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use myrlet_protocol::{
    FinishReceipt, FinishReportRequest, HubEventEnvelope, ProgressReceipt, ProgressReportRequest,
    ProgressView, TaskId, TaskStatus, WorkerId,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::{load_task, TaskRow};
use crate::tasks::{self, status_str, EVENT_TASK_FINISHED};

const EVENT_PROGRESS: &str = "task.progress";

/// The Task's latest accepted Progress, when one exists.
pub fn progress_view(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<ProgressView>, StoreError> {
    let row = conn
        .query_row(
            "SELECT text, observed_at_ms, received_at_ms, first_accepted_at_ms \
             FROM task_progress WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((text, observed_at_ms, received_at_ms, first_received_at_ms)) = row else {
        return Ok(None);
    };
    Ok(Some(ProgressView {
        task_id: task_id.clone(),
        text,
        observed_at_ms,
        received_at_ms,
        first_received_at_ms,
    }))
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
    let tx = conn.transaction()?;
    claimed_task(&tx, worker_id, task_id)?;
    let existing = tx
        .query_row(
            "SELECT observed_at_ms, first_accepted_at_ms, received_at_ms \
             FROM task_progress WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?;

    let receipt = match existing {
        None => {
            tx.execute(
                "INSERT INTO task_progress (task_id, text, observed_at_ms, \
                 first_accepted_at_ms, received_at_ms) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![
                    task_id.as_str(),
                    request.text,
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
        Some((observed_at_ms, first_accepted_at_ms, received_at_ms)) => {
            if request.observed_at_ms < observed_at_ms {
                return Err(StoreError::StaleWrite);
            }
            if request.observed_at_ms == observed_at_ms {
                return Ok((
                    ProgressReceipt {
                        task_id: task_id.clone(),
                        accepted_at_ms: received_at_ms,
                        first_accepted_at_ms,
                        duplicate: true,
                    },
                    None,
                ));
            }
            tx.execute(
                "UPDATE task_progress SET text = ?1, observed_at_ms = ?2, received_at_ms = ?3 \
                 WHERE task_id = ?4",
                params![
                    request.text,
                    request.observed_at_ms,
                    now_ms,
                    task_id.as_str()
                ],
            )?;
            touch(&tx, task_id, now_ms)?;
            ProgressReceipt {
                task_id: task_id.clone(),
                accepted_at_ms: now_ms,
                first_accepted_at_ms,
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

/// Load a Task only after verifying the authenticated Worker is its claimant.
fn claimed_task(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<TaskRow, StoreError> {
    let task = load_task(conn, task_id)?;
    if task.claimed_worker_id.as_ref() != Some(worker_id) {
        return Err(StoreError::Unauthorized);
    }
    Ok(task)
}

/// Record the end of Worker handling; `cancelled` is never overwritten and replay is a no-op.
pub fn record_finish(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    _request: &FinishReportRequest,
    now_ms: i64,
) -> Result<(FinishReceipt, Option<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    let task = claimed_task(&tx, worker_id, task_id)?;
    if task.status == TaskStatus::Cancelled {
        return Ok((
            FinishReceipt {
                task_id: task.id,
                task_status: TaskStatus::Cancelled,
                changed: false,
            },
            None,
        ));
    }
    if task.status == TaskStatus::Finished {
        return Ok((
            FinishReceipt {
                task_id: task.id,
                task_status: task.status,
                changed: false,
            },
            None,
        ));
    }
    if task.status != TaskStatus::Dispatched {
        return Err(StoreError::InvalidTransition);
    }
    tasks::transition_task(&tx, &task, TaskStatus::Finished, now_ms)?;
    let event = insert_event(
        &tx,
        EVENT_TASK_FINISHED,
        &serde_json::json!({
            "taskId": task.id.as_str(),
            "status": status_str(TaskStatus::Finished),
        }),
        now_ms,
    )?;
    crate::commands::promote_siblings(&tx, &task, now_ms)?;
    tx.commit()?;
    Ok((
        FinishReceipt {
            task_id: task.id,
            task_status: TaskStatus::Finished,
            changed: true,
        },
        Some(event),
    ))
}
