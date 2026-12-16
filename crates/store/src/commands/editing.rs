//! Task creation and pending edits: submit, revalidate, and recompute readiness.

use rusqlite::{params, Connection, Transaction};

use protocol::{PendingTaskUpdate, TaskDefinition, TaskId, TaskReceipt, TaskStatus};

use super::{created_event, insert_new_task, queue_event, task_status_events};
use crate::access::Coordinator;
use crate::capability::validate_required_capabilities as validate_capabilities;
use crate::error::StoreError;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::{
    recompute_readiness, require_authority, validate_definition, validate_draft_definition,
};
use crate::TaskMutation;

const OP_CREATE: &str = "tasks.submit";
const OP_UPDATE: &str = "tasks.update";

/// Submit one Task: validate, resolve its tree position, and persist it as `queued`
/// when every prerequisite is already `finished`, otherwise as `held`.
///
/// A Worker-credential submission owns the Task; an Admin submission has no owner.
pub fn create_task(
    conn: &mut Connection,
    idempotency_key: &str,
    def: &TaskDefinition,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    validate_definition(def)?;
    let digest = digest_request(def)?;
    let tx = conn.transaction()?;
    credential.authenticate(&tx)?;
    let owner_worker_id = credential.owner();
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, owner_worker_id, idempotency_key),
        &digest,
    )? {
        let response: TaskReceipt = serde_json::from_str(&hit.response_json)?;
        return Ok((response, Vec::new(), true));
    }
    let row = insert_new_task(&tx, def, credential, TaskStatus::Held, now_ms)?;
    // Submission itself authorizes execution: the new rows decide `held` vs `queued`.
    let row = recompute_readiness(&tx, &row, now_ms)?;
    let mut events = vec![created_event(&row, now_ms)];
    if row.status == Some(TaskStatus::Queued) {
        events.push(queue_event(&row.id, now_ms));
    }
    let response = row.receipt();
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, owner_worker_id, idempotency_key),
        &digest,
        &serde_json::to_string(&response)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((response, events, false))
}

/// Apply pending edits to an unclaimed Task that the caller has authority over.
///
/// Kind, identity and parentage stay fixed. Dependency edits revalidate sibling rules,
/// reject cycles and recompute readiness.
pub fn update_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &PendingTaskUpdate,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    credential.authenticate(&tx)?;
    let caller = credential.owner();
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_UPDATE, caller, idempotency_key),
        &digest,
    )? {
        let record: TaskReceipt = serde_json::from_str(&hit.response_json)?;
        return Ok((record, Vec::new(), true));
    }
    require_authority(&tx, task_id, credential)?;
    let row = load_task(&tx, task_id)?;
    // A claimed or terminal Task keeps the execution context it was claimed with, so an
    // edit that races a claim fails here.
    if row
        .status
        .is_some_and(|s| s.is_terminal() || s.is_claimed())
    {
        return Err(StoreError::InvalidTransition);
    }
    let mut def = row.definition()?;
    let edges_changed = if let Some(next) = &request.dependencies {
        let current = crate::reads::dependencies(&tx, task_id)?;
        let mut proposed = next.clone();
        proposed.sort_unstable();
        proposed != current
    } else {
        false
    };
    let schedule_patch = request.trigger_at_ms.is_some() || request.repeat_every_seconds.is_some();
    if schedule_patch && row.status != Some(TaskStatus::Draft) {
        return Err(StoreError::invalid("only a draft can have a schedule"));
    }
    // authenticate() already verified the current tier, credential and revocation.
    let direct = caller.is_some() && caller == row.owner_worker_id.as_ref();
    if !direct
        && (request.trigger_at_ms.flatten().is_some()
            || request.repeat_every_seconds.flatten().is_some())
    {
        return Err(StoreError::ScheduleOwnerRequired);
    }
    apply_pending_update(&mut def, request);
    if !direct {
        def.trigger_at_ms = None;
        def.repeat_every_seconds = None;
    } else if request.trigger_at_ms == Some(None) && request.repeat_every_seconds.is_none() {
        def.repeat_every_seconds = None;
    }
    if row.status == Some(TaskStatus::Draft) {
        // A draft has not been authorized yet, so an unscheduled one may lack its prompt.
        validate_draft_definition(&def)?;
    } else {
        // Only a draft may carry a schedule; an unclaimed non-draft keeps none.
        validate_definition(&def)?;
    }
    validate_capabilities(&tx, &def)?;
    crate::space::require_space(&tx, &def)?;
    if def.space_id != row.space_id {
        let has_edges: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_dependencies \
             WHERE task_id = ?1 OR depends_on_task_id = ?1)",
            params![task_id.as_str()],
            |row| row.get(0),
        )?;
        if has_edges {
            return Err(StoreError::invalid(
                "cannot change Space while the Task has dependency edges",
            ));
        }
    }
    if edges_changed {
        connect_dependencies(
            &tx,
            task_id,
            &def.parent_task_id,
            &def.space_id,
            &def.dependencies,
        )?;
    }
    tx.execute(
        "UPDATE tasks SET definition_json = json_remove(?1,'$.dependencies'), space_id = ?2, title = ?3, updated_at_ms = ?4 \
         WHERE id = ?5",
        params![
            serde_json::to_string(&def)?,
            def.space_id.as_str(),
            def.title,
            now_ms,
            task_id.as_str()
        ],
    )?;
    let row = load_task(&tx, task_id)?;
    let row = if edges_changed {
        recompute_readiness(&tx, &row, now_ms)?
    } else {
        row
    };
    let events = task_status_events(task_id, row.status, now_ms);
    let record = row.receipt();
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_UPDATE, caller, idempotency_key),
        &digest,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, events, false))
}

fn apply_pending_update(def: &mut TaskDefinition, update: &PendingTaskUpdate) {
    let update = update.clone();
    if let Some(value) = update.dependencies {
        def.dependencies = value;
    }
    if let Some(value) = update.space_id {
        def.space_id = value;
    }
    if let Some(value) = update.tags {
        def.tags = value;
    }
    if let Some(value) = update.title {
        def.title = value;
    }
    if let Some(value) = update.prompt {
        def.prompt = value;
    }
    if let Some(value) = update.input {
        def.input = value;
    }
    if let Some(value) = update.expected_output {
        def.expected_output = value;
    }
    if let Some(value) = update.external_references {
        def.external_references = value;
    }
    if let Some(value) = update.routing {
        if let Some(caps) = value.required_capabilities {
            def.routing.required_capabilities = caps;
        }
        if let Some(worker) = value.preferred_worker_id {
            def.routing.preferred_worker_id = worker;
        }
        if let Some(role) = value.preferred_role {
            def.routing.preferred_role = role;
        }
        if let Some(kind) = value.preferred_executor_kind {
            def.routing.preferred_executor_kind = kind;
        }
    }
    if let Some(value) = update.execution {
        if let Some(model) = value.preferred_model {
            def.execution.preferred_model = model;
        }
        if let Some(timeout) = value.timeout_seconds {
            def.execution.timeout_seconds = timeout;
        }
        if let Some(policy) = value.completion_policy {
            def.execution.completion_policy = policy;
        }
        if let Some(params) = value.parameters {
            def.execution.parameters = params;
        }
    }
    if let Some(value) = update.repeat {
        def.repeat = value;
    }
    if let Some(value) = update.trigger_at_ms {
        def.trigger_at_ms = value;
    }
    if let Some(value) = update.repeat_every_seconds {
        def.repeat_every_seconds = value;
    }
    if let Some(value) = update.metadata {
        def.metadata = value;
    }
}

/// Replace dependency rows after sibling, self, and cycle checks, then write them.
fn connect_dependencies(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    parent_task_id: &Option<TaskId>,
    space_id: &protocol::SpaceId,
    dependencies: &[protocol::Dependency],
) -> Result<(), StoreError> {
    for dependency in dependencies {
        if dependency.task_id == *task_id {
            return Err(StoreError::invalid("a task cannot depend on itself"));
        }
        let dep = load_task(tx, &dependency.task_id)?;
        if dep.status.is_none() || &dep.parent_task_id != parent_task_id {
            return Err(StoreError::invalid(
                "dependencies must be execution siblings",
            ));
        }
        if &dep.space_id != space_id {
            return Err(StoreError::invalid(
                "dependencies must be in the same Space",
            ));
        }
        if depends_on(tx, &dependency.task_id, task_id)? {
            return Err(StoreError::invalid("dependencies must not form a cycle"));
        }
    }
    tx.execute(
        "DELETE FROM task_dependencies WHERE task_id = ?1",
        params![task_id.as_str()],
    )?;
    for dependency in dependencies {
        tx.execute(
            "INSERT INTO task_dependencies (task_id, depends_on_task_id, condition) \
             VALUES (?1, ?2, ?3)",
            params![
                task_id.as_str(),
                dependency.task_id.as_str(),
                dependency.condition.as_str()
            ],
        )?;
    }
    Ok(())
}

/// Whether `from` transitively depends on `target`.
fn depends_on(conn: &Connection, from: &TaskId, target: &TaskId) -> Result<bool, StoreError> {
    let count: i64 = conn.query_row(
        "WITH RECURSIVE reach(id) AS ( \
             SELECT ?1 \
             UNION \
             SELECT d.depends_on_task_id FROM task_dependencies d JOIN reach r ON d.task_id = r.id \
         ) \
         SELECT COUNT(*) FROM reach WHERE id = ?2",
        params![from.as_str(), target.as_str()],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}
