//! Replayed stream event handling for the attention wait.

use tokio::time::Instant;

use client::Client;
use protocol::{is_inbox_attention, InboxMessage};

use super::super::attention_chat::ChatWatch;
use super::super::poll_end;
use super::super::resume::{self, ActiveInboxScan, Check, InboxScanStep, ResumeDriver};
use super::state::{finalize_pending_attention, resume_attention_decision, AttentionResumeState};
use crate::output::{WatchChatMention, WatchDecision};
use crate::CliError;

/// Apply the front resumed-stream event as an attention candidate, confirming it through
/// authoritative reads before acknowledging the decision cursor. Confirmed Inbox signals are
/// returned after one bounded poll even while a slow Space scan is still incomplete, with the
/// cursor held before the unfinished work.
pub(crate) async fn resume_attention_step(
    client: &Client,
    resume: &mut ResumeDriver,
    chats: &mut ChatWatch,
    state: &mut AttentionResumeState,
    deadline: Option<Instant>,
) -> Result<Option<WatchDecision>, CliError> {
    loop {
        // A confirmed match stops replay at that event until one bounded Chat poll has run
        // after the latest arm; later independent events stay queued for the next wait.
        if state.has_pending_match() {
            return Ok(finalize_pending_attention(state, resume, chats));
        }
        let Some(event) = resume.front_event() else {
            return Ok(finalize_pending_attention(state, resume, chats));
        };
        state.for_event(event.event_seq, &event.epoch_id);
        match event.kind.as_str() {
            "task.lifecycle" | "task.finished" | "task.failed"
                if resume::failed_event_task_id(&event).is_some() =>
            {
                let Some(task_id) = resume::failed_event_task_id(&event) else {
                    resume.resolve();
                    continue;
                };
                let end = poll_end(deadline);
                match resume::failed_task(client, &task_id, end).await? {
                    Check::Unresolved => {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    Check::Resolved(None) => {
                        resume.resolve();
                        continue;
                    }
                    Check::Resolved(Some(terminal)) => {
                        resume.resolve();
                        state.pending_terminals.push(terminal);
                        continue;
                    }
                }
            }
            "task.lifecycle" | "task.finished" | "task.failed" => {
                resume.resolve();
                continue;
            }
            "chat.owner_mentioned" => {
                let space_id = resume::notification_field(&event, "space_id", "spaceId");
                if space_id.is_some_and(|id| !chats.tracks_space(id)) {
                    resume.resolve();
                    continue;
                }
                if !state.chat_armed {
                    chats.resume_from_ms(event.created_at_ms);
                    state.arm_chat();
                }
                resume.hold_cursor();
                resume.resolve();
                continue;
            }
            "inbox.changed" | "inbox.attention_required" => {
                let scan = if let Some(scan) = &mut state.inbox_scan {
                    scan
                } else {
                    if state
                        .completed_scan
                        .as_ref()
                        .is_some_and(|scan| scan.covers(&event))
                    {
                        resume.resolve();
                        continue;
                    }
                    if !state.confirmed.is_empty() {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    if !state.chat_armed {
                        chats.resume_from_ms(event.created_at_ms);
                        state.arm_chat();
                    }
                    state.inbox_scan.insert(ActiveInboxScan::new(
                        event.created_at_ms,
                        None,
                        resume.received_position(),
                        true,
                    ))
                };
                let step = scan.next_step(client, deadline).await?;
                match step {
                    InboxScanStep::Progress => continue,
                    InboxScanStep::Paused => return Ok(None),
                    InboxScanStep::Retry => {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    InboxScanStep::TimedOut => {
                        let partial = state.partial_messages();
                        if partial.is_empty() && state.confirmed.is_empty() {
                            return Ok(None);
                        }
                        let chat_mentions = chats
                            .take_confirmed_mentions()
                            .into_iter()
                            .map(WatchChatMention::from)
                            .collect();
                        return Ok(Some(resume_attention_decision(
                            state,
                            Vec::new(),
                            chat_mentions,
                            Vec::new(),
                            Some(partial),
                        )));
                    }
                    InboxScanStep::BudgetReached(messages) => {
                        state.add_confirmed(messages);
                        resume.hold_cursor();
                        let chat_mentions = chats
                            .take_confirmed_mentions()
                            .into_iter()
                            .map(WatchChatMention::from)
                            .collect();
                        let terminals = std::mem::take(&mut state.pending_terminals);
                        let workers = std::mem::take(&mut state.pending_workers);
                        return Ok(Some(resume_attention_decision(
                            state,
                            terminals,
                            chat_mentions,
                            workers,
                            Some(Vec::new()),
                        )));
                    }
                    InboxScanStep::Complete(messages) => {
                        state.completed_scan =
                            state.inbox_scan.as_ref().map(ActiveInboxScan::coverage);
                        let matched: Vec<InboxMessage> =
                            messages.into_iter().filter(is_inbox_attention).collect();
                        state.add_confirmed(matched);
                        if chats.has_pending_resume() {
                            resume.hold_cursor();
                        }
                        resume.resolve();
                        state.inbox_scan = None;
                        state.chat_armed = false;
                        continue;
                    }
                }
            }
            "worker.presence" | "worker.offline" if resume::worker_offline_id(&event).is_some() => {
                let Some(worker_id) = resume::worker_offline_id(&event) else {
                    resume.resolve();
                    continue;
                };
                let end = poll_end(deadline);
                match resume::worker_events(client, &[worker_id], &[], end).await? {
                    Check::Unresolved => {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    Check::Resolved(events) => {
                        resume.resolve();
                        if !events.is_empty() {
                            state.pending_workers.extend(events);
                        }
                        continue;
                    }
                }
            }
            "worker.presence" | "worker.offline" => {
                resume.resolve();
                continue;
            }
            "worker.paired" | "worker.pending_approval"
                if resume::worker_pending_id(&event).is_some() =>
            {
                let Some(worker_id) = resume::worker_pending_id(&event) else {
                    resume.resolve();
                    continue;
                };
                let end = poll_end(deadline);
                match resume::worker_events(client, &[], &[worker_id], end).await? {
                    Check::Unresolved => {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    Check::Resolved(events) => {
                        resume.resolve();
                        if !events.is_empty() {
                            state.pending_workers.extend(events);
                        }
                        continue;
                    }
                }
            }
            "worker.paired" | "worker.pending_approval" => {
                resume.resolve();
                continue;
            }
            _ => {
                resume.resolve();
                continue;
            }
        }
    }
}
