//! Draft creation and the manual trigger transaction.
//!
//! A `draft` captures reusable work without authorizing execution. It is created, edited,
//! read, and cancelled through the ordinary Task rules, but nothing claims it and no Worker
//! or satisfied dependency releases it. An authorized manual trigger moves it to
//! `held`/`queued` by the normal readiness rule. Drafts are not Schedules; automatic release
//! is owned by the standalone Schedule model.

use rusqlite::Connection;

use protocol::{
    HubEventEnvelope, TaskDefinition, TaskId, TaskReceipt, TaskStatus, TriggerTaskRequest,
    TriggerTaskResponse,
};

use super::{created_event, insert_new_task, task_status_events};
use crate::access::Coordinator;
use crate::error::StoreError;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::{load_task, TaskRow};
use crate::tasks::{
    place_new_task, transition_task, validate_capabilities, validate_definition,
    validate_draft_definition, validate_source_task,
};
use crate::{TaskMutation, TriggerOutcome};

const OP_CREATE: &str = "tasks.draft";
const OP_TRIGGER: &str = "tasks.trigger";

/// Create one draft Task. A title suffices; the prompt may remain blank.
pub fn create_draft(
    conn: &mut Connection,
    idempotency_key: &str,
    def: &TaskDefinition,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    if def.role.is_some() {
        return Err(StoreError::invalid(
            "role applies only to Task submission, not draft capture",
        ));
    }
    validate_draft_definition(def)?;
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
/// The transaction validates the complete executable definition and applies the ordinary
/// dependency-readiness rule (`queued` or `held`).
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
    let row = load_task(&tx, task_id)?;
    if row.status != Some(TaskStatus::Draft) {
        return Err(StoreError::InvalidTransition);
    }
    // Trigger authorizes execution: validate the complete executable definition exactly as
    // submission does before the first write. Any failure rolls back leaving the draft.
    let definition = row.claim_definition(&tx)?;
    validate_definition(&definition)?;
    validate_capabilities(&tx, &definition)?;
    crate::space::require_space(&tx, &definition)?;
    validate_source_task(&tx, &definition)?;
    place_new_task(&tx, &definition, &row.id)?;
    let (response, events) = release_draft(&tx, &row, now_ms)?;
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

pub(super) fn release_draft(
    tx: &rusqlite::Transaction<'_>,
    row: &TaskRow,
    now_ms: i64,
) -> Result<(TriggerTaskResponse, Vec<HubEventEnvelope>), StoreError> {
    let status = crate::tasks::released_status(tx, &row.id)?;
    transition_task(tx, row, status, now_ms)?;
    let events = task_status_events(&row.id, Some(status), now_ms);
    Ok((
        TriggerTaskResponse {
            task_id: row.id.clone(),
            status,
        },
        events,
    ))
}
