//! The one decision line a blocking `watch` prints.

use std::io::{self, Write};

use protocol::WatchDecision;

use super::{sanitize_terminal, to_json};

/// Print the targeted decision as one JSON object, or as human `label: value` lines.
pub fn watch_decision<W: Write>(
    out: &mut W,
    decision: &WatchDecision,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return to_json(out, decision);
    }
    writeln!(out, "outcome: {}", decision.outcome.as_str())?;
    let terminal = if decision.terminal.is_empty() {
        "none".to_string()
    } else {
        decision
            .terminal
            .iter()
            .map(|seen| format!("{} {}", sanitize_terminal(&seen.id), seen.describe()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(out, "terminal: {terminal}")?;
    if !decision.messages.is_empty() {
        let messages = decision
            .messages
            .iter()
            .map(|message| {
                format!(
                    "{} at {}",
                    sanitize_terminal(&message.id),
                    message.created_at_ms
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "messages: {messages}")?;
    }
    if !decision.chat_mentions.is_empty() {
        let mentions = decision
            .chat_mentions
            .iter()
            .map(|mention| {
                format!(
                    "{} space {} at {}",
                    sanitize_terminal(&mention.id),
                    sanitize_terminal(mention.space_id.as_str()),
                    mention.created_at_ms
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "chatMentions: {mentions}")?;
    }
    if !decision.workers.is_empty() {
        let workers = decision
            .workers
            .iter()
            .map(|event| {
                format!(
                    "{} {}",
                    sanitize_terminal(event.worker_id.as_str()),
                    event.event.as_str()
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "workers: {workers}")?;
    }
    if let Some(cursor) = &decision.inbox_cursor {
        writeln!(out, "inboxCursor: {}", sanitize_terminal(cursor))?;
    }
    if let Some(reason) = &decision.reason {
        writeln!(out, "reason: {}", sanitize_terminal(reason))?;
    }
    if let Some(sequence) = decision.event_seq {
        writeln!(out, "eventSeq: {sequence}")?;
    }
    if let Some(epoch) = &decision.epoch_id {
        writeln!(out, "epochId: {}", sanitize_terminal(epoch))?;
    }
    if decision.resync_required {
        writeln!(out, "resyncRequired: true")?;
    }
    let remaining = if decision.remaining.is_empty() {
        "none".to_string()
    } else {
        decision
            .remaining
            .iter()
            .map(|id| sanitize_terminal(id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(out, "remaining: {remaining}")
}
