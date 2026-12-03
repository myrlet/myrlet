//! Human and `--json` rendering for every CLI command.
//!
//! Shared formatting primitives live here; each domain renders in its own submodule.

use std::io::{self, Write};

use myrlet_protocol::{GlobalSnapshot, HubEventEnvelope, LocalReply, ProgressSummary};
use serde::Serialize;

mod context;
mod setup;
mod tasks;
mod workers;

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

/// `resolved/total` and the reported estimate for one Progress summary.
///
/// The estimate is the Harness's own value and is never predicted or counted
/// down; `none` marks an unknown estimate and an empty plan has no percentage.
pub(super) fn progress_summary(summary: &ProgressSummary) -> String {
    let percentage = summary
        .percentage
        .map_or_else(String::new, |value| format!(" {value}%"));
    let estimate = summary
        .estimated_remaining_ms
        .map_or_else(|| "eta none".to_string(), |ms| format!("eta {ms}ms"));
    format!(
        "steps {}/{}{percentage} {estimate}",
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
    writeln!(out, "Outcome: {}", reply.outcome)?;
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
        if let Some(cursor) = &page.next_cursor {
            writeln!(
                out,
                "Continue: myrlet context {} read {} {}--cursor {}",
                page.kind,
                page.task_id,
                page.name
                    .as_deref()
                    .map(|name| format!("{name} "))
                    .unwrap_or_default(),
                cursor
            )?;
        }
    }
    for warning in &reply.warnings {
        writeln!(out, "Warning: {warning}")?;
    }
    Ok(())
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
