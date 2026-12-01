//! Human and `--json` rendering for every CLI command.

use std::io::{self, Write};

use myrlet_protocol::{
    ActivityItem, ActivityPage, GlobalSnapshot, HubEventEnvelope, LocalReply, ProgressSummary,
    RelatedTaskSummary, TaskBundleImportResponse, TaskEligibility, TaskListResponse,
    TaskReadResponse, TaskRecord, TaskTreeResponse,
};
use serde::Serialize;

mod workers;

pub use workers::{
    approved, capability_added, capability_list, capability_removed, enrollment, policy, revoked,
    rotate, stats, worker_detail, worker_list, worker_updated,
};

fn to_json<W: Write, T: Serialize>(out: &mut W, value: &T) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value).map_err(io::Error::other)?;
    writeln!(out)
}

fn label<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn optional<T: std::fmt::Display>(value: Option<&T>) -> String {
    value.map_or_else(|| "none".to_string(), |value| value.to_string())
}

fn list<T: std::fmt::Display>(values: &[T]) -> String {
    if values.is_empty() {
        return "none".to_string();
    }
    values
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(width.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

/// `resolved/total` and the reported estimate for one Progress summary.
///
/// The estimate is the Harness's own value and is never predicted or counted
/// down; `none` marks an unknown estimate and an empty plan has no percentage.
fn progress_summary(summary: &ProgressSummary) -> String {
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

/// Print one Task read within the credential's visibility.
pub fn task_read<W: Write>(out: &mut W, read: &TaskReadResponse, as_json: bool) -> io::Result<()> {
    if as_json {
        return to_json(out, read);
    }
    match (&read.task, &read.summary) {
        (Some(record), _) => task_record(out, record, false)?,
        (None, Some(summary)) => related_summary(out, summary)?,
        (None, None) => writeln!(out, "Task: (not visible)")?,
    }
    if !read.related.is_empty() {
        writeln!(out, "RelatedTasks:")?;
        for related in &read.related {
            writeln!(
                out,
                "  {}  {}  {}",
                related.id,
                label(&related.status),
                truncate(&related.title, 40)
            )?;
        }
        if read.related_truncated {
            writeln!(out, "  (more related Tasks exist than shown)")?;
        }
    }
    Ok(())
}

fn related_summary<W: Write>(out: &mut W, summary: &RelatedTaskSummary) -> io::Result<()> {
    writeln!(out, "Task: {}", summary.id)?;
    writeln!(out, "Title: {}", summary.title)?;
    writeln!(out, "Status: {}", label(&summary.status))?;
    writeln!(out, "Parent: {}", optional(summary.parent_task_id.as_ref()))?;
    writeln!(out, "Depth: {}", summary.depth)?;
    writeln!(out, "Dependencies: {}", list(&summary.dependencies))?;
    writeln!(out, "Summary: limited one-hop related-Task view")
}

/// Print one authoritative Task record, including its claim, run record, and activity count.
pub fn task_record<W: Write>(out: &mut W, record: &TaskRecord, as_json: bool) -> io::Result<()> {
    if as_json {
        return to_json(out, record);
    }
    writeln!(out, "Task: {}", record.id)?;
    writeln!(out, "Title: {}", record.task.title)?;
    writeln!(out, "Status: {}", label(&record.status))?;
    writeln!(out, "Owner: {}", optional(record.owner_worker_id.as_ref()))?;
    writeln!(out, "Root: {}", record.root_task_id)?;
    writeln!(
        out,
        "Parent: {}",
        optional(record.task.parent_task_id.as_ref())
    )?;
    writeln!(out, "Depth: {}", record.depth)?;
    writeln!(out, "Dependencies: {}", list(&record.task.dependencies))?;
    if record.blocked_by.is_empty() {
        writeln!(out, "BlockedBy: none")?;
    } else {
        writeln!(out, "BlockedBy:")?;
        for blocker in &record.blocked_by {
            writeln!(out, "  {} ({})", blocker.task_id, label(&blocker.status))?;
        }
    }
    write_claim(out, record)?;
    write_progress(out, record)?;
    if let Some(result) = &record.result_markdown {
        writeln!(out, "Result:")?;
        if let Some(recorded_at_ms) = record.result_recorded_at_ms {
            writeln!(out, "  RecordedAtMs: {recorded_at_ms}")?;
        }
        if let Some(sha256) = &record.result_sha256 {
            writeln!(out, "  Sha256: {sha256}")?;
        }
        for line in result.lines() {
            writeln!(out, "  {line}")?;
        }
    }
    if let Some(summary) = &record.harness_summary {
        writeln!(out, "HarnessSummary: {summary}")?;
    }
    writeln!(out, "ActivityCount: {}", record.activity_count)?;
    if let Some(run) = &record.run {
        writeln!(out, "Run:")?;
        writeln!(out, "  ExecutorKind: {}", run.executor_kind.as_str())?;
        writeln!(out, "  Model: {}", optional(run.model.as_ref()))?;
        writeln!(out, "  SessionId: {}", optional(run.session_id.as_ref()))?;
        writeln!(
            out,
            "  StartedAtMs: {}",
            optional(run.started_at_ms.as_ref())
        )?;
        writeln!(out, "  EndedAtMs: {}", optional(run.ended_at_ms.as_ref()))?;
        if let Some(usage) = &run.usage {
            writeln!(
                out,
                "  Usage: input={} output={} cacheRead={} cacheWrite={} reasoning={}",
                optional(usage.input_tokens.as_ref()),
                optional(usage.output_tokens.as_ref()),
                optional(usage.cache_read_tokens.as_ref()),
                optional(usage.cache_write_tokens.as_ref()),
                optional(usage.reasoning_tokens.as_ref()),
            )?;
        }
    }
    Ok(())
}

/// Print the latest accepted Progress steps in index order.
///
/// `none` states that no report was accepted yet; `(empty plan)` states an
/// explicit `[]`. A step keeps its own status and only its reported times.
fn write_progress<W: Write>(out: &mut W, record: &TaskRecord) -> io::Result<()> {
    let Some(steps) = &record.progress else {
        writeln!(out, "Progress: none")?;
        return Ok(());
    };
    if steps.is_empty() {
        writeln!(out, "Progress: (empty plan)")?;
        return Ok(());
    }
    writeln!(out, "Progress:")?;
    for step in steps {
        let detail = step
            .detail
            .as_deref()
            .filter(|detail| !detail.is_empty())
            .map_or_else(String::new, |detail| format!("  detail: {detail}"));
        writeln!(
            out,
            "  {} {} [{}]{detail}",
            step.index,
            step.title,
            label(&step.status)
        )?;
        if step.started_at_ms.is_some()
            || step.ended_at_ms.is_some()
            || step.estimated_end_at_ms.is_some()
        {
            writeln!(
                out,
                "    StartedAtMs: {}  EndedAtMs: {}  EstimatedEndAtMs: {}",
                optional(step.started_at_ms.as_ref()),
                optional(step.ended_at_ms.as_ref()),
                optional(step.estimated_end_at_ms.as_ref())
            )?;
        }
    }
    Ok(())
}

fn write_claim<W: Write>(out: &mut W, record: &TaskRecord) -> io::Result<()> {
    match &record.claimed_worker_id {
        None => writeln!(out, "Claim: none"),
        Some(worker_id) => {
            writeln!(out, "Claim:")?;
            writeln!(out, "  Worker: {worker_id}")?;
            writeln!(out, "  Slot: {}", optional(record.slot_id.as_ref()))?;
            let executor = record
                .executor_kind
                .map_or_else(|| "none".to_string(), |kind| kind.as_str().to_string());
            writeln!(out, "  ExecutorKind: {executor}")?;
            writeln!(
                out,
                "  ClaimedAtMs: {}",
                optional(record.claimed_at_ms.as_ref())
            )?;
            let cancel_state = record
                .cancel_state
                .as_ref()
                .map_or_else(|| "none".to_string(), label);
            writeln!(out, "  CancelState: {cancel_state}")?;
            Ok(())
        }
    }
}

/// Print the bounded Task summary page.
pub fn task_list<W: Write>(out: &mut W, page: &TaskListResponse, as_json: bool) -> io::Result<()> {
    if as_json {
        return to_json(out, page);
    }
    writeln!(out, "ID | STATUS | CLAIM | ACTIVITY | TITLE")?;
    for task in &page.tasks {
        let claim = task
            .claimed_worker_id
            .as_ref()
            .map_or_else(|| "-".to_string(), |worker_id| worker_id.to_string());
        let blocked = if task.blocked_by.is_empty() {
            String::new()
        } else {
            format!(" blocked:{}", task.blocked_by.len())
        };
        let progress = task
            .progress_summary
            .as_ref()
            .map_or_else(String::new, |summary| {
                format!(" {}", progress_summary(summary))
            });
        writeln!(
            out,
            "{:<36} {:<10} {:<20} {:>8}  {:<24}{}{}",
            task.id,
            label(&task.status),
            claim,
            task.activity_count,
            truncate(&task.title, 24),
            progress,
            blocked
        )?;
    }
    writeln!(
        out,
        "total {} task(s), truncated: {}",
        page.total_tasks, page.truncated
    )
}

/// Print a bounded Task tree.
pub fn task_tree<W: Write>(out: &mut W, tree: &TaskTreeResponse, as_json: bool) -> io::Result<()> {
    if as_json {
        return to_json(out, tree);
    }
    writeln!(out, "Root: {}", tree.root_task_id)?;
    for task in &tree.tasks {
        let indent = "  ".repeat(task.depth.saturating_sub(1) as usize);
        writeln!(
            out,
            "{indent}{}  {}  {}",
            task.id,
            label(&task.status),
            task.task.title
        )?;
    }
    for related in &tree.related {
        writeln!(
            out,
            "  related {}  {}  {}",
            related.id,
            label(&related.status),
            truncate(&related.title, 40)
        )?;
    }
    if tree.related_truncated {
        writeln!(out, "related truncated: true")?;
    }
    writeln!(out, "truncated: {}", tree.truncated)
}

/// Print one Task's claimability diagnostics (`tasks eligibility`).
pub fn task_eligibility<W: Write>(
    out: &mut W,
    eligibility: &TaskEligibility,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, eligibility);
    }
    writeln!(out, "Task: {}", eligibility.task_id)?;
    writeln!(out, "Claimable: {}", eligibility.claimable)?;
    if eligibility.blocked_by.is_empty() {
        writeln!(out, "BlockedBy: none")?;
    } else {
        writeln!(out, "BlockedBy:")?;
        for blocker in &eligibility.blocked_by {
            writeln!(out, "  {} ({})", blocker.task_id, label(&blocker.status))?;
        }
    }
    Ok(())
}

/// Print a Bundle import response.
pub fn bundle_import<W: Write>(
    out: &mut W,
    response: &TaskBundleImportResponse,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, response);
    }
    writeln!(out, "Imported {} task(s)", response.tasks.len())?;
    writeln!(out, "Eligible now: {}", list(&response.eligible_task_ids))?;
    for (client_ref, id) in &response.client_ref_to_task_id {
        let status = response
            .tasks
            .iter()
            .find(|task| &task.id == id)
            .map(|task| label(&task.status))
            .unwrap_or_default();
        writeln!(out, "  {client_ref} -> {id} ({status})")?;
    }
    Ok(())
}

/// Print one page of a Task's Activity timeline, ordered by `seq`.
pub fn task_activity<W: Write>(out: &mut W, page: &ActivityPage, as_json: bool) -> io::Result<()> {
    if as_json {
        return to_json(out, page);
    }
    writeln!(out, "Task: {}", page.task_id)?;
    for item in &page.items {
        activity_item(out, item)?;
    }
    match page.next_seq {
        Some(next) => writeln!(out, "nextSeq: {next} (truncated: {})", page.truncated),
        None => writeln!(out, "truncated: {}", page.truncated),
    }
}

fn activity_item<W: Write>(out: &mut W, item: &ActivityItem) -> io::Result<()> {
    let kind = label(&item.kind);
    match &item.kind {
        myrlet_protocol::ActivityKind::ToolCall => {
            let status = item
                .status
                .as_ref()
                .map_or_else(|| "unknown".to_string(), label);
            let error = item.is_error.unwrap_or(false);
            writeln!(
                out,
                "  [{}] {} {} status={status} error={error}",
                item.seq,
                kind,
                optional(item.name.as_ref())
            )?;
        }
        _ => writeln!(
            out,
            "  [{}] {} {}",
            item.seq,
            kind,
            item.text.as_deref().unwrap_or_default()
        )?,
    }
    Ok(())
}

/// Print the result of one execution-local command.
pub fn local_reply<W: Write>(out: &mut W, reply: &LocalReply, as_json: bool) -> io::Result<()> {
    if as_json {
        return to_json(out, reply);
    }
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
