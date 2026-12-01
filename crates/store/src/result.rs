//! Latest-value Markdown Result per Task: the claiming Worker is its only writer.
//!
//! The Hub stores one value plus that value's SHA-256. A report with content replaces the
//! value, an identical digest is a no-op, and an explicit `text: null` clears it. There is
//! no revision counter, history, content CAS, or separate missing/clear state: the absent
//! value *is* the absence.

use rusqlite::{params, Connection};

use myrlet_protocol::{
    HubEventEnvelope, ResultReceipt, ResultReportRequest, TaskId, WorkerId, WorkerResultView,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::{load_task, TaskRow};

const EVENT_RESULT: &str = "task.result";

/// Reconcile the Hub copy with the Worker's current content.
///
/// `observedAtMs` orders writes, so a delayed report can never undo a newer value.
/// The Result never changes Task status.
pub fn record_result(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ResultReportRequest,
    now_ms: i64,
) -> Result<(ResultReceipt, Option<HubEventEnvelope>), StoreError> {
    request
        .validate()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    if task.claimed_worker_id.as_ref() != Some(worker_id) {
        return Err(StoreError::Unauthorized);
    }
    if let Some(observed) = task.result_observed_at_ms {
        if request.observed_at_ms < observed {
            return Err(StoreError::StaleWrite);
        }
    }
    let wanted = request.digest();
    if wanted.as_deref() == task.result_sha256.as_deref() {
        // The value is unchanged, but a newer stamp still advances the observation
        // watermark: persisting it fences out a later delayed report carrying an older
        // stamp, which must not overwrite this newer observed state. No content event is
        // emitted and the receipt stays a duplicate.
        if request.observed_at_ms > task.result_observed_at_ms.unwrap_or(i64::MIN) {
            tx.execute(
                "UPDATE tasks SET result_observed_at_ms = ?1 WHERE id = ?2",
                params![request.observed_at_ms, task_id.as_str()],
            )?;
            tx.commit()?;
        }
        return Ok((
            ResultReceipt {
                task_id: task_id.clone(),
                recorded_at_ms: task.result_recorded_at_ms,
                result_sha256: task.result_sha256.clone(),
                cleared: false,
                duplicate: true,
            },
            None,
        ));
    }

    let cleared = wanted.is_none();
    let recorded_at_ms = (!cleared).then_some(now_ms);
    tx.execute(
        "UPDATE tasks SET result_markdown = ?1, result_sha256 = ?2, result_observed_at_ms = ?3, \
         result_recorded_at_ms = ?4, updated_at_ms = ?5 WHERE id = ?6",
        params![
            request.text,
            wanted,
            request.observed_at_ms,
            recorded_at_ms,
            now_ms,
            task_id.as_str()
        ],
    )?;
    let event = insert_event(
        &tx,
        EVENT_RESULT,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "cleared": cleared,
            "recordedAtMs": recorded_at_ms,
        }),
        now_ms,
    )?;
    tx.commit()?;
    Ok((
        ResultReceipt {
            task_id: task_id.clone(),
            recorded_at_ms,
            result_sha256: wanted,
            cleared,
            duplicate: false,
        },
        Some(event),
    ))
}

/// The stored Result fields of one row as its own Worker sees them.
pub fn result_view(row: &TaskRow) -> WorkerResultView {
    WorkerResultView {
        task_id: row.id.clone(),
        text: row.result_markdown.clone(),
        recorded_at_ms: row.result_recorded_at_ms,
        result_sha256: row.result_sha256.clone(),
    }
}

/// Read one Task's current Hub Result only after verifying it belongs to this Worker.
pub fn worker_result(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<WorkerResultView, StoreError> {
    let row = load_task(conn, task_id)?;
    if row.claimed_worker_id.as_ref() != Some(worker_id) {
        return Err(StoreError::Unauthorized);
    }
    Ok(result_view(&row))
}
