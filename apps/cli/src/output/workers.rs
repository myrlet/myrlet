//! Human and `--json` rendering for Worker administration commands.

use std::io::{self, Write};

use protocol::{
    WorkerApprovalStatus, WorkerDetailView, WorkerInventory, WorkerListResponse,
    WorkerUpdateResponse,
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
            "slots={} osFamily={} capabilities={} executors={}",
            inventory.slots,
            inventory
                .os_family
                .map_or("unknown", protocol::OsFamily::as_str),
            list(&inventory.capabilities),
            inventory
                .executors
                .iter()
                .map(|executor| {
                    if executor.models.is_empty() {
                        format!("{}(default)", executor.kind.as_str())
                    } else {
                        format!(
                            "{}(models: {})",
                            executor.kind.as_str(),
                            list(&executor.models)
                        )
                    }
                })
                .collect::<Vec<_>>()
                .join("; ")
        ),
    }
}

/// Print the Worker list.
pub fn worker_list<W: Write>(out: &mut W, response: &WorkerListResponse) -> io::Result<()> {
    writeln!(
        out,
        "WORKER | TIER | APPROVAL | DRAINING | ONLINE | ACTIVE | NAME | UNKNOWN-CAPABILITIES"
    )?;
    for worker in &response.workers {
        writeln!(
            out,
            "{:<20} {:<6} {:<8} {:<8} {:<6} {:>6}  {}  {}",
            worker.worker_id,
            worker.permission_tier.as_str(),
            approval_label(worker.approval),
            worker.draining,
            worker.online,
            worker.active_tasks,
            optional(worker.name.as_ref()),
            list(&worker.unknown_capabilities)
        )?;
    }
    Ok(())
}

/// Print one Worker's detail, including its reported inventory and claimable Tasks.
pub fn worker_detail<W: Write>(out: &mut W, detail: &WorkerDetailView) -> io::Result<()> {
    let worker = &detail.worker;
    writeln!(out, "Worker: {}", worker.worker_id)?;
    writeln!(out, "Name: {}", optional(worker.name.as_ref()))?;
    writeln!(out, "PermissionTier: {}", worker.permission_tier.as_str())?;
    writeln!(out, "Approval: {}", approval_label(worker.approval))?;
    writeln!(out, "Draining: {}", worker.draining)?;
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

/// Print the stored Worker attributes after `update worker:<id>`.
pub fn worker_updated<W: Write>(out: &mut W, response: &WorkerUpdateResponse) -> io::Result<()> {
    writeln!(out, "Worker: {}", response.worker_id)?;
    writeln!(out, "PermissionTier: {}", response.permission_tier.as_str())?;
    writeln!(out, "Name: {}", optional(response.name.as_ref()))?;
    writeln!(out, "Draining: {}", response.draining)?;
    Ok(())
}

/// Print a newly issued enrollment code (operator bootstrap).
pub fn enrollment<W: Write>(
    out: &mut W,
    response: &protocol::CreateEnrollmentCodeResponse,
) -> io::Result<()> {
    writeln!(out, "EnrollmentCode: {}", response.enrollment_code)?;
    writeln!(out, "ExpiresAtMs: {}", response.expires_at_ms)?;
    writeln!(
        out,
        "SuggestedWorkerId: {}",
        optional(response.suggested_worker_id.as_ref())
    )?;
    writeln!(out, "AutoApprove: {}", response.auto_approve)
}

/// Print a rotated Worker credential.
pub fn rotate<W: Write>(out: &mut W, response: &protocol::WorkerCredentials) -> io::Result<()> {
    writeln!(out, "Worker: {}", response.worker_id)?;
    writeln!(out, "Credential: {}", response.credential)
}

/// Print a revocation acknowledgement.
pub fn revoked<W: Write>(
    out: &mut W,
    worker_id: &protocol::WorkerId,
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
    worker_id: &protocol::WorkerId,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        let payload = serde_json::json!({ "workerId": worker_id, "approval": "approved" });
        return to_json(out, &payload);
    }
    writeln!(out, "Approved worker {worker_id}")
}
