//! Worker claims: the atomic eligibility recheck and the single committed claim.
//!
//! A claim writes the Worker, Slot, Executor kind, and stamp onto the `queued` Task and
//! moves it to `dispatched`. There is no separate Delivery identity: a Task is claimed at
//! most once, and the Slot range, capabilities, and Executor kind are hard constraints.

use rusqlite::{params, Connection};

use myrlet_protocol::{
    AuthorizedSessionReuse, ClaimTaskRequest, ClaimTaskResponse, ExecutorKind, HubEventEnvelope,
    SlotId, TaskDefinition, TaskRouting, TaskStatus, WorkerId, WorkerInventory,
};

use crate::context::{load_claimed_context, resolve_context_snapshot};
use crate::error::StoreError;
use crate::events::insert_event;
use crate::session_reuse::resolve_authorized_session;
use crate::task_row::load_task;
use crate::tasks::{are_dependencies_satisfied, EVENT_TASK_DISPATCHED};
use crate::workers::load_worker;

/// Whether a Worker with this inventory supports the Task's hard routing constraints.
///
/// Only `requiredCapabilities` is hard: every name must be reported. The soft
/// `preferredExecutorKind` never blocks a claim; it only picks the Executor when the
/// Worker reports that kind. The Hub never rejects a report for an unknown capability name.
pub fn supports(routing: &TaskRouting, inventory: &WorkerInventory) -> bool {
    routing.is_supported_by(inventory)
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
                .filter(|kind| inventory.has_executor(*kind))
        })
        .or_else(|| inventory.default_executor_kind())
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
/// acknowledgement receives the already committed Task and immutable context again instead
/// of a second claim.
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
        // owning Worker gets its committed Task and byte-identical context back.
        let replay = row.status == TaskStatus::Dispatched
            && claimed_worker_id == worker_id
            && row.slot_id.as_ref() == Some(&request.slot_id);
        if replay {
            let task = crate::tasks::build_record(&tx, &row)?;
            let context = load_claimed_context(&tx, &request.task_id)?;
            // Recompute the same authorization from committed rows so a replayed claim
            // answers identically without persisting a separate decision.
            let definition = row.definition()?;
            let executor_kind = row.executor_kind.ok_or(StoreError::InvalidTransition)?;
            let session_reuse = resolve_authorized_session(
                &tx,
                &row.id,
                &definition,
                row.owner_worker_id.as_ref(),
                worker_id,
                executor_kind,
            )?
            .map(|source| AuthorizedSessionReuse {
                session_id: source.session_id,
                session_source_task_id: source.session_source_task_id,
            });
            return Ok((
                ClaimTaskResponse {
                    task,
                    context,
                    session_reuse,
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
        || !inventory.has_executor(executor_kind)
    {
        return Err(StoreError::InvalidTransition);
    }
    // Resolve and size-check the complete snapshot before writing any claim field. A
    // too-large snapshot leaves the Task queued and unclaimed.
    let context = resolve_context_snapshot(&tx, &definition.space_id, worker_id, &definition)?;
    let context_json = serde_json::to_string(&context)?;
    tx.execute(
        "UPDATE tasks SET status = ?1, claimed_worker_id = ?2, slot_id = ?3, \
         executor_kind = ?4, claimed_at_ms = ?5, claimed_context_json = ?6, \
         updated_at_ms = ?5 WHERE id = ?7",
        params![
            TaskStatus::Dispatched.as_str(),
            worker_id.as_str(),
            request.slot_id.as_str(),
            executor_kind.as_str(),
            now_ms,
            context_json,
            request.task_id.as_str()
        ],
    )?;
    // A replayed claim recomputes this same authorization from the committed rows, so it
    // never depends on when the decision was first made beyond the stored run records.
    let session_reuse = resolve_authorized_session(
        &tx,
        &row.id,
        &definition,
        row.owner_worker_id.as_ref(),
        worker_id,
        executor_kind,
    )?
    .map(|source| AuthorizedSessionReuse {
        session_id: source.session_id,
        session_source_task_id: source.session_source_task_id,
    });
    let event = insert_event(
        &tx,
        EVENT_TASK_DISPATCHED,
        &serde_json::json!({
            "taskId": request.task_id.as_str(),
            "workerId": worker_id.as_str(),
            "slotId": request.slot_id.as_str(),
            "executorKind": executor_kind.as_str(),
            "status": TaskStatus::Dispatched.as_str(),
        }),
        now_ms,
    )?;
    let task = crate::tasks::build_record(&tx, &load_task(&tx, &request.task_id)?)?;
    tx.commit()?;
    Ok((
        ClaimTaskResponse {
            task,
            context,
            session_reuse,
        },
        Some(event),
    ))
}
