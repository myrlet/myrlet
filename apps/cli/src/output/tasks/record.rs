//! Task record, receipt, and eligibility rendering for the `tasks` command family.

use std::io::{self, Write};

use protocol::{TaskEligibility, TaskReadResponse, TaskRecord, TriggerTaskResponse};

use super::super::{label, list, optional, sanitize_terminal, truncate};
use super::rounds::write_rounds;

/// Print the receipt of one manual draft trigger.
pub fn task_trigger<W: Write>(out: &mut W, response: &TriggerTaskResponse) -> io::Result<()> {
    writeln!(out, "Task: {}", response.task_id)?;
    writeln!(out, "Status: {}", response.status.as_str())
}

/// Print one Task read within the credential's visibility.
pub fn task_read<W: Write>(out: &mut W, read: &TaskReadResponse) -> io::Result<()> {
    let TaskReadResponse::Full {
        task,
        related,
        related_truncated,
    } = read;
    task_record(out, task)?;
    if !related.is_empty() {
        writeln!(out, "RelatedTasks:")?;
        for related in related {
            writeln!(
                out,
                "  {}  {}  {}",
                related.id,
                related.status.as_str(),
                truncate(&sanitize_terminal(&related.title), 40)
            )?;
        }
        if *related_truncated {
            writeln!(out, "  (more related Tasks exist than shown)")?;
        }
    }
    Ok(())
}

pub fn task_receipt<W: Write>(out: &mut W, receipt: &protocol::TaskReceipt) -> io::Result<()> {
    writeln!(out, "Task: {}", receipt.id)?;
    writeln!(out, "Status: {}", receipt.status.as_str())?;
    writeln!(out, "Owner: {}", optional(receipt.owner_worker_id.as_ref()))
}

/// Print one authoritative Task record, including its claim, Rounds, and activity count.
pub fn task_record<W: Write>(out: &mut W, record: &TaskRecord) -> io::Result<()> {
    writeln!(out, "Task: {}", record.id)?;
    writeln!(out, "Title: {}", sanitize_terminal(&record.task.title))?;
    writeln!(out, "Space: {}", record.task.space_id)?;
    writeln!(out, "Status: {}", record.status.as_str())?;
    writeln!(out, "Priority: {}", record.task.priority.as_str())?;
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
            writeln!(
                out,
                "  {} ({}, {})",
                blocker.task_id,
                blocker.status.as_str(),
                blocker.condition.as_str()
            )?;
        }
    }
    write_claim(out, record)?;
    write_rounds(out, &record.rounds)?;
    if let Some(diagnostic) = &record.failure_diagnostic {
        writeln!(out, "FailureDiagnostic:")?;
        for line in diagnostic.lines() {
            writeln!(out, "  {}", sanitize_terminal(line))?;
        }
    }
    if let Some(result) = &record.deliverable.result {
        writeln!(out, "Result:")?;
        writeln!(out, "  RecordedAtMs: {}", result.recorded_at_ms)?;
        writeln!(out, "  Sha256: {}", sanitize_terminal(&result.sha256))?;
        for line in result.markdown.lines() {
            writeln!(out, "  {}", sanitize_terminal(line))?;
        }
    }
    if !record.deliverable.artifacts.is_empty() {
        writeln!(out, "Artifacts:")?;
        for artifact in &record.deliverable.artifacts {
            writeln!(
                out,
                "  {}  {}  {} bytes  {}{}",
                sanitize_terminal(&artifact.id),
                sanitize_terminal(&artifact.name),
                artifact.size_bytes,
                sanitize_terminal(
                    artifact
                        .media_type
                        .as_deref()
                        .unwrap_or("unknown media type")
                ),
                artifact
                    .source_round_number
                    .map(|number| format!("  Round {number}"))
                    .unwrap_or_default()
            )?;
        }
    }
    if !record.deliverable.links.is_empty() {
        writeln!(out, "Links:")?;
        for link in &record.deliverable.links {
            writeln!(
                out,
                "  {}  {}  {}{}",
                sanitize_terminal(&link.id),
                link.title
                    .as_deref()
                    .map_or_else(|| "untitled".to_string(), sanitize_terminal),
                sanitize_terminal(&link.url),
                link.source_round_number
                    .map(|number| format!("  Round {number}"))
                    .unwrap_or_default()
            )?;
        }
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
        // The final native turn's outcome; absent is unknown, never a success verdict.
        if let Some(outcome) = run.end_outcome {
            writeln!(out, "  EndOutcome: {}", label(&outcome))?;
        }
    }
    Ok(())
}

fn write_claim<W: Write>(out: &mut W, record: &TaskRecord) -> io::Result<()> {
    writeln!(out, "WorkerOnline: {}", record.worker_online)?;
    writeln!(out, "ControlAvailable: {}", record.control_available)?;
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
            writeln!(
                out,
                "  ClaimReleasedAtMs: {}",
                optional(record.claim_released_at_ms.as_ref())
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

/// Print one Task's claimability diagnostics (`eligibility`).
pub fn task_eligibility<W: Write>(out: &mut W, eligibility: &TaskEligibility) -> io::Result<()> {
    writeln!(out, "Task: {}", eligibility.task_id)?;
    writeln!(out, "Claimable: {}", eligibility.claimable)?;
    if eligibility.blocked_by.is_empty() {
        writeln!(out, "BlockedBy: none")?;
    } else {
        writeln!(out, "BlockedBy:")?;
        for blocker in &eligibility.blocked_by {
            writeln!(out, "  {} ({})", blocker.task_id, blocker.status.as_str())?;
        }
    }
    Ok(())
}
