//! Harness Activity timeline storage: `seq`-ordered upserts, the run record, and reads.
//!
//! `POST /v1/worker/tasks/{taskId}/activity` upserts every item by `(task_id, seq)`, so a
//! replay is never duplicated and a `toolCall` first uploaded `running` is replaced when
//! it ends. The run record merges field by field; the Summary replaces the stored one.

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    ActivityItem, ActivityKind, ActivityPage, ActivityStatus, ActivityUploadReceipt,
    ActivityUploadRequest, ExecutorKind, HubEventEnvelope, RunRecord, TaskId, WorkerId,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::load_task;

pub const EVENT_ACTIVITY: &str = "task.activity";
pub const EVENT_DELIVERABLE: &str = "task.deliverable";

fn kind_str(kind: ActivityKind) -> &'static str {
    match kind {
        ActivityKind::Message => "message",
        ActivityKind::ToolCall => "toolCall",
        ActivityKind::Error => "error",
        ActivityKind::Notification => "notification",
    }
}

fn parse_kind(raw: &str) -> Result<ActivityKind, StoreError> {
    match raw {
        "message" => Ok(ActivityKind::Message),
        "toolCall" => Ok(ActivityKind::ToolCall),
        "error" => Ok(ActivityKind::Error),
        "notification" => Ok(ActivityKind::Notification),
        other => Err(StoreError::corrupt(format!(
            "unknown stored activity kind {other}"
        ))),
    }
}

fn status_str(status: ActivityStatus) -> &'static str {
    match status {
        ActivityStatus::Running => "running",
        ActivityStatus::Completed => "completed",
        ActivityStatus::Unknown => "unknown",
    }
}

fn parse_status(raw: &str) -> Result<ActivityStatus, StoreError> {
    match raw {
        "running" => Ok(ActivityStatus::Running),
        "completed" => Ok(ActivityStatus::Completed),
        "unknown" => Ok(ActivityStatus::Unknown),
        other => Err(StoreError::corrupt(format!(
            "unknown stored activity status {other}"
        ))),
    }
}

/// Convert one wire `u64` into the nonnegative `i64` SQLite stores, refusing values that
/// have no exact representation instead of wrapping them to a negative row.
fn stored_i64(value: u64, field: &str) -> Result<i64, StoreError> {
    i64::try_from(value)
        .map_err(|_| StoreError::invalid(format!("activity {field} is out of range")))
}

/// Upsert one item by `(task_id, seq)`; returns whether the stored row changed.
fn upsert_item(
    conn: &Connection,
    task_id: &TaskId,
    item: &ActivityItem,
) -> Result<bool, StoreError> {
    let seq = stored_i64(item.seq, "sequence")?;
    let status = item.status.map(|status| status_str(status).to_string());
    let stored = conn
        .query_row(
            "SELECT kind, text, name, input, output, is_error, status FROM task_activity \
             WHERE task_id = ?1 AND seq = ?2",
            params![task_id.as_str(), seq],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()?;
    let unchanged = stored.is_some_and(
        |(kind, text, name, input, output, is_error, stored_status)| {
            kind == kind_str(item.kind)
                && text == item.text
                && name == item.name
                && input == item.input
                && output == item.output
                && is_error == item.is_error.map(i64::from)
                && stored_status == status
        },
    );
    if unchanged {
        return Ok(false);
    }
    conn.execute(
        "INSERT INTO task_activity (task_id, seq, kind, text, name, input, output, is_error, \
         status) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(task_id, seq) DO UPDATE SET kind = excluded.kind, text = excluded.text, \
         name = excluded.name, input = excluded.input, output = excluded.output, \
         is_error = excluded.is_error, status = excluded.status",
        params![
            task_id.as_str(),
            seq,
            kind_str(item.kind),
            item.text,
            item.name,
            item.input,
            item.output,
            item.is_error.map(i64::from),
            status
        ],
    )?;
    Ok(true)
}

/// Merge one run record into the Task's stored run columns as known.
fn merge_run(
    tx: &rusqlite::Transaction<'_>,
    task_id: &TaskId,
    run: &RunRecord,
) -> Result<bool, StoreError> {
    let row = load_task(tx, task_id)?;
    let mut next = row.run.clone();
    let executor_changed = next.executor_kind != Some(run.executor_kind);
    next.executor_kind = Some(run.executor_kind);
    if run.model.is_some() {
        next.model = run.model.clone();
    }
    if run.session_id.is_some() {
        next.session_id = run.session_id.clone();
    }
    if run.started_at_ms.is_some() {
        next.started_at_ms = run.started_at_ms;
    }
    if run.ended_at_ms.is_some() {
        next.ended_at_ms = run.ended_at_ms;
    }
    let (usage_in, usage_out, cache_read, cache_write, reasoning) = match &run.usage {
        Some(usage) => (
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
            usage.reasoning_tokens,
        ),
        None => (None, None, None, None, None),
    };
    next.usage_input_tokens = usage_in.or(next.usage_input_tokens);
    next.usage_output_tokens = usage_out.or(next.usage_output_tokens);
    next.usage_cache_read_tokens = cache_read.or(next.usage_cache_read_tokens);
    next.usage_cache_write_tokens = cache_write.or(next.usage_cache_write_tokens);
    next.usage_reasoning_tokens = reasoning.or(next.usage_reasoning_tokens);
    let changed = executor_changed
        || next.model != row.run.model
        || next.session_id != row.run.session_id
        || next.started_at_ms != row.run.started_at_ms
        || next.ended_at_ms != row.run.ended_at_ms
        || next.usage_input_tokens != row.run.usage_input_tokens
        || next.usage_output_tokens != row.run.usage_output_tokens
        || next.usage_cache_read_tokens != row.run.usage_cache_read_tokens
        || next.usage_cache_write_tokens != row.run.usage_cache_write_tokens
        || next.usage_reasoning_tokens != row.run.usage_reasoning_tokens;
    if !changed {
        return Ok(false);
    }
    let usage = |count: Option<u64>| count.map(|n| stored_i64(n, "usage count")).transpose();
    tx.execute(
        "UPDATE tasks SET run_executor_kind = ?1, run_model = ?2, run_session_id = ?3, \
         run_started_at_ms = ?4, run_ended_at_ms = ?5, usage_input_tokens = ?6, \
         usage_output_tokens = ?7, usage_cache_read_tokens = ?8, usage_cache_write_tokens = ?9, \
         usage_reasoning_tokens = ?10 WHERE id = ?11",
        params![
            next.executor_kind.map(ExecutorKind::as_str),
            next.model,
            next.session_id,
            next.started_at_ms,
            next.ended_at_ms,
            usage(next.usage_input_tokens)?,
            usage(next.usage_output_tokens)?,
            usage(next.usage_cache_read_tokens)?,
            usage(next.usage_cache_write_tokens)?,
            usage(next.usage_reasoning_tokens)?,
            task_id.as_str()
        ],
    )?;
    Ok(true)
}

/// Store one Activity upload for a Task this Worker claimed.
///
/// Activity never changes Task status; the event is emitted only when something changed.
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
    if let Some(run) = &request.run {
        activity_changed |= merge_run(&tx, task_id, run)?;
    }
    let mut events = Vec::new();
    if activity_changed {
        events.push(insert_event(
            &tx,
            EVENT_ACTIVITY,
            &serde_json::json!({ "taskId": task_id.as_str() }),
            now_ms,
        )?);
    }
    // The Summary is the Deliverable's Summary part, not an Activity item: it emits its own
    // invalidation kind and leaves the ordered Activity timeline untouched.
    let mut summary_changed = false;
    if let Some(summary) = &request.summary {
        if task.deliverable_summary.as_deref() != Some(summary.as_str()) {
            tx.execute(
                "UPDATE tasks SET deliverable_summary = ?1 WHERE id = ?2",
                params![summary, task_id.as_str()],
            )?;
            summary_changed = true;
            events.push(insert_event(
                &tx,
                EVENT_DELIVERABLE,
                &serde_json::json!({ "taskId": task_id.as_str() }),
                now_ms,
            )?);
        }
    }
    tx.commit()?;
    Ok((
        ActivityUploadReceipt {
            task_id: task_id.clone(),
            stored: request.items.len() as u64,
            changed: activity_changed || summary_changed,
        },
        events,
    ))
}

/// Read a `seq`-ordered activity page after `after`, bounded by `limit`.
///
/// `after` is exclusive; `None` starts before the first item (sequence `0`).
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
        "SELECT seq, kind, text, name, input, output, is_error, status FROM task_activity \
         WHERE task_id = ?1 AND seq > ?2 ORDER BY seq ASC LIMIT ?3",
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
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        },
    )?;
    let mut items = Vec::new();
    for row in rows {
        let (seq, kind, text, name, input, output, is_error, status) = row?;
        items.push(ActivityItem {
            seq: u64::try_from(seq)
                .map_err(|_| StoreError::corrupt("stored activity sequence is negative"))?,
            kind: parse_kind(&kind)?,
            text,
            name,
            input,
            output,
            is_error: is_error.map(|value| value != 0),
            status: status.as_deref().map(parse_status).transpose()?,
        });
    }
    let truncated = items.len() > limit;
    items.truncate(limit);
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
