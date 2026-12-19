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
    allocate_task_id, insert_task_dependencies, insert_task_row, recompute_readiness,
    validate_definition, NewTask,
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

    // Hub owns every ID; bundle-local `clientRef` and `@handle` strings resolve to them. One
    // `taken` set spans the whole import so IDs allocated in this transaction cannot collide.
    let mut allocated: HashSet<TaskId> = HashSet::with_capacity(request.tasks.len());
    let mut ids = Vec::with_capacity(request.tasks.len());
    for _ in &request.tasks {
        ids.push(allocate_task_id(&tx, &mut allocated)?);
    }

    // Resolve every entry's static Role blueprint before dependency and Space checks. Each
    // resolved definition becomes an ordinary immutable Task snapshot; explicit entry fields
    // already present on the wire win over Role defaults.
    let mut resolved_inputs = Vec::with_capacity(request.tasks.len());
    for task in &request.tasks {
        resolved_inputs.push(crate::roles::resolve_submit_definition(&tx, task)?);
    }
    let mut ref_to_id: BTreeMap<String, TaskId> = BTreeMap::new();
    let mut handles: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, task) in resolved_inputs.iter().enumerate() {
        if let Some(client_ref) = &task.client_ref {
            ref_to_id.insert(client_ref.clone(), ids[index].clone());
        }
        if let Some(handle) = &task.handle {
            handles.entry(handle.as_str()).or_default().push(index);
        }
    }
    let resolve = |task_index: usize, reference: &TaskReference| -> Result<TaskId, StoreError> {
        match reference {
            TaskReference::TaskId(id) => Ok(id.clone()),
            TaskReference::ClientRef(local) if local.starts_with('@') => {
                let handle = &local[1..];
                let candidates = handles.get(handle).ok_or_else(|| {
                    StoreError::invalid(format!("unknown bundle handle reference {local:?}"))
                })?;
                let task = &resolved_inputs[task_index];
                let mut same_space = candidates
                    .iter()
                    .copied()
                    .filter(|&index| resolved_inputs[index].space_id == task.space_id);
                let Some(target) = same_space.next() else {
                    if candidates.len() == 1 {
                        return Err(StoreError::invalid(
                            "dependencies must be in the same Space",
                        ));
                    }
                    return Err(StoreError::invalid(format!(
                        "bundle handle reference {local:?} is ambiguous across Spaces"
                    )));
                };
                if same_space.next().is_some() {
                    return Err(StoreError::invalid(format!(
                        "bundle handle reference {local:?} is duplicated in Space {:?}",
                        task.space_id.as_str()
                    )));
                }
                Ok(ids[target].clone())
            }
            TaskReference::ClientRef(local) => ref_to_id
                .get(local)
                .cloned()
                .ok_or_else(|| StoreError::invalid(format!("unknown bundle clientRef {local:?}"))),
        }
    };
    let mut resolved: Vec<TaskDefinition> = Vec::with_capacity(resolved_inputs.len());
    for (index, task) in resolved_inputs.iter().enumerate() {
        let parent_task_id = task
            .parent_task_id
            .as_ref()
            .map(|parent| resolve(index, parent))
            .transpose()?;
        let mut seen_dependencies = HashSet::with_capacity(task.dependencies.len());
        let dependencies = task
            .dependencies
            .iter()
            .map(|dependency| {
                let task_id = resolve(index, &dependency.task_id)?;
                if !seen_dependencies.insert(task_id.clone()) {
                    return Err(StoreError::invalid("dependencies must be unique"));
                }
                Ok(Dependency {
                    task_id,
                    condition: dependency.condition,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        let definition = TaskDefinition {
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
            role: task.role.clone(),
            handle: task.handle.clone(),
            presence: task.presence.clone(),
        };
        validate_definition(&definition)?;
        resolved.push(definition);
    }
    let internal: HashMap<&TaskId, usize> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| (id, index))
        .collect();
    if let Some(index) = dependency_cycle(&resolved, &internal) {
        return Err(StoreError::invalid(format!(
            "task at index {index} participates in a dependency cycle"
        )));
    }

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

    // Dependencies must name execution siblings in the same Space after Role resolution.
    for def in &resolved {
        for dependency in &def.dependencies {
            if let Some(&dependency_index) = internal.get(&dependency.task_id) {
                if resolved[dependency_index].kind == protocol::TaskKind::Coordination
                    || resolved[dependency_index].parent_task_id != def.parent_task_id
                {
                    return Err(StoreError::invalid(
                        "dependencies must be execution siblings",
                    ));
                }
                if resolved[dependency_index].space_id != def.space_id {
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

/// Return one Task index participating in a cycle after bundle-local references resolve.
fn dependency_cycle(
    resolved: &[TaskDefinition],
    internal: &HashMap<&TaskId, usize>,
) -> Option<usize> {
    let mut edges = vec![Vec::new(); resolved.len()];
    for (index, task) in resolved.iter().enumerate() {
        for dependency in &task.dependencies {
            if let Some(&dependency_index) = internal.get(&dependency.task_id) {
                edges[dependency_index].push(index);
            }
        }
    }
    let mut indegree = vec![0usize; edges.len()];
    for targets in &edges {
        for &target in targets {
            indegree[target] += 1;
        }
    }
    let mut ready: Vec<usize> = (0..edges.len())
        .filter(|&index| indegree[index] == 0)
        .collect();
    while let Some(index) = ready.pop() {
        for &target in &edges[index] {
            indegree[target] -= 1;
            if indegree[target] == 0 {
                ready.push(target);
            }
        }
    }
    (0..edges.len()).find(|&index| indegree[index] > 0)
}
