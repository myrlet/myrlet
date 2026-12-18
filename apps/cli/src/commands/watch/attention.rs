//! High-signal Owner attention wait behind `watch --until attention`.
//!
//! The wait polls four authoritative sources and wakes only on Owner-relevant signals:
//! Space Chat messages that explicitly mention `@owner` / `@admin`, new unread or
//! pending-decision Inbox messages, Tasks entering the `failed` terminal state, and
//! approved Workers going offline or new pending Workers waiting for approval. Routine
//! Task states/transitions and peer Space Chat handoffs are ignored.

use std::io::Write;
use std::time::Duration;

use tokio::time::Instant;

use client::Client;
use protocol::{InboxMessage, SpaceId, TaskState, TaskStatus};

use super::attention_chat::{ChatPoll, ChatWatch};
use super::attention_workers::{WorkerStep, WorkerWatch};
use super::fleet_scan::{next_watermark_step, TaskScan, TaskStep, WatermarkStep};
use super::inbox_wait::{InboxStep, InboxWatch};
use super::{finish_wait, pause, Backoff, TARGET_POLL_INTERVAL};
use crate::output::{
    WatchChatMention, WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerEvent,
};
use crate::CliError;

/// Whether an Inbox message is an Owner attention signal: a new unread message or a
/// pending decision request.
fn is_inbox_attention(message: &InboxMessage) -> bool {
    message.read_at_ms.is_none() || message.is_decision_pending()
}

/// Deadline decision that preserves confirmed signals from partially scanned sources.
///
/// The Inbox cursor stays at the wait's original baseline so unscanned later pages are
/// never skipped; duplicates on the next wait are acceptable, gaps are not.
fn deadline_attention_decision(inbox: &mut InboxWatch, chats: &mut ChatWatch) -> WatchDecision {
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

/// Attention wait: block until any high-signal Owner event is observed.
pub(super) async fn watch_attention<W: Write>(
    client: &Client,
    space: Option<SpaceId>,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let result = wait_attention(client, space, deadline).await;
    finish_wait(result, Vec::new(), json, stdout).await
}

async fn wait_attention(
    client: &Client,
    space: Option<SpaceId>,
    deadline: Option<Instant>,
) -> Result<WatchDecision, CliError> {
    let mut inbox = InboxWatch::new(None);
    let mut chats = ChatWatch::new(space);
    let mut workers = WorkerWatch::new();
    let mut task_scan = TaskScan::new();
    let mut watermark: Option<i64> = None;
    let mut watermark_backoff = Backoff::new();
    let mut next_watermark_at = Instant::now();
    let mut backoff = Backoff::new();
    loop {
        let poll_started = Instant::now();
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
                    next_watermark_at = Instant::now() + watermark_backoff.take();
                }
                Ok(WatermarkStep::TimedOut) | Err(CliError::Timeout) => timed_out = true,
                Err(error) => return Err(error),
            }
        }

        let mut inbox_messages = Vec::new();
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
                    inbox_cursor = poll.cursor.map(|cursor| cursor.encode());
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
                    for task in page.tasks {
                        if matches!(task.state, TaskState::Execution(TaskStatus::Failed))
                            && task.updated_at_ms >= watermark
                        {
                            failed_tasks.push(WatchTerminal::task(task.id.to_string(), task.state));
                        }
                    }
                    if page.complete {
                        any_ready = true;
                    } else {
                        made_progress = true;
                    }
                }
                Ok(TaskStep::Retry) => {}
                Err(CliError::Timeout) => timed_out = true,
                Err(error) => return Err(error),
            }
        }

        let has_match = !failed_tasks.is_empty()
            || !inbox_messages.is_empty()
            || !chat_mentions.is_empty()
            || !worker_events.is_empty();
        if has_match {
            // A source that matched while another source was mid-pagination must not drop
            // that other source's already-confirmed attention observations.
            let partial_inbox = inbox.take_deadline_poll();
            inbox_messages.extend(
                partial_inbox
                    .messages
                    .into_iter()
                    .filter(is_inbox_attention)
                    .map(WatchInboxMessage::from),
            );
            chat_mentions.extend(
                chats
                    .take_confirmed_mentions()
                    .into_iter()
                    .map(WatchChatMention::from),
            );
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
            return Ok(deadline_attention_decision(&mut inbox, &mut chats));
        }
        if made_progress {
            backoff.reset();
            continue;
        }
        if any_ready {
            backoff.reset();
            let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
            if pause(deadline, delay).await.is_err() {
                return Ok(deadline_attention_decision(&mut inbox, &mut chats));
            }
            continue;
        }
        if pause(deadline, backoff.take()).await.is_err() {
            return Ok(deadline_attention_decision(&mut inbox, &mut chats));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{InboxDecision, TaskId, WorkerId};

    fn inbox(
        read_at_ms: Option<i64>,
        decision: Option<InboxDecision>,
        withdrawn_at_ms: Option<i64>,
    ) -> InboxMessage {
        InboxMessage {
            id: "msg_00000000000000000000000000000001".to_owned(),
            sender_worker_id: WorkerId::new("0000000000000000").unwrap(),
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            markdown: "note".to_owned(),
            created_at_ms: 100,
            read_at_ms,
            decision,
            answer: None,
            withdrawn_at_ms,
        }
    }

    #[test]
    fn attention_requires_unread_or_pending_decision() {
        assert!(is_inbox_attention(&inbox(None, None, None)));
        assert!(!is_inbox_attention(&inbox(Some(200), None, None)));
        assert!(is_inbox_attention(&inbox(
            Some(200),
            Some(InboxDecision::default()),
            None
        )));
        assert!(!is_inbox_attention(&inbox(
            Some(200),
            Some(InboxDecision::default()),
            Some(300)
        )));
    }
}
