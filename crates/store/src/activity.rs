//! Harness Activity timeline storage: `seq`-ordered upserts, the retained run record, and
//! reads filtered by Round.
//!
//! `POST /v1/worker/tasks/{taskId}/activity` upserts every item by `(task_id, seq)`, so a
//! replay is never duplicated and an item first uploaded `running` is replaced when it ends.
//! The Hub stores the canonical wire JSON verbatim and never interprets any Harness format.
//! The run record merges field by field on the Task's claim row. Round association and
//! canonical Round output travel on the ordered lifecycle report, never here.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    ActivityItem, ActivityPage, ActivityUploadReceipt, ActivityUploadRequest, HubEventEnvelope,
    RunRecord, TaskId, WorkerId,
};

use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::{load_task, TaskRow};

pub const EVENT_ACTIVITY: &str = "task.activity";

/// Convert one wire `u64` into the nonnegative `i64` SQLite stores, refusing values that
/// have no exact representation instead of wrapping them to a negative row.
fn stored_i64(value: u64, field: &str) -> Result<i64, StoreError> {
    i64::try_from(value)
        .map_err(|_| StoreError::invalid(format!("activity {field} is out of range")))
}

/// The canonical stored form of one item.
fn payload_json(item: &ActivityItem) -> Result<String, StoreError> {
    serde_json::to_string(item)
        .map_err(|error| StoreError::corrupt(format!("activity item could not be stored: {error}")))
}

/// Upsert one item by `(task_id, seq)`; returns whether the stored row changed.
///
/// A canonical Round output is frozen once referenced: an upload that tries to rewrite it
/// is refused rather than silently ignored, so the Round Result never changes.
pub(crate) fn upsert_item(
    conn: &Connection,
    task_id: &TaskId,
    item: &ActivityItem,
) -> Result<bool, StoreError> {
    let seq = stored_i64(item.seq, "sequence")?;
    if let Some(number) = item.round_number {
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_rounds WHERE task_id=?1 AND number=?2)",
            params![task_id.as_str(), number],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(StoreError::InvalidTransition);
        }
    }
    let previous: Option<Option<u32>> = conn
        .query_row(
            "SELECT round_number FROM task_activity WHERE task_id=?1 AND seq=?2",
            params![task_id.as_str(), seq],
            |row| row.get(0),
        )
        .optional()?;
    if previous.is_some_and(|round| round != item.round_number) {
        return Err(StoreError::LifecycleConflict);
    }
    let payload = payload_json(item)?;
    let frozen: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_rounds r \
         WHERE r.task_id = ?1 AND r.result_seq = ?2)",
        params![task_id.as_str(), seq],
        |row| row.get(0),
    )?;
    if frozen {
        let stored: String = conn.query_row(
            "SELECT payload_json FROM task_activity WHERE task_id = ?1 AND seq = ?2",
            params![task_id.as_str(), seq],
            |row| row.get(0),
        )?;
        if stored == payload {
            return Ok(false);
        }
        return Err(StoreError::LifecycleConflict);
    }
    let changed = conn.execute(
        "INSERT INTO task_activity (task_id, seq, round_number, parent_seq, payload_json) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(task_id, seq) DO UPDATE SET \
         round_number = excluded.round_number, parent_seq = excluded.parent_seq, \
         payload_json = excluded.payload_json \
         WHERE task_activity.payload_json IS NOT excluded.payload_json \
            OR task_activity.round_number IS NOT excluded.round_number \
            OR task_activity.parent_seq IS NOT excluded.parent_seq",
        params![
            task_id.as_str(),
            seq,
            item.round_number.map(i64::from),
            item.parent_seq
                .map(|parent| stored_i64(parent, "parent sequence"))
                .transpose()?,
            payload
        ],
    )?;
    Ok(changed > 0)
}

/// Merge one run record into the claim's stored run columns as known.
///
/// The run facts survive claim release and are independent of per-Round usage.
fn merge_run(
    tx: &rusqlite::Transaction<'_>,
    task: &TaskRow,
    run: &RunRecord,
) -> Result<bool, StoreError> {
    let mut next = run.clone();
    if let Some(old) = task.run() {
        next.model = next.model.or_else(|| old.model.clone());
        next.session_id = next.session_id.or_else(|| old.session_id.clone());
        next.started_at_ms = next.started_at_ms.or(old.started_at_ms);
        next.ended_at_ms = next.ended_at_ms.or(old.ended_at_ms);
        next.end_outcome = next.end_outcome.or(old.end_outcome);
        if &next == old {
            return Ok(false);
        }
    }
    tx.execute(
        "UPDATE task_claims SET run_json = ?1 WHERE task_id = ?2",
        params![serde_json::to_string(&next)?, task.id.as_str()],
    )?;
    Ok(true)
}

/// Store one Activity upload for a Task this Worker claimed.
///
/// Activity never changes Task status; the event is emitted only when something changed.
/// Accepted results and other draining reports remain writable after a Task is cancelled.
pub fn record_activity(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ActivityUploadRequest,
    now_ms: i64,
) -> Result<(ActivityUploadReceipt, Vec<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let mut activity_changed = false;
    for item in &request.items {
        activity_changed |= upsert_item(&tx, task_id, item)?;
    }
    let mut run_changed = false;
    if let Some(run) = &request.run {
        run_changed = merge_run(&tx, &task, run)?;
    }
    let changed = activity_changed || run_changed;
    let events = if changed {
        vec![invalidation(
            EVENT_ACTIVITY,
            serde_json::json!({ "taskId": task_id.as_str() }),
            now_ms,
        )]
    } else {
        Vec::new()
    };
    tx.commit()?;
    Ok((
        ActivityUploadReceipt {
            task_id: task_id.clone(),
            stored: request.items.len() as u64,
            changed,
        },
        events,
    ))
}

/// Read a `seq`-ordered activity page after `after`, bounded by `limit`, optionally
/// filtered to one Round.
///
/// `after` is exclusive; `None` starts before the first item (sequence `0`).
pub fn read_activity(
    conn: &Connection,
    task_id: &TaskId,
    after: Option<u64>,
    limit: usize,
    round: Option<u32>,
) -> Result<ActivityPage, StoreError> {
    let fetch = limit.saturating_add(1);
    let lower = after
        .map(|seq| {
            i64::try_from(seq).map_err(|_| StoreError::invalid("activity cursor out of range"))
        })
        .transpose()?
        .unwrap_or(-1);
    let round_filter = round.map(i64::from);
    let mut stmt = conn.prepare(
        "SELECT seq, payload_json FROM task_activity \
         WHERE task_id = ?1 AND seq > ?2 AND (?3 IS NULL OR round_number = ?3) \
         ORDER BY seq ASC LIMIT ?4",
    )?;
    let rows = stmt.query_map(
        params![
            task_id.as_str(),
            lower,
            round_filter,
            i64::try_from(fetch).unwrap_or(i64::MAX)
        ],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
    )?;
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    for row in rows {
        let (seq, payload) = row?;
        bytes += payload.len() + 1;
        if items.len() >= limit || (!items.is_empty() && bytes > protocol::MAX_REQUEST_BODY_BYTES) {
            truncated = true;
            break;
        }
        let expected_seq = u64::try_from(seq)
            .map_err(|_| StoreError::corrupt("stored activity sequence is negative"))?;
        let item: ActivityItem = serde_json::from_str(&payload).map_err(|error| {
            StoreError::corrupt(format!("stored activity item is unreadable: {error}"))
        })?;
        // The stored discriminator and the full payload must agree with the row.
        if item.seq != expected_seq {
            return Err(StoreError::corrupt(format!(
                "stored activity row {expected_seq} does not match its payload"
            )));
        }
        items.push(item);
    }
    // `after` is exclusive, so the last delivered `seq` is the next page's cursor.
    let next_seq = truncated
        .then(|| items.last().map(|item| item.seq))
        .flatten();
    Ok(ActivityPage {
        task_id: task_id.clone(),
        items,
        next_seq,
        truncated,
    })
}
