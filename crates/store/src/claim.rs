//! Worker claims: the atomic eligibility recheck and the single committed claim.
//!
//! A claim writes the Worker, Slot, Executor kind, and stamp onto the `queued` Task and
//! moves it to `dispatched`. There is no separate Delivery identity: a Task is claimed at
//! most once, and the Slot range, capabilities, and Executor kind are hard constraints.

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    ClaimTaskRequest, ClaimTaskResponse, ExecutorKind, HubEventEnvelope, SlotId, TaskDefinition,
    TaskId, TaskRouting, TaskStatus, WorkerId, WorkerInventory,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::load_task;
use crate::tasks::{are_dependencies_satisfied, status_str, EVENT_TASK_DISPATCHED};
use crate::workers::load_worker;

/// Whether a Worker with this inventory supports the Task's hard routing constraints.
///
/// Only `requiredCapabilities` is hard: every name must be reported. The soft
/// `preferredExecutorKind` never blocks a claim; it only picks the Executor when the
/// Worker reports that kind. The Hub never rejects a report for an unknown capability name.
pub fn supports(routing: &TaskRouting, inventory: &WorkerInventory) -> bool {
    routing
        .required_capabilities
        .iter()
        .all(|required| inventory.capabilities.contains(required))
}

/// Resolve the Executor kind a claim runs: the request's kind, else the Task's soft
/// preference when the Worker reports it, else the Worker's first configured kind.
fn resolve_executor_kind(
    request: &ClaimTaskRequest,
    definition: &TaskDefinition,
    inventory: &WorkerInventory,
) -> Option<ExecutorKind> {
    request
        .executor_kind
        .or_else(|| {
            definition
                .routing
                .preferred_executor_kind
                .filter(|kind| inventory.executor_kinds.contains(kind))
        })
        .or_else(|| inventory.executor_kinds.first().copied())
}

/// Whether `slot_id` names one of the Worker's latest reported `slot-1` … `slot-N`.
fn slot_in_range(slot_id: &SlotId, inventory: &WorkerInventory) -> bool {
    slot_id
        .index()
        .is_some_and(|index| index <= inventory.slots)
}

/// Commit one claim: the Hub rechecks readiness, approval, Slot range, capability and
/// Executor-kind fit, and claim uniqueness, then records the claim on the Task itself.
///
/// A competing claim for the same Task loses the transaction (`AlreadyClaimed`), so
/// exactly one winner commits. The winning Worker replaying its claim after losing the
/// acknowledgement receives the already committed Task again instead of a second claim.
pub fn claim_task(
    conn: &mut Connection,
    worker_id: &WorkerId,
    request: &ClaimTaskRequest,
    now_ms: i64,
) -> Result<(ClaimTaskResponse, Option<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    let worker = load_worker(&tx, worker_id)?;
    if worker.revoked {
        return Err(StoreError::Unauthorized);
    }
    let row = load_task(&tx, &request.task_id)?;
    if let Some(claimed_worker_id) = &row.claimed_worker_id {
        // A lost claim acknowledgement is recovered by replaying the same claim: the
        // owning Worker gets its committed Task back rather than a second claim.
        let replay = row.status == TaskStatus::Dispatched
            && claimed_worker_id == worker_id
            && row.slot_id.as_ref() == Some(&request.slot_id);
        if replay {
            let task = crate::tasks::build_record(&tx, &row)?;
            let prompt = claimed_workspace_prompt(&tx, &request.task_id)?;
            return Ok((
                ClaimTaskResponse {
                    task,
                    workspace_prompt: prompt,
                },
                None,
            ));
        }
        return Err(StoreError::AlreadyClaimed);
    }
    if !worker.may_claim() {
        return Err(StoreError::InvalidTransition);
    }
    if row.status != TaskStatus::Queued || !are_dependencies_satisfied(&tx, &request.task_id)? {
        return Err(StoreError::InvalidTransition);
    }
    let inventory = worker.inventory()?.ok_or(StoreError::InvalidTransition)?;
    let definition = row.definition()?;
    let executor_kind = resolve_executor_kind(request, &definition, &inventory)
        .ok_or(StoreError::InvalidTransition)?;
    // Slot range, capability fit, and Executor kind are conflicts with the Task's current
    // eligibility, not malformed input, so the Hub reports `409 InvalidTransition`.
    if !slot_in_range(&request.slot_id, &inventory)
        || !supports(&definition.routing, &inventory)
        || !inventory.executor_kinds.contains(&executor_kind)
    {
        return Err(StoreError::InvalidTransition);
    }
    let prompt = crate::workspace::workspace_prompt(&tx, &definition.workspace_id)?;
    tx.execute(
        "UPDATE tasks SET status = ?1, claimed_worker_id = ?2, slot_id = ?3, \
         executor_kind = ?4, claimed_at_ms = ?5, claimed_workspace_prompt = ?6, \
         updated_at_ms = ?5 WHERE id = ?7",
        params![
            status_str(TaskStatus::Dispatched),
            worker_id.as_str(),
            request.slot_id.as_str(),
            executor_kind.as_str(),
            now_ms,
            prompt.as_deref(),
            request.task_id.as_str()
        ],
    )?;
    let event = insert_event(
        &tx,
        EVENT_TASK_DISPATCHED,
        &serde_json::json!({
            "taskId": request.task_id.as_str(),
            "workerId": worker_id.as_str(),
            "slotId": request.slot_id.as_str(),
            "executorKind": executor_kind.as_str(),
            "status": status_str(TaskStatus::Dispatched),
        }),
        now_ms,
    )?;
    let task = crate::tasks::build_record(&tx, &load_task(&tx, &request.task_id)?)?;
    tx.commit()?;
    Ok((
        ClaimTaskResponse {
            task,
            workspace_prompt: prompt,
        },
        Some(event),
    ))
}

/// The Workspace prompt captured by the first committed claim, returned on replay.
///
/// It is a private claim artifact: Task reads, lists, and the Snapshot never select it.
fn claimed_workspace_prompt(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<String>, StoreError> {
    conn.query_row(
        "SELECT claimed_workspace_prompt FROM tasks WHERE id = ?1",
        params![task_id.as_str()],
        |row| row.get(0),
    )
    .optional()?
    .ok_or(StoreError::NotFound)
}
