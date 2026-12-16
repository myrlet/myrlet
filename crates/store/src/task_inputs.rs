//! Durable Task-directed `followUp` inputs (`docs/architecture/task-model.md#task-inputs`).
//!
//! `task_inputs` is the single source of truth for Task inputs. Every accepted `followUp`
//! is committed as a `pending` row before delivery is attempted. A drain transaction selects
//! the eligible pending rows for one target Task and assigns them a shared `batch_id`
//! (recovery reuses an already-assigned batch identity). The batch is delivered through the
//! existing Worker Control Follow-up path using the batch ID as its `requestId`, then each
//! row is marked `delivered` with its correlated target Round and later `settled` when that
//! Round ends. `failed` and `uncertain` are exceptional outcomes; an uncertain batch is
//! never replayed automatically and requires an explicit Owner resolution.
//!
//! The Admin Inbox (`inbox_messages`) is untouched: Task inputs are execution-bearing and
//! separate from notification storage and lifecycle.

use crate::access::Coordinator;
use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::load_task;
use crate::tasks::{effective_owner, require_authority};
use protocol::{
    combine_task_input_messages, generate_task_input_id, ControlReason, ExecutorKind,
    HubEventEnvelope, SpaceAccessLevel, SubmitTaskInputRequest, TaskId, TaskInputListResponse,
    TaskInputResolution, TaskInputStatus, TaskInputTextItem, TaskInputView, TaskStatus, WorkerId,
    MAX_TASK_INPUT_BATCH_BYTES,
};
use rusqlite::{params, Connection, OptionalExtension};

/// Invalidation hint for persisted Task input changes.
pub const EVENT_TASK_INPUTS: &str = "task.inputs";

const INPUT_COLUMNS: &str = "id, task_id, request_id, message, after_round, source_task_id, \
    source_round_number, created_by_worker_id, status, batch_id, target_round_number, \
    outcome_reason, resolution, created_at_ms, updated_at_ms, delivered_at_ms, settled_at_ms";

fn map_input(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskInputView> {
    let status: String = row.get(8)?;
    let resolution: Option<String> = row.get(12)?;
    let status_parsed = TaskInputStatus::parse(&status).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(StoredInputError(format!(
                "unknown stored task input status {status}"
            ))),
        )
    })?;
    let resolution_parsed = match resolution.as_deref() {
        None => None,
        Some("confirmConsumed") => Some(TaskInputResolution::ConfirmConsumed),
        Some("discard") => Some(TaskInputResolution::Discard),
        Some("retry") => Some(TaskInputResolution::Retry),
        Some(other) => {
            return Err(rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(StoredInputError(format!(
                    "unknown stored task input resolution {other}"
                ))),
            ))
        }
    };
    Ok(TaskInputView {
        id: row.get(0)?,
        task_id: TaskId::new(row.get::<_, String>(1)?),
        request_id: row.get(2)?,
        message: row.get(3)?,
        after_round: row
            .get::<_, Option<i64>>(4)?
            .and_then(|n| u32::try_from(n).ok()),
        source_task_id: row.get::<_, Option<String>>(5)?.map(TaskId::new),
        source_round_number: row
            .get::<_, Option<i64>>(6)?
            .and_then(|n| u32::try_from(n).ok()),
        created_by_worker_id: row.get::<_, Option<String>>(7)?.map(WorkerId::new),
        status: status_parsed,
        batch_id: row.get(9)?,
        target_round_number: row
            .get::<_, Option<i64>>(10)?
            .and_then(|n| u32::try_from(n).ok()),
        reason: row.get(11)?,
        resolution: resolution_parsed,
        created_at_ms: row.get(13)?,
        updated_at_ms: row.get(14)?,
        delivered_at_ms: row.get(15)?,
        settled_at_ms: row.get(16)?,
    })
}

#[derive(Debug)]
struct StoredInputError(String);
impl std::fmt::Display for StoredInputError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}
impl std::error::Error for StoredInputError {}

fn load_input(
    conn: &Connection,
    task_id: &TaskId,
    input_id: &str,
) -> Result<Option<TaskInputView>, StoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {INPUT_COLUMNS} FROM task_inputs WHERE task_id = ?1 AND id = ?2"),
            params![task_id.as_str(), input_id],
            map_input,
        )
        .optional()?)
}

fn input_by_request(
    conn: &Connection,
    task_id: &TaskId,
    request_id: &str,
) -> Result<Option<TaskInputView>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {INPUT_COLUMNS} FROM task_inputs WHERE task_id = ?1 AND request_id = ?2"
            ),
            params![task_id.as_str(), request_id],
            map_input,
        )
        .optional()?)
}

fn inputs_for_batch(
    conn: &Connection,
    task_id: &TaskId,
    batch_id: &str,
    pending_only: bool,
) -> Result<Vec<TaskInputView>, StoreError> {
    let filter = if pending_only {
        " AND status = 'pending'"
    } else {
        ""
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT {INPUT_COLUMNS} FROM task_inputs WHERE task_id = ?1 AND batch_id = ?2{filter} \
         ORDER BY created_at_ms ASC, id ASC"
    ))?;
    let rows = stmt.query_map(params![task_id.as_str(), batch_id], map_input)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
}

fn input_event(
    task_id: &TaskId,
    input_id: Option<&str>,
    batch_id: Option<&str>,
    status: &str,
    now_ms: i64,
) -> HubEventEnvelope {
    invalidation(
        EVENT_TASK_INPUTS,
        serde_json::json!({
            "taskId": task_id.as_str(),
            "inputId": input_id,
            "batchId": batch_id,
            "status": status,
        }),
        now_ms,
    )
}

/// Result of one durable input submission.
#[derive(Debug, Clone)]
pub enum SubmitInputOutcome {
    Accepted {
        input: Box<TaskInputView>,
        duplicate: bool,
        events: Vec<HubEventEnvelope>,
    },
    Rejected(ControlReason),
}

/// One drained batch ready for Worker Control delivery.
#[derive(Debug, Clone)]
pub struct InputBatch {
    pub task_id: TaskId,
    pub batch_id: String,
    pub worker_id: WorkerId,
    pub executor_kind: ExecutorKind,
    /// The latest Round number observed for the target Task, used both as the eligibility
    /// gate and as the compare-and-act guard sent with the Follow-up payload.
    pub current_round: Option<u32>,
    /// Combined Follow-up text preserving per-input provenance.
    pub message: String,
    pub inputs: Vec<TaskInputView>,
}

/// Persist one accepted Task-directed `followUp` input before any delivery attempt.
///
/// Authorization: Admin, the effective owner of the target Task or ancestor, or a Worker
/// with `collaborate` on the target Task's Space. A Worker-supplied `sourceTaskId` must be a
/// Task that Worker is actively claiming (Hub-derived Task context) — a Worker cannot spoof
/// another Task. The target Task state matrix rejects `draft`, `closing`, `finished`, and
/// `cancelled`; `held`, `queued`, `starting`, `running`, and `idle` accept and retain the
/// input as pending without changing Task status, Rounds, claims, or dependencies.
pub fn submit_input(
    conn: &mut Connection,
    task_id: &TaskId,
    request: &SubmitTaskInputRequest,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<SubmitInputOutcome, StoreError> {
    let request_id = request.request_id.as_str();
    let message = request.message.as_str();
    let after_round = request.after_round;
    let source_task_id = request.source_task_id.as_ref();
    let tx = conn.transaction()?;
    let credential_check = credential.verified_worker(&tx)?;
    let row = load_task(&tx, task_id)?;
    let operator = credential.owner();
    if let Some((worker_id, _tier)) = credential_check {
        let owns = effective_owner(&tx, task_id, worker_id)?;
        let collaborates = crate::grants::has_access(
            &tx,
            worker_id,
            &row.space_id,
            SpaceAccessLevel::Collaborate,
        )?;
        if !owns && !collaborates {
            return Err(StoreError::NotTaskOwner);
        }
    }
    // Replay of the same request identity returns the original persisted row, even after its
    // status moved; a different payload under the same identity is refused.
    if let Some(existing) = input_by_request(&tx, task_id, request_id)? {
        let same = existing.message == message
            && existing.after_round == after_round
            && existing.source_task_id.as_ref() == source_task_id
            && existing.created_by_worker_id.as_ref() == operator;
        if same {
            return Ok(SubmitInputOutcome::Accepted {
                input: Box::new(existing),
                duplicate: true,
                events: Vec::new(),
            });
        }
        return Ok(SubmitInputOutcome::Rejected(ControlReason::RequestIdReused));
    }
    match row.status {
        None => return Err(StoreError::InvalidTransition),
        Some(TaskStatus::Draft) | Some(TaskStatus::Finished) | Some(TaskStatus::Cancelled) => {
            return Ok(SubmitInputOutcome::Rejected(ControlReason::TaskNotLive));
        }
        Some(TaskStatus::Closing) => {
            return Ok(SubmitInputOutcome::Rejected(ControlReason::Closing));
        }
        Some(
            TaskStatus::Held
            | TaskStatus::Queued
            | TaskStatus::Starting
            | TaskStatus::Running
            | TaskStatus::Idle,
        ) => {}
    }
    // Source Task identity is validated against the authenticated Worker's active execution
    // context; Admin submissions carry no Task sender.
    let (validated_source, source_round_number) = match (credential_check, source_task_id) {
        (Some((worker_id, _)), Some(source)) => {
            let active: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_claims c JOIN tasks t ON t.id = c.task_id \
                 WHERE c.task_id = ?1 AND c.worker_id = ?2 AND c.released_at_ms IS NULL \
                   AND t.status IN ('starting','running','idle','closing'))",
                params![source.as_str(), worker_id.as_str()],
                |row| row.get(0),
            )?;
            if !active {
                return Err(StoreError::Forbidden);
            }
            let round: Option<i64> = tx
                .query_row(
                    "SELECT number FROM task_rounds WHERE task_id = ?1 AND ended_at_ms IS NULL \
                     ORDER BY number DESC LIMIT 1",
                    params![source.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            (
                Some(source.clone()),
                round.and_then(|n| u32::try_from(n).ok()),
            )
        }
        (None, Some(_)) => {
            return Err(StoreError::invalid(
                "sourceTaskId requires an authenticated Worker execution context",
            ))
        }
        (_, None) => (None, None),
    };
    let id = generate_task_input_id();
    tx.execute(
        "INSERT INTO task_inputs (id, task_id, request_id, message, after_round, source_task_id, \
         source_round_number, created_by_worker_id, status, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9, ?9)",
        params![
            id,
            task_id.as_str(),
            request_id,
            message,
            after_round.map(i64::from),
            validated_source.as_ref().map(TaskId::as_str),
            source_round_number.map(i64::from),
            operator.map(WorkerId::as_str),
            now_ms
        ],
    )?;
    let input = load_input(&tx, task_id, &id)?.ok_or(StoreError::NotFound)?;
    let events = vec![input_event(task_id, Some(&id), None, "pending", now_ms)];
    tx.commit()?;
    Ok(SubmitInputOutcome::Accepted {
        input: Box::new(input),
        duplicate: false,
        events,
    })
}

/// Read one input for an internal handler after a drain attempt.
pub fn read_input(
    conn: &Connection,
    task_id: &TaskId,
    input_id: &str,
) -> Result<Option<TaskInputView>, StoreError> {
    load_input(conn, task_id, input_id)
}

/// List a Task's persisted inputs in creation order, with full Task read authorization.
pub fn list_inputs(
    conn: &Connection,
    task_id: &TaskId,
    caller: &Coordinator,
    status: Option<TaskInputStatus>,
) -> Result<TaskInputListResponse, StoreError> {
    let row = load_task(conn, task_id)?;
    let verified = caller.verified_worker(conn)?;
    if let Some((worker_id, tier)) = verified {
        if !tier.is_global() {
            let claimed = crate::scoped::worker_claimed(conn, worker_id, task_id)?;
            let readable =
                crate::grants::has_access(conn, worker_id, &row.space_id, SpaceAccessLevel::Read)?;
            if !claimed && !readable {
                return Err(StoreError::NotFound);
            }
        }
    }
    let sql = match &status {
        Some(_status) => format!(
            "SELECT {INPUT_COLUMNS} FROM task_inputs WHERE task_id = ?1 AND status = ?2 \
             ORDER BY created_at_ms ASC, id ASC"
        ),
        None => format!(
            "SELECT {INPUT_COLUMNS} FROM task_inputs WHERE task_id = ?1 \
             ORDER BY created_at_ms ASC, id ASC"
        ),
    };
    let mut stmt = conn.prepare(&sql)?;
    let mut inputs = Vec::new();
    match status {
        Some(status) => {
            let rows = stmt.query_map(params![task_id.as_str(), status.as_str()], map_input)?;
            for row in rows {
                inputs.push(row?);
            }
        }
        None => {
            let rows = stmt.query_map(params![task_id.as_str()], map_input)?;
            for row in rows {
                inputs.push(row?);
            }
        }
    }
    Ok(TaskInputListResponse { inputs })
}

/// Explicitly resolve one uncertain batch. Resolution applies to that batch only and never
/// blocks or replays other pending inputs.
pub fn resolve_batch(
    conn: &mut Connection,
    task_id: &TaskId,
    batch_id: &str,
    resolution: TaskInputResolution,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<(Vec<TaskInputView>, Vec<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    credential.authenticate(&tx)?;
    load_task(&tx, task_id)?;
    require_authority(&tx, task_id, credential)?;
    let rows = inputs_for_batch(&tx, task_id, batch_id, false)?;
    if rows.is_empty() {
        return Err(StoreError::NotFound);
    }
    if rows
        .iter()
        .any(|row| row.status != TaskInputStatus::Uncertain)
    {
        return Err(StoreError::InvalidTransition);
    }
    let status = match resolution {
        TaskInputResolution::ConfirmConsumed => "settled",
        TaskInputResolution::Discard => "failed",
        TaskInputResolution::Retry => "pending",
    };
    let reason: Option<&str> = match resolution {
        TaskInputResolution::ConfirmConsumed => None,
        TaskInputResolution::Discard => Some("discarded"),
        TaskInputResolution::Retry => rows.first().and_then(|row| row.reason.as_deref()),
    };
    let settled_at = match resolution {
        TaskInputResolution::ConfirmConsumed => Some(now_ms),
        _ => None,
    };
    let target_round: Option<i64> = match resolution {
        TaskInputResolution::Retry => None,
        _ => rows
            .first()
            .and_then(|row| row.target_round_number.map(i64::from)),
    };
    tx.execute(
        "UPDATE task_inputs SET status = ?1, resolution = ?2, outcome_reason = ?3, \
         target_round_number = ?4, settled_at_ms = COALESCE(?5, settled_at_ms), \
         updated_at_ms = ?6 WHERE task_id = ?7 AND batch_id = ?8 AND status = 'uncertain'",
        params![
            status,
            resolution.as_str(),
            reason,
            target_round,
            settled_at,
            now_ms,
            task_id.as_str(),
            batch_id
        ],
    )?;
    let updated = inputs_for_batch(&tx, task_id, batch_id, false)?;
    let events = vec![input_event(task_id, None, Some(batch_id), status, now_ms)];
    tx.commit()?;
    Ok((updated, events))
}

/// Delivery context for a Task: its status, active claim Worker, and executor kind.
///
/// The Hub uses this to avoid assigning a batch while the claiming Worker is offline, so
/// inputs accepted during an outage batch together when the connection returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDeliveryTarget {
    pub status: TaskStatus,
    pub worker_id: WorkerId,
    pub executor_kind: ExecutorKind,
}

/// Read the current delivery context of `task_id`, when it has an active claim.
pub fn input_delivery_target(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<InputDeliveryTarget>, StoreError> {
    let row = load_task(conn, task_id)?;
    let Some(status) = row.status else {
        return Ok(None);
    };
    let Some(worker_id) = row
        .claim
        .as_ref()
        .filter(|claim| claim.is_active())
        .map(|claim| claim.worker_id.clone())
    else {
        return Ok(None);
    };
    let Some(executor_kind) = row.executor_kind() else {
        return Ok(None);
    };
    Ok(Some(InputDeliveryTarget {
        status,
        worker_id,
        executor_kind,
    }))
}

/// Select the next eligible pending batch for `task_id`, assigning a shared `batch_id` in one
/// transaction when none is already assigned. An already-assigned pending batch keeps its
/// exact membership and identity across crash recovery and retries.
pub fn assign_batch(
    conn: &mut Connection,
    task_id: &TaskId,
    now_ms: i64,
) -> Result<Option<InputBatch>, StoreError> {
    let tx = conn.transaction()?;
    let row = load_task(&tx, task_id)?;
    // A claimed non-interactive (Process) execution can never accept a Follow-up, so a
    // starting Process Task also drains straight to the definitive `failed` outcome.
    let process_starting = row.status == Some(TaskStatus::Starting)
        && row.executor_kind() == Some(ExecutorKind::Process);
    if !matches!(
        row.status,
        Some(TaskStatus::Running) | Some(TaskStatus::Idle)
    ) && !process_starting
    {
        return Ok(None);
    }
    let Some(worker_id) = row
        .claim
        .as_ref()
        .filter(|claim| claim.is_active())
        .map(|claim| claim.worker_id.clone())
    else {
        return Ok(None);
    };
    let Some(executor_kind) = row.executor_kind() else {
        return Ok(None);
    };
    let latest = crate::rounds::latest_number(&tx, task_id)?;
    let current_round = (latest > 0).then_some(latest);

    // Reuse an already-assigned pending batch identity, with its exact frozen membership.
    let existing: Option<String> = tx
        .query_row(
            "SELECT batch_id FROM task_inputs \
             WHERE task_id = ?1 AND status = 'pending' AND batch_id IS NOT NULL \
             ORDER BY created_at_ms ASC, id ASC LIMIT 1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(batch_id) = existing {
        let inputs = inputs_for_batch(&tx, task_id, &batch_id, true)?;
        if inputs.is_empty() {
            return Ok(None);
        }
        // Keep the guard fixed with the assigned batch so a retry payload is byte-identical
        // for the Worker's request-ID dedupe even if the Task advanced meanwhile.
        let frozen_round: Option<i64> = tx
            .query_row(
                "SELECT batch_round_number FROM task_inputs \
                 WHERE task_id = ?1 AND batch_id = ?2 AND status = 'pending' \
                 ORDER BY created_at_ms ASC, id ASC LIMIT 1",
                params![task_id.as_str(), batch_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let batch_round = frozen_round.and_then(|n| u32::try_from(n).ok());
        let message = combined(&inputs);
        tx.commit()?;
        return Ok(Some(InputBatch {
            task_id: task_id.clone(),
            batch_id,
            worker_id,
            executor_kind,
            current_round: batch_round,
            message,
            inputs,
        }));
    }

    // Select all eligible unassigned pending inputs, bounded by the combined message size.
    let mut stmt = tx.prepare(&format!(
        "SELECT {INPUT_COLUMNS} FROM task_inputs \
         WHERE task_id = ?1 AND status = 'pending' AND batch_id IS NULL \
           AND (after_round IS NULL OR after_round <= ?2) \
         ORDER BY created_at_ms ASC, id ASC"
    ))?;
    let rows = stmt.query_map(params![task_id.as_str(), i64::from(latest)], map_input)?;
    let mut selected: Vec<TaskInputView> = Vec::new();
    let mut encoded_len = 0usize;
    for row in rows {
        let view = row?;
        let rendered = combine_task_input_messages(&[TaskInputTextItem::from(&view)]);
        let next_len = encoded_len
            .saturating_add(rendered.len())
            .saturating_add(if selected.is_empty() { 0 } else { 7 });
        if !selected.is_empty() && next_len > MAX_TASK_INPUT_BATCH_BYTES {
            break;
        }
        encoded_len = next_len;
        selected.push(view);
    }
    drop(stmt);
    if selected.is_empty() {
        return Ok(None);
    }
    // The batch identity is the stable requestId of the first input in the batch. It is
    // shared by all rows, reused across recovery, and becomes the Worker Control requestId
    // and the Idle-started Round requestId, preserving single-input correlation.
    let batch_id = selected[0].request_id.clone();
    {
        let mut update = tx.prepare(
            "UPDATE task_inputs SET batch_id = ?1, batch_round_number = ?2, updated_at_ms = ?3 \
             WHERE task_id = ?4 AND id = ?5 AND status = 'pending' AND batch_id IS NULL",
        )?;
        let batch_round = (latest > 0).then_some(i64::from(latest));
        for input in &selected {
            update.execute(params![
                batch_id,
                batch_round,
                now_ms,
                task_id.as_str(),
                input.id
            ])?;
        }
    }
    for input in &mut selected {
        input.batch_id = Some(batch_id.clone());
        input.updated_at_ms = now_ms;
    }
    let message = combined(&selected);
    tx.commit()?;
    Ok(Some(InputBatch {
        task_id: task_id.clone(),
        batch_id,
        worker_id,
        executor_kind,
        current_round,
        message,
        inputs: selected,
    }))
}

fn combined(inputs: &[TaskInputView]) -> String {
    let items: Vec<TaskInputTextItem> = inputs.iter().map(TaskInputTextItem::from).collect();
    combine_task_input_messages(&items)
}

/// Mark a pending batch delivered and correlate it to its target Round. If that Round already
/// ended before correlation, the rows are settled directly.
pub fn mark_batch_delivered(
    conn: &mut Connection,
    task_id: &TaskId,
    batch_id: &str,
    target_round_number: Option<u32>,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    let inputs = inputs_for_batch(&tx, task_id, batch_id, true)?;
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    // Resolve the target Round from the sent guard or the Round that named this batch as its
    // opening request identity when the Worker did not report one.
    let target = match target_round_number {
        Some(number) => Some(number),
        None => tx
            .query_row(
                "SELECT number FROM task_rounds WHERE task_id = ?1 AND request_id = ?2 \
                 ORDER BY number DESC LIMIT 1",
                params![task_id.as_str(), batch_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .and_then(|n| u32::try_from(n).ok())
            .or_else(|| {
                crate::rounds::open_round(&tx, task_id)
                    .ok()
                    .flatten()
                    .map(|r| r.number)
            }),
    };
    let round_ended = match target {
        Some(number) => tx
            .query_row(
                "SELECT ended_at_ms FROM task_rounds WHERE task_id = ?1 AND number = ?2",
                params![task_id.as_str(), i64::from(number)],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .and_then(|ended| ended),
        None => None,
    };
    let status = if round_ended.is_some() {
        "settled"
    } else {
        "delivered"
    };
    tx.execute(
        "UPDATE task_inputs SET status = ?1, target_round_number = ?2, delivered_at_ms = ?3, \
         settled_at_ms = CASE WHEN ?1 = 'settled' THEN ?3 ELSE settled_at_ms END, \
         outcome_reason = NULL, updated_at_ms = ?3 \
         WHERE task_id = ?4 AND batch_id = ?5 AND status = 'pending'",
        params![
            status,
            target.map(i64::from),
            now_ms,
            task_id.as_str(),
            batch_id
        ],
    )?;
    let events = vec![input_event(task_id, None, Some(batch_id), status, now_ms)];
    tx.commit()?;
    Ok(events)
}

/// Mark every pending row in a batch failed with a stable reason token.
pub fn mark_batch_failed(
    conn: &mut Connection,
    task_id: &TaskId,
    batch_id: &str,
    reason: &str,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE task_inputs SET status = 'failed', outcome_reason = ?1, updated_at_ms = ?2 \
         WHERE task_id = ?3 AND batch_id = ?4 AND status = 'pending'",
        params![reason, now_ms, task_id.as_str(), batch_id],
    )?;
    let events = vec![input_event(task_id, None, Some(batch_id), "failed", now_ms)];
    tx.commit()?;
    Ok(events)
}

/// Mark every pending row in a batch uncertain. Uncertain rows are never replayed
/// automatically and require explicit Owner resolution.
pub fn mark_batch_uncertain(
    conn: &mut Connection,
    task_id: &TaskId,
    batch_id: &str,
    reason: &str,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE task_inputs SET status = 'uncertain', outcome_reason = ?1, updated_at_ms = ?2 \
         WHERE task_id = ?3 AND batch_id = ?4 AND status = 'pending'",
        params![reason, now_ms, task_id.as_str(), batch_id],
    )?;
    let events = vec![input_event(
        task_id,
        None,
        Some(batch_id),
        "uncertain",
        now_ms,
    )];
    tx.commit()?;
    Ok(events)
}

/// Mark a delivered input batch failed when the Worker reports its idle input was rejected
/// without opening the anticipated Round.
pub fn fail_delivered_by_request(
    conn: &Connection,
    task_id: &TaskId,
    request_id: &str,
    reason: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE task_inputs SET status = 'failed', outcome_reason = ?1, updated_at_ms = ?2 \
         WHERE task_id = ?3 AND batch_id = ?4 AND status IN ('pending','delivered')",
        params![reason, now_ms, task_id.as_str(), request_id],
    )?;
    Ok(())
}

/// Mark all still-pending inputs failed when a Task reaches a terminal state.
pub(crate) fn fail_pending_for_terminal(
    conn: &Connection,
    task_id: &TaskId,
    reason: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE task_inputs SET status = 'failed', outcome_reason = ?1, updated_at_ms = ?2 \
         WHERE task_id = ?3 AND status = 'pending'",
        params![reason, now_ms, task_id.as_str()],
    )?;
    Ok(())
}

/// Settle all delivered inputs whose target Round is `number` (called inside Round close).
pub(crate) fn settle_round_inputs(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
    now_ms: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE task_inputs SET status = 'settled', settled_at_ms = ?1, updated_at_ms = ?1, \
         outcome_reason = NULL \
         WHERE task_id = ?2 AND status = 'delivered' AND target_round_number = ?3",
        params![now_ms, task_id.as_str(), i64::from(number)],
    )?;
    Ok(())
}

/// Startup reconciliation: settle delivered rows whose target Round already ended and return
/// the target Tasks that still hold pending rows so the Hub can wake eligible runtimes.
pub fn reconcile_inputs(conn: &Connection, now_ms: i64) -> Result<Vec<TaskId>, StoreError> {
    conn.execute(
        "UPDATE task_inputs SET status = 'settled', settled_at_ms = ?1, updated_at_ms = ?1, \
         outcome_reason = NULL \
         WHERE status = 'delivered' AND target_round_number IS NOT NULL \
           AND EXISTS (SELECT 1 FROM task_rounds r \
                       WHERE r.task_id = task_inputs.task_id \
                         AND r.number = task_inputs.target_round_number \
                         AND r.ended_at_ms IS NOT NULL)",
        params![now_ms],
    )?;
    let mut stmt = conn.prepare(
        "SELECT DISTINCT task_id FROM task_inputs WHERE status = 'pending' ORDER BY task_id",
    )?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(TaskId::new(row?));
    }
    Ok(ids)
}

/// Pending-input target Tasks whose active claim belongs to `worker_id`.
pub fn pending_tasks_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
) -> Result<Vec<TaskId>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT i.task_id FROM task_inputs i \
         JOIN task_claims c ON c.task_id = i.task_id AND c.released_at_ms IS NULL \
         WHERE i.status = 'pending' AND c.worker_id = ?1 ORDER BY i.task_id",
    )?;
    let rows = stmt.query_map(params![worker_id.as_str()], |row| row.get::<_, String>(0))?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(TaskId::new(row?));
    }
    Ok(ids)
}
