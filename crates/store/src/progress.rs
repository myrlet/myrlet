//! Progress and Finish reporting: latest-value step snapshots and outcome-free finish.
//!
//! Every report is bound to the Task's claim: only the Worker that claimed the Task may
//! write it, and a stale report never moves a stored value backwards. The Hub stores one
//! latest report per Task — normalized steps plus the nullable Harness estimate from the
//! same write — and derives every read projection from it. There is no Progress history.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use myrlet_protocol::{
    FinishReceipt, FinishReportRequest, HubEventEnvelope, ProgressFileDocument, ProgressReceipt,
    ProgressReportRequest, ProgressStep, ProgressSummary, TaskId, TaskStatus, WorkerId,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::{load_task, TaskRow};
use crate::tasks::{self, status_str, EVENT_TASK_FINISHED};

const EVENT_PROGRESS: &str = "task.progress";

/// One stored latest-value Progress report.
struct ProgressRow {
    steps: Vec<ProgressStep>,
    estimated_remaining_ms: Option<u64>,
    observed_at_ms: i64,
    first_accepted_at_ms: i64,
    received_at_ms: i64,
}

/// The Task's latest accepted steps in index order, when a report was accepted.
///
/// `None` means no report was ever accepted; `Some([])` is an explicitly empty plan.
pub fn progress_steps(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<Vec<ProgressStep>>, StoreError> {
    Ok(load_row(conn, task_id)?.map(|row| row.steps))
}

/// Derived counts and the reported estimate for Task lists and the Snapshot.
pub fn progress_summary(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<ProgressSummary>, StoreError> {
    let Some(row) = load_row(conn, task_id)? else {
        return Ok(None);
    };
    Ok(Some(
        ProgressFileDocument {
            progress: row.steps,
            estimated_remaining_ms: row.estimated_remaining_ms,
        }
        .summary(),
    ))
}

fn load_row(conn: &Connection, task_id: &TaskId) -> Result<Option<ProgressRow>, StoreError> {
    let raw = conn
        .query_row(
            "SELECT steps_json, estimated_remaining_ms, observed_at_ms, \
             first_accepted_at_ms, received_at_ms FROM task_progress WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((steps_json, estimated_remaining_ms, observed_at_ms, first, received)) = raw else {
        return Ok(None);
    };
    let mut steps: Vec<ProgressStep> = serde_json::from_str(&steps_json)?;
    steps.sort_by_key(|step| step.index);
    Ok(Some(ProgressRow {
        steps,
        estimated_remaining_ms: estimate_from_column(estimated_remaining_ms)?,
        observed_at_ms,
        first_accepted_at_ms: first,
        received_at_ms: received,
    }))
}

/// The nullable estimate column as an unsigned value; a stored negative value is corrupt.
fn estimate_from_column(raw: Option<i64>) -> Result<Option<u64>, StoreError> {
    raw.map(|value| {
        u64::try_from(value)
            .map_err(|_| StoreError::invalid("stored progress estimate is negative"))
    })
    .transpose()
}

/// The estimate as its stored column value.
fn estimate_column(estimate: Option<u64>) -> Result<Option<i64>, StoreError> {
    estimate
        .map(|value| {
            i64::try_from(value)
                .map_err(|_| StoreError::invalid("progress estimate is out of range"))
        })
        .transpose()
}

/// Canonical encoding of the known step fields, used only for write de-duplication.
fn steps_json(steps: &[ProgressStep]) -> Result<String, StoreError> {
    Ok(serde_json::to_string(steps)?)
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
    let steps = steps_json(&request.report.progress)?;
    let estimate = estimate_column(request.report.estimated_remaining_ms)?;
    let tx = conn.transaction()?;
    claimed_task(&tx, worker_id, task_id)?;
    let existing = load_row(&tx, task_id)?;

    let receipt = match existing {
        None => {
            tx.execute(
                "INSERT INTO task_progress (task_id, steps_json, estimated_remaining_ms, \
                 observed_at_ms, first_accepted_at_ms, received_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![
                    task_id.as_str(),
                    steps,
                    estimate,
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
            // Equal stamp is an idempotent duplicate; an older one is fenced out. A newer
            // stamp whose value already matches the latest accepted report changes nothing.
            let unchanged = steps == steps_json(&row.steps)?
                && estimate_from_column(estimate)? == row.estimated_remaining_ms;
            if request.observed_at_ms < row.observed_at_ms {
                return Err(StoreError::StaleWrite);
            }
            if request.observed_at_ms == row.observed_at_ms || unchanged {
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
                "UPDATE task_progress SET steps_json = ?1, estimated_remaining_ms = ?2, \
                 observed_at_ms = ?3, received_at_ms = ?4 WHERE task_id = ?5",
                params![
                    steps,
                    estimate,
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
