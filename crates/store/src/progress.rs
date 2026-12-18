//! Round-local Progress reporting: one latest snapshot per Round
//! (`harness-integration.md#progress-and-result-files`, `task-model.md#lifecycle`).
//!
//! Every report is bound to the Task's claim: only the Worker that claimed the Task may
//! write it, and a stale report never moves a stored value backwards. The snapshot lives on
//! its Round, never in a Task-level table, and never changes Task status. Step counts are
//! persisted as typed derived columns beside the snapshot on write.

use rusqlite::Connection;

use protocol::{HubEventEnvelope, ProgressReceipt, ProgressReportRequest, TaskId, WorkerId};

use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::load_task;

pub const EVENT_PROGRESS: &str = "task.progress";

/// One stamp identifies one observation, including an explicit Result clear.
pub(crate) fn check_stamp(incoming: i64, stored: i64, identical: bool) -> Result<(), StoreError> {
    if incoming < stored || (incoming == stored && !identical) {
        return Err(StoreError::StaleWrite);
    }
    Ok(())
}

/// Store one bounded latest-value Progress for its Round; never changes Task status.
///
/// The Round must exist, belong to the Task, and still be open, so a delayed report for an
/// already settled Round can never overwrite a later Round's observations. An equal
/// observation is an idempotent duplicate.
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
    let document_json = String::from_utf8(
        request
            .report
            .canonical_bytes()
            .map_err(|source| StoreError::invalid(source.to_string()))?,
    )
    .map_err(|_| StoreError::invalid("progress report is not valid UTF-8"))?;
    let summary = request.report.summary();
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let round_number = request.round_number;
    crate::rounds::require_open_round(&tx, task_id, round_number)?;
    let existing = crate::rounds::progress_stamps(&tx, task_id, round_number)?;
    let duplicate = match existing {
        None => false,
        Some(stamps) => {
            let identical = stamps.observed_at_ms == request.observed_at_ms
                && crate::rounds::progress_json(&tx, task_id, round_number)?.as_deref()
                    == Some(document_json.as_str());
            check_stamp(request.observed_at_ms, stamps.observed_at_ms, identical)?;
            if identical {
                return Ok((
                    ProgressReceipt {
                        task_id: task_id.clone(),
                        round_number,
                        accepted_at_ms: crate::rounds::received_at_ms(&tx, task_id, round_number)?
                            .unwrap_or(now_ms),
                        first_accepted_at_ms: crate::rounds::first_accepted_at_ms(
                            &tx,
                            task_id,
                            round_number,
                        )?
                        .unwrap_or(now_ms),
                        duplicate: true,
                    },
                    None,
                ));
            }
            false
        }
    };
    crate::rounds::write_progress(
        &tx,
        task_id,
        round_number,
        &document_json,
        summary.total_steps,
        summary.resolved_steps,
        request.observed_at_ms,
        now_ms,
    )?;
    tx.execute(
        "UPDATE tasks SET updated_at_ms = ?1 WHERE id = ?2",
        rusqlite::params![now_ms, task_id.as_str()],
    )?;
    let first_accepted_at_ms =
        crate::rounds::first_accepted_at_ms(&tx, task_id, round_number)?.unwrap_or(now_ms);
    let event = invalidation(
        EVENT_PROGRESS,
        serde_json::json!({
            "taskId": task_id.as_str(),
            "roundNumber": round_number,
            "observedAtMs": request.observed_at_ms,
            "receivedAtMs": now_ms,
        }),
        now_ms,
    );
    tx.commit()?;
    Ok((
        ProgressReceipt {
            task_id: task_id.clone(),
            round_number,
            accepted_at_ms: now_ms,
            first_accepted_at_ms,
            duplicate,
        },
        Some(event),
    ))
}
