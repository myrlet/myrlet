//! Human and `--json` rendering for the Hub setup and administration commands:
//! `stats`, `policy`, and the capability list.

use std::io::{self, Write};

use protocol::{
    CapabilityListResponse, CreateCapabilityResponse, DeleteSpaceGrantResponse,
    DeleteSpaceResponse, RemoveCapabilityResponse, RuntimeSetting, RuntimeSettings,
    SecurityTrustSettings, Space, SpaceGrant, SpaceGrantListResponse, SpaceListResponse,
    StatsResponse, TokenTotals, UsageStatsResponse,
};

/// Print the Hub-wide Worker approval policy.
pub fn policy<W: Write>(out: &mut W, settings: &SecurityTrustSettings) -> io::Result<()> {
    writeln!(
        out,
        "AutoApproveWorkers: {}",
        !settings.require_worker_approval
    )
}

/// Print the current effective runtime settings with source and startup default.
pub fn runtime_settings<W: Write>(out: &mut W, settings: &RuntimeSettings) -> io::Result<()> {
    print_runtime_setting(
        out,
        "ArchiveRetentionDays",
        &settings.archive_retention_days,
        |value| value.map_or_else(|| "none".to_string(), |days| days.to_string()),
    )?;
    print_runtime_setting(out, "McpMode", &settings.mcp_mode, |value| {
        value.as_str().to_string()
    })?;
    print_runtime_setting(
        out,
        "McpAllowAdminToken",
        &settings.mcp_allow_admin_token,
        |value| value.to_string(),
    )?;
    print_runtime_setting(
        out,
        "McpOAuthAllowedSubjects",
        &settings.mcp_oauth_allowed_subjects,
        |values| format_list(values),
    )?;
    print_runtime_setting(
        out,
        "McpOAuthAllowedEmails",
        &settings.mcp_oauth_allowed_emails,
        |values| format_list(values),
    )
}

fn print_runtime_setting<T, W: Write>(
    out: &mut W,
    label: &str,
    setting: &RuntimeSetting<T>,
    display: impl Fn(&T) -> String,
) -> io::Result<()> {
    writeln!(
        out,
        "{label}: {} [source={}, default={}]",
        display(&setting.value),
        setting.source.as_str(),
        display(&setting.default)
    )
}

fn format_list(values: &[String]) -> String {
    if values.is_empty() {
        "none".to_string()
    } else {
        values.join(",")
    }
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
        "Tasks: {} total (draft {} / held {} / queued {} / starting {} / running {} / idle {} / closing {} / finished {} / failed {} / cancelled {})",
        overview.totals.tasks,
        overview.tasks.draft,
        overview.tasks.held,
        overview.tasks.queued,
        overview.tasks.starting,
        overview.tasks.running,
        overview.tasks.idle,
        overview.tasks.closing,
        overview.tasks.finished,
        overview.tasks.failed,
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
    )?;
    super::onboarding_tip(out)
}

/// Print usage and latency analytics.
pub fn usage_stats<W: Write>(out: &mut W, stats: &UsageStatsResponse) -> io::Result<()> {
    writeln!(
        out,
        "Tasks: {} total (finished {}, failed {}, cancelled {})",
        stats.tasks.total, stats.tasks.finished, stats.tasks.failed, stats.tasks.cancelled
    )?;
    let duration = &stats.rounds.duration_ms;
    writeln!(
        out,
        "Rounds: {} total; duration median={} p90={} max={}",
        stats.rounds.total,
        format_duration(duration.median),
        format_duration(duration.p90),
        format_duration(duration.max)
    )?;
    writeln!(
        out,
        "Tools: duration={} latencyShare={} calls={} errors={} errorRate={}",
        format_duration(stats.rounds.tool_duration_ms),
        format_ratio(stats.rounds.tool_latency_share),
        format_counter(stats.rounds.tool_call_count),
        format_counter(stats.rounds.tool_error_count),
        format_ratio(stats.rounds.tool_error_rate)
    )?;
    writeln!(out, "Tokens: {}", format_tokens(&stats.tokens))?;
    if stats.models.is_empty() {
        writeln!(out, "Models: none")?;
    } else {
        writeln!(out, "Models:")?;
        for model in &stats.models {
            writeln!(
                out,
                "  {} ({})  tasks={}  settledRounds={}  median={}  {}",
                model.model.as_deref().unwrap_or("unknown"),
                model.executor_kind.as_str(),
                model.tasks,
                model.settled_rounds,
                format_duration(model.median_duration_ms),
                format_tokens(&model.tokens)
            )?;
        }
    }
    if stats.workers.is_empty() {
        writeln!(out, "Workers: none")?;
    } else {
        writeln!(out, "Workers:")?;
        for worker in &stats.workers {
            writeln!(
                out,
                "  {}  tasks={}  {}",
                worker.worker_id,
                worker.tasks,
                format_tokens(&worker.tokens)
            )?;
        }
    }
    super::onboarding_tip(out)
}

fn format_duration(value: Option<u64>) -> String {
    value.map_or_else(|| "unknown".to_string(), |ms| format!("{ms}ms"))
}

fn format_counter(value: Option<u64>) -> String {
    value.map_or_else(|| "unknown".to_string(), |count| count.to_string())
}

fn format_ratio(value: Option<f64>) -> String {
    value.map_or_else(
        || "unknown".to_string(),
        |ratio| format!("{:.1}%", ratio * 100.0),
    )
}

fn format_tokens(tokens: &TokenTotals) -> String {
    let cache_hit_rate = tokens.cache_hit_rate.map_or_else(
        || "unknown".to_string(),
        |rate| format!("{:.2}%", rate * 100.0),
    );
    format!(
        "input={} output={} cacheRead={} cacheWrite={} reasoning={} cacheHitRate={}",
        format_counter(tokens.input_tokens),
        format_counter(tokens.output_tokens),
        format_counter(tokens.cache_read_tokens),
        format_counter(tokens.cache_write_tokens),
        format_counter(tokens.reasoning_tokens),
        cache_hit_rate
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
            capability.name,
            capability.created_at_ms,
            super::sanitize_terminal(&capability.description)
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
    writeln!(
        out,
        "Description: {}",
        super::sanitize_terminal(&capability.description)
    )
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

/// Print explicit grants for one Space.
pub fn space_grant_list<W: Write>(out: &mut W, list: &SpaceGrantListResponse) -> io::Result<()> {
    writeln!(out, "Space: {}", list.space_id)?;
    if list.grants.is_empty() {
        writeln!(out, "Grants: none")?;
        return Ok(());
    }
    writeln!(out, "Grants:")?;
    for grant in &list.grants {
        writeln!(
            out,
            "  {}  {}  updatedAtMs={}",
            grant.worker_id,
            grant.level.as_str(),
            grant.updated_at_ms
        )?;
    }
    Ok(())
}

/// Print one stored grant.
pub fn space_grant<W: Write>(out: &mut W, grant: &SpaceGrant) -> io::Result<()> {
    writeln!(out, "Space: {}", grant.space_id)?;
    writeln!(out, "Worker: {}", grant.worker_id)?;
    writeln!(out, "Level: {}", grant.level.as_str())?;
    writeln!(out, "CreatedAtMs: {}", grant.created_at_ms)?;
    writeln!(out, "UpdatedAtMs: {}", grant.updated_at_ms)
}

/// Print one revoked grant.
pub fn space_grant_removed<W: Write>(
    out: &mut W,
    response: &DeleteSpaceGrantResponse,
) -> io::Result<()> {
    writeln!(
        out,
        "Revoked grant for worker {} on space {} (removed: {})",
        response.worker_id, response.space_id, response.removed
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
