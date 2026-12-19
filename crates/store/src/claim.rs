//! Worker claims: the atomic eligibility recheck and the single committed claim.
//!
//! The claim is one `task_claims` row, unique per Task and, while active, per
//! `(worker_id, slot_id)`. Committing it moves the Task `queued -> starting`. There is no
//! separate Delivery identity: a Task is claimed at most once, and the Slot range,
//! capabilities, and Executor kind are hard constraints.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    ClaimTaskRequest, ClaimTaskResponse, ExecutorKind, HubEventEnvelope, SlotId, TaskDefinition,
    TaskStatus, WorkerId, WorkerInventory,
};

use crate::context::{load_claimed_context, resolve_context_snapshot};
use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::load_task;
use crate::tasks::{are_dependencies_satisfied, EVENT_TASK_LIFECYCLE};

/// Resolve the Executor kind a claim runs: the requested kind (when compatible), else the
/// Task's soft preference among compatible kinds, else the Worker's first compatible kind.
///
/// Compatibility is applied before every preference decision, so a `manual` Task can never
/// resolve to the plain `process` executor merely because the preference or inventory order
/// names it first.
fn resolve_executor_kind(
    request: &ClaimTaskRequest,
    definition: &TaskDefinition,
    inventory: &WorkerInventory,
) -> Option<ExecutorKind> {
    let policy = definition.execution.completion_policy;
    if let Some(kind) = request.executor_kind {
        return policy.supports_executor(kind).then_some(kind);
    }
    if let Some(kind) = definition
        .routing
        .preferred_executor_name
        .as_deref()
        .and_then(|name| inventory.named_acp_executor(name))
        .filter(|kind| policy.supports_executor(*kind))
    {
        return Some(kind);
    }
    definition
        .routing
        .preferred_executor_kind
        .filter(|kind| policy.supports_executor(*kind) && inventory.has_executor(*kind))
        .or_else(|| policy.compatible_kinds(inventory).next())
}

/// Whether `slot_id` names one of the Worker's latest reported `slot-1` … `slot-N`.
fn slot_in_range(slot_id: &SlotId, inventory: &WorkerInventory) -> bool {
    slot_id
        .index()
        .is_some_and(|index| index <= inventory.slots)
}

/// Whether another Task holds an active claim on `(worker_id, slot_id)`.
fn slot_busy(
    conn: &Connection,
    worker_id: &WorkerId,
    slot_id: &SlotId,
    task_id: &protocol::TaskId,
) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM task_claims WHERE worker_id = ?1 AND slot_id = ?2 \
             AND released_at_ms IS NULL AND task_id != ?3)",
            params![worker_id.as_str(), slot_id.as_str(), task_id.as_str()],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// Commit one claim: the Hub rechecks readiness, approval, Slot range, capability and
/// Executor-kind fit, Slot exclusivity, and claim uniqueness, then records the claim.
///
/// A competing claim for the same Task loses the transaction (`AlreadyClaimed`), so exactly
/// one winner commits. A busy Slot is a conflict too: one Slot runs one Task. The winning
/// Worker replaying its claim after losing the acknowledgement receives the already
/// committed Task and immutable context again instead of a second claim.
pub fn claim_task(
    conn: &mut Connection,
    worker_id: &WorkerId,
    request: &ClaimTaskRequest,
    now_ms: i64,
) -> Result<(ClaimTaskResponse, Option<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    let worker = crate::access::require_active_worker(&tx, worker_id)?;
    // Refuse an unapproved Worker before loading the Task so a pending Worker cannot probe
    // Task existence through a different error for an existing Task.
    if !worker.may_claim() {
        return Err(StoreError::InvalidTransition);
    }
    let row = load_task(&tx, &request.task_id)?;
    // A Task outside the Worker's read visibility is concealed as missing, including one
    // already claimed by another Worker. The Worker's own retained claim stays readable so
    // replay remains recoverable after a grant revocation.
    if !crate::scoped::can_read_task(&tx, worker_id, &request.task_id)? {
        return Err(StoreError::NotFound);
    }
    if let Some(claim) = &row.claim {
        // A lost claim acknowledgement is recovered by replaying the same claim: the
        // owning Worker gets its committed Task and byte-identical context back. An active
        // retained claim only replays while the Task is still in its claimed lifecycle;
        // once cancelled or finished, a repeat is no longer the same claim.
        let replay = claim.is_active()
            && claim.worker_id == *worker_id
            && claim.slot_id == request.slot_id
            && row.status.is_some_and(|status| status.is_claimed());
        if replay {
            let task = row.claim_definition(&tx)?;
            let context = load_claimed_context(&tx, &request.task_id)?;
            return Ok((
                ClaimTaskResponse {
                    task_id: row.id,
                    slot_id: request.slot_id.clone(),
                    executor_kind: claim.executor_kind,
                    task,
                    context,
                },
                None,
            ));
        }
        return Err(StoreError::AlreadyClaimed);
    }
    // Execution requires the Space `collaborate` grant even when capabilities match. A
    // claim replay above stays recoverable after a grant is revoked so the claim is never
    // stranded.
    if !crate::grants::has_access(
        &tx,
        worker_id,
        &row.space_id,
        protocol::SpaceAccessLevel::Collaborate,
    )? {
        return Err(StoreError::SpaceAccessDenied);
    }
    if row.status != Some(TaskStatus::Queued) || !are_dependencies_satisfied(&tx, &request.task_id)?
    {
        return Err(StoreError::InvalidTransition);
    }
    let inventory = worker.inventory()?.ok_or(StoreError::InvalidTransition)?;
    let definition = row.claim_definition(&tx)?;
    let executor_kind = resolve_executor_kind(request, &definition, &inventory)
        .ok_or(StoreError::InvalidTransition)?;
    // Slot range, capability fit, Executor kind, and Slot exclusivity are conflicts with the
    // Task's current eligibility, not malformed input, so the Hub reports `409`.
    if !slot_in_range(&request.slot_id, &inventory)
        || !definition.is_supported_by(&inventory)
        || !inventory.has_executor(executor_kind)
        || slot_busy(&tx, worker_id, &request.slot_id, &request.task_id)?
    {
        return Err(StoreError::InvalidTransition);
    }
    // Resolve and size-check the complete snapshot before writing any claim field. A
    // too-large snapshot leaves the Task queued and unclaimed.
    let context = resolve_context_snapshot(&tx, &definition.space_id, worker_id, &definition)?;
    let context_json = serde_json::to_string(&context)?;
    tx.execute(
        "INSERT INTO task_claims (task_id, worker_id, slot_id, executor_kind, claimed_at_ms, \
         claimed_context_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            request.task_id.as_str(),
            worker_id.as_str(),
            request.slot_id.as_str(),
            executor_kind.as_str(),
            now_ms,
            context_json
        ],
    )?;
    crate::tasks::transition_task(&tx, &row, TaskStatus::Starting, now_ms)?;
    let event = invalidation(
        EVENT_TASK_LIFECYCLE,
        serde_json::json!({
            "taskId": request.task_id.as_str(),
            "workerId": worker_id.as_str(),
            "slotId": request.slot_id.as_str(),
            "executorKind": executor_kind.as_str(),
            "status": TaskStatus::Starting.as_str(),
        }),
        now_ms,
    );
    tx.commit()?;
    Ok((
        ClaimTaskResponse {
            task_id: row.id,
            slot_id: request.slot_id.clone(),
            executor_kind,
            task: definition,
            context,
        },
        Some(event),
    ))
}
