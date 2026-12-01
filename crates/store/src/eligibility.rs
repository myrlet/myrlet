//! Read-only claimability diagnostics for `GET /v1/tasks/{id}/eligibility`.
//!
//! The diagnostics explain why a `queued` Task is not being claimed. They are advisory
//! observations over current Hub state and never reserve capacity, pick a Worker, or alter
//! scheduling. The base claimability (`claimable`, `blockedBy`) is owned by [`reads`].

use std::collections::HashMap;

use rusqlite::Connection;

use myrlet_protocol::{
    EligibilityDiagnostics, SnapshotWorker, TaskDefinition, TaskEligibility, TaskId, TaskStatus,
    WorkerId,
};

use crate::error::StoreError;
use crate::inventory;
use crate::reads;
use crate::task_row::load_task;

/// Whether a Worker could run this Task's hard routing constraints right now: online,
/// approved, unrevoked, with Slots and every required capability reported.
fn can_run(worker: &SnapshotWorker, definition: &TaskDefinition) -> bool {
    worker.may_receive_work()
        && worker.inventory.as_ref().is_some_and(|inventory| {
            inventory.slots > 0 && crate::claim::supports(&definition.routing, inventory)
        })
}

/// The base eligibility plus read-only diagnostics for one Task.
pub fn diagnose(
    conn: &Connection,
    task_id: &TaskId,
    online_map: &HashMap<WorkerId, u64>,
    now_ms: i64,
) -> Result<TaskEligibility, StoreError> {
    let mut eligibility = reads::eligibility(conn, task_id)?;
    eligibility.diagnostics = diagnostics(conn, task_id, online_map, now_ms)?;
    Ok(eligibility)
}

/// Compute the diagnostic hints for one Task.
fn diagnostics(
    conn: &Connection,
    task_id: &TaskId,
    online_map: &HashMap<WorkerId, u64>,
    now_ms: i64,
) -> Result<EligibilityDiagnostics, StoreError> {
    let row = load_task(conn, task_id)?;
    let definition = row.definition()?;
    let mut workers = inventory::list_workers(conn, online_map)?;
    workers.retain(|worker| can_run(worker, &definition));

    let missing_capabilities: Vec<String> = definition
        .routing
        .required_capabilities
        .iter()
        .filter(|required| {
            !workers.iter().any(|worker| {
                worker
                    .inventory
                    .as_ref()
                    .is_some_and(|inventory| inventory.capabilities.contains(required))
            })
        })
        .cloned()
        .collect();

    let worker_with_preferred_role_online =
        definition.routing.preferred_role.as_deref().map(|role| {
            workers
                .iter()
                .any(|worker| worker.roles.iter().any(|stored| stored == role))
        });
    let worker_with_preferred_executor_kind_online =
        definition.routing.preferred_executor_kind.map(|kind| {
            workers.iter().any(|worker| {
                worker
                    .inventory
                    .as_ref()
                    .is_some_and(|inventory| inventory.executor_kinds.contains(&kind))
            })
        });
    let queued_for_ms = (row.status == TaskStatus::Queued)
        .then(|| u64::try_from(now_ms.saturating_sub(row.created_at_ms).max(0)).unwrap_or(0));

    Ok(EligibilityDiagnostics {
        online_eligible_worker_count: u64::try_from(workers.len()).unwrap_or(u64::MAX),
        missing_capabilities,
        worker_with_preferred_role_online,
        worker_with_preferred_executor_kind_online,
        queued_for_ms,
    })
}
