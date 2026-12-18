//! Human rendering for Role (Task Blueprint) commands.

use std::io::{self, Write};

use protocol::{DeleteRoleResponse, RoleListResponse, RoleRecord};

/// Print the Role catalog.
pub fn role_list<W: Write>(out: &mut W, list: &RoleListResponse) -> io::Result<()> {
    if list.roles.is_empty() {
        return writeln!(out, "Roles: none");
    }
    writeln!(out, "NAME | PROMPT | SPACE | UPDATED-AT-MS | DESCRIPTION")?;
    for role in &list.roles {
        writeln!(
            out,
            "{:<24} {:<20} {:<16} {:>14}  {}",
            role.name,
            role.prompt_key.as_deref().unwrap_or("-"),
            role.space_id
                .as_ref()
                .map_or_else(|| "-".to_string(), |space| space.to_string()),
            role.updated_at_ms,
            super::sanitize_terminal(&role.description)
        )?;
    }
    Ok(())
}

/// Print one Role record.
pub fn role_record<W: Write>(out: &mut W, role: &RoleRecord) -> io::Result<()> {
    writeln!(out, "Role: {}", role.name)?;
    writeln!(
        out,
        "Description: {}",
        super::sanitize_terminal(&role.description)
    )?;
    writeln!(
        out,
        "PromptKey: {}",
        super::optional(role.prompt_key.as_ref())
    )?;
    writeln!(out, "Space: {}", super::optional(role.space_id.as_ref()))?;
    writeln!(out, "Priority: {}", role.priority.as_str())?;
    writeln!(out, "Tags: {}", super::list(&role.tags))?;
    writeln!(
        out,
        "Capabilities: {}",
        super::list(&role.routing.required_capabilities)
    )?;
    writeln!(
        out,
        "PreferredWorkerId: {}",
        super::optional(role.routing.preferred_worker_id.as_ref())
    )?;
    let executor = role
        .routing
        .preferred_executor_kind
        .map_or_else(|| "none".to_string(), |kind| kind.as_str().to_string());
    writeln!(out, "PreferredExecutorKind: {executor}")?;
    writeln!(
        out,
        "PreferredModel: {}",
        super::optional(role.execution.preferred_model.as_ref())
    )?;
    writeln!(
        out,
        "TimeoutSeconds: {}",
        super::optional(role.execution.timeout_seconds.as_ref())
    )?;
    writeln!(
        out,
        "CompletionPolicy: {}",
        role.execution.completion_policy.as_str()
    )?;
    writeln!(out, "CreatedAtMs: {}", role.created_at_ms)?;
    writeln!(out, "UpdatedAtMs: {}", role.updated_at_ms)
}

/// Print one deleted Role acknowledgement.
pub fn role_removed<W: Write>(out: &mut W, response: &DeleteRoleResponse) -> io::Result<()> {
    writeln!(
        out,
        "Removed role {} (removed: {})",
        response.name, response.removed
    )
}
