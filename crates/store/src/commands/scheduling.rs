//! Scheduled draft release: the bounded due scan and the automatic trigger transaction.
//!
//! A schedule is a draft-only grant held by the draft's direct effective owner. The Hub's
//! timer asks [`due_draft_ids`] for at most [`MAX_DUE_DRAFTS`] due drafts and hands each ID
//! to [`trigger_due_draft`], which rechecks everything under the single writer and reuses
//! the manual release transaction. The contract is owned by
//! `docs/architecture/task-model.md#draft-capture-trigger-and-repeat`.

use rusqlite::{params, Connection};

use protocol::{HubEventEnvelope, TaskId, TaskStatus};

use super::drafts::{prepare_release, release_draft};
use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::load_task;
use crate::tasks::{effective_direct_owner, EVENT_TASK_UPDATED};

/// Most due drafts one Hub pass releases; the timer repeats until the scan is empty.
pub const MAX_DUE_DRAFTS: usize = 32;

/// Names of the two schedule fields as stored in `definition_json`; both are cleared
/// together because a draft without an instant has no interval.
const SCHEDULE_PATHS: &str = "'$.triggerAtMs', '$.repeatEverySeconds'";

/// Due drafts in `(trigger_at_ms, id)` order, bounded to [`MAX_DUE_DRAFTS`].
///
/// The partial `idx_tasks_due` index serves the scan. This is only a candidate list: the
/// release transaction rechecks status, due time, authority and validity.
pub fn due_draft_ids(conn: &Connection, now_ms: i64) -> Result<Vec<TaskId>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id FROM tasks \
         WHERE status = 'draft' AND trigger_at_ms IS NOT NULL AND trigger_at_ms <= ?1 \
         ORDER BY trigger_at_ms ASC, id ASC LIMIT ?2",
    )?;
    let limit = i64::try_from(MAX_DUE_DRAFTS).unwrap_or(i64::MAX);
    let rows = stmt.query_map(params![now_ms, limit], |row| row.get::<_, String>(0))?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(TaskId::new(row?));
    }
    Ok(ids)
}

/// Release one due draft inside its own transaction.
///
/// Returns the committed invalidations, or nothing when the draft stopped being a due
/// `draft` (a manual trigger, edit or cancellation committed first). An invalid grant or
/// definition disarms the schedule and returns one diagnostic `task.updated` hint; the
/// draft stays editable and no release is consumed. Any storage failure rolls back.
pub fn trigger_due_draft(
    conn: &mut Connection,
    task_id: &TaskId,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    let row = match load_task(&tx, task_id) {
        Ok(row) => row,
        // A vanished Task is simply no longer due; nothing to publish.
        Err(StoreError::NotFound) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if row.status != Some(TaskStatus::Draft) || !schedule_due(&row, now_ms) {
        return Ok(Vec::new());
    }
    let Some(owner) = row.owner_worker_id.as_ref() else {
        return disarm_committed(&mut tx, task_id, now_ms, "ownerless");
    };
    if !effective_direct_owner(&tx, &row.id, owner)? {
        return disarm_committed(&mut tx, task_id, now_ms, "owner_invalid");
    }
    let stored = row.claim_definition(&tx)?;
    let release = match prepare_release(&tx, &row, &stored, now_ms)? {
        Ok(release) => release,
        // An invalid grant or definition disarms; the draft stays editable and no release
        // is consumed. Storage failures propagate before this point.
        Err(StoreError::InvalidInput(_)) => {
            return disarm_committed(&mut tx, task_id, now_ms, "definition_invalid");
        }
        Err(error) => return Err(error),
    };
    let mut events = Vec::new();
    release_draft(&tx, &row, &release, now_ms, &mut events)?;
    tx.commit()?;
    Ok(events)
}

/// Commit one disarm and return its diagnostic invalidation.
fn disarm_committed(
    tx: &mut rusqlite::Transaction<'_>,
    task_id: &TaskId,
    now_ms: i64,
    reason: &'static str,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    clear_task_schedule(tx, task_id, now_ms)?;
    tx.commit()?;
    Ok(vec![invalidation(
        EVENT_TASK_UPDATED,
        serde_json::json!({
            "taskId": task_id.as_str(),
            "status": TaskStatus::Draft.as_str(),
            "scheduleDisarmed": true,
            "reason": reason,
        }),
        now_ms,
    )])
}

/// Whether the stored instant is at or before `now_ms`.
fn schedule_due(row: &crate::task_row::TaskRow, now_ms: i64) -> bool {
    row.trigger_at_ms.is_some_and(|at| at <= now_ms)
}

/// Remove the schedule fields from one stored definition. The virtual columns are computed
/// from `definition_json`, so rewriting that JSON is the only write; generated columns are
/// never assigned directly.
pub(crate) fn clear_task_schedule(
    tx: &rusqlite::Transaction<'_>,
    task_id: &TaskId,
    now_ms: i64,
) -> Result<(), StoreError> {
    tx.execute(
        &format!(
            "UPDATE tasks SET updated_at_ms = ?2, \
             definition_json = json_remove(definition_json, {SCHEDULE_PATHS}) \
             WHERE id = ?1 AND (json_extract(definition_json, '$.triggerAtMs') IS NOT NULL \
             OR json_extract(definition_json, '$.repeatEverySeconds') IS NOT NULL)"
        ),
        params![task_id.as_str(), now_ms],
    )?;
    Ok(())
}

/// Clear the schedules of every draft directly owned by `worker_id`, inside the open
/// transaction. Revocation and demotion use this so a grant never outlives the authority
/// that armed it; the committed `worker.*` invalidation already refreshes the fleet.
pub(crate) fn clear_owned_schedules(
    tx: &rusqlite::Transaction<'_>,
    worker_id: &protocol::WorkerId,
    now_ms: i64,
) -> Result<(), StoreError> {
    tx.execute(
        &format!(
            "UPDATE tasks SET updated_at_ms = ?2, \
             definition_json = json_remove(definition_json, {SCHEDULE_PATHS}) \
             WHERE status = 'draft' AND owner_worker_id = ?1 \
             AND (json_extract(definition_json, '$.triggerAtMs') IS NOT NULL \
             OR json_extract(definition_json, '$.repeatEverySeconds') IS NOT NULL)"
        ),
        params![worker_id.as_str(), now_ms],
    )?;
    Ok(())
}
