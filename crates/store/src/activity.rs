//! Harness Activity timeline storage: `seq`-ordered upserts and the retained run record.
//!
//! `POST /v1/worker/tasks/{taskId}/activity` upserts every item by `(task_id, seq)`, so a
//! replay is never duplicated and an item first uploaded `running` is replaced when it ends.
//! The Hub stores the canonical wire JSON and never interprets any Harness format; it only
//! applies canonical persistence guardrails (bounded tool output previews and omission of
//! plain per-step Turn lifecycle markers).
//! The first successful insert assigns the Hub receipt time; later updates, retries and
//! replays preserve it, and historical rows with no receipt stay unknown. The run record
//! merges field by field on the Task's claim row. Activity is Task-scoped: its optional
//! Round provenance is immutable attribution metadata, never a foreign key or a dependency on
//! Round arrival.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    ActivityData, ActivityItem, ActivityPage, ActivityUploadReceipt, ActivityUploadRequest,
    HubEventEnvelope, RunRecord, TaskId, WorkerId,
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

/// The canonical stored form of one item. `receivedAtMs` is a Hub-owned column, never part
/// of the stored payload.
fn payload_json(item: &ActivityItem) -> Result<String, StoreError> {
    // Persistence guardrail: an older or buggy Worker may upload an unbounded tool output.
    // Bound the preview before serializing so one row cannot exceed its stored size budget.
    let mut bounded = item.clone();
    if let ActivityData::ToolCall(data) = &mut bounded.data {
        data.bound_output_preview();
    }
    serde_json::to_string(&bounded)
        .map_err(|error| StoreError::corrupt(format!("activity item could not be stored: {error}")))
}

/// Upsert one item by `(task_id, seq)`; returns whether the stored row changed.
///
/// Attribution is bound at first observation and immutable on upsert. The first insert also
/// records the Hub receipt time; a conflict update never rewrites it, so an update, retry,
/// replay, reconnection or restart sees the original receipt, and a historical NULL stays
/// NULL. A replay with the same optional attribution replaces the payload; a different
/// optional attribution or a Worker-supplied receipt is refused without overwriting.
pub(crate) fn upsert_item(
    conn: &Connection,
    task_id: &TaskId,
    item: &ActivityItem,
    received_at_ms: i64,
) -> Result<bool, StoreError> {
    item.validate_round_number().map_err(StoreError::invalid)?;
    item.validate_received_at_ms()
        .map_err(StoreError::invalid)?;
    let seq = stored_i64(item.seq, "sequence")?;
    if let Some(existing) = conn
        .query_row(
            "SELECT payload_json FROM task_activity WHERE task_id = ?1 AND seq = ?2",
            params![task_id.as_str(), seq],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        let stored: ActivityItem = serde_json::from_str(&existing).map_err(|error| {
            StoreError::corrupt(format!("stored activity item is unreadable: {error}"))
        })?;
        if stored.round_number != item.round_number {
            return Err(StoreError::invalid(
                "activity roundNumber conflicts with the stored attribution",
            ));
        }
    }
    let payload = payload_json(item)?;
    let changed = conn.execute(
        "INSERT INTO task_activity (task_id, seq, parent_seq, payload_json, received_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(task_id, seq) DO UPDATE SET \
         parent_seq = excluded.parent_seq, \
         payload_json = excluded.payload_json \
         WHERE task_activity.payload_json IS NOT excluded.payload_json \
            OR task_activity.parent_seq IS NOT excluded.parent_seq",
        params![
            task_id.as_str(),
            seq,
            item.parent_seq
                .map(|parent| stored_i64(parent, "parent sequence"))
                .transpose()?,
            payload,
            received_at_ms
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
/// Every new row in this batch shares the Hub commit time as its first receipt; updates and
/// no-op replays keep the stored receipt. Accepted results and other draining reports remain
/// writable after a Task is cancelled.
pub fn record_activity(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ActivityUploadRequest,
    now_ms: i64,
) -> Result<(ActivityUploadReceipt, Vec<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    crate::access::require_claimant(&tx, worker_id, task_id)?;
    let task = load_task(&tx, task_id)?;
    let mut activity_changed = false;
    let mut stored = 0u64;
    for item in &request.items {
        // Validate every uploaded item even when it is omitted from persistence, so malformed
        // or forged fields are rejected consistently.
        item.validate_round_number().map_err(StoreError::invalid)?;
        item.validate_received_at_ms()
            .map_err(StoreError::invalid)?;
        if item.data.is_plain_step_boundary() {
            continue;
        }
        stored += 1;
        activity_changed |= upsert_item(&tx, task_id, item, now_ms)?;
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
            stored,
            changed,
        },
        events,
    ))
}

/// Read a `seq`-ordered activity page after `after`, bounded by `limit`.
///
/// `after` is exclusive; `None` starts before the first item (sequence `0`).
/// The page is the whole Task. Activity is not filtered by Round. Both the native source
/// time and the first Hub receipt time remain independent optional values; neither affects
/// ordering or pagination.
pub fn read_activity(
    conn: &Connection,
    task_id: &TaskId,
    after: Option<u64>,
    limit: usize,
) -> Result<ActivityPage, StoreError> {
    let fetch = limit.saturating_add(1);
    let lower = after
        .map(|seq| {
            i64::try_from(seq).map_err(|_| StoreError::invalid("activity cursor out of range"))
        })
        .transpose()?
        .unwrap_or(-1);
    let mut stmt = conn.prepare(
        "SELECT seq, received_at_ms, payload_json FROM task_activity \
         WHERE task_id = ?1 AND seq > ?2 \
         ORDER BY seq ASC LIMIT ?3",
    )?;
    let rows = stmt.query_map(
        params![
            task_id.as_str(),
            lower,
            i64::try_from(fetch).unwrap_or(i64::MAX)
        ],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    for row in rows {
        let (seq, received_at_ms, payload) = row?;
        let expected_seq = u64::try_from(seq)
            .map_err(|_| StoreError::corrupt("stored activity sequence is negative"))?;
        let mut item: ActivityItem = serde_json::from_str(&payload).map_err(|error| {
            StoreError::corrupt(format!("stored activity item is unreadable: {error}"))
        })?;
        // The stored discriminator and the full payload must agree with the row.
        if item.seq != expected_seq {
            return Err(StoreError::corrupt(format!(
                "stored activity row {expected_seq} does not match its payload"
            )));
        }
        // The receipt lives in its own immutable column, never in the stored payload.
        item.received_at_ms = received_at_ms;
        let encoded_len = serde_json::to_string(&item)
            .map_err(|error| {
                StoreError::corrupt(format!("stored activity item is unreadable: {error}"))
            })?
            .len()
            + 1;
        bytes += encoded_len;
        if items.len() >= limit || (!items.is_empty() && bytes > protocol::MAX_REQUEST_BODY_BYTES) {
            truncated = true;
            break;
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
