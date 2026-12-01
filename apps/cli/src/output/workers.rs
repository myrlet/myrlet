//! Human and `--json` rendering for Worker administration commands.

use std::io::{self, Write};

use myrlet_protocol::{
    CapabilityListResponse, CreateCapabilityResponse, RemoveCapabilityResponse,
    SecurityTrustSettings, StatsResponse, WorkerApprovalStatus, WorkerDetailView, WorkerInventory,
    WorkerListResponse, WorkerUpdateResponse,
};

use super::{list, optional, to_json};

fn approval_label(approval: WorkerApprovalStatus) -> &'static str {
    match approval {
        WorkerApprovalStatus::Pending => "pending",
        WorkerApprovalStatus::Approved => "approved",
        WorkerApprovalStatus::Revoked => "revoked",
    }
}

fn inventory_line(inventory: Option<&WorkerInventory>) -> String {
    match inventory {
        None => "none".to_string(),
        Some(inventory) => format!(
            "slots={} capabilities={} executorKinds={}",
            inventory.slots,
            list(&inventory.capabilities),
            inventory
                .executor_kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Print the Worker list.
pub fn worker_list<W: Write>(
    out: &mut W,
    response: &WorkerListResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, response);
    }
    writeln!(
        out,
        "WORKER | TIER | APPROVAL | ONLINE | ACTIVE | NAME | ROLES | UNKNOWN-CAPABILITIES"
    )?;
    for worker in &response.workers {
        writeln!(
            out,
            "{:<20} {:<6} {:<8} {:<6} {:>6}  {}  {}  {}",
            worker.worker_id,
            worker.permission_tier.as_str(),
            approval_label(worker.approval),
            worker.online,
            worker.active_tasks,
            optional(worker.name.as_ref()),
            list(&worker.roles),
            list(&worker.unknown_capabilities)
        )?;
    }
    Ok(())
}

/// Print one Worker's detail, including its reported inventory and claimable Tasks.
pub fn worker_detail<W: Write>(
    out: &mut W,
    detail: &WorkerDetailView,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, detail);
    }
    let worker = &detail.worker;
    writeln!(out, "Worker: {}", worker.worker_id)?;
    writeln!(out, "Name: {}", optional(worker.name.as_ref()))?;
    writeln!(out, "Roles: {}", list(&worker.roles))?;
    writeln!(out, "PermissionTier: {}", worker.permission_tier.as_str())?;
    writeln!(out, "Approval: {}", approval_label(worker.approval))?;
    writeln!(out, "Online: {}", worker.online)?;
    writeln!(out, "Revoked: {}", worker.revoked)?;
    writeln!(
        out,
        "LastSeenAtMs: {}",
        optional(worker.last_seen_at_ms.as_ref())
    )?;
    writeln!(out, "ActiveTasks: {}", worker.active_tasks)?;
    writeln!(
        out,
        "Inventory: {}",
        inventory_line(worker.inventory.as_ref())
    )?;
    writeln!(
        out,
        "UnknownCapabilities: {}",
        list(&worker.unknown_capabilities)
    )?;
    if let Some(tier) = &detail.permission_tier {
        writeln!(out, "StoredPermissionTier: {}", tier.as_str())?;
    }
    if let Some(created_at_ms) = detail.created_at_ms {
        writeln!(out, "CreatedAtMs: {created_at_ms}")?;
    }
    if let Some(rotated_at_ms) = detail.rotated_at_ms {
        writeln!(out, "RotatedAtMs: {rotated_at_ms}")?;
    }
    writeln!(
        out,
        "ClaimableTasks: {}",
        if detail.claimable_task_ids.is_empty() {
            "none".to_string()
        } else {
            detail
                .claimable_task_ids
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        }
    )
}

/// Print the stored Worker attributes after `workers update`.
pub fn worker_updated<W: Write>(
    out: &mut W,
    response: &WorkerUpdateResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, response);
    }
    writeln!(out, "Worker: {}", response.worker_id)?;
    writeln!(out, "PermissionTier: {}", response.permission_tier.as_str())?;
    writeln!(out, "Name: {}", optional(response.name.as_ref()))?;
    writeln!(out, "Roles: {}", list(&response.roles))
}

/// Print a newly issued enrollment code (operator bootstrap).
pub fn enrollment<W: Write>(
    out: &mut W,
    response: &myrlet_protocol::CreateEnrollmentCodeResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, response);
    }
    writeln!(out, "EnrollmentCode: {}", response.enrollment_code)?;
    writeln!(out, "ExpiresAtMs: {}", response.expires_at_ms)?;
    writeln!(
        out,
        "SuggestedWorkerId: {}",
        optional(response.suggested_worker_id.as_ref())
    )
}

/// Print a rotated Worker credential.
pub fn rotate<W: Write>(
    out: &mut W,
    response: &myrlet_protocol::RotateWorkerCredentialResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, response);
    }
    writeln!(out, "Worker: {}", response.worker_id)?;
    writeln!(out, "Hub: {}", response.hub_id)?;
    writeln!(out, "Credential: {}", response.credential)
}

/// Print a revocation acknowledgement.
pub fn revoked<W: Write>(
    out: &mut W,
    worker_id: &myrlet_protocol::WorkerId,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        let payload = serde_json::json!({ "workerId": worker_id, "revoked": true });
        return to_json(out, &payload);
    }
    writeln!(out, "Revoked worker {worker_id}")
}

/// Print an approval acknowledgement.
pub fn approved<W: Write>(
    out: &mut W,
    worker_id: &myrlet_protocol::WorkerId,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        let payload = serde_json::json!({ "workerId": worker_id, "approval": "approved" });
        return to_json(out, &payload);
    }
    writeln!(out, "Approved worker {worker_id}")
}

/// Print the Hub-wide Worker approval policy.
pub fn policy<W: Write>(
    out: &mut W,
    settings: &SecurityTrustSettings,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, settings);
    }
    writeln!(
        out,
        "AutoApproveWorkers: {}",
        !settings.require_worker_approval
    )
}

/// Print the Hub operations overview.
pub fn stats<W: Write>(out: &mut W, overview: &StatsResponse, as_json: bool) -> io::Result<()> {
    if as_json {
        return to_json(out, overview);
    }
    writeln!(
        out,
        "Workers: {} online, {} offline, {} pending approval",
        overview.workers.online, overview.workers.offline, overview.workers.pending_approval
    )?;
    writeln!(
        out,
        "Tasks: {} total (held {} / queued {} / dispatched {} / finished {} / cancelled {})",
        overview.totals.tasks,
        overview.tasks.held,
        overview.tasks.queued,
        overview.tasks.dispatched,
        overview.tasks.finished,
        overview.tasks.cancelled
    )?;
    let oldest = overview
        .queued
        .oldest_queued_for_ms
        .map_or_else(|| "none".to_string(), |ms| format!("{ms}ms"));
    writeln!(
        out,
        "Queued: {} (backlog, dependency-ready {}), oldest {}",
        overview.queued.count, overview.queued.dependency_ready, oldest
    )
}

/// Print the Admin-managed capability list.
pub fn capability_list<W: Write>(
    out: &mut W,
    list: &CapabilityListResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, list);
    }
    if list.capabilities.is_empty() {
        return writeln!(out, "Capabilities: none");
    }
    writeln!(out, "NAME | CREATED-AT-MS | DESCRIPTION")?;
    for capability in &list.capabilities {
        writeln!(
            out,
            "{:<32} {:>14}  {}",
            capability.name, capability.created_at_ms, capability.description
        )?;
    }
    Ok(())
}

/// Print one added capability.
pub fn capability_added<W: Write>(
    out: &mut W,
    response: &CreateCapabilityResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, response);
    }
    let capability = &response.capability;
    writeln!(out, "Added capability {}", capability.name)?;
    writeln!(out, "Description: {}", capability.description)
}

/// Print one removed capability name.
pub fn capability_removed<W: Write>(
    out: &mut W,
    response: &RemoveCapabilityResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, response);
    }
    writeln!(
        out,
        "Removed capability {} (removed: {})",
        response.name, response.removed
    )
}
