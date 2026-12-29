//! Human rendering for `myrlet owner brief`.

use std::io::{self, Write};

use protocol::{
    OwnerBrief, OwnerBriefDocumentPointer, OwnerBriefInboxDecision, OwnerBriefOwnerMention,
    OwnerBriefTask, OwnerBriefWorker,
};

use super::{optional, sanitize_terminal};

fn document_pointer(
    out: &mut dyn Write,
    label: &str,
    pointer: &OwnerBriefDocumentPointer,
) -> io::Result<()> {
    writeln!(
        out,
        "  {label}: {} revision={} updatedAtMs={}",
        pointer.id,
        pointer.revision,
        optional(pointer.updated_at_ms.as_ref())
    )
}

fn worker_line(out: &mut dyn Write, worker: &OwnerBriefWorker) -> io::Result<()> {
    let slots = worker
        .slots
        .map_or_else(|| "unknown".to_string(), |slots| slots.to_string());
    let available = worker
        .available_slots
        .map_or_else(|| "unknown".to_string(), |slots| slots.to_string());
    let approval = match worker.approval {
        protocol::WorkerApprovalStatus::Pending => "pending",
        protocol::WorkerApprovalStatus::Approved => "approved",
        protocol::WorkerApprovalStatus::Revoked => "revoked",
    };
    writeln!(
        out,
        "  {}  tier={} approval={} draining={} slots={} active={} available={} name={}",
        worker.worker_id,
        worker.permission_tier.as_str(),
        approval,
        worker.draining,
        slots,
        worker.active_tasks,
        available,
        optional(worker.name.as_ref())
    )
}

fn task_lines(out: &mut dyn Write, label: &str, tasks: &[OwnerBriefTask]) -> io::Result<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    writeln!(out, "  {label}:")?;
    for task in tasks {
        writeln!(
            out,
            "    {}  {}  {}  updatedAtMs={}",
            task.id,
            task.status.as_str(),
            sanitize_terminal(&task.title),
            task.updated_at_ms
        )?;
    }
    Ok(())
}

fn decision_line(out: &mut dyn Write, decision: &OwnerBriefInboxDecision) -> io::Result<()> {
    let choices = if decision.choices.is_empty() {
        "free-text".to_string()
    } else {
        decision
            .choices
            .iter()
            .map(|choice| format!("{}={}", choice.id, sanitize_terminal(&choice.label)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(
        out,
        "  message:{}  task:{}  space:{}  createdAtMs={}  choices=[{choices}]  {}",
        decision.id,
        decision.task_id,
        optional(decision.space_id.as_ref()),
        decision.created_at_ms,
        sanitize_terminal(&decision.markdown)
    )
}

fn mention_line(out: &mut dyn Write, mention: &OwnerBriefOwnerMention) -> io::Result<()> {
    writeln!(
        out,
        "  message:{}  space:{}  sender={}  inInbox={}  createdAtMs={}  mentions={}  {}",
        mention.id,
        mention.space_id,
        mention.sender_kind.as_str(),
        mention.in_inbox,
        mention.created_at_ms,
        mention.mentions.join(","),
        sanitize_terminal(&mention.markdown)
    )
}

/// Print one compact cross-Space operational brief.
pub fn owner_brief<W: Write>(out: &mut W, brief: &OwnerBrief) -> io::Result<()> {
    writeln!(out, "GeneratedAtMs: {}", brief.generated_at_ms)?;
    writeln!(
        out,
        "Tasks: total={} truncated={}",
        brief.total_tasks, brief.tasks_truncated
    )?;
    writeln!(
        out,
        "Workers: {} online, {} offline",
        brief.workers.online.len(),
        brief.workers.offline.len()
    )?;
    if !brief.workers.online.is_empty() {
        writeln!(out, "  Online:")?;
        for worker in &brief.workers.online {
            worker_line(out, worker)?;
        }
    }
    if !brief.workers.offline.is_empty() {
        writeln!(out, "  Offline:")?;
        for worker in &brief.workers.offline {
            worker_line(out, worker)?;
        }
    }

    for space in &brief.spaces {
        writeln!(
            out,
            "Space: {} ({})",
            space.id,
            sanitize_terminal(&space.name)
        )?;
        document_pointer(out, "Memory", &space.documents.memory)?;
        document_pointer(out, "Board", &space.documents.board)?;
        task_lines(out, "Active", &space.tasks.active)?;
        task_lines(out, "Queued", &space.tasks.queued)?;
        task_lines(out, "Held", &space.tasks.held)?;
        task_lines(out, "Idle", &space.tasks.idle)?;
        task_lines(out, "Failed", &space.tasks.failed)?;
    }

    if brief.pending_inbox_decisions.is_empty() {
        if brief.pending_inbox_decisions_truncated {
            writeln!(
                out,
                "PendingInboxDecisions: none (truncated; nextCursor={})",
                optional(brief.pending_inbox_decisions_next_cursor.as_ref())
            )?;
        } else {
            writeln!(out, "PendingInboxDecisions: none")?;
        }
    } else {
        let truncation = if brief.pending_inbox_decisions_truncated {
            format!(
                " (truncated; nextCursor={})",
                optional(brief.pending_inbox_decisions_next_cursor.as_ref())
            )
        } else {
            String::new()
        };
        writeln!(
            out,
            "PendingInboxDecisions: {}{truncation}",
            brief.pending_inbox_decisions.len()
        )?;
        for decision in &brief.pending_inbox_decisions {
            decision_line(out, decision)?;
        }
    }
    if brief.recent_owner_mentions.is_empty() {
        if brief.recent_owner_mentions_truncated {
            writeln!(
                out,
                "RecentOwnerMentions: none (truncated; nextCursor={})",
                optional(brief.recent_owner_mentions_next_cursor.as_ref())
            )?;
        } else {
            writeln!(out, "RecentOwnerMentions: none")?;
        }
    } else {
        let truncation = if brief.recent_owner_mentions_truncated {
            format!(
                " (truncated; nextCursor={})",
                optional(brief.recent_owner_mentions_next_cursor.as_ref())
            )
        } else {
            String::new()
        };
        writeln!(
            out,
            "RecentOwnerMentions: {}{truncation}",
            brief.recent_owner_mentions.len(),
        )?;
        for mention in &brief.recent_owner_mentions {
            mention_line(out, mention)?;
        }
    }
    Ok(())
}
