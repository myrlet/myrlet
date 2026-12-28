//! The concurrent authoritative polling loop and deadline decision for attention.

use std::io::Write;

use tokio::time::Instant;

use client::Client;
use protocol::{is_inbox_attention, InboxCursor, InboxMessage, SpaceId};

use super::super::attention_chat::{ChatPoll, ChatWatch};
use super::super::attention_workers::{WorkerStep, WorkerWatch};
use super::super::fleet_scan::{next_watermark_step, TaskScan, TaskStep, WatermarkStep};
use super::super::inbox_wait::{InboxStep, InboxWatch};
use super::super::resume::{self, ResumeDriver};
use super::super::{Backoff, TARGET_POLL_INTERVAL};
use super::failed::FailedWatch;
use super::resume::resume_attention_step;
use super::state::{deadline_attention_with_pending, AttentionResumeState};
use crate::output::{
    WatchChatMention, WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerEvent,
};
use crate::CliError;

/// Whether a candidate encoded Inbox cursor is newer than the current one.
fn newer_inbox_cursor(candidate: &str, current: Option<&str>) -> bool {
    let Some(candidate) = InboxCursor::decode(candidate) else {
        return false;
    };
    match current.and_then(InboxCursor::decode) {
        Some(current) => {
            (candidate.created_at_ms, candidate.id.as_str())
                > (current.created_at_ms, current.id.as_str())
        }
        None => true,
    }
}

/// Deadline decision that preserves confirmed signals from partially scanned sources.
///
/// The Inbox cursor stays at the wait's original baseline so unscanned later pages are
/// never skipped; duplicates on the next wait are acceptable, gaps are not.
pub(crate) fn deadline_attention_decision(
    inbox: &mut InboxWatch,
    chats: &mut ChatWatch,
) -> WatchDecision {
    let poll = inbox.take_deadline_poll();
    let cursor = inbox.cursor_string();
    let messages: Vec<WatchInboxMessage> = poll
        .messages
        .into_iter()
        .filter(is_inbox_attention)
        .map(WatchInboxMessage::from)
        .collect();
    let chat_mentions: Vec<WatchChatMention> = chats
        .take_confirmed_mentions()
        .into_iter()
        .map(WatchChatMention::from)
        .collect();
    if messages.is_empty() && chat_mentions.is_empty() {
        return WatchDecision::timeout(Vec::new()).with_inbox_cursor(cursor);
    }
    WatchDecision::matched_attention(Vec::new(), messages, cursor, chat_mentions, Vec::new())
}

pub(crate) async fn wait_attention(
    client: &Client,
    space: Option<SpaceId>,
    deadline: Option<Instant>,
    resume: &mut ResumeDriver,
    stderr: &mut dyn Write,
) -> Result<WatchDecision, CliError> {
    let mut inbox = InboxWatch::new(None);
    let mut chats = ChatWatch::new(space);
    let mut workers = WorkerWatch::new();
    let mut failed_watch = FailedWatch::default();
    let mut task_scan = TaskScan::new();
    let mut watermark: Option<i64> = None;
    let mut watermark_backoff = Backoff::new();
    let mut next_watermark_at = Instant::now();
    let mut backoff = Backoff::new();
    let mut resume_state = AttentionResumeState::default();
    loop {
        super::super::emit_resume_diagnostic(resume, stderr);
        let poll_started = Instant::now();
        if let Some(decision) =
            resume_attention_step(client, resume, &mut chats, &mut resume_state, deadline).await?
        {
            return Ok(decision);
        }
        let poll_watermark = watermark.is_none() && Instant::now() >= next_watermark_at;
        let poll_tasks = watermark.is_some();
        let (inbox_step, chat_step, worker_step, task_step, watermark_step) = tokio::join!(
            inbox.next_step(client, deadline),
            chats.poll(client, deadline),
            workers.poll(client, deadline),
            async {
                if poll_tasks {
                    Some(task_scan.next_step(client, deadline).await)
                } else {
                    None
                }
            },
            async {
                if poll_watermark {
                    Some(next_watermark_step(client, deadline).await)
                } else {
                    None
                }
            },
        );
        let chat_progressed = matches!(&chat_step, Ok(ChatPoll::Progress));
        let chat_exhausted = matches!(
            &chat_step,
            Ok(ChatPoll::Retry | ChatPoll::TimedOut) | Err(_)
        ) || matches!(&chat_step, Ok(ChatPoll::Ready(_)));
        resume_state.observe_chat_poll(&chats, chat_progressed, chat_exhausted, Instant::now());
        let mut made_progress = false;
        let mut any_ready = false;
        let mut timed_out = false;

        if let Some(result) = watermark_step {
            match result {
                Ok(WatermarkStep::Ready(value)) => {
                    watermark = Some(value);
                    watermark_backoff.reset();
                }
                Ok(WatermarkStep::Retry) => {
                    next_watermark_at = Instant::now() + watermark_backoff.next_delay();
                }
                Ok(WatermarkStep::TimedOut) | Err(CliError::Timeout) => timed_out = true,
                Err(error) => return Err(error),
            }
        }

        let mut inbox_messages: Vec<WatchInboxMessage> = Vec::new();
        let mut inbox_cursor = None;
        match inbox_step {
            Ok(InboxStep::Progress) => made_progress = true,
            Ok(InboxStep::Ready(poll)) => {
                any_ready = true;
                if let Some(cursor) = &poll.cursor {
                    inbox.advance_cursor(cursor.clone());
                }
                let matched: Vec<InboxMessage> = poll
                    .messages
                    .into_iter()
                    .filter(is_inbox_attention)
                    .collect();
                if !matched.is_empty() {
                    inbox_cursor = resume::newest_inbox_cursor(&matched);
                    inbox_messages = matched.into_iter().map(WatchInboxMessage::from).collect();
                }
            }
            Ok(InboxStep::TimedOut) | Err(CliError::Timeout) => timed_out = true,
            Ok(InboxStep::Retry) => {}
            Err(error) => return Err(error),
        }

        let mut chat_mentions = Vec::new();
        match chat_step {
            Ok(ChatPoll::Progress) => made_progress = true,
            Ok(ChatPoll::Ready(messages)) => {
                any_ready = true;
                chat_mentions = messages.into_iter().map(WatchChatMention::from).collect();
            }
            Ok(ChatPoll::Retry) => {}
            Ok(ChatPoll::TimedOut) => timed_out = true,
            Err(error) => return Err(error),
        }

        if resume.is_holding() && !chats.has_pending_resume() {
            resume.release_cursor();
        }

        let mut worker_events: Vec<WatchWorkerEvent> = Vec::new();
        match worker_step {
            Ok(WorkerStep::Ready(events)) => {
                any_ready = true;
                worker_events = events;
            }
            Ok(WorkerStep::Retry) => {}
            Ok(WorkerStep::TimedOut) => timed_out = true,
            Err(error) => return Err(error),
        }

        let mut failed_tasks: Vec<WatchTerminal> = Vec::new();
        if let Some(task_step) = task_step {
            match task_step {
                Ok(TaskStep::Page(page)) => {
                    let watermark = watermark.expect("task scan follows watermark acquisition");
                    failed_tasks = failed_watch
                        .observe(client, &page.tasks, watermark, deadline)
                        .await?;
                    if page.complete {
                        any_ready = true;
                    } else {
                        made_progress = true;
                    }
                }
                Ok(TaskStep::Retry) => {
                    let watermark = watermark.expect("task scan follows watermark acquisition");
                    failed_tasks = failed_watch
                        .observe(client, &[], watermark, deadline)
                        .await?;
                }
                Err(CliError::Timeout) => timed_out = true,
                Err(error) => return Err(error),
            }
        }

        let mut has_match = !failed_tasks.is_empty()
            || !inbox_messages.is_empty()
            || !chat_mentions.is_empty()
            || !worker_events.is_empty();
        if !has_match {
            if let Some(decision) =
                resume_attention_step(client, resume, &mut chats, &mut resume_state, deadline)
                    .await?
            {
                return Ok(decision);
            }
            has_match = !inbox_messages.is_empty()
                || !chat_mentions.is_empty()
                || !worker_events.is_empty();
        }
        if has_match {
            // A source that matched while another source was mid-pagination must not drop
            // that other source's already-confirmed attention observations.
            let partial_inbox = inbox.take_deadline_poll();
            for message in partial_inbox
                .messages
                .into_iter()
                .filter(is_inbox_attention)
            {
                if !inbox_messages
                    .iter()
                    .any(|existing| existing.id == message.id)
                {
                    inbox_messages.push(WatchInboxMessage::from(message));
                }
            }
            chat_mentions.extend(
                chats
                    .take_confirmed_mentions()
                    .into_iter()
                    .map(WatchChatMention::from),
            );
            for terminal in std::mem::take(&mut resume_state.pending_terminals) {
                if !failed_tasks
                    .iter()
                    .any(|existing| existing.id == terminal.id)
                {
                    failed_tasks.push(terminal);
                }
            }
            for event in std::mem::take(&mut resume_state.pending_workers) {
                if !worker_events.iter().any(|existing| {
                    existing.worker_id == event.worker_id && existing.event == event.event
                }) {
                    worker_events.push(event);
                }
            }
            if !resume_state.confirmed.is_empty() {
                if let Some(newest) = resume::newest_inbox_cursor(&resume_state.confirmed) {
                    if newer_inbox_cursor(&newest, inbox_cursor.as_deref()) {
                        inbox_cursor = Some(newest);
                    }
                }
                for message in resume_state.confirmed.clone() {
                    if !inbox_messages
                        .iter()
                        .any(|existing| existing.id == message.id)
                    {
                        inbox_messages.push(WatchInboxMessage::from(message));
                    }
                }
            }
            let cursor = inbox_cursor.or_else(|| inbox.cursor_string());
            return Ok(WatchDecision::matched_attention(
                failed_tasks,
                inbox_messages,
                cursor,
                chat_mentions,
                worker_events,
            ));
        }
        if timed_out {
            return Ok(deadline_attention_with_pending(
                &mut inbox,
                &mut chats,
                &resume_state,
                resume.enabled(),
            ));
        }
        if resume_state.waiting_for_chat_poll(&chats) {
            continue;
        }
        if made_progress {
            backoff.reset();
            continue;
        }
        if any_ready {
            backoff.reset();
            let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
            if resume::pause_or_event(resume, deadline, delay)
                .await
                .is_err()
            {
                return Ok(deadline_attention_with_pending(
                    &mut inbox,
                    &mut chats,
                    &resume_state,
                    resume.enabled(),
                ));
            }
            continue;
        }
        if resume::pause_or_event(resume, deadline, backoff.next_delay())
            .await
            .is_err()
        {
            return Ok(deadline_attention_with_pending(
                &mut inbox,
                &mut chats,
                &resume_state,
                resume.enabled(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::newer_inbox_cursor;

    #[test]
    fn newest_matched_cursor_wins_when_merging_sources() {
        let older = "100:msg_00000000000000000000000000000001";
        let newer = "200:msg_00000000000000000000000000000002";
        assert!(newer_inbox_cursor(newer, Some(older)));
        assert!(!newer_inbox_cursor(older, Some(newer)));
        assert!(!newer_inbox_cursor(older, Some(older)));
        assert!(newer_inbox_cursor(older, None));
    }
}
