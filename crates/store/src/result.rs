//! Latest-value Markdown Result per Task: the Deliverable-owned Result part.
//!
//! The Hub stores one value plus that value's SHA-256. A report with content replaces the
//! value, an identical digest is a no-op, and an explicit `text: null` clears it. There is
//! no revision counter, history, content CAS, or separate missing/clear state: the absent
//! value *is* the absence. Result updates leave Summary, Artifacts, and Links unchanged.

use rusqlite::{params, Connection};

use myrlet_protocol::{
    HubEventEnvelope, ResultReceipt, ResultReportRequest, TaskId, WorkerId, WorkerResultView,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::{load_task, TaskRow};

const EVENT_DELIVERABLE: &str = "task.deliverable";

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
    crate::access::require_claimant(&tx, &task, worker_id)?;
    if let Some(observed) = task.deliverable_result_observed_at_ms {
        if request.observed_at_ms < observed {
            return Err(StoreError::StaleWrite);
        }
    }
    let wanted = request.digest();
    if wanted.as_deref() == task.deliverable_result_sha256.as_deref() {
        // The value is unchanged, but a newer stamp still advances the observation
        // watermark: persisting it fences out a later delayed report carrying an older
        // stamp, which must not overwrite this newer observed state. No content event is
        // emitted and the receipt stays a duplicate.
        if request.observed_at_ms > task.deliverable_result_observed_at_ms.unwrap_or(i64::MIN) {
            tx.execute(
                "UPDATE tasks SET deliverable_result_observed_at_ms = ?1 WHERE id = ?2",
                params![request.observed_at_ms, task_id.as_str()],
            )?;
            tx.commit()?;
        }
        return Ok((
            ResultReceipt {
                task_id: task_id.clone(),
                recorded_at_ms: task.deliverable_result_recorded_at_ms,
                result_sha256: task.deliverable_result_sha256.clone(),
                cleared: false,
                duplicate: true,
            },
            None,
        ));
    }

    let cleared = wanted.is_none();
    let recorded_at_ms = (!cleared).then_some(now_ms);
    let text = request.text.as_ref().and_then(|text| text.as_deref());
    tx.execute(
        "UPDATE tasks SET deliverable_result_markdown = ?1, deliverable_result_sha256 = ?2, \
         deliverable_result_observed_at_ms = ?3, deliverable_result_recorded_at_ms = ?4, updated_at_ms = ?5 WHERE id = ?6",
        params![
            text,
            wanted,
            request.observed_at_ms,
            recorded_at_ms,
            now_ms,
            task_id.as_str()
        ],
    )?;
    // The invalidation payload is source-independent: every Deliverable write, including a
    // Result clear, emits exactly `{ taskId }`.
    let event = insert_event(
        &tx,
        EVENT_DELIVERABLE,
        &serde_json::json!({ "taskId": task_id.as_str() }),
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
        text: row.deliverable_result_markdown.clone(),
        recorded_at_ms: row.deliverable_result_recorded_at_ms,
        result_sha256: row.deliverable_result_sha256.clone(),
    }
}

/// Read one Task's current Hub Result only after verifying it belongs to this Worker.
pub fn worker_result(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<WorkerResultView, StoreError> {
    let row = load_task(conn, task_id)?;
    crate::access::require_claimant(conn, &row, worker_id)?;
    Ok(result_view(&row))
}
