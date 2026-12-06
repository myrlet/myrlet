//! Human and `--json` rendering for every CLI command.
//!
//! Shared formatting primitives live here; each domain renders in its own submodule.

use std::io::{self, Write};

use myrlet_protocol::{ContextPage, GlobalSnapshot, HubEventEnvelope, LocalReply, ProgressSummary};
use serde::Serialize;

mod auth;
mod context;
mod setup;
mod tasks;
mod workers;

pub use self::auth::{
    approved_device, credential_list, denied_device, device_request_list, local_admin_reply,
    login_complete, login_started, logout, revoked_credential, rotated_web_token, status,
};
pub use self::context::{binding_record, prompt_list, prompt_record, skill_list, skill_record};
pub use self::setup::{
    capability_added, capability_list, capability_removed, policy, stats, workspace_list,
    workspace_record, workspace_removed,
};
pub use self::workers::{
    approved, enrollment, revoked, rotate, worker_detail, worker_list, worker_updated,
};
pub use tasks::{
    bundle_import, task_activity, task_eligibility, task_list, task_read, task_record, task_tree,
};

pub(crate) fn to_json<W: Write, T: Serialize>(out: &mut W, value: &T) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value).map_err(io::Error::other)?;
    writeln!(out)
}

pub(super) fn label<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(super) fn optional<T: std::fmt::Display>(value: Option<&T>) -> String {
    value.map_or_else(
        || "none".to_string(),
        |value| sanitize_terminal(&value.to_string()),
    )
}

pub(super) fn list<T: std::fmt::Display>(values: &[T]) -> String {
    if values.is_empty() {
        return "none".to_string();
    }
    values
        .iter()
        .map(|value| sanitize_terminal(&value.to_string()))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(width.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

/// Neutralize terminal control characters in untrusted text.
///
/// Newlines and tabs are kept so intended multiline rendering still works; every
/// other Unicode control character (C0, DEL, and C1) becomes `U+FFFD`. Human output
/// uses this; `--json` keeps the raw value and lets JSON escaping carry the controls.
pub(crate) fn sanitize_terminal(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '\n' | '\t' => character,
            control if control.is_control() => '\u{FFFD}',
            other => other,
        })
        .collect()
}

/// `resolved/total` and the optional percentage for one Progress summary.
///
/// An empty plan has no percentage, and Progress carries no whole-Task estimate.
pub(super) fn progress_summary(summary: &ProgressSummary) -> String {
    let percentage = summary
        .percentage
        .map_or_else(String::new, |value| format!(" {value}%"));
    format!(
        "steps {}/{}{percentage}",
        summary.resolved_steps, summary.total_steps
    )
}

/// Print the result of one execution-local command.
pub fn local_reply<W: Write>(out: &mut W, reply: &LocalReply) -> io::Result<()> {
    writeln!(out, "Operation: {}", reply.operation)?;
    writeln!(out, "Task: {}", reply.task_id)?;
    writeln!(out, "LocalReceipt: {}", reply.local_receipt)?;
    if let Some(confirmed) = reply.hub_confirmed {
        writeln!(out, "HubConfirmed: {confirmed}")?;
    }
    if let Some(outcome) = reply.deliverable_outcome {
        writeln!(out, "DeliverableOutcome: {}", label(&outcome))?;
    }
    writeln!(out, "Outcome: {}", reply.outcome)?;
    if let Some(artifact_id) = &reply.artifact_id {
        writeln!(out, "ArtifactId: {artifact_id}")?;
    }
    if let Some(link_id) = &reply.link_id {
        writeln!(out, "LinkId: {link_id}")?;
    }
    if let Some(local) = &reply.local_sha256 {
        writeln!(out, "LocalSha256: {local}")?;
    }
    if let Some(hub) = &reply.hub_sha256 {
        writeln!(out, "HubSha256: {hub}")?;
    }
    if let Some(context) = &reply.context {
        writeln!(out, "Workspace: {}", context.workspace_id)?;
        writeln!(out, "Prompts: {}", context.prompts.len())?;
        for prompt in &context.prompts {
            writeln!(
                out,
                "  {} [{}] {} bytes",
                sanitize_terminal(&prompt.name),
                sanitize_terminal(&prompt.source),
                prompt.byte_length
            )?;
        }
        writeln!(out, "Skills: {}", context.skills.len())?;
        for skill in &context.skills {
            writeln!(
                out,
                "  {} [{}] {}",
                sanitize_terminal(&skill.name),
                list(&skill.sources),
                sanitize_terminal(&skill.description)
            )?;
        }
        if context.truncated {
            writeln!(out, "Index truncated at the fixed entry bound")?;
        }
    }
    if let Some(page) = &reply.page {
        write!(out, "{}", sanitize_terminal(&page.text))?;
        if !page.text.ends_with('\n') {
            writeln!(out)?;
        }
        writeln!(
            out,
            "Page: {} {}{} (done: {})",
            page.kind,
            page.name.as_deref().unwrap_or("all"),
            page.path
                .as_deref()
                .map(|path| format!(" {path}"))
                .unwrap_or_default(),
            page.done
        )?;
        if let Some(command) = continuation_command(page) {
            writeln!(out, "Continue: {command}")?;
        }
    }
    for warning in &reply.warnings {
        writeln!(out, "Warning: {warning}")?;
    }
    Ok(())
}

/// Build the concrete, shell-safe continuation command for one partial page.
fn continuation_command(page: &ContextPage) -> Option<String> {
    let cursor = page.next_cursor.as_deref()?;
    let command = match page.kind.as_str() {
        "prompts" => "prompts",
        "skill" | "skills" => "skills",
        other => other,
    };
    let mut parts = vec![
        "myrlet".to_string(),
        "context".to_string(),
        command.to_string(),
        "read".to_string(),
        shell_quote(page.task_id.as_str()),
    ];
    if let Some(name) = &page.name {
        parts.push(shell_quote(name));
    }
    if let Some(path) = &page.path {
        parts.push(shell_quote(path));
    }
    parts.push("--cursor".to_string());
    parts.push(shell_quote(cursor));
    Some(parts.join(" "))
}

/// Quote one argument for a POSIX shell only when it is not a plain safe token.
fn shell_quote(raw: &str) -> String {
    if !raw.is_empty()
        && raw.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'.' | b'_' | b'-' | b'/' | b':' | b'+' | b',' | b'@' | b'='
                )
        })
    {
        return raw.to_string();
    }
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Print one NDJSON Snapshot line for `events watch`.
pub fn snapshot_line<W: Write>(
    out: &mut W,
    snapshot: &GlobalSnapshot,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        let payload = serde_json::json!({ "type": "snapshot", "snapshot": snapshot });
        return to_json(out, &payload);
    }
    writeln!(
        out,
        "snapshot: {} task(s), {} worker(s), eventCursor {}",
        snapshot.total_tasks,
        snapshot.workers.len(),
        snapshot.event_cursor
    )
}

/// Print one NDJSON event line for `events watch`.
pub fn event_line<W: Write>(
    out: &mut W,
    event: &HubEventEnvelope,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        let payload = serde_json::json!({ "type": "event", "event": event });
        return to_json(out, &payload);
    }
    writeln!(
        out,
        "event {} {} at {}",
        event.seq, event.kind, event.created_at_ms
    )
}
