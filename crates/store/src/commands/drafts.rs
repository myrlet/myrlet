//! Draft creation and the explicit manual trigger.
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
use crate::task_row::load_task;
use crate::tasks::{
    allocate_task_id, insert_task_with_status, require_authority, transition_task,
    validate_definition, validate_draft_definition, NewTask,
};
use crate::{TaskMutation, TriggerOutcome};

const OP_CREATE: &str = "tasks.draft";
const OP_TRIGGER: &str = "tasks.trigger";

/// Persist one Task as `draft`. A title suffices; the executable definition is required only
/// when the Task is manually triggered.
///
/// Draft creation uses the same coordinator authentication, tree placement, source link,
/// capability, Space, and ownership rules as submission; it just never authorizes execution.
pub fn create_draft(
    conn: &mut Connection,
    idempotency_key: &str,
    def: &TaskDefinition,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    validate_draft_definition(def)?;
    // A schedule is armed only by the draft's direct owner, so an Admin-created ownerless
    // draft cannot arrive armed; it needs Owner takeover and an explicit edit.
    let armed = def
        .validate_schedule()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    if armed && credential.owner().is_none() {
        return Err(StoreError::invalid(
            "an Admin-created draft is ownerless and cannot be armed; take ownership first",
        ));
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
    let stored = row.claim_definition(&tx)?;
    // A manual trigger keeps ordinary write authority for Admin and ancestor owners, even
    // when the draft still carries a standing grant armed by its direct owner: triggering
    // does not grant a schedule. Only create and edit reserve arming to that owner.
    let release = match prepare_release(&tx, &row, &stored, now_ms)? {
        Ok(release) => release,
        Err(error) => return Err(error),
    };
    let mut events = Vec::new();
    let (status, next_draft_id) = release_draft(&tx, &row, &release, now_ms, &mut events)?;
    let response = TriggerTaskResponse {
        task_id: task_id.clone(),
        status,
        next_draft_id,
    };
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

/// One release prepared inside the transaction: the stored definition for the successor
/// copy rules, the complete executable definition with its schedule removed, the committed
/// status, and the successor's next armed occurrence.
pub(crate) struct Release {
    source: TaskDefinition,
    executable: TaskDefinition,
    status: TaskStatus,
    successor_at: Option<i64>,
}

/// Prepare one release exactly once. The stored schedule is stripped from a local copy so
/// the full executable validator (which rejects any schedule) sees a plain definition.
///
/// The outer error is a storage failure and must roll back. The inner error is a blocking
/// definition problem: the manual trigger reports it, while the scheduled release disarms.
/// No write happens here.
pub(crate) fn prepare_release(
    tx: &rusqlite::Transaction<'_>,
    row: &crate::task_row::TaskRow,
    stored: &TaskDefinition,
    now_ms: i64,
) -> Result<Result<Release, StoreError>, StoreError> {
    if let Err(source) = stored.validate_schedule() {
        return Ok(Err(StoreError::invalid(source.to_string())));
    }
    let successor_at = match successor_instant(stored, now_ms) {
        Ok(instant) => instant,
        Err(error) => return Ok(Err(error)),
    };
    let mut executable = stored.clone();
    executable.trigger_at_ms = None;
    executable.repeat_every_seconds = None;
    if let Err(error) = validate_definition(&executable) {
        return Ok(Err(error));
    }
    match validate_capabilities(tx, &executable) {
        Ok(()) => {}
        Err(error @ StoreError::InvalidInput(_)) => return Ok(Err(error)),
        Err(error) => return Err(error),
    }
    match crate::space::require_space(tx, &executable) {
        Ok(()) => {}
        Err(error @ StoreError::InvalidInput(_)) => return Ok(Err(error)),
        Err(error) => return Err(error),
    }
    Ok(Ok(Release {
        source: stored.clone(),
        executable,
        status: crate::tasks::released_status(tx, &row.id)?,
        successor_at,
    }))
}

/// Apply a prepared release: transition to the readiness status, clear the consumed
/// schedule, and create the one successor a repeat draft requires.
pub(crate) fn release_draft(
    tx: &rusqlite::Transaction<'_>,
    row: &crate::task_row::TaskRow,
    release: &Release,
    now_ms: i64,
    events: &mut Vec<HubEventEnvelope>,
) -> Result<(TaskStatus, Option<TaskId>), StoreError> {
    transition_task(tx, row, release.status, now_ms)?;
    // The released row never keeps a consumed schedule; its virtual columns read from the
    // definition JSON, so clearing that JSON is the only write.
    clear_task_schedule(tx, &row.id, now_ms)?;
    events.extend(task_status_events(&row.id, Some(release.status), now_ms));
    if !release.executable.repeat {
        return Ok((release.status, None));
    }
    let successor_id = create_successor_draft(tx, row, release, now_ms, events)?;
    Ok((release.status, Some(successor_id)))
}

/// The instant a repeating release hands to its successor, or `None` for a manual chain.
///
/// With an interval the successor fires at the first occurrence at least one whole interval
/// after the scheduled instant and strictly after the release, so repeated or delayed
/// releases coalesce downtime into one release. An interval that cannot be represented is
/// an input error, never a silent downgrade to a manual chain.
pub(crate) fn successor_instant(
    definition: &TaskDefinition,
    now_ms: i64,
) -> Result<Option<i64>, StoreError> {
    let (Some(at), Some(seconds)) = (definition.trigger_at_ms, definition.repeat_every_seconds)
    else {
        return Ok(None);
    };
    let overflow = || StoreError::invalid("the repeat interval overflows the schedule");
    let interval = seconds
        .checked_mul(1_000)
        .filter(|interval| *interval > 0)
        .ok_or_else(overflow)?;
    let steps = now_ms
        .max(at)
        .saturating_sub(at)
        .checked_div(interval)
        .and_then(|steps| steps.checked_add(1))
        .ok_or_else(overflow)?;
    let next = steps
        .checked_mul(interval)
        .and_then(|offset| at.checked_add(offset))
        .ok_or_else(overflow)?;
    Ok(Some(next))
}

/// Insert the one successor draft for a repeat trigger and append its `task.created` event.
///
/// The successor is a new draft: `next_instant` is its armed occurrence, or `None` when the
/// chain continues only by manual trigger. The released row keeps no schedule.
fn create_successor_draft(
    tx: &rusqlite::Transaction<'_>,
    released: &crate::task_row::TaskRow,
    release: &Release,
    now_ms: i64,
    events: &mut Vec<HubEventEnvelope>,
) -> Result<TaskId, StoreError> {
    let mut successor = successor_definition(&release.source);
    successor.trigger_at_ms = release.successor_at;
    if release.successor_at.is_none() {
        // Clearing the instant clears the interval with it.
        successor.repeat_every_seconds = None;
    }
    validate_draft_definition(&successor)?;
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
        &successor,
        TaskStatus::Draft,
        now_ms,
    )?;
    let row = load_task(tx, &successor_id)?;
    events.push(created_event(&row, now_ms));
    Ok(successor_id)
}

/// Copy the reusable definition into a successor draft.
///
/// Every client-supplied reusable field is copied verbatim, including `repeat`, ownership,
/// and Space (carried by the caller). `clientRef` is deliberately cleared because it is a
/// bundle-local correlation for the original submission; the schedule is applied separately
/// from the recurrence rule.
fn successor_definition(source: &TaskDefinition) -> TaskDefinition {
    let mut definition = source.clone();
    definition.client_ref = None;
    definition
}
