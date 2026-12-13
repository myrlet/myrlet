//! Draft creation and the release transaction shared by both trigger paths.
//!
//! A `draft` captures reusable work without authorizing execution. It is created, edited,
//! read, and cancelled through the ordinary Task rules, but nothing claims it and no Worker
//! or satisfied dependency releases it. An authorized manual trigger, or the Hub's scheduled
//! release reusing this routine, moves it to `held`/`queued` by the normal readiness rule;
//! when the draft has `repeat` set, one successor draft is created in the same transaction.
//!
//! The exact field-copy rules are owned by
//! `docs/architecture/task-model.md#draft-capture-trigger-and-repeat`.

use std::collections::HashSet;

use rusqlite::Connection;

use protocol::{
    HubEventEnvelope, TaskDefinition, TaskId, TaskReceipt, TaskStatus, TriggerTaskRequest,
    TriggerTaskResponse,
};

use super::scheduling::clear_task_schedule;
use super::{created_event, insert_new_task, task_status_events};
use crate::access::Coordinator;
use crate::capability::validate_required_capabilities as validate_capabilities;
use crate::error::StoreError;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::{load_task, TaskRow};
use crate::tasks::{
    allocate_task_id, insert_task_with_status, require_authority, transition_task,
    validate_definition, validate_draft_definition, NewTask,
};
use crate::{TaskMutation, TriggerOutcome};

const OP_CREATE: &str = "tasks.draft";
const OP_TRIGGER: &str = "tasks.trigger";

/// A title suffices for manual capture. A schedule requires a complete definition.
pub fn create_draft(
    conn: &mut Connection,
    idempotency_key: &str,
    def: &TaskDefinition,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    validate_draft_definition(def)?;
    if def.trigger_at_ms.is_some() && credential.owner().is_none() {
        return Err(StoreError::ScheduleOwnerRequired);
    }
    let digest = digest_request(def)?;
    let tx = conn.transaction()?;
    credential.authenticate(&tx)?;
    let owner_worker_id = credential.owner();
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, owner_worker_id, idempotency_key),
        &digest,
    )? {
        let record: TaskReceipt = serde_json::from_str(&hit.response_json)?;
        return Ok((record, Vec::new(), true));
    }
    let row = insert_new_task(&tx, def, credential, TaskStatus::Draft, now_ms)?;
    let events = vec![created_event(&row, now_ms)];
    let record = row.receipt();
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, owner_worker_id, idempotency_key),
        &digest,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, events, false))
}

/// Explicitly release one `draft` Task under its existing ID.
///
/// The transaction validates the complete executable definition, applies the ordinary
/// dependency-readiness rule (`queued` or `held`), and, for a repeat draft, inserts exactly
/// one successor draft. Any failure rolls the whole transaction back, leaving the original
/// `draft` and creating no extra Task.
pub fn trigger_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &TriggerTaskRequest,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<TriggerOutcome, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    credential.authenticate(&tx)?;
    let caller = credential.owner();
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_TRIGGER, caller, idempotency_key),
        &digest,
    )? {
        let response: TriggerTaskResponse = serde_json::from_str(&hit.response_json)?;
        return Ok((response, Vec::new(), true));
    }
    require_authority(&tx, task_id, credential)?;
    let row = load_task(&tx, task_id)?;
    // Terminal and already released Tasks cannot be triggered again. The single writer
    // makes a concurrent distinct trigger lose here after the winner commits.
    if row.status != Some(TaskStatus::Draft) {
        return Err(StoreError::InvalidTransition);
    }
    let successor = prepare_release(&tx, &row, now_ms)?;
    let (response, events) = release_draft(&tx, &row, successor, now_ms)?;
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_TRIGGER, caller, idempotency_key),
        &digest,
        &serde_json::to_string(&response)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((response, events, false))
}

/// Validate everything before the first write. The scheduled path may safely disarm on
/// InvalidInput here. Any error during the subsequent release must roll back instead.
pub(super) fn prepare_release(
    tx: &rusqlite::Transaction<'_>,
    row: &TaskRow,
    now_ms: i64,
) -> Result<Option<TaskDefinition>, StoreError> {
    let mut definition = row.claim_definition(tx)?;
    definition
        .validate_schedule()
        .map_err(|e| StoreError::invalid(e.to_string()))?;
    let at = definition.trigger_at_ms.take();
    let interval = definition.repeat_every_seconds.take();
    validate_definition(&definition)?;
    validate_capabilities(tx, &definition)?;
    crate::space::require_space(tx, &definition)?;
    if !definition.repeat {
        return Ok(None);
    }

    // Move the original definition into the successor. The bundle-local reference and
    // consumed occurrence never follow it. Advance from the planned instant even if early.
    definition.client_ref = None;
    if let (Some(at), Some(seconds)) = (at, interval) {
        // validate_schedule proved a positive interval and nonnegative instant.
        let period = seconds * 1_000;
        let floor = now_ms.max(at);
        let delta = period - (floor - at) % period;
        let next = floor
            .checked_add(delta)
            .ok_or_else(|| StoreError::invalid("repeat instant overflow"))?;
        definition.trigger_at_ms = Some(next);
        definition.repeat_every_seconds = Some(seconds);
        definition
            .validate_schedule()
            .map_err(|e| StoreError::invalid(e.to_string()))?;
    }
    Ok(Some(definition))
}

pub(super) fn release_draft(
    tx: &rusqlite::Transaction<'_>,
    row: &TaskRow,
    successor: Option<TaskDefinition>,
    now_ms: i64,
) -> Result<(TriggerTaskResponse, Vec<HubEventEnvelope>), StoreError> {
    let status = crate::tasks::released_status(tx, &row.id)?;
    transition_task(tx, row, status, now_ms)?;
    if row.trigger_at_ms.is_some() {
        clear_task_schedule(tx, &row.id, now_ms)?;
    }
    let mut events = task_status_events(&row.id, Some(status), now_ms);
    let next_draft_id = successor
        .map(|definition| create_successor_draft(tx, row, &definition, now_ms, &mut events))
        .transpose()?;
    Ok((
        TriggerTaskResponse {
            task_id: row.id.clone(),
            status,
            next_draft_id,
        },
        events,
    ))
}

fn create_successor_draft(
    tx: &rusqlite::Transaction<'_>,
    released: &TaskRow,
    successor: &TaskDefinition,
    now_ms: i64,
    events: &mut Vec<HubEventEnvelope>,
) -> Result<TaskId, StoreError> {
    let successor_id = allocate_task_id(tx, &mut HashSet::new())?;
    // A root Task is its own tree root; a successor of a root is a new root, so it cannot
    // inherit the released Task's ID. A child successor stays in the released Task's tree.
    let (root_task_id, depth) = if released.parent_task_id.is_none() {
        (successor_id.clone(), 1)
    } else {
        (released.root_task_id.clone(), released.depth)
    };
    insert_task_with_status(
        tx,
        &NewTask {
            id: &successor_id,
            root_task_id: &root_task_id,
            depth,
            owner_worker_id: released.owner_worker_id.as_ref(),
        },
        successor,
        TaskStatus::Draft,
        now_ms,
    )?;
    let row = load_task(tx, &successor_id)?;
    events.push(created_event(&row, now_ms));
    Ok(successor_id)
}
