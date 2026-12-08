//! Task creation and pending edits: submit, revalidate, and recompute readiness.

use rusqlite::{params, Connection, Transaction};

use myrlet_protocol::{
    PendingTaskUpdate, SubmitTaskResponse, TaskDefinition, TaskId, TaskRecord, TaskStatus,
    MAX_TREE_DEPTH,
};

use super::{created_event, queue_event};
use crate::access::{authenticated_coordinator, CoordinationCredential};
use crate::capability::validate_required_capabilities as validate_capabilities;
use crate::error::StoreError;
use crate::events::insert_event;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::{
    build_record, generate_task_id, insert_task, recompute_readiness, require_authority,
    validate_definition, validate_draft_definition, validate_source_task, NewTask,
    EVENT_TASK_UPDATED,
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
    credential: Option<&CoordinationCredential>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    validate_definition(def)?;
    let digest = digest_request(def)?;
    let tx = conn.transaction()?;
    let owner_worker_id = authenticated_coordinator(&tx, credential)?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, owner_worker_id, idempotency_key),
        &digest,
    )? {
        let response: SubmitTaskResponse = serde_json::from_str(&hit.response_json)?;
        return Ok((response.task, Vec::new(), true));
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
            // A root Task is a coordination write: the Worker must still be an unrevoked
            // owner-tier principal in this transaction.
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
    insert_task(
        &tx,
        &NewTask {
            id: &id,
            root_task_id: &root_task_id,
            depth,
            owner_worker_id,
        },
        def,
        now_ms,
    )?;
    // Submission itself authorizes execution: the new rows decide `held` vs `queued`.
    let row = recompute_readiness(&tx, &load_task(&tx, &id)?, now_ms)?;
    let mut events = vec![created_event(&tx, &row, now_ms)?];
    if row.status == TaskStatus::Queued {
        events.push(queue_event(&tx, &id, now_ms)?);
    }
    let record = build_record(&tx, &load_task(&tx, &id)?)?;
    let response = SubmitTaskResponse {
        task: record,
        eligible: row.status == TaskStatus::Queued,
    };
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, owner_worker_id, idempotency_key),
        &digest,
        &serde_json::to_string(&response)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((response.task, events, false))
}

/// Apply pending edits to an unclaimed Task that the caller has authority over.
///
/// Every `TaskDefinition` field except `parentTaskId`, `sourceTaskId`, and `clientRef` may
/// change; the Hub revalidates sibling rules, rejects cycles, and recomputes readiness.
pub fn update_task(
    conn: &mut Connection,
    idempotency_key: &str,
    task_id: &TaskId,
    request: &PendingTaskUpdate,
    credential: Option<&CoordinationCredential>,
    now_ms: i64,
) -> Result<TaskMutation, StoreError> {
    let digest = digest_request(&serde_json::json!({
        "taskId": task_id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    let caller = authenticated_coordinator(&tx, credential)?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_UPDATE, caller, idempotency_key),
        &digest,
    )? {
        let record: TaskRecord = serde_json::from_str(&hit.response_json)?;
        return Ok((record, Vec::new(), true));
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
    if row.status == TaskStatus::Draft {
        // A draft has not been authorized yet, so it may still lack its prompt.
        validate_draft_definition(&def)?;
    } else {
        validate_definition(&def)?;
    }
    validate_capabilities(&tx, &def)?;
    crate::space::require_space(&tx, &def)?;
    connect_dependencies(&tx, task_id, &def.parent_task_id, &def.dependencies)?;
    tx.execute(
        "UPDATE tasks SET definition_json = ?1, space_id = ?2, title = ?3, updated_at_ms = ?4 \
         WHERE id = ?5",
        params![
            serde_json::to_string(&def)?,
            def.space_id.as_str(),
            def.title,
            now_ms,
            task_id.as_str()
        ],
    )?;
    let row = recompute_readiness(&tx, &load_task(&tx, task_id)?, now_ms)?;
    let mut events = vec![insert_event(
        &tx,
        EVENT_TASK_UPDATED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": row.status.as_str(),
        }),
        now_ms,
    )?];
    if row.status == TaskStatus::Queued {
        events.push(queue_event(&tx, task_id, now_ms)?);
    }
    let record = build_record(&tx, &row)?;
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
        def.routing = value;
    }
    if let Some(value) = update.execution {
        def.execution = value;
    }
    if let Some(value) = update.repeat {
        def.repeat = value;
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
