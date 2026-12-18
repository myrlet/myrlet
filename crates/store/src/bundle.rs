//! Atomic Task Bundle import: up to 100 Tasks in one SQLite transaction.
//!
//! Each Task is authorized with the same readiness rules and owned by the importer. A
//! bundle imported under an existing parent requires authority on that parent.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::Connection;

use protocol::{
    Dependency, TaskBundleImportRequest, TaskBundleImportResponse, TaskDefinition, TaskId,
    TaskReference, TaskStatus, MAX_TREE_DEPTH,
};

use crate::access::Coordinator;
use crate::capability::validate_required_capabilities;
use crate::commands::{created_event, queue_event};
use crate::error::StoreError;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::{
    allocate_task_id, insert_task_dependencies, insert_task_row, recompute_readiness, NewTask,
};
use crate::BundleOutcome;

const OP_BUNDLE: &str = "task-bundles.import";

/// Create every Task of a bundle as `held`; local references resolve inside one transaction.
pub fn import_bundle(
    conn: &mut Connection,
    idempotency_key: &str,
    request: &TaskBundleImportRequest,
    credential: &Coordinator,
    now_ms: i64,
) -> Result<BundleOutcome, StoreError> {
    request
        .validate()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    let digest = digest_request(request)?;
    let tx = conn.transaction()?;
    credential.authenticate(&tx)?;
    let owner_worker_id = credential.owner();
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_BUNDLE, owner_worker_id, idempotency_key),
        &digest,
    )? {
        let response: TaskBundleImportResponse = serde_json::from_str(&hit.response_json)?;
        return Ok((response, Vec::new(), true));
    }

    // Hub owns every ID; bundle-local `clientRef` strings resolve to them. One `taken`
    // set spans the whole import so IDs allocated in this transaction cannot collide.
    let mut ref_to_id: BTreeMap<String, TaskId> = BTreeMap::new();
    let mut allocated: HashSet<TaskId> = HashSet::with_capacity(request.tasks.len());
    let mut ids = Vec::with_capacity(request.tasks.len());
    for task in &request.tasks {
        let id = allocate_task_id(&tx, &mut allocated)?;
        if let Some(client_ref) = &task.client_ref {
            ref_to_id.insert(client_ref.clone(), id.clone());
        }
        ids.push(id);
    }
    let resolve = |reference: &TaskReference| -> Result<TaskId, StoreError> {
        match reference {
            TaskReference::TaskId(id) => Ok(id.clone()),
            TaskReference::ClientRef(local) => ref_to_id
                .get(local)
                .cloned()
                .ok_or_else(|| StoreError::invalid(format!("unknown bundle clientRef {local:?}"))),
        }
    };
    let mut resolved: Vec<TaskDefinition> = Vec::with_capacity(request.tasks.len());
    for task in &request.tasks {
        if task.role.is_some() {
            return Err(StoreError::invalid(
                "role applies only to single Task submission, not bundle import",
            ));
        }
        let parent_task_id = task.parent_task_id.as_ref().map(&resolve).transpose()?;
        let dependencies = task
            .dependencies
            .iter()
            .map(|dependency| {
                Ok(Dependency {
                    task_id: resolve(&dependency.task_id)?,
                    condition: dependency.condition,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        resolved.push(TaskDefinition {
            kind: task.kind,
            client_ref: task.client_ref.clone(),
            parent_task_id,
            source_task_id: task.source_task_id.clone(),
            dependencies,
            space_id: task.space_id.clone(),
            priority: task.priority,
            tags: task.tags.clone(),
            title: task.title.clone(),
            prompt: task.prompt.clone(),
            input: task.input.clone(),
            expected_output: task.expected_output.clone(),
            external_references: task.external_references.clone(),
            routing: task.routing.clone(),
            execution: task.execution.clone(),
            metadata: task.metadata.clone(),
            role: None,
            handle: task.handle.clone(),
            presence: Default::default(),
        });
    }
    let internal: HashMap<&TaskId, usize> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| (id, index))
        .collect();

    // Depth/root come from in-bundle parents or already stored Tasks; a cycle never resolves.
    let mut raw_depths: Vec<Option<u8>> = vec![None; ids.len()];
    let mut raw_roots: Vec<Option<TaskId>> = vec![None; ids.len()];
    for _ in 0..=ids.len() {
        let mut progressed = false;
        for index in 0..ids.len() {
            if raw_depths[index].is_some() {
                continue;
            }
            match &resolved[index].parent_task_id {
                None => {
                    raw_depths[index] = Some(1);
                    raw_roots[index] = Some(ids[index].clone());
                    progressed = true;
                }
                Some(parent_id) => match internal.get(parent_id) {
                    Some(&parent_index) => {
                        if let Some(parent_depth) = raw_depths[parent_index] {
                            raw_depths[index] = Some(parent_depth + 1);
                            raw_roots[index] = raw_roots[parent_index].clone();
                            progressed = true;
                        }
                    }
                    None => {
                        let parent = load_task(&tx, parent_id)?;
                        raw_depths[index] = Some(parent.depth + 1);
                        raw_roots[index] = Some(parent.root_task_id);
                        progressed = true;
                    }
                },
            }
        }
        if !progressed || raw_depths.iter().all(Option::is_some) {
            break;
        }
    }

    // Every Task must resolve its own stored position, listed capabilities, and source.
    for def in &resolved {
        crate::tasks::validate_source_task(&tx, def)?;
        validate_required_capabilities(&tx, def)?;
        crate::space::require_space(&tx, def)?;
    }

    let mut placement = Vec::with_capacity(ids.len());
    for (index, depth) in raw_depths.into_iter().enumerate() {
        let Some(depth) = depth else {
            return Err(StoreError::invalid("bundle parent references form a cycle"));
        };
        if depth > MAX_TREE_DEPTH {
            return Err(StoreError::invalid(format!(
                "task tree cannot exceed {MAX_TREE_DEPTH} levels"
            )));
        }
        let root = raw_roots[index]
            .clone()
            .ok_or_else(|| StoreError::invalid("bundle parent references form a cycle"))?;
        placement.push((depth, root));
    }

    // External dependencies must exist and stay siblings in the same Space.
    for def in &resolved {
        for dependency in &def.dependencies {
            if let Some(&index) = internal.get(&dependency.task_id) {
                if resolved[index].kind == protocol::TaskKind::Coordination {
                    return Err(StoreError::invalid(
                        "dependencies must be execution siblings",
                    ));
                }
                if resolved[index].space_id != def.space_id {
                    return Err(StoreError::invalid(
                        "dependencies must be in the same Space",
                    ));
                }
                continue;
            }
            let dep = load_task(&tx, &dependency.task_id)?;
            if dep.status.is_none() || dep.parent_task_id != def.parent_task_id {
                return Err(StoreError::invalid(
                    "dependencies must be execution siblings",
                ));
            }
            if dep.space_id != def.space_id {
                return Err(StoreError::invalid(
                    "dependencies must be in the same Space",
                ));
            }
        }
    }

    // Two passes keep clientRef order independent: every Task row exists before any
    // dependency edge is inserted, so a dependent may precede its prerequisite.
    for (index, id) in ids.iter().enumerate() {
        let (depth, root) = &placement[index];
        insert_task_row(
            &tx,
            &NewTask {
                id,
                root_task_id: root,
                depth: *depth,
                owner_worker_id,
                created_by_worker_id: owner_worker_id,
            },
            &resolved[index],
            TaskStatus::Held,
            now_ms,
        )?;
    }
    for (id, def) in ids.iter().zip(&resolved) {
        insert_task_dependencies(&tx, id, &def.dependencies)?;
    }

    let mut events = Vec::with_capacity(ids.len());
    let mut eligible_task_ids = Vec::new();
    let mut records = Vec::with_capacity(ids.len());
    for id in &ids {
        let row = recompute_readiness(&tx, &load_task(&tx, id)?, now_ms)?;
        if row.status == Some(TaskStatus::Queued) {
            eligible_task_ids.push(id.clone());
        }
        events.push(created_event(&row, now_ms));
        if row.status == Some(TaskStatus::Queued) {
            events.push(queue_event(id, now_ms));
        }
        records.push(row.receipt());
    }

    let response = TaskBundleImportResponse {
        client_ref_to_task_id: ref_to_id,
        tasks: records,
        eligible_task_ids,
    };
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_BUNDLE, owner_worker_id, idempotency_key),
        &digest,
        &serde_json::to_string(&response)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((response, events, false))
}
