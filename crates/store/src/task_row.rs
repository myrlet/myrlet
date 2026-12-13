//! The stored Task row: every column read back into one typed struct.
//!
//! The row carries the claim, the latest Result, the activity Summary, and the one run
//! record as typed JSON; `storage.md#tables` owns that shape.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    CancelState, ExecutorKind, RunRecord, SlotId, SpaceId, TaskDefinition, TaskId, TaskStatus,
    WorkerId,
};

use crate::error::StoreError;

macro_rules! task_columns {
    ($($extra:literal),* $(,)?) => {
        concat!(
            "id, parent_task_id, root_task_id, depth, source_task_id, space_id, \
             title, status, trigger_at_ms, repeat_every_seconds, owner_worker_id, claimed_worker_id, slot_id, executor_kind, \
             claimed_at_ms, cancel_state, cancel_reason, deliverable_result_sha256, \
             deliverable_result_observed_at_ms, deliverable_result_recorded_at_ms, \
             created_at_ms, updated_at_ms, \
             finished_at_ms, terminal_at_ms, archived_at_ms"
            $(, ", ", $extra)*
        )
    };
}

/// Columns every summary projection reads; full rows append the stored definition and
/// Deliverable bodies to the same base list.
pub(crate) const TASK_SUMMARY_COLUMNS: &str = task_columns!();
pub(crate) const TASK_COLUMNS: &str = task_columns!(
    "run_json",
    "definition_json",
    "deliverable_result_markdown",
    "deliverable_summary"
);

/// Stored Task row before derived enrichment.
#[derive(Debug, Clone)]
pub struct TaskRow {
    pub id: TaskId,
    pub parent_task_id: Option<TaskId>,
    pub root_task_id: TaskId,
    pub depth: u8,
    pub source_task_id: Option<TaskId>,
    pub space_id: SpaceId,
    pub title: String,
    pub trigger_at_ms: Option<i64>,
    pub repeat_every_seconds: Option<i64>,
    pub definition_json: Option<String>,
    /// NULL denotes the coordination kind. Its display state only exists on reads.
    pub status: Option<TaskStatus>,
    pub owner_worker_id: Option<WorkerId>,
    pub claimed_worker_id: Option<WorkerId>,
    pub slot_id: Option<SlotId>,
    pub executor_kind: Option<ExecutorKind>,
    pub claimed_at_ms: Option<i64>,
    pub cancel_state: Option<CancelState>,
    pub cancel_reason: Option<String>,
    pub deliverable_result_markdown: Option<String>,
    pub deliverable_result_sha256: Option<String>,
    /// The Worker stamp ordering Result writes; never exposed on the wire.
    pub deliverable_result_observed_at_ms: Option<i64>,
    pub deliverable_result_recorded_at_ms: Option<i64>,
    pub deliverable_summary: Option<String>,
    pub run: Option<RunRecord>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    /// First observation of a terminal status; `None` for legacy rows and live Tasks.
    pub terminal_at_ms: Option<i64>,
    /// Set once the Hub marks the terminal Task Archived; never cleared.
    pub archived_at_ms: Option<i64>,
}

impl TaskRow {
    pub(crate) fn receipt(self) -> protocol::TaskReceipt {
        protocol::TaskReceipt {
            id: self.id,
            status: self.status,
            owner_worker_id: self.owner_worker_id,
        }
    }

    pub(crate) fn claim_definition(&self, conn: &Connection) -> Result<TaskDefinition, StoreError> {
        Ok(TaskDefinition {
            dependencies: crate::reads::dependencies(conn, &self.id)?,
            ..self.definition()?
        })
    }

    pub fn definition(&self) -> Result<TaskDefinition, StoreError> {
        Ok(serde_json::from_str(
            self.definition_json
                .as_deref()
                .ok_or_else(|| StoreError::internal("summary lacks a definition"))?,
        )?)
    }
}

/// Read one Task row by column name.
///
/// Every column is named, so reordering `SELECT` columns cannot silently shift a value
/// into the wrong field. A stored value that no longer parses is a conversion failure,
/// which the Hub reports as an internal storage error rather than client input.
pub(crate) fn task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    read_row(row, true)
}

/// Summary queries omit the three large text fields from the projection. Never use this for full reads.
pub(crate) fn summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    read_row(row, false)
}

fn read_row(row: &rusqlite::Row<'_>, full: bool) -> rusqlite::Result<TaskRow> {
    let depth: i64 = row.get("depth")?;
    let depth = u8::try_from(depth)
        .map_err(|_| corrupt("depth", format!("stored depth {depth} is out of range")))?;
    let status = row
        .get::<_, Option<String>>("status")?
        .map(|s| {
            TaskStatus::parse(&s)
                .ok_or_else(|| corrupt("status", format!("unknown task status {s}")))
        })
        .transpose()?;
    let cancel_state: Option<String> = row.get("cancel_state")?;
    let cancel_state = cancel_state
        .as_deref()
        .map(|raw| {
            CancelState::parse(raw)
                .ok_or_else(|| corrupt("cancel_state", format!("unknown cancel state {raw}")))
        })
        .transpose()?;
    let executor_kind: Option<String> = row.get("executor_kind")?;
    let executor_kind = executor_kind
        .as_deref()
        .map(|raw| parse_executor_kind("executor_kind", raw))
        .transpose()?;
    Ok(TaskRow {
        id: TaskId::new(row.get::<_, String>("id")?),
        parent_task_id: row
            .get::<_, Option<String>>("parent_task_id")?
            .map(TaskId::new),
        root_task_id: TaskId::new(row.get::<_, String>("root_task_id")?),
        depth,
        source_task_id: row
            .get::<_, Option<String>>("source_task_id")?
            .map(TaskId::new),
        space_id: SpaceId::new(row.get::<_, String>("space_id")?),
        title: row.get("title")?,
        trigger_at_ms: row.get("trigger_at_ms")?,
        repeat_every_seconds: row.get("repeat_every_seconds")?,
        definition_json: if full {
            row.get("definition_json")?
        } else {
            None
        },
        status,
        owner_worker_id: row
            .get::<_, Option<String>>("owner_worker_id")?
            .map(WorkerId::new),
        claimed_worker_id: row
            .get::<_, Option<String>>("claimed_worker_id")?
            .map(WorkerId::new),
        slot_id: row.get::<_, Option<String>>("slot_id")?.map(SlotId::new),
        executor_kind,
        claimed_at_ms: row.get("claimed_at_ms")?,
        cancel_state,
        cancel_reason: row.get("cancel_reason")?,
        deliverable_result_markdown: if full {
            row.get("deliverable_result_markdown")?
        } else {
            None
        },
        deliverable_result_sha256: row.get("deliverable_result_sha256")?,
        deliverable_result_observed_at_ms: row.get("deliverable_result_observed_at_ms")?,
        deliverable_result_recorded_at_ms: row.get("deliverable_result_recorded_at_ms")?,
        deliverable_summary: if full {
            row.get("deliverable_summary")?
        } else {
            None
        },
        run: if full {
            row.get::<_, Option<String>>("run_json")?
                .map(|json| {
                    serde_json::from_str(&json).map_err(|e| corrupt("run_json", e.to_string()))
                })
                .transpose()?
        } else {
            None
        },
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        finished_at_ms: row.get("finished_at_ms")?,
        terminal_at_ms: row.get("terminal_at_ms")?,
        archived_at_ms: row.get("archived_at_ms")?,
    })
}

/// A stored value that no longer parses: reported as SQLite conversion failure so the
/// Hub maps it to a logged internal error, never to client `InvalidInput`.
#[derive(Debug)]
struct StoredValueError {
    column: &'static str,
    message: String,
}

impl std::fmt::Display for StoredValueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "stored {}: {}", self.column, self.message)
    }
}

impl std::error::Error for StoredValueError {}

fn corrupt(column: &'static str, message: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        Box::new(StoredValueError {
            column,
            message: message.into(),
        }),
    )
}

fn parse_executor_kind(column: &'static str, raw: &str) -> rusqlite::Result<ExecutorKind> {
    ExecutorKind::parse(raw).ok_or_else(|| corrupt(column, format!("unknown executor kind {raw}")))
}

pub fn load_task(conn: &Connection, task_id: &TaskId) -> Result<TaskRow, StoreError> {
    let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1");
    conn.query_row(&sql, params![task_id.as_str()], task_row)
        .optional()?
        .ok_or(StoreError::NotFound)
}

/// Newest Tasks first; the Snapshot page bound is applied by the caller.
pub(crate) fn list_task_rows(conn: &Connection, limit: usize) -> Result<Vec<TaskRow>, StoreError> {
    let sql = all_task_rows_sql();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        params![i64::try_from(limit).unwrap_or(i64::MAX)],
        summary_row,
    )?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(row?);
    }
    Ok(tasks)
}

fn all_task_rows_sql() -> String {
    format!(
        "SELECT {TASK_SUMMARY_COLUMNS} FROM tasks ORDER BY created_at_ms DESC, id DESC LIMIT ?1"
    )
}

/// `EXPLAIN QUERY PLAN` for the unfiltered Snapshot Task page.
///
/// Test-only performance guard: the plan must use `idx_tasks_created` and must not sort.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_all_task_rows(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {}", all_task_rows_sql()))
}
