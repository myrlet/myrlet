//! Human and `--json` rendering for the Hub setup and administration commands:
//! `stats`, `policy`, and the capability list.

use std::io::{self, Write};

use protocol::{
    CapabilityListResponse, CreateCapabilityResponse, DeleteSpaceResponse,
    RemoveCapabilityResponse, SecurityTrustSettings, Space, SpaceListResponse, StatsResponse,
};

/// Print the Hub-wide Worker approval policy.
pub fn policy<W: Write>(out: &mut W, settings: &SecurityTrustSettings) -> io::Result<()> {
    writeln!(
        out,
        "AutoApproveWorkers: {}",
        !settings.require_worker_approval
    )
}

/// Print the Hub operations overview.
pub fn stats<W: Write>(out: &mut W, overview: &StatsResponse) -> io::Result<()> {
    writeln!(
        out,
        "Workers: {} online, {} offline, {} pending approval",
        overview.workers.online, overview.workers.offline, overview.workers.pending_approval
    )?;
    writeln!(
        out,
        "Tasks: {} total (draft {} / held {} / queued {} / starting {} / running {} / idle {} / closing {} / finished {} / cancelled {})",
        overview.totals.tasks,
        overview.tasks.draft,
        overview.tasks.held,
        overview.tasks.queued,
        overview.tasks.starting,
        overview.tasks.running,
        overview.tasks.idle,
        overview.tasks.closing,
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
pub fn capability_list<W: Write>(out: &mut W, list: &CapabilityListResponse) -> io::Result<()> {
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
) -> io::Result<()> {
    let capability = &response.capability;
    writeln!(out, "Added capability {}", capability.name)?;
    writeln!(out, "Description: {}", capability.description)
}

/// Print the Space catalog.
pub fn space_list<W: Write>(out: &mut W, list: &SpaceListResponse) -> io::Result<()> {
    writeln!(out, "ID | UPDATED-AT-MS | NAME")?;
    for space in &list.spaces {
        writeln!(
            out,
            "{:<24} {:>14}  {}",
            space.id,
            space.updated_at_ms,
            super::sanitize_terminal(&space.name)
        )?;
    }
    Ok(())
}

/// Print one Space.
pub fn space_record<W: Write>(out: &mut W, space: &Space) -> io::Result<()> {
    writeln!(out, "Space: {}", space.id)?;
    writeln!(out, "Name: {}", super::sanitize_terminal(&space.name))?;
    writeln!(out, "CreatedAtMs: {}", space.created_at_ms)?;
    writeln!(out, "UpdatedAtMs: {}", space.updated_at_ms)
}

/// Print one removed Space.
pub fn space_removed<W: Write>(out: &mut W, response: &DeleteSpaceResponse) -> io::Result<()> {
    writeln!(
        out,
        "Removed space {} (removed: {})",
        response.id, response.removed
    )
}

/// Print one removed capability name.
pub fn capability_removed<W: Write>(
    out: &mut W,
    response: &RemoveCapabilityResponse,
) -> io::Result<()> {
    writeln!(
        out,
        "Removed capability {} (removed: {})",
        response.name, response.removed
    )
}
