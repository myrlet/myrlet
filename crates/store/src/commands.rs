//! Task commands: submission, pending edits, cancellation, coordination-only finish, and
//! ownership takeover.
//!
//! Every coordination write first authenticates the writer's Task authority: the Admin
//! principal (`None`) or the effective owner of the Task or one of its ancestors. There is
//! no version fence; the single writer checks the unclaimed precondition in the transaction.

use rusqlite::{params, Connection, Transaction};

use myrlet_protocol::{
    CancelTaskRequest, FinishTaskRequest, HubEventEnvelope, SubmitTaskResponse, TaskDefinition,
    TaskId, TaskOwnerChangedPayload, TaskRecord, TaskStatus, UpdateTaskRequest, WorkerId,
};

use crate::capability::validate_required_capabilities as validate_capabilities;
use crate::error::StoreError;
use crate::events::insert_event;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency};
use crate::task_row::load_task;
use crate::tasks::{
    are_dependencies_satisfied, build_record, force_task_state, generate_task_id, insert_task,
    recompute_readiness, require_authority, status_str, transition_task, validate_definition,
    validate_source_task, NewTask, EVENT_TASK_CANCELLED, EVENT_TASK_CREATED, EVENT_TASK_FINISHED,
    EVENT_TASK_OWNER_CHANGED, EVENT_TASK_QUEUED, EVENT_TASK_UPDATED, MAX_TREE_DEPTH,
};
use crate::{CancellationOutcome, TaskMutation};

const OP_CREATE: &str = "tasks.submit";
const OP_UPDATE: &str = "tasks.update";
const OP_CANCEL: &str = "tasks.cancel";
const OP_FINISH: &str = "tasks.finish";
const OP_TAKEOVER: &str = "tasks.take_ownership";

/// Submit one Task: validate, resolve its tree position, and persist it as `queued`
/// when every prerequisite is already `finished`, otherwise as `held`.
///
/// A Worker-credential submission owns the Task; an Admin submission has no owner.
pub fn create_task(
    conn: &mut Connection,
    idempotency_key: &str,
    def: &TaskDefinition,
    owner_worker_id: Option<&WorkerId>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    validate_definition(def)?;
    let digest = digest_request(def)?;
    let tx = conn.transaction()?;
    if let Some(hit) = check_idempotency(&tx, OP_CREATE, idempotency_key, &digest)? {
        let response: SubmitTaskResponse = serde_json::from_str(&hit.response_json)?;
        return Ok((response.task, None, true));
    }
    let id = generate_task_id();
    validate_source_task(&tx, def)?;
    validate_capabilities(&tx, def)?;
    let (root_task_id, depth) = match &def.parent_task_id {
        Some(parent_id) => {
            // Creating a child requires authority on the parent.
            require_authority(&tx, parent_id, owner_worker_id)?;
            let parent = load_task(&tx, parent_id)?;
            if parent.depth >= MAX_TREE_DEPTH {
                return Err(StoreError::invalid("task tree cannot exceed 5 levels"));
            }
            (parent.root_task_id, parent.depth + 1)
        }
        None => (id.clone(), 1),
    };
    for dependency in &def.dependencies {
        let dep = load_task(&tx, dependency)?;
        if dep.parent_task_id != def.parent_task_id {
            return Err(StoreError::invalid(
                "dependencies must share the same parent task",
            ));
        }
    }
    insert_task(
        &tx,
        &NewTask {
            id: &id,
            root_task_id: &root_task_id,
            depth,
            owner_worker_id,
            status: TaskStatus::Held,
        },
        def,
        now_ms,
    )?;
    // Submission itself authorizes execution: the new rows decide `held` vs `queued`.
    let row = recompute_readiness(&tx, &load_task(&tx, &id)?, now_ms)?;
    let mut event = insert_event(
        &tx,
        EVENT_TASK_CREATED,
        &serde_json::json!({
            "taskId": id.as_str(),
            "parentTaskId": def.parent_task_id.as_ref().map(TaskId::as_str),
            "rootTaskId": root_task_id.as_str(),
            "ownerWorkerId": owner_worker_id.map(WorkerId::as_str),
            "status": status_str(row.status),
        }),
        now_ms,
    )?;
    if row.status == TaskStatus::Queued {
        event = queue_event(&tx, &id, now_ms)?;
    }
    let record = build_record(&tx, &load_task(&tx, &id)?)?;
    let response = SubmitTaskResponse {
        task: record,
        eligible: row.status == TaskStatus::Queued,
    };
    record_idempotency(
        &tx,
        OP_CREATE,
        idempotency_key,
        &digest,
        201,
        &serde_json::to_string(&response)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((response.task, Some(event), false))
}

/// Apply pending edits to an unclaimed Task that the caller has authority over.
///
/// Every `TaskDefinition` field except `parentTaskId`, `sourceTaskId`, and `clientRef` may
/// change; the Hub revalidates sibling rules, rejects cycles, and recomputes readiness.
pub fn update_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &UpdateTaskRequest,
    caller: Option<&WorkerId>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    if let Some(hit) = check_idempotency(&tx, OP_UPDATE, idempotency_key, &digest)? {
        let record: TaskRecord = serde_json::from_str(&hit.response_json)?;
        return Ok((record, None, true));
    }
    require_authority(&tx, task_id, caller)?;
    let row = load_task(&tx, task_id)?;
    // A claimed or terminal Task keeps the execution context it was claimed with, so an
    // edit that races a claim fails here.
    if row.status.is_terminal() || row.status == TaskStatus::Dispatched {
        return Err(StoreError::InvalidTransition);
    }
    let mut def = row.definition()?;
    apply_pending_update(&mut def, request);
    validate_definition(&def)?;
    validate_capabilities(&tx, &def)?;
    connect_dependencies(&tx, task_id, &def.parent_task_id, &def.dependencies)?;
    tx.execute(
        "UPDATE tasks SET definition_json = ?1, category = ?2, title = ?3, updated_at_ms = ?4 \
         WHERE id = ?5",
        params![
            serde_json::to_string(&def)?,
            def.category,
            def.title,
            now_ms,
            task_id.as_str()
        ],
    )?;
    let row = recompute_readiness(&tx, &load_task(&tx, task_id)?, now_ms)?;
    let mut event = insert_event(
        &tx,
        EVENT_TASK_UPDATED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status_str(row.status),
        }),
        now_ms,
    )?;
    if row.status == TaskStatus::Queued {
        event = queue_event(&tx, task_id, now_ms)?;
    }
    let record = build_record(&tx, &row)?;
    record_idempotency(
        &tx,
        OP_UPDATE,
        idempotency_key,
        &digest,
        200,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, Some(event), false))
}

fn apply_pending_update(def: &mut TaskDefinition, request: &UpdateTaskRequest) {
    let update = request.update.clone();
    if let Some(value) = update.dependencies {
        def.dependencies = value;
    }
    if let Some(value) = update.category {
        def.category = value;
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
        def.routing = value;
    }
    if let Some(value) = update.execution {
        def.execution = value;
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
    dependencies: &[TaskId],
) -> Result<(), StoreError> {
    for dependency in dependencies {
        if dependency == task_id {
            return Err(StoreError::invalid("a task cannot depend on itself"));
        }
        let dep = load_task(tx, dependency)?;
        if &dep.parent_task_id != parent_task_id {
            return Err(StoreError::invalid(
                "dependencies must share the same parent task",
            ));
        }
        if depends_on(tx, dependency, task_id)? {
            return Err(StoreError::invalid("dependencies must not form a cycle"));
        }
    }
    tx.execute(
        "DELETE FROM task_deps WHERE task_id = ?1",
        params![task_id.as_str()],
    )?;
    for dependency in dependencies {
        tx.execute(
            "INSERT INTO task_deps (task_id, depends_on_task_id) VALUES (?1, ?2)",
            params![task_id.as_str(), dependency.as_str()],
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
             SELECT d.depends_on_task_id FROM task_deps d JOIN reach r ON d.task_id = r.id \
         ) \
         SELECT COUNT(*) FROM reach WHERE id = ?2",
        params![from.as_str(), target.as_str()],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Cancel any non-terminal Task and hand back the claimed Task so the Hub can send
/// `task.cancel` to its current connection.
///
/// Dependents are never touched: a `cancelled` prerequisite keeps them `held`.
pub fn cancel_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &CancelTaskRequest,
    caller: Option<&WorkerId>,
    now_ms: i64,
) -> Result<CancellationOutcome, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    if let Some(hit) = check_idempotency(&tx, OP_CANCEL, idempotency_key, &digest)? {
        let record: TaskRecord = serde_json::from_str(&hit.response_json)?;
        return Ok((record, None, None, true));
    }
    require_authority(&tx, task_id, caller)?;
    let row = load_task(&tx, task_id)?;
    if row.status.is_terminal() {
        return Err(StoreError::InvalidTransition);
    }
    let claimed = row.claimed_worker_id.clone();
    transition_task(&tx, &row, TaskStatus::Cancelled, now_ms)?;
    if claimed.is_some() {
        tx.execute(
            "UPDATE tasks SET cancel_reason = ?1 WHERE id = ?2",
            params![request.reason, task_id.as_str()],
        )?;
    }
    let event = insert_event(
        &tx,
        EVENT_TASK_CANCELLED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status_str(TaskStatus::Cancelled),
            "reason": request.reason,
        }),
        now_ms,
    )?;
    let record = build_record(&tx, &load_task(&tx, task_id)?)?;
    record_idempotency(
        &tx,
        OP_CANCEL,
        idempotency_key,
        &digest,
        200,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, claimed, Some(event), false))
}

/// Finish a coordination-only Task that was never claimed, then promote its siblings.
pub fn finish_coordination_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &FinishTaskRequest,
    caller: Option<&WorkerId>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    if let Some(hit) = check_idempotency(&tx, OP_FINISH, idempotency_key, &digest)? {
        let record: TaskRecord = serde_json::from_str(&hit.response_json)?;
        return Ok((record, None, true));
    }
    require_authority(&tx, task_id, caller)?;
    let row = load_task(&tx, task_id)?;
    if row.status.is_terminal() || row.claimed_worker_id.is_some() {
        return Err(StoreError::InvalidTransition);
    }
    // A coordination-only Task may still be waiting (`held`) or already authorized
    // (`queued`); either way it was never claimed, so the owner closes it directly.
    force_task_state(&tx, &row, TaskStatus::Finished, now_ms)?;
    let event = insert_event(
        &tx,
        EVENT_TASK_FINISHED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status_str(TaskStatus::Finished),
            "coordination": true,
        }),
        now_ms,
    )?;
    promote_siblings(&tx, &row, now_ms)?;
    let record = build_record(&tx, &load_task(&tx, task_id)?)?;
    record_idempotency(
        &tx,
        OP_FINISH,
        idempotency_key,
        &digest,
        200,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, Some(event), false))
}

/// Take ownership of a Task: unconditional by design, and only an owner-tier Worker (or
/// the Admin principal) may do it. Each takeover appends one `task.owner_changed` event.
pub fn take_ownership(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    caller: Option<&WorkerId>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({ "taskId": task_id.as_str() }))?;
    let tx = conn.transaction()?;
    if let Some(hit) = check_idempotency(&tx, OP_TAKEOVER, idempotency_key, &digest)? {
        let record: TaskRecord = serde_json::from_str(&hit.response_json)?;
        return Ok((record, None, true));
    }
    let row = load_task(&tx, task_id)?;
    let previous = row.owner_worker_id.clone();
    if previous.as_ref() != caller {
        tx.execute(
            "UPDATE tasks SET owner_worker_id = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![caller.map(WorkerId::as_str), now_ms, task_id.as_str()],
        )?;
    }
    let event = insert_event(
        &tx,
        EVENT_TASK_OWNER_CHANGED,
        &serde_json::to_value(TaskOwnerChangedPayload {
            task_id: task_id.clone(),
            previous_owner_worker_id: previous,
            owner_worker_id: caller.cloned(),
            by_admin: caller.is_none(),
        })?,
        now_ms,
    )?;
    let record = build_record(&tx, &load_task(&tx, task_id)?)?;
    record_idempotency(
        &tx,
        OP_TAKEOVER,
        idempotency_key,
        &digest,
        200,
        &serde_json::to_string(&record)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((record, Some(event), false))
}

/// Promote every waiting sibling of `row` whose dependencies all finished.
///
/// Only a `finished` Task releases its dependents; a `cancelled` prerequisite keeps them
/// `held` until the Owner edits dependencies or cancels them explicitly.
pub fn promote_siblings(
    tx: &Transaction<'_>,
    row: &crate::task_row::TaskRow,
    now_ms: i64,
) -> Result<Vec<TaskId>, StoreError> {
    let candidates: Vec<String> = match &row.parent_task_id {
        Some(parent) => {
            let mut stmt = tx.prepare(
                "SELECT id FROM tasks WHERE parent_task_id = ?1 AND status = 'held' \
                 ORDER BY created_at_ms ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![parent.as_str()], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        }
        None => {
            let mut stmt = tx.prepare(
                "SELECT id FROM tasks WHERE parent_task_id IS NULL AND status = 'held' \
                 ORDER BY created_at_ms ASC, id ASC",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        }
    };
    let mut promoted = Vec::new();
    for raw_id in candidates {
        let task_id = TaskId::new(raw_id);
        if !are_dependencies_satisfied(tx, &task_id)? {
            continue;
        }
        let waiting = load_task(tx, &task_id)?;
        transition_task(tx, &waiting, TaskStatus::Queued, now_ms)?;
        queue_event(tx, &task_id, now_ms)?;
        promoted.push(task_id);
    }
    Ok(promoted)
}

fn queue_event(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    insert_event(
        tx,
        EVENT_TASK_QUEUED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status_str(TaskStatus::Queued),
        }),
        now_ms,
    )
}
