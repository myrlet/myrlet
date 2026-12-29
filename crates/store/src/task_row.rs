//! The stored Task row plus its one retained claim.
//!
//! Claim facts live on `task_claims`, not on the Task row. A released claim stays readable
//! for history, so authorization and presentation both join the last claim. `storage.md`
//! owns this shape.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    CancelState, ExecutorKind, RoleName, RunRecord, SlotId, SpaceId, TaskDefinition, TaskHandle,
    TaskId, TaskPriority, TaskStatus, WorkerId,
};

use crate::error::{stored_id, StoreError};

macro_rules! task_columns {
    ($($extra:literal),* $(,)?) => {
        concat!(
            "t.id, t.parent_task_id, t.root_task_id, t.depth, t.source_task_id, t.space_id, t.handle, \
             t.priority, t.title, t.status, t.owner_worker_id, t.created_by_worker_id, t.cancel_state, t.cancel_reason, t.deliverable_result_sha256, \
             t.deliverable_result_observed_at_ms, t.deliverable_result_recorded_at_ms, \
             t.created_at_ms, t.updated_at_ms, \
             t.finished_at_ms, t.terminal_at_ms, t.archived_at_ms, t.failure_diagnostic"
            $(, ", ", $extra)*
        )
    };
}

/// Claim columns every projection reads; the full projection adds the context snapshot.
pub(crate) const CLAIM_SUMMARY_COLUMNS: &str = "c.worker_id, c.slot_id, c.executor_kind, \
     c.claimed_at_ms, c.lifecycle_seq, c.lifecycle_digest, c.pending_start_request_id, \
     c.last_rejected_request_id, c.released_at_ms";

pub(crate) const CLAIM_FULL_COLUMNS: &str = "c.worker_id, c.slot_id, c.executor_kind, \
     c.claimed_at_ms, c.claimed_context_json, c.lifecycle_seq, c.lifecycle_digest, \
     c.pending_start_request_id, c.last_rejected_request_id, c.run_json, c.released_at_ms";

/// Columns every summary projection reads; full rows append the stored definition and
/// Deliverable bodies to the same base list.
pub(crate) const TASK_SUMMARY_COLUMNS: &str =
    task_columns!("json_extract(t.definition_json, '$.role') AS role");
pub(crate) const TASK_RELATED_COLUMNS: &str = task_columns!();
pub(crate) const TASK_COLUMNS: &str =
    task_columns!("t.definition_json", "t.deliverable_result_markdown");

/// `SELECT ... FROM tasks t LEFT JOIN task_claims c` for summary projections.
pub(crate) fn summary_select() -> String {
    format!("SELECT {TASK_SUMMARY_COLUMNS}, {CLAIM_SUMMARY_COLUMNS} FROM tasks t LEFT JOIN task_claims c ON c.task_id = t.id")
}

pub(crate) fn related_select() -> String {
    format!("SELECT {TASK_RELATED_COLUMNS}, {CLAIM_SUMMARY_COLUMNS} FROM tasks t LEFT JOIN task_claims c ON c.task_id = t.id")
}

/// The full projection, including the stored definition, Result body, and claim context.
pub(crate) fn full_select() -> String {
    format!("SELECT {TASK_COLUMNS}, {CLAIM_FULL_COLUMNS} FROM tasks t LEFT JOIN task_claims c ON c.task_id = t.id")
}

/// One retained claim row, released or active.
#[derive(Debug, Clone)]
pub struct ClaimRow {
    pub worker_id: WorkerId,
    pub slot_id: SlotId,
    pub executor_kind: ExecutorKind,
    pub claimed_at_ms: i64,
    pub context_json: Option<String>,
    pub lifecycle_seq: u64,
    pub lifecycle_digest: Option<String>,
    pub pending_start_request_id: Option<String>,
    pub last_rejected_request_id: Option<String>,
    pub run: Option<RunRecord>,
    pub released_at_ms: Option<i64>,
}

impl ClaimRow {
    /// Whether the claim still owns its Slot (Finish has not proven execution gone).
    pub fn is_active(&self) -> bool {
        self.released_at_ms.is_none()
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
    pub space_id: SpaceId,
    pub handle: Option<TaskHandle>,
    /// Claim ordering priority, stored as its numeric rank in the dedicated column.
    pub priority: TaskPriority,
    /// Resolved submit-time Role name extracted from the stored definition.
    pub role: Option<RoleName>,
    pub title: String,
    /// Stored definition fields that have no dedicated Task column. The column-backed
    /// `title`, `spaceId`, `parentTaskId`, `sourceTaskId`, and dependency edges are never
    /// duplicated here; `definition()` reconstructs the complete definition.
    pub definition_json: Option<String>,
    pub status: TaskStatus,
    pub owner_worker_id: Option<WorkerId>,
    /// Immutable audit provenance: the Worker that created the Task, or `None` for Admin.
    pub created_by_worker_id: Option<WorkerId>,
    pub claim: Option<ClaimRow>,
    pub cancel_state: Option<CancelState>,
    pub cancel_reason: Option<String>,
    pub deliverable_result_markdown: Option<String>,
    pub deliverable_result_sha256: Option<String>,
    /// The Worker stamp ordering Result writes; never exposed on the wire.
    pub deliverable_result_observed_at_ms: Option<i64>,
    pub deliverable_result_recorded_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    /// First observation of a terminal status; `None` for legacy rows and live Tasks.
    pub terminal_at_ms: Option<i64>,
    /// Set once the Hub marks the terminal Task Archived; never cleared.
    pub archived_at_ms: Option<i64>,
    /// Readable abnormal-termination diagnostic supplied with a zero-round terminated report.
    pub failure_diagnostic: Option<String>,
}

impl TaskRow {
    pub(crate) fn receipt(self) -> protocol::TaskReceipt {
        protocol::TaskReceipt {
            id: self.id,
            status: self.status,
            owner_worker_id: self.owner_worker_id,
        }
    }

    /// The claiming Worker for reads and authorization, even after release.
    pub fn claimed_worker_id(&self) -> Option<&WorkerId> {
        self.claim.as_ref().map(|claim| &claim.worker_id)
    }

    pub fn slot_id(&self) -> Option<&SlotId> {
        self.claim.as_ref().map(|claim| &claim.slot_id)
    }

    pub fn executor_kind(&self) -> Option<ExecutorKind> {
        self.claim.as_ref().map(|claim| claim.executor_kind)
    }

    pub fn claimed_at_ms(&self) -> Option<i64> {
        self.claim.as_ref().map(|claim| claim.claimed_at_ms)
    }

    pub fn run(&self) -> Option<&RunRecord> {
        self.claim.as_ref().and_then(|claim| claim.run.as_ref())
    }

    pub(crate) fn claim_definition(&self, conn: &Connection) -> Result<TaskDefinition, StoreError> {
        Ok(TaskDefinition {
            dependencies: crate::reads::dependencies(conn, &self.id)?,
            ..self.definition()?
        })
    }

    pub fn definition(&self) -> Result<TaskDefinition, StoreError> {
        stored_definition(
            self.definition_json
                .as_deref()
                .ok_or_else(|| StoreError::internal("summary lacks a definition"))?,
            &self.title,
            &self.space_id,
            self.handle.as_ref(),
            self.priority,
            self.parent_task_id.as_ref(),
            self.source_task_id.as_ref(),
        )
    }
}

/// Serialize the stored definition payload for the fields that do not have dedicated Task
/// columns. `title`, `spaceId`, `parentTaskId`, `sourceTaskId`, and `dependencies` live in
/// their authoritative columns/edges, so they are never duplicated into the JSON document.
pub(crate) fn definition_payload(def: &TaskDefinition) -> Result<String, StoreError> {
    let mut value = serde_json::to_value(def)?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| StoreError::internal("Task definition did not serialize as an object"))?;
    for key in [
        "dependencies",
        "title",
        "spaceId",
        "priority",
        "parentTaskId",
        "sourceTaskId",
        "handle",
    ] {
        object.remove(key);
    }
    Ok(serde_json::to_string(&value)?)
}

/// Rebuild one complete definition from the stored payload plus its authoritative columns.
pub(crate) fn stored_definition(
    raw: &str,
    title: &str,
    space_id: &SpaceId,
    handle: Option<&TaskHandle>,
    priority: TaskPriority,
    parent_task_id: Option<&TaskId>,
    source_task_id: Option<&TaskId>,
) -> Result<TaskDefinition, StoreError> {
    let mut value: serde_json::Value = serde_json::from_str(raw)?;
    let Some(object) = value.as_object_mut() else {
        return serde_json::from_value::<TaskDefinition>(value).map_err(StoreError::from);
    };
    // Pre-release stored definitions carried the removed `kind` discriminator. The wire
    // contract still rejects `kind`; only stored payloads ignore this legacy key.
    object.remove("kind");
    object.insert(
        "title".to_string(),
        serde_json::Value::String(title.to_owned()),
    );
    object.insert(
        "spaceId".to_string(),
        serde_json::Value::String(space_id.as_str().to_owned()),
    );
    object.insert(
        "priority".to_string(),
        serde_json::Value::String(priority.as_str().to_owned()),
    );
    object.insert(
        "parentTaskId".to_string(),
        parent_task_id.map_or(serde_json::Value::Null, |id| {
            serde_json::Value::String(id.as_str().to_owned())
        }),
    );
    object.insert(
        "sourceTaskId".to_string(),
        source_task_id.map_or(serde_json::Value::Null, |id| {
            serde_json::Value::String(id.as_str().to_owned())
        }),
    );
    if let Some(handle) = handle {
        object.insert(
            "handle".to_string(),
            serde_json::Value::String(handle.as_str().to_owned()),
        );
    } else {
        object.remove("handle");
    }
    serde_json::from_value(value).map_err(StoreError::from)
}

/// Read one Task row by column name.
///
/// Every column is named, so reordering `SELECT` columns cannot silently shift a value
/// into the wrong field. A stored value that no longer parses is a conversion failure,
/// which the Hub reports as an internal storage error rather than client input.
pub(crate) fn task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    read_row(row, true, false)
}

/// Summary queries omit the large text fields from the projection. Never use for full reads.
pub(crate) fn summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    read_row(row, false, true)
}

pub(crate) fn related_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    read_row(row, false, false)
}

fn read_row(row: &rusqlite::Row<'_>, full: bool, include_role: bool) -> rusqlite::Result<TaskRow> {
    let depth: i64 = row.get("depth")?;
    let depth = u8::try_from(depth)
        .map_err(|_| corrupt("depth", format!("stored depth {depth} is out of range")))?;
    let status = row.get::<_, String>("status")?;
    let status = TaskStatus::parse(&status)
        .ok_or_else(|| corrupt("status", format!("unknown task status {status}")))?;
    let cancel_state: Option<String> = row.get("cancel_state")?;
    let cancel_state = cancel_state
        .as_deref()
        .map(|raw| {
            CancelState::parse(raw)
                .ok_or_else(|| corrupt("cancel_state", format!("unknown cancel state {raw}")))
        })
        .transpose()?;
    let claim = read_claim(row, full)?;
    Ok(TaskRow {
        id: stored_id("tasks.id", row.get::<_, String>("id")?)?,
        parent_task_id: row
            .get::<_, Option<String>>("parent_task_id")?
            .map(|raw| stored_id("tasks.parent_task_id", raw))
            .transpose()?,
        root_task_id: stored_id("tasks.root_task_id", row.get::<_, String>("root_task_id")?)?,
        depth,
        source_task_id: row
            .get::<_, Option<String>>("source_task_id")?
            .map(|raw| stored_id("tasks.source_task_id", raw))
            .transpose()?,
        space_id: SpaceId::new(row.get::<_, String>("space_id")?),
        handle: row
            .get::<_, Option<String>>("handle")?
            .map(|raw| {
                TaskHandle::new(raw).map_err(|error| {
                    corrupt("handle", format!("stored handle is invalid: {error}"))
                })
            })
            .transpose()?,
        title: row.get("title")?,
        priority: TaskPriority::from_rank(row.get::<_, i64>("priority")?)
            .ok_or_else(|| corrupt("priority", "stored priority rank is out of range"))?,
        role: if include_role {
            row.get::<_, Option<String>>("role")?
                .map(|raw| {
                    RoleName::new(raw).map_err(|error| {
                        corrupt("role", format!("stored role is invalid: {error}"))
                    })
                })
                .transpose()?
        } else {
            None
        },
        definition_json: if full {
            row.get("definition_json")?
        } else {
            None
        },
        status,
        owner_worker_id: row
            .get::<_, Option<String>>("owner_worker_id")?
            .map(|raw| stored_id("tasks.owner_worker_id", raw))
            .transpose()?,
        created_by_worker_id: row
            .get::<_, Option<String>>("created_by_worker_id")?
            .map(|raw| stored_id("tasks.created_by_worker_id", raw))
            .transpose()?,
        claim,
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
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        finished_at_ms: row.get("finished_at_ms")?,
        terminal_at_ms: row.get("terminal_at_ms")?,
        archived_at_ms: row.get("archived_at_ms")?,
        failure_diagnostic: row.get("failure_diagnostic")?,
    })
}

fn read_claim(row: &rusqlite::Row<'_>, full: bool) -> rusqlite::Result<Option<ClaimRow>> {
    let Some(worker_id) = row.get::<_, Option<String>>("worker_id")? else {
        return Ok(None);
    };
    let executor_kind: String = row.get("executor_kind")?;
    let executor_kind = ExecutorKind::parse(&executor_kind).ok_or_else(|| {
        corrupt(
            "executor_kind",
            format!("unknown executor kind {executor_kind}"),
        )
    })?;
    let lifecycle_seq: i64 = row.get("lifecycle_seq")?;
    let lifecycle_seq = u64::try_from(lifecycle_seq)
        .map_err(|_| corrupt("lifecycle_seq", "stored lifecycle sequence is negative"))?;
    let run = if full {
        row.get::<_, Option<String>>("run_json")?
            .map(|json| serde_json::from_str(&json).map_err(|e| corrupt("run_json", e.to_string())))
            .transpose()?
    } else {
        None
    };
    Ok(Some(ClaimRow {
        worker_id: stored_id("task_claims.worker_id", worker_id)?,
        slot_id: SlotId::new(row.get::<_, String>("slot_id")?),
        executor_kind,
        claimed_at_ms: row.get("claimed_at_ms")?,
        context_json: if full {
            row.get("claimed_context_json")?
        } else {
            None
        },
        lifecycle_seq,
        lifecycle_digest: row.get("lifecycle_digest")?,
        pending_start_request_id: row.get("pending_start_request_id")?,
        last_rejected_request_id: row.get("last_rejected_request_id")?,
        run,
        released_at_ms: row.get("released_at_ms")?,
    }))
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

pub fn load_task(conn: &Connection, task_id: &TaskId) -> Result<TaskRow, StoreError> {
    let sql = format!("{} WHERE t.id = ?1", full_select());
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
        "{} ORDER BY t.created_at_ms DESC, t.id DESC LIMIT ?1",
        summary_select()
    )
}

/// `EXPLAIN QUERY PLAN` for the unfiltered Snapshot Task page.
///
/// Test-only performance guard: the plan must use `idx_tasks_created` and must not sort.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_all_task_rows(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {}", all_task_rows_sql()))
}
