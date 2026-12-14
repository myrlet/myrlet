//! Scheduled draft release: the bounded due scan and the automatic trigger transaction.
//!
//! A schedule is a draft-only grant held by the draft's direct effective owner. The Hub's
//! timer asks [`due_draft_ids`] for at most [`MAX_DUE_DRAFTS`] due drafts and hands each ID
//! to [`trigger_due_draft`], which rechecks everything under the single writer and reuses
//! the manual release transaction. The contract is owned by
//! `docs/architecture/task-model.md#draft-capture-trigger-and-repeat`.
//!
//! A candidate that keeps failing stays due, so the scan resumes after the last candidate it
//! returned. Fixed ordering alone would retry the same earliest rows forever and starve later
//! healthy work; the cursor keeps every pass bounded without disarming a valid schedule.

use protocol::{HubEventEnvelope, TaskId, TaskStatus, WorkerId};
use rusqlite::{params, Connection, Transaction};

use super::drafts::{prepare_release, release_draft};
use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::load_task;
use crate::tasks::EVENT_TASK_UPDATED;

const MAX_DUE_DRAFTS: i64 = 32;

/// One position in the `(trigger_at_ms, id)` due order, used to resume a due scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueDraftCursor {
    pub trigger_at_ms: i64,
    pub task_id: TaskId,
}

/// One bounded page of due drafts, in `(trigger_at_ms, id)` order after the cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DueDraftPage {
    pub ids: Vec<TaskId>,
    /// Where the next page starts, or `None` when this page reached the end of the due set.
    pub resume_after: Option<DueDraftCursor>,
}

/// At most [`MAX_DUE_DRAFTS`] due drafts after `after`, so a failing candidate cannot block
/// later due work. Every pass rechecks each candidate under the release transaction.
pub fn due_draft_ids(
    conn: &Connection,
    now_ms: i64,
    after: Option<&DueDraftCursor>,
) -> Result<DueDraftPage, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, trigger_at_ms FROM tasks \
         WHERE trigger_at_ms <= ?1 \
           AND (?2 IS NULL OR trigger_at_ms > ?2 OR (trigger_at_ms = ?2 AND id > ?3)) \
         ORDER BY trigger_at_ms, id LIMIT ?4",
    )?;
    let after_at = after.map(|cursor| cursor.trigger_at_ms);
    let after_id = after.map(|cursor| cursor.task_id.as_str());
    let rows = stmt.query_map(params![now_ms, after_at, after_id, MAX_DUE_DRAFTS], |row| {
        Ok((TaskId::new(row.get::<_, String>(0)?), row.get::<_, i64>(1)?))
    })?;
    let mut page = DueDraftPage::default();
    for row in rows {
        let (task_id, trigger_at_ms) = row?;
        page.ids.push(task_id.clone());
        page.resume_after = Some(DueDraftCursor {
            trigger_at_ms,
            task_id,
        });
    }
    if i64::try_from(page.ids.len()).unwrap_or(MAX_DUE_DRAFTS) < MAX_DUE_DRAFTS {
        page.resume_after = None;
    }
    Ok(page)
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
