//! Read-only claimability diagnostics for `GET /v1/tasks/{id}/eligibility`.
//!
//! The diagnostics explain why a `queued` Task is not being claimed. They are advisory
//! observations over current Hub state and never reserve capacity, pick a Worker, or alter
//! scheduling. The base claimability (`claimable`, `blockedBy`) is owned by [`reads`].

use std::collections::HashSet;

use rusqlite::Connection;

use protocol::{EligibilityDiagnostics, TaskEligibility, TaskId, TaskStatus, WorkerId};

use crate::error::StoreError;
use crate::inventory;
use crate::reads;
use crate::task_row::{load_task, TaskRow};

/// The base eligibility plus read-only diagnostics for one Task.
pub fn diagnose(
    conn: &Connection,
    task_id: &TaskId,
    online_map: &HashSet<WorkerId>,
    now_ms: i64,
) -> Result<TaskEligibility, StoreError> {
    let row = load_task(conn, task_id)?;
    let diagnostics = diagnostics(conn, &row, online_map, now_ms)?;
    reads::eligibility(conn, &row, diagnostics)
}

/// Compute the diagnostic hints for one Task over two separate worker sets.
///
/// `missingCapabilities` is judged across every **online** Worker (not just fully eligible
/// ones): a capability is missing only if no online Worker reports it, so capability coverage
/// is not under-reported when no single Worker matches the whole Task. Role and Executor-kind
/// preference matches are likewise checked across online Workers. Only
/// `onlineEligibleWorkerCount` requires a Worker that satisfies the full Task.
fn diagnostics(
    conn: &Connection,
    row: &TaskRow,
    online_map: &HashSet<WorkerId>,
    now_ms: i64,
) -> Result<EligibilityDiagnostics, StoreError> {
    let definition = row.definition()?;
    let online = inventory::scheduling_workers(conn, online_map)?;
    let space_execute = crate::grants::workers_with_access(
        conn,
        &definition.space_id,
        protocol::SpaceAccessLevel::Collaborate,
    )?;
    let eligible_count = online
        .iter()
        .filter(|worker| space_execute.contains(&worker.worker_id) && worker.supports(&definition))
        .count();

    let missing_capabilities: Vec<String> = definition
        .routing
        .required_capabilities
        .iter()
        .filter(|required| {
            !online.iter().any(|worker| {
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
            online
                .iter()
                .any(|worker| worker.roles.iter().any(|stored| stored == role))
        });
    let policy = definition.execution.completion_policy;
    let worker_with_preferred_executor_kind_online =
        definition.routing.preferred_executor_kind.map(|kind| {
            policy.supports_executor(kind)
                && online.iter().any(|worker| {
                    worker
                        .inventory
                        .as_ref()
                        .is_some_and(|inventory| inventory.has_executor(kind))
                })
        });
    let queued_for_ms = (row.status == Some(TaskStatus::Queued))
        .then(|| u64::try_from(now_ms.saturating_sub(row.created_at_ms).max(0)).unwrap_or(0));

    Ok(EligibilityDiagnostics {
        online_eligible_worker_count: u64::try_from(eligible_count).unwrap_or(u64::MAX),
        missing_capabilities,
        worker_with_preferred_role_online,
        worker_with_preferred_executor_kind_online,
        queued_for_ms,
    })
}
