//! The stored Task row: every column read back into one typed struct.
//!
//! The row carries the claim, the latest Result, the activity Summary, and the one run
//! record as flat columns; `storage.md#tables` owns that shape.

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    CancelState, ExecutorKind, RunRecord, SlotId, TaskDefinition, TaskId, TaskStatus, Usage,
    WorkerId,
};

use crate::error::StoreError;

/// Stored free text; an absent column reads as `None`.
pub type Text = String;

const TASK_COLUMNS: &str = "id, parent_task_id, root_task_id, depth, source_task_id, category, \
     title, definition_json, status, owner_worker_id, claimed_worker_id, slot_id, executor_kind, \
     claimed_at_ms, cancel_state, cancel_reason, result_markdown, result_sha256, \
     result_observed_at_ms, result_recorded_at_ms, harness_summary, run_executor_kind, run_model, \
     run_session_id, run_started_at_ms, run_ended_at_ms, usage_input_tokens, usage_output_tokens, \
     usage_cache_read_tokens, usage_cache_write_tokens, usage_reasoning_tokens, created_at_ms, \
     updated_at_ms, finished_at_ms";

fn parse_status(raw: &str) -> Result<TaskStatus, StoreError> {
    match raw {
        "held" => Ok(TaskStatus::Held),
        "queued" => Ok(TaskStatus::Queued),
        "dispatched" => Ok(TaskStatus::Dispatched),
        "finished" => Ok(TaskStatus::Finished),
        "cancelled" => Ok(TaskStatus::Cancelled),
        other => Err(StoreError::invalid(format!("unknown task status {other}"))),
    }
}

fn parse_cancel_state(raw: &str) -> Result<CancelState, StoreError> {
    match raw {
        "confirmed" => Ok(CancelState::Confirmed),
        "failed" => Ok(CancelState::Failed),
        "uncertain" => Ok(CancelState::Uncertain),
        "unsupported" => Ok(CancelState::Unsupported),
        other => Err(StoreError::invalid(format!("unknown cancel state {other}"))),
    }
}

fn parse_executor_kind(raw: &str) -> Result<ExecutorKind, StoreError> {
    ExecutorKind::parse(raw)
        .ok_or_else(|| StoreError::invalid(format!("unknown executor kind {raw}")))
}

fn usage_count(raw: Option<i64>) -> Option<u64> {
    raw.and_then(|value| u64::try_from(value).ok())
}

/// The Task's one run record as stored across the Task row's run columns.
#[derive(Debug, Clone, Default)]
pub struct RunRow {
    pub executor_kind: Option<ExecutorKind>,
    pub model: Option<Text>,
    pub session_id: Option<Text>,
    pub started_at_ms: Option<i64>,
    pub ended_at_ms: Option<i64>,
    pub usage_input_tokens: Option<u64>,
    pub usage_output_tokens: Option<u64>,
    pub usage_cache_read_tokens: Option<u64>,
    pub usage_cache_write_tokens: Option<u64>,
    pub usage_reasoning_tokens: Option<u64>,
}

impl RunRow {
    /// The wire run record; a Task whose run has not started reports `null`.
    pub fn run_record(&self) -> Option<RunRecord> {
        let executor_kind = self.executor_kind?;
        let any_usage = [
            self.usage_input_tokens,
            self.usage_output_tokens,
            self.usage_cache_read_tokens,
            self.usage_cache_write_tokens,
            self.usage_reasoning_tokens,
        ]
        .into_iter()
        .any(|value| value.is_some());
        let usage = any_usage.then_some(Usage {
            input_tokens: self.usage_input_tokens,
            output_tokens: self.usage_output_tokens,
            cache_read_tokens: self.usage_cache_read_tokens,
            cache_write_tokens: self.usage_cache_write_tokens,
            reasoning_tokens: self.usage_reasoning_tokens,
        });
        Some(RunRecord {
            executor_kind,
            model: self.model.clone(),
            session_id: self.session_id.clone(),
            started_at_ms: self.started_at_ms,
            ended_at_ms: self.ended_at_ms,
            usage,
        })
    }
}

/// Stored Task row before derived enrichment.
#[derive(Debug, Clone)]
pub struct TaskRow {
    pub id: TaskId,
    pub parent_task_id: Option<TaskId>,
    pub root_task_id: TaskId,
    pub depth: u8,
    pub source_task_id: Option<TaskId>,
    pub category: String,
    pub title: String,
    pub definition_json: String,
    pub status: TaskStatus,
    pub owner_worker_id: Option<WorkerId>,
    pub claimed_worker_id: Option<WorkerId>,
    pub slot_id: Option<SlotId>,
    pub executor_kind: Option<ExecutorKind>,
    pub claimed_at_ms: Option<i64>,
    pub cancel_state: Option<CancelState>,
    pub cancel_reason: Option<Text>,
    pub result_markdown: Option<Text>,
    pub result_sha256: Option<Text>,
    /// The Worker stamp ordering Result writes; never exposed on the wire.
    pub result_observed_at_ms: Option<i64>,
    pub result_recorded_at_ms: Option<i64>,
    pub harness_summary: Option<Text>,
    pub run: RunRow,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

impl TaskRow {
    pub fn definition(&self) -> Result<TaskDefinition, StoreError> {
        Ok(serde_json::from_str(&self.definition_json)?)
    }
}

type RawTask = (
    String,
    Option<Text>,
    String,
    i64,
    Option<Text>,
    String,
    String,
    String,
    String,
    Option<Text>,
    Option<Text>,
    Option<Text>,
    Option<Text>,
    Option<i64>,
    Option<Text>,
    Option<Text>,
    Option<Text>,
    Option<Text>,
    Option<i64>,
    Option<i64>,
    Option<Text>,
    Option<Text>,
    Option<Text>,
    Option<Text>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    i64,
    i64,
    Option<i64>,
);

fn map_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawTask> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
        row.get(13)?,
        row.get(14)?,
        row.get(15)?,
        row.get(16)?,
        row.get(17)?,
        row.get(18)?,
        row.get(19)?,
        row.get(20)?,
        row.get(21)?,
        row.get(22)?,
        row.get(23)?,
        row.get(24)?,
        row.get(25)?,
        row.get(26)?,
        row.get(27)?,
        row.get(28)?,
        row.get(29)?,
        row.get(30)?,
        row.get(31)?,
        row.get(32)?,
        row.get(33)?,
    ))
}

fn to_task_row(raw: RawTask) -> Result<TaskRow, StoreError> {
    Ok(TaskRow {
        id: TaskId::new(raw.0),
        parent_task_id: raw.1.map(TaskId::new),
        root_task_id: TaskId::new(raw.2),
        depth: u8::try_from(raw.3)
            .map_err(|_| StoreError::invalid("stored depth is out of range"))?,
        source_task_id: raw.4.map(TaskId::new),
        category: raw.5,
        title: raw.6,
        definition_json: raw.7,
        status: parse_status(&raw.8)?,
        owner_worker_id: raw.9.map(WorkerId::new),
        claimed_worker_id: raw.10.map(WorkerId::new),
        slot_id: raw.11.map(SlotId::new),
        executor_kind: raw.12.as_deref().map(parse_executor_kind).transpose()?,
        claimed_at_ms: raw.13,
        cancel_state: raw.14.as_deref().map(parse_cancel_state).transpose()?,
        cancel_reason: raw.15,
        result_markdown: raw.16,
        result_sha256: raw.17,
        result_observed_at_ms: raw.18,
        result_recorded_at_ms: raw.19,
        harness_summary: raw.20,
        run: RunRow {
            executor_kind: raw.21.as_deref().map(parse_executor_kind).transpose()?,
            model: raw.22,
            session_id: raw.23,
            started_at_ms: raw.24,
            ended_at_ms: raw.25,
            usage_input_tokens: usage_count(raw.26),
            usage_output_tokens: usage_count(raw.27),
            usage_cache_read_tokens: usage_count(raw.28),
            usage_cache_write_tokens: usage_count(raw.29),
            usage_reasoning_tokens: usage_count(raw.30),
        },
        created_at_ms: raw.31,
        updated_at_ms: raw.32,
        finished_at_ms: raw.33,
    })
}

pub fn load_task(conn: &Connection, task_id: &TaskId) -> Result<TaskRow, StoreError> {
    let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1");
    let raw = conn
        .query_row(&sql, params![task_id.as_str()], map_task)
        .optional()?
        .ok_or(StoreError::NotFound)?;
    to_task_row(raw)
}

/// Newest Tasks first; the Snapshot page bound is applied by the caller.
pub fn list_task_rows(conn: &Connection, limit: usize) -> Result<Vec<TaskRow>, StoreError> {
    let sql =
        format!("SELECT {TASK_COLUMNS} FROM tasks ORDER BY created_at_ms DESC, id DESC LIMIT ?1");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![i64::try_from(limit).unwrap_or(i64::MAX)], map_task)?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(to_task_row(row?)?);
    }
    Ok(tasks)
}
