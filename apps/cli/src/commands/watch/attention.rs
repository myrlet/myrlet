//! High-signal Owner attention wait behind `watch --until attention`.
//!
//! The wait polls four authoritative sources and wakes only on Owner-relevant signals:
//! Space Chat messages that explicitly mention `@owner` / `@admin`, new unread or
//! pending-decision Inbox messages, Tasks entering the `failed` terminal state, and
//! approved Workers going offline or new pending Workers waiting for approval. Routine
//! Task states/transitions and peer Space Chat handoffs are ignored.

use std::collections::HashSet;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{
    InboxMessage, SnapshotTaskSummary, SpaceId, TaskId, TaskReadResponse, TaskState, TaskStatus,
    WorkerId,
};

use super::attention_chat::{ChatPoll, ChatWatch};
use super::attention_workers::{WorkerStep, WorkerWatch};
use super::fleet_scan::{next_watermark_step, TaskScan, TaskStep, WatermarkStep};
use super::inbox_wait::{InboxStep, InboxWatch};
use super::resume::{self, EventResume, ResumeMessage};
use super::{
    finish_wait, is_not_found, runtime, Backoff, TARGET_POLL_INTERVAL, TARGET_READ_CONCURRENCY,
};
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
    after_event: Option<u64>,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let mut resume = after_event.map(|seq| EventResume::spawn(client.clone(), seq));
    let result = wait_attention(client, space, deadline, &mut resume)
        .await
        .map(|decision| resume::decorate(decision, &resume));
    drop(resume);
    finish_wait(result, Vec::new(), json, stdout).await
}

async fn wait_attention(
    client: &Client,
    space: Option<SpaceId>,
    deadline: Option<Instant>,
    resume: &mut Option<EventResume>,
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
    loop {
        let poll_started = Instant::now();
        if let Some(decision) =
            resume_attention_step(client, resume, &inbox, &mut chats, deadline).await?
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
            if resume::pause_or_event(resume, deadline, delay)
                .await
                .is_err()
            {
                return Ok(deadline_attention_decision(&mut inbox, &mut chats));
            }
            continue;
        }
        if resume::pause_or_event(resume, deadline, backoff.take())
            .await
            .is_err()
        {
            return Ok(deadline_attention_decision(&mut inbox, &mut chats));
        }
    }
}

/// Apply replayed or live resumed-stream signals as attention candidates, then confirm them
/// through authoritative reads before returning a decision.
async fn resume_attention_step(
    client: &Client,
    resume: &mut Option<EventResume>,
    inbox: &InboxWatch,
    chats: &mut ChatWatch,
    deadline: Option<Instant>,
) -> Result<Option<WatchDecision>, CliError> {
    let Some(resume) = resume.as_mut() else {
        return Ok(None);
    };
    let mut failed_ids = Vec::new();
    let mut inbox_since = None;
    let mut offline = Vec::new();
    let mut pending = Vec::new();
    while let Some(message) = resume.try_recv() {
        let event = match message {
            ResumeMessage::Resync => continue,
            ResumeMessage::Event(event) => event,
        };
        match event.kind.as_str() {
            "task.lifecycle" | "task.finished"
                if event
                    .payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    == Some("failed") =>
            {
                if let Some(raw) = event
                    .payload
                    .get("taskId")
                    .and_then(serde_json::Value::as_str)
                {
                    if let Ok(id) = TaskId::new(raw) {
                        resume::push_unique(&mut failed_ids, id);
                    }
                }
            }
            "inbox.changed" => {
                chats.resume_from_ms(event.created_at_ms);
                inbox_since = Some(inbox_since.map_or(event.created_at_ms, |previous: i64| {
                    previous.min(event.created_at_ms)
                }));
            }
            "worker.presence"
                if event
                    .payload
                    .get("online")
                    .and_then(serde_json::Value::as_bool)
                    == Some(false) =>
            {
                if let Some(raw) = event
                    .payload
                    .get("workerId")
                    .and_then(serde_json::Value::as_str)
                {
                    if let Ok(id) = WorkerId::new(raw) {
                        resume::push_unique(&mut offline, id);
                    }
                }
            }
            "worker.paired"
                if event
                    .payload
                    .get("approval")
                    .and_then(serde_json::Value::as_str)
                    == Some("pending") =>
            {
                if let Some(raw) = event
                    .payload
                    .get("workerId")
                    .and_then(serde_json::Value::as_str)
                {
                    if let Ok(id) = WorkerId::new(raw) {
                        resume::push_unique(&mut pending, id);
                    }
                }
            }
            _ => {}
        }
    }
    if failed_ids.is_empty() && inbox_since.is_none() && offline.is_empty() && pending.is_empty() {
        return Ok(None);
    }
    let end = resume::check_end(deadline);
    let mut terminals = Vec::new();
    for id in failed_ids {
        if let Some(terminal) = resume::failed_task(client, &id, end).await? {
            terminals.push(terminal);
        }
    }
    let mut messages = Vec::new();
    if let Some(since) = inbox_since {
        messages = resume::inbox_since(client, since, end)
            .await?
            .into_iter()
            .filter(is_inbox_attention)
            .collect();
    }
    let workers = resume::worker_events(client, &offline, &pending, end).await?;
    if terminals.is_empty() && messages.is_empty() && workers.is_empty() {
        return Ok(None);
    }
    let cursor = resume::newest_inbox_cursor(&messages).or_else(|| inbox.cursor_string());
    let messages = resume::watch_inbox_messages(messages);
    Ok(Some(WatchDecision::matched_attention(
        terminals,
        messages,
        cursor,
        Vec::new(),
        workers,
    )))
}

/// Re-reads `failed` fleet candidates and matches only an authoritative terminal stamp
/// observed after the wait's Hub watermark.
///
/// A Task summary's `updatedAtMs` can change after termination (for example a later
/// ownership change), so a historical `failed` Task must not wake merely because its
/// summary was touched. Confirmed historical failures are cached for the wait, and
/// unverified candidates are retained across cycles with fair rotation so a large page of
/// candidates plus slow detail reads cannot permanently starve the last one.
#[derive(Default)]
struct FailedWatch {
    historical: HashSet<TaskId>,
    pending: Vec<TaskId>,
}

enum FailedCheck {
    New(WatchTerminal),
    Historical,
    Pending,
}

impl FailedWatch {
    async fn observe(
        &mut self,
        client: &Client,
        tasks: &[SnapshotTaskSummary],
        watermark: i64,
        deadline: Option<Instant>,
    ) -> Result<Vec<WatchTerminal>, CliError> {
        for task in tasks {
            if matches!(task.state, TaskState::Execution(TaskStatus::Failed))
                && !self.historical.contains(&task.id)
                && !self.pending.contains(&task.id)
            {
                self.pending.push(task.id.clone());
            }
        }
        if self.pending.is_empty() {
            return Ok(Vec::new());
        }
        let ordered = std::mem::take(&mut self.pending);
        let cycle_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(cycle_end, |deadline| deadline.min(cycle_end));
        let mut results = stream::iter(ordered.into_iter().enumerate().map(
            |(index, task_id)| async move {
                let outcome = verify_failed(client, &task_id, watermark, end).await;
                (index, task_id, outcome)
            },
        ))
        .buffer_unordered(TARGET_READ_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
        results.sort_by_key(|(index, _, _)| *index);
        let mut matched = Vec::new();
        let mut next_pending = Vec::new();
        for (_, task_id, outcome) in results {
            match outcome? {
                FailedCheck::New(terminal) => matched.push(terminal),
                FailedCheck::Historical => {
                    self.historical.insert(task_id);
                }
                FailedCheck::Pending => next_pending.push(task_id),
            }
        }
        if !next_pending.is_empty() {
            let step = TARGET_READ_CONCURRENCY.min(next_pending.len()) % next_pending.len();
            next_pending.rotate_left(step);
        }
        self.pending = next_pending;
        Ok(matched)
    }
}

async fn verify_failed(
    client: &Client,
    task_id: &TaskId,
    watermark: i64,
    end: Instant,
) -> Result<FailedCheck, CliError> {
    if Instant::now() >= end {
        return Ok(FailedCheck::Pending);
    }
    match tokio::time::timeout_at(end, client.get_task(task_id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if matches!(task.state, TaskState::Execution(TaskStatus::Failed)) =>
        {
            match task.terminal_at_ms {
                Some(terminal_at_ms) if terminal_at_ms >= watermark => Ok(FailedCheck::New(
                    WatchTerminal::task(task.id.to_string(), task.state),
                )),
                Some(_) => Ok(FailedCheck::Historical),
                None => Ok(FailedCheck::Pending),
            }
        }
        Ok(Ok(_)) => Ok(FailedCheck::Pending),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(FailedCheck::Pending),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(FailedCheck::Pending),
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
