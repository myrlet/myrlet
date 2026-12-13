//! Scheduled draft release: the bounded due scan and the automatic trigger transaction.
//!
//! A schedule is a draft-only grant held by the draft's direct effective owner. The Hub's
//! timer asks [`due_draft_ids`] for at most [`MAX_DUE_DRAFTS`] due drafts and hands each ID
//! to [`trigger_due_draft`], which rechecks everything under the single writer and reuses
//! the manual release transaction. The contract is owned by
//! `docs/architecture/task-model.md#draft-capture-trigger-and-repeat`.

use protocol::{HubEventEnvelope, TaskId, TaskStatus, WorkerId};
use rusqlite::{params, Connection, Transaction};

use super::drafts::{prepare_release, release_draft};
use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::load_task;
use crate::tasks::EVENT_TASK_UPDATED;

const MAX_DUE_DRAFTS: i64 = 32;

pub fn due_draft_ids(conn: &Connection, now_ms: i64) -> Result<Vec<TaskId>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id FROM tasks WHERE trigger_at_ms <= ?1 ORDER BY trigger_at_ms, id LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![now_ms, MAX_DUE_DRAFTS], |row| {
        Ok(TaskId::new(row.get::<_, String>(0)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A stale candidate is harmless. Recheck the stored grant under the same writer that
/// serializes manual triggers, edits, takeover, cancellation, demotion and revocation.
pub fn trigger_due_draft(
    conn: &mut Connection,
    task_id: &TaskId,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    let row = load_task(&tx, task_id)?;
    if row.status != Some(TaskStatus::Draft) || row.trigger_at_ms.is_none_or(|at| at > now_ms) {
        return Ok(Vec::new());
    }
    let authorized: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workers WHERE worker_id = ?1 AND revoked = 0 AND permission_tier = 'owner')",
        [row.owner_worker_id.as_ref().map(WorkerId::as_str)],
        |row| row.get(0),
    )?;
    let outcome = if authorized {
        prepare_release(&tx, &row, now_ms)
    } else {
        Err(StoreError::NotTaskOwner)
    };
    let events = match outcome {
        Ok(successor) => release_draft(&tx, &row, successor, now_ms)?.1,
        Err(error @ (StoreError::NotTaskOwner | StoreError::InvalidInput(_))) => {
            let reason = if matches!(error, StoreError::NotTaskOwner) {
                "owner_invalid"
            } else {
                "definition_invalid"
            };
            clear_task_schedule(&tx, task_id, now_ms)?;
            vec![invalidation(
                EVENT_TASK_UPDATED,
                serde_json::json!({
                    "taskId": task_id, "status": TaskStatus::Draft, "scheduleDisarmed": true, "reason": reason,
                }),
                now_ms,
            )]
        }
        Err(error) => return Err(error),
    };
    tx.commit()?;
    Ok(events)
}

pub(crate) fn clear_task_schedule(
    tx: &Transaction<'_>,
    id: &TaskId,
    now_ms: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE tasks SET updated_at_ms = ?2, definition_json = json_remove(definition_json, '$.triggerAtMs', '$.repeatEverySeconds') WHERE id = ?1",
        params![id.as_str(), now_ms],
    )?;
    Ok(())
}

/// The Worker invalidation refreshes the Snapshot after this same transaction commits.
pub(crate) fn clear_owned_schedules(
    tx: &Transaction<'_>,
    id: &WorkerId,
    now_ms: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE tasks SET updated_at_ms = ?2, definition_json = json_remove(definition_json, '$.triggerAtMs', '$.repeatEverySeconds') \
         WHERE owner_worker_id = ?1 AND trigger_at_ms IS NOT NULL",
        params![id.as_str(), now_ms],
    )?;
    Ok(())
}
