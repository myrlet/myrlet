//! Draft creation and the explicit manual trigger.
//!
//! A `draft` captures reusable work without authorizing execution. It is created, edited,
//! read, and cancelled through the ordinary Task rules, but nothing claims it and no Worker,
//! elapsed time, or satisfied dependency releases it. Only an authorized manual trigger
//! moves it to `held`/`queued` by the normal readiness rule; when the draft has `repeat`
//! set, one successor draft is created in the same transaction.
//!
//! The exact field-copy rules are owned by
//! `docs/architecture/task-model.md#draft-capture-trigger-and-repeat`.

use rusqlite::Connection;

use myrlet_protocol::{
    HubEventEnvelope, TaskDefinition, TaskId, TaskRecord, TaskStatus, TriggerTaskRequest,
    TriggerTaskResponse, MAX_TREE_DEPTH,
};

use super::{created_event, queue_event};
use crate::access::{authenticated_coordinator, CoordinationCredential};
use crate::capability::validate_required_capabilities as validate_capabilities;
use crate::error::StoreError;
use crate::events::insert_event;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::{
    are_dependencies_satisfied, build_record, generate_task_id, insert_task_with_status,
    require_authority, transition_task, validate_definition, validate_draft_definition,
    validate_source_task, NewTask, EVENT_TASK_UPDATED,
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
    credential: Option<&CoordinationCredential>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    validate_draft_definition(def)?;
    let digest = digest_request(def)?;
    let tx = conn.transaction()?;
    let owner_worker_id = authenticated_coordinator(&tx, credential)?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, owner_worker_id, idempotency_key),
        &digest,
    )? {
        let record: TaskRecord = serde_json::from_str(&hit.response_json)?;
        return Ok((record, Vec::new(), true));
    }
    let id = generate_task_id();
    validate_source_task(&tx, def)?;
    validate_capabilities(&tx, def)?;
    crate::space::require_space(&tx, def)?;
    let (root_task_id, depth) = match &def.parent_task_id {
        Some(parent_id) => {
            // Creating a child requires authority on the parent.
            require_authority(&tx, parent_id, owner_worker_id)?;
            let parent = load_task(&tx, parent_id)?;
            if parent.depth >= MAX_TREE_DEPTH {
                return Err(StoreError::invalid(format!(
                    "task tree cannot exceed {MAX_TREE_DEPTH} levels"
                )));
            }
            (parent.root_task_id, parent.depth + 1)
        }
        None => {
            crate::access::require_coordinator(&tx, owner_worker_id)?;
            (id.clone(), 1)
        }
    };
    for dependency in &def.dependencies {
        let dep = load_task(&tx, dependency)?;
        if dep.parent_task_id != def.parent_task_id {
            return Err(StoreError::invalid(
                "dependencies must share the same parent task",
            ));
        }
    }
    insert_task_with_status(
        &tx,
        &NewTask {
            id: &id,
            root_task_id: &root_task_id,
            depth,
            owner_worker_id,
        },
        def,
        TaskStatus::Draft,
        now_ms,
    )?;
    let row = load_task(&tx, &id)?;
    let events = vec![created_event(&tx, &row, now_ms)?];
    let record = build_record(&tx, &row)?;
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
    credential: Option<&CoordinationCredential>,
    now_ms: i64,
) -> Result<TriggerOutcome, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    let caller = authenticated_coordinator(&tx, credential)?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_TRIGGER, caller, idempotency_key),
        &digest,
    )? {
        let response: TriggerTaskResponse = serde_json::from_str(&hit.response_json)?;
        return Ok((response, Vec::new(), true));
    }
    require_authority(&tx, task_id, caller)?;
    let row = load_task(&tx, task_id)?;
    // Terminal and already released Tasks cannot be triggered again. The single writer
    // makes a concurrent distinct trigger lose here after the winner commits.
    if row.status != TaskStatus::Draft {
        return Err(StoreError::InvalidTransition);
    }
    let definition = row.definition()?;
    // Validate the complete executable definition before any write; an incomplete draft is
    // reported as invalid input and stays a draft with no successor.
    validate_definition(&definition)?;
    validate_capabilities(&tx, &definition)?;
    crate::space::require_space(&tx, &definition)?;

    let status = if are_dependencies_satisfied(&tx, task_id)? {
        TaskStatus::Queued
    } else {
        TaskStatus::Held
    };
    transition_task(&tx, &row, status, now_ms)?;

    let mut events: Vec<HubEventEnvelope> = vec![insert_event(
        &tx,
        EVENT_TASK_UPDATED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status.as_str(),
        }),
        now_ms,
    )?];
    if status == TaskStatus::Queued {
        events.push(queue_event(&tx, task_id, now_ms)?);
    }

    let next_draft_id = if definition.repeat {
        Some(create_successor_draft(
            &tx,
            &row,
            &definition,
            now_ms,
            &mut events,
        )?)
    } else {
        None
    };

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

/// Insert the one successor draft for a repeat trigger and append its `task.created` event.
fn create_successor_draft(
    tx: &rusqlite::Transaction<'_>,
    released: &crate::task_row::TaskRow,
    definition: &TaskDefinition,
    now_ms: i64,
    events: &mut Vec<HubEventEnvelope>,
) -> Result<TaskId, StoreError> {
    let successor = successor_definition(definition);
    validate_draft_definition(&successor)?;
    let successor_id = generate_task_id();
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
    events.push(created_event(tx, &row, now_ms)?);
    Ok(successor_id)
}

/// Copy the reusable definition into a successor draft.
///
/// Every client-supplied reusable field is copied verbatim, including `repeat`, ownership,
/// and Space (carried by the caller). `clientRef` is deliberately cleared because it is a
/// bundle-local correlation for the original submission.
fn successor_definition(source: &TaskDefinition) -> TaskDefinition {
    let mut definition = source.clone();
    definition.client_ref = None;
    definition
}
