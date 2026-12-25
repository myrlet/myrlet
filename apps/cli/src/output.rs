//! Human and `--json` rendering for every CLI command.
//!
//! Shared formatting primitives live here; each domain renders in its own submodule.

use std::io::{self, Write};

use protocol::{GlobalSnapshot, HubStreamEvent, LocalReply};
use serde::Serialize;

pub(crate) mod auth;
mod control;
pub(crate) mod doctor;
mod documents;
mod download;
mod export;
mod owner;
mod prompts;
mod restore;
mod roles;
mod schedules;
mod setup;
mod tasks;
mod watch;
mod webhooks;
mod workers;

pub use self::auth::{
    issued_credential, local_admin_reply, login_complete, logout, revoked_credential,
    rotated_web_token, status,
};
pub use self::control::{
    append_wait, control_outcome, task_control, AppendOutcome, AppendWaitReceipt,
};
pub use self::documents::{document_revision_list, document_saved};
pub use self::download::{download_receipt, DownloadReceipt};
pub use self::export::{export_receipt, ExportReceipt};
pub use self::owner::owner_brief;
pub use self::prompts::{prompt_list, prompt_removed, prompt_saved};
pub use self::restore::{restore_receipt, RestoreReceipt};
pub use self::roles::{role_list, role_record, role_removed};
pub use self::schedules::{schedule_list, schedule_record, schedule_removed};
pub use self::setup::{
    capability_added, capability_list, capability_removed, policy, runtime_settings, space_grant,
    space_grant_list, space_grant_removed, space_list, space_record, space_removed, stats,
    usage_stats,
};
pub use self::workers::{
    approved, enrollment, revoked, rotate, worker_detail, worker_list, worker_updated,
};
pub use protocol::{
    WatchChatMention, WatchCondition, WatchDecision, WatchInboxMessage, WatchOutcome,
    WatchTerminal, WatchWorkerEvent, WatchWorkerEventKind,
};
pub use tasks::{
    bundle_dry_run, bundle_import, round_detail, round_list, task_activity, task_eligibility,
    task_list, task_read, task_receipt, task_record, task_tree, task_trigger,
};
pub use watch::watch_decision;
pub use webhooks::{
    event_subscription_list, event_subscription_removed, webhook_deliveries, webhook_list,
    webhook_record, webhook_removed, webhook_test,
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

/// Print the result of one execution-local command.
///
/// The `context` command never uses this renderer: it prints the Context Markdown, or the
/// full `LocalReply` with `--json`.
pub fn local_reply<W: Write>(out: &mut W, reply: &LocalReply) -> io::Result<()> {
    writeln!(
        out,
        "Operation: {}",
        sanitize_terminal(&reply.operation.to_string())
    )?;
    writeln!(out, "Task: {}", sanitize_terminal(reply.task_id.as_str()))?;
    writeln!(out, "LocalReceipt: {}", reply.local_receipt)?;
    if let Some(confirmed) = reply.hub_confirmed {
        writeln!(out, "HubConfirmed: {confirmed}")?;
    }
    if let Some(outcome) = reply.deliverable_outcome {
        writeln!(out, "DeliverableOutcome: {}", label(&outcome))?;
    }
    if let Some(accepted) = reply.close_accepted {
        writeln!(out, "CloseAccepted: {accepted}")?;
    }
    writeln!(out, "Outcome: {}", sanitize_terminal(&reply.outcome))?;
    if let Some(artifact_id) = &reply.artifact_id {
        writeln!(out, "ArtifactId: {}", sanitize_terminal(artifact_id))?;
    }
    if let Some(link_id) = &reply.link_id {
        writeln!(out, "LinkId: {}", sanitize_terminal(link_id))?;
    }
    if let Some(local) = &reply.local_sha256 {
        writeln!(out, "LocalSha256: {}", sanitize_terminal(local))?;
    }
    if let Some(hub) = &reply.hub_sha256 {
        writeln!(out, "HubSha256: {}", sanitize_terminal(hub))?;
    }
    for warning in &reply.warnings {
        writeln!(out, "Warning: {}", sanitize_terminal(warning))?;
    }
    Ok(())
}

/// Print one NDJSON Snapshot line for `watch`.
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
        "snapshot: {} task(s), {} worker(s)",
        snapshot.total_tasks,
        snapshot.workers.len(),
    )
}

/// Print one NDJSON event line for `watch`.
pub fn event_line<W: Write>(out: &mut W, event: &HubStreamEvent, as_json: bool) -> io::Result<()> {
    if as_json {
        let payload = serde_json::json!({ "type": "event", "event": event });
        return to_json(out, &payload);
    }
    writeln!(
        out,
        "event {} #{} at {}",
        event.kind, event.event_seq, event.created_at_ms
    )
}
