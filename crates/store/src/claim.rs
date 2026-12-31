//! Worker claims: the atomic eligibility recheck and the single committed claim.
//!
//! The claim is one `task_claims` row, unique per Task and, while active, per
//! `(worker_id, slot_id)`. Committing it moves the Task `queued -> starting`. There is no
//! separate Delivery identity: a Task is claimed at most once, and the Slot range,
//! capabilities, and Executor kind are hard constraints.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    is_capability_name, ClaimNextRequest, ClaimTaskRequest, ClaimTaskResponse, ExecutorInventory,
    ExecutorKind, HubEventEnvelope, SlotId, TaskDefinition, TaskStatus, WorkerId, WorkerInventory,
    MAX_WORKER_CAPABILITIES,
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
    if request.capabilities.is_empty() {
        claim_with_inventory(conn, worker_id, request, None, now_ms)
    } else {
        claim_task_with_capabilities(conn, worker_id, request, now_ms)
    }
}

/// Claim one Task with an optional claim-time inventory override (used by pull Workers that
/// have not reported a `worker.hello` inventory).
fn claim_with_inventory(
    conn: &mut Connection,
    worker_id: &WorkerId,
    request: &ClaimTaskRequest,
    inventory_override: Option<&WorkerInventory>,
    now_ms: i64,
) -> Result<(ClaimTaskResponse, Option<HubEventEnvelope>), StoreError> {
    let tx = conn.transaction()?;
    let worker = crate::access::require_active_worker(&tx, worker_id)?;
    // Refuse an unapproved Worker before loading the Task so a pending Worker cannot probe
    // Task existence through a different error for an existing Task.
    if worker.approval != protocol::WorkerApprovalStatus::Approved {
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
        // A lost claim acknowledgement is recovered by replaying the same unreleased claim
        // to its owning Worker and Slot, regardless of later Task status changes (including
        // cancellation or terminal failure) until Finish releases it. Another Worker or Slot
        // still sees AlreadyClaimed.
        let replay =
            claim.is_active() && claim.worker_id == *worker_id && claim.slot_id == request.slot_id;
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
    // Draining refuses only new Tasks; an already committed claim was replayed above.
    if !worker.may_claim() {
        return Err(StoreError::InvalidTransition);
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
    if row.status != TaskStatus::Queued || !are_dependencies_satisfied(&tx, &request.task_id)? {
        return Err(StoreError::InvalidTransition);
    }
    let stored_inventory;
    let inventory = match inventory_override {
        Some(inventory) => inventory,
        None => {
            let mut inventory = worker.inventory()?.ok_or(StoreError::InvalidTransition)?;
            if !request.capabilities.is_empty() {
                validate_claim_capabilities(&request.capabilities)?;
                inventory.capabilities = request.capabilities.clone();
            }
            stored_inventory = inventory;
            &stored_inventory
        }
    };
    let definition = row.claim_definition(&tx)?;
    let executor_kind = resolve_executor_kind(request, &definition, inventory)
        .ok_or(StoreError::InvalidTransition)?;
    // Slot range, capability fit, and Executor kind are conflicts with the Task's current
    // eligibility, not malformed input, so the Hub reports `409 InvalidTransition`.
    if !slot_in_range(&request.slot_id, inventory)
        || !definition.is_supported_by(inventory)
        || !inventory.has_executor(executor_kind)
    {
        return Err(StoreError::InvalidTransition);
    }
    // A busy Slot is a distinct conflict so the Worker can avoid this Slot and try another.
    if slot_busy(&tx, worker_id, &request.slot_id, &request.task_id)? {
        return Err(StoreError::SlotOccupied);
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

fn validate_claim_capabilities(capabilities: &[String]) -> Result<(), StoreError> {
    if capabilities.len() > MAX_WORKER_CAPABILITIES {
        return Err(StoreError::invalid(format!(
            "capabilities may list at most {MAX_WORKER_CAPABILITIES} names"
        )));
    }
    if let Some(invalid) = capabilities.iter().find(|name| !is_capability_name(name)) {
        return Err(StoreError::invalid(format!(
            "capability name {invalid:?} is not a valid capability name"
        )));
    }
    Ok(())
}

fn default_pull_slot() -> SlotId {
    SlotId::new("slot-1")
}

/// Effective inventory for a pull Worker claim. A Worker with no reported inventory gets a
/// claim-time inventory bounded by the requested Slot; a stored inventory may have its
/// capabilities narrowed or replaced by explicit claim-time capabilities.
fn effective_inventory(
    stored: Option<WorkerInventory>,
    slot_id: &SlotId,
    capabilities: &[String],
    executor_kind: Option<ExecutorKind>,
    synthesize: bool,
) -> Result<WorkerInventory, StoreError> {
    validate_claim_capabilities(capabilities)?;
    let slot_index = slot_id
        .index()
        .ok_or_else(|| StoreError::invalid("slotId must be slot-1 through slot-256"))?;
    match stored {
        Some(mut inventory) => {
            if !capabilities.is_empty() {
                inventory.capabilities = capabilities.to_vec();
            }
            Ok(inventory)
        }
        None if synthesize => Ok(WorkerInventory {
            slots: slot_index,
            capabilities: capabilities.to_vec(),
            executors: vec![ExecutorInventory::from(
                executor_kind.unwrap_or(ExecutorKind::Claude),
            )],
            os_family: None,
        }),
        None => Err(StoreError::InvalidTransition),
    }
}

/// Claim one explicit Task for a pull Worker, synthesizing an inventory when none was
/// reported and applying explicit claim-time capabilities.
pub fn claim_task_with_capabilities(
    conn: &mut Connection,
    worker_id: &WorkerId,
    request: &ClaimTaskRequest,
    now_ms: i64,
) -> Result<(ClaimTaskResponse, Option<HubEventEnvelope>), StoreError> {
    let worker = crate::access::require_active_worker(conn, worker_id)?;
    let inventory = effective_inventory(
        worker.inventory()?,
        &request.slot_id,
        &request.capabilities,
        request.executor_kind,
        true,
    )?;
    claim_with_inventory(conn, worker_id, request, Some(&inventory), now_ms)
}

fn owned_claim_task_id(
    conn: &Connection,
    worker_id: &WorkerId,
    slot_id: &SlotId,
) -> Result<Option<protocol::TaskId>, StoreError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT c.task_id FROM task_claims c \
             WHERE c.worker_id = ?1 AND c.slot_id = ?2 AND c.released_at_ms IS NULL \
             ORDER BY c.claimed_at_ms ASC LIMIT 1",
            params![worker_id.as_str(), slot_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|raw| crate::error::stored_id("tasks.id", raw).map_err(StoreError::from))
        .transpose()
}

/// Atomically claim the highest-priority eligible queued Task for this Worker.
///
/// Returns `Ok(None)` when no eligible Task is available. If this Worker's Slot already
/// holds an active claimed Task (for example after a lost claim-next acknowledgement), that
/// claim is returned unchanged instead of claiming a second Task.
pub fn claim_next(
    conn: &mut Connection,
    worker_id: &WorkerId,
    request: &ClaimNextRequest,
    now_ms: i64,
    mut on_refusal: impl FnMut(&protocol::TaskId, usize, usize),
) -> Result<Option<(ClaimTaskResponse, Option<HubEventEnvelope>)>, StoreError> {
    let worker = crate::access::require_active_worker(conn, worker_id)?;
    if worker.approval != protocol::WorkerApprovalStatus::Approved {
        return Err(StoreError::InvalidTransition);
    }
    let slot_id = request.slot_id.clone().unwrap_or_else(default_pull_slot);
    // A committed claim occupying this Slot is replayed even while draining, before
    // inventory/slot revalidation or after the Task became terminal, until Finish releases it.
    if let Some(task_id) = owned_claim_task_id(conn, worker_id, &slot_id)? {
        let replay = ClaimTaskRequest {
            task_id,
            slot_id,
            executor_kind: request.executor_kind,
            capabilities: request.capabilities.clone(),
        };
        return claim_with_inventory(conn, worker_id, &replay, None, now_ms).map(Some);
    }
    let mut inventory = effective_inventory(
        worker.inventory()?,
        &slot_id,
        &request.capabilities,
        request.executor_kind,
        true,
    )?;
    if !slot_in_range(&slot_id, &inventory) {
        return Err(StoreError::InvalidTransition);
    }
    if !worker.may_claim() {
        return Err(StoreError::InvalidTransition);
    }
    // The scan limits matches, not rows. A different configured Executor must not
    // fill that limit with Tasks the requested kind cannot run (e.g. manual on Process).
    if let Some(kind) = request.executor_kind {
        inventory.executors.retain(|executor| executor.kind == kind);
        if inventory.executors.is_empty() {
            return Ok(None);
        }
    }
    let mut after = None;
    let mut first_refusal = None;
    loop {
        let page = crate::reads::claimable_for_worker_row(
            conn,
            &worker,
            Some(&inventory),
            after.as_ref(),
            256,
        )?;
        for task_id in page.tasks {
            let candidate = ClaimTaskRequest {
                task_id,
                slot_id: slot_id.clone(),
                executor_kind: request.executor_kind,
                capabilities: request.capabilities.clone(),
            };
            match claim_with_inventory(conn, worker_id, &candidate, Some(&inventory), now_ms) {
                Ok(result) => return Ok(Some(result)),
                Err(error @ StoreError::ContextSnapshotTooLarge { size, limit }) => {
                    on_refusal(&candidate.task_id, size, limit);
                    first_refusal.get_or_insert(error);
                }
                Err(
                    StoreError::InvalidTransition
                    | StoreError::AlreadyClaimed
                    | StoreError::SlotOccupied
                    | StoreError::NotFound
                    | StoreError::SpaceAccessDenied,
                ) => continue,
                Err(error) => return Err(error),
            }
        }
        let Some(next) = page.next else {
            return first_refusal.map_or(Ok(None), Err);
        };
        after = Some(next);
    }
}
