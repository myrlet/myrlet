//! Human and `--json` rendering for the Hub setup and administration commands:
//! `stats`, `policy`, and the capability list.

use std::io::{self, Write};

use myrlet_protocol::{
    CapabilityListResponse, CreateCapabilityResponse, DeleteWorkspaceResponse,
    RemoveCapabilityResponse, SecurityTrustSettings, StatsResponse, Workspace,
    WorkspaceListResponse,
};

use super::to_json;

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

/// Print the Workspace catalog.
pub fn workspace_list<W: Write>(
    out: &mut W,
    list: &WorkspaceListResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, list);
    }
    writeln!(out, "ID | LENGTH | UPDATED-AT-MS | NAME")?;
    for workspace in &list.workspaces {
        writeln!(
            out,
            "{:<24} {:>6} {:>14}  {}",
            workspace.id,
            workspace.prompt.as_ref().map_or(0, String::len),
            workspace.updated_at_ms,
            super::sanitize_terminal(&workspace.name)
        )?;
    }
    Ok(())
}

/// Print one Workspace.
pub fn workspace_record<W: Write>(
    out: &mut W,
    workspace: &Workspace,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, workspace);
    }
    writeln!(out, "Workspace: {}", workspace.id)?;
    writeln!(out, "Name: {}", super::sanitize_terminal(&workspace.name))?;
    match &workspace.prompt {
        Some(prompt) => {
            writeln!(out, "Prompt:")?;
            for line in prompt.lines() {
                writeln!(out, "  {}", super::sanitize_terminal(line))?;
            }
        }
        None => writeln!(out, "Prompt: none")?,
    }
    writeln!(out, "CreatedAtMs: {}", workspace.created_at_ms)?;
    writeln!(out, "UpdatedAtMs: {}", workspace.updated_at_ms)
}

/// Print one removed Workspace.
pub fn workspace_removed<W: Write>(
    out: &mut W,
    response: &DeleteWorkspaceResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, response);
    }
    writeln!(
        out,
        "Removed workspace {} (removed: {})",
        response.id, response.removed
    )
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
