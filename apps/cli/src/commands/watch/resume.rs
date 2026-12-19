//! Resumable Hub event-stream pump for `watch --after-event`.
//!
//! The pump keeps the last observed `eventSeq`/`epochId`, reconnects from it with bounded
//! backoff, and forwards replayed plus live events to the wait loop. Every wait still
//! confirms a matching condition through authoritative reads.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use client::Client;
use protocol::{
    HubStreamEvent, InboxCursor, InboxMessage, TaskId, TaskReadResponse, TaskState, TaskStatus,
    WorkerApprovalStatus, WorkerId, EVENT_RESYNC_REQUIRED, MAX_INBOX_LIMIT,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{runtime, Backoff, TARGET_POLL_INTERVAL};
use crate::output::{
    WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerEvent, WatchWorkerEventKind,
};
use crate::CliError;

/// One routed item from the resumed event stream.
pub(super) enum ResumeMessage {
    Event(HubStreamEvent),
    Resync,
}

struct ResumeState {
    after_event: u64,
    epoch: Option<String>,
    resync_required: bool,
}

/// Background event-stream reader with a shared resume cursor.
pub(super) struct EventResume {
    rx: mpsc::Receiver<ResumeMessage>,
    pending: VecDeque<ResumeMessage>,
    state: Arc<Mutex<ResumeState>>,
    task: JoinHandle<()>,
    closed: bool,
}

impl EventResume {
    /// Open a resumable subscription starting after `after_event`.
    pub(super) fn spawn(client: Client, after_event: u64) -> Self {
        let state = Arc::new(Mutex::new(ResumeState {
            after_event,
            epoch: None,
            resync_required: false,
        }));
        let (tx, rx) = mpsc::channel(256);
        let task = tokio::spawn(pump(client, tx, state.clone()));
        Self {
            rx,
            pending: VecDeque::new(),
            state,
            task,
            closed: false,
        }
    }

    /// Next queued or immediately available message, if any.
    pub(super) fn try_recv(&mut self) -> Option<ResumeMessage> {
        if let Some(message) = self.pending.pop_front() {
            return Some(message);
        }
        if self.closed {
            return None;
        }
        match self.rx.try_recv() {
            Ok(message) => Some(message),
            Err(mpsc::error::TryRecvError::Empty) => None,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.closed = true;
                None
            }
        }
    }

    /// Current cursor observed by the pump.
    pub(super) fn cursor(&self) -> (u64, Option<String>) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (state.after_event, state.epoch.clone())
    }

    pub(super) fn resync_required(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .resync_required
    }

    /// Sleep for `delay` or until the next stream message arrives, whichever comes first.
    pub(super) async fn pause(
        &mut self,
        deadline: Option<Instant>,
        delay: Duration,
    ) -> Result<(), CliError> {
        if self.closed {
            return super::pause(deadline, delay).await;
        }
        let wake_at = (Instant::now() + delay).min(deadline.unwrap_or(Instant::now() + delay));
        tokio::select! {
            message = self.rx.recv() => {
                match message {
                    Some(message) => self.pending.push_back(message),
                    None => self.closed = true,
                }
                Ok(())
            }
            _ = tokio::time::sleep_until(wake_at) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    Err(CliError::Timeout)
                } else {
                    Ok(())
                }
            }
        }
    }
}

impl Drop for EventResume {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Attach the observed stream cursor to a wait decision.
pub(super) fn decorate(mut decision: WatchDecision, resume: &Option<EventResume>) -> WatchDecision {
    if let Some(resume) = resume {
        let (event_seq, epoch_id) = resume.cursor();
        decision.event_seq = Some(event_seq);
        decision.epoch_id = epoch_id;
        decision.resync_required = resume.resync_required();
    }
    decision
}

/// Pause between wait polls while also waking on resumed stream activity.
pub(super) async fn pause_or_event(
    resume: &mut Option<EventResume>,
    deadline: Option<Instant>,
    delay: Duration,
) -> Result<(), CliError> {
    match resume {
        Some(resume) => resume.pause(deadline, delay).await,
        None => super::pause(deadline, delay).await,
    }
}

async fn pump(client: Client, tx: mpsc::Sender<ResumeMessage>, state: Arc<Mutex<ResumeState>>) {
    let mut backoff = Backoff::new();
    loop {
        if tx.is_closed() {
            return;
        }
        let (after_event, epoch) = {
            let state = state.lock().unwrap_or_else(|error| error.into_inner());
            (state.after_event, state.epoch.clone())
        };
        let mut stream = match client
            .open_events(Some(after_event), epoch.as_deref())
            .await
        {
            Ok(stream) => stream,
            Err(error) if error.is_retryable() => {
                tokio::time::sleep(backoff.take()).await;
                continue;
            }
            Err(_) => return,
        };
        let mut delivered = false;
        loop {
            match stream.next().await {
                Some(Ok(event)) => {
                    let resync = event.kind == EVENT_RESYNC_REQUIRED;
                    {
                        let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
                        state.after_event = event.event_seq;
                        state.epoch = Some(event.epoch_id.clone());
                        state.resync_required |= resync;
                    }
                    let message = if resync {
                        ResumeMessage::Resync
                    } else {
                        ResumeMessage::Event(event)
                    };
                    if tx.send(message).await.is_err() {
                        return;
                    }
                    delivered = true;
                }
                Some(Err(error)) if error.is_retryable() => break,
                Some(Err(_)) => return,
                None => break,
            }
        }
        if delivered {
            backoff.reset();
        }
        tokio::time::sleep(backoff.take()).await;
    }
}

/// A bounded time budget for one resumed-event authoritative check.
pub(super) fn check_end(deadline: Option<Instant>) -> Instant {
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    deadline.map_or(interval_end, |deadline| deadline.min(interval_end))
}

/// Confirm a replayed failed-Task signal through the full Task read.
pub(super) async fn failed_task(
    client: &Client,
    task_id: &TaskId,
    end: Instant,
) -> Result<Option<WatchTerminal>, CliError> {
    if Instant::now() >= end {
        return Ok(None);
    }
    match tokio::time::timeout_at(end, client.get_task(task_id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if matches!(task.state, TaskState::Execution(TaskStatus::Failed)) =>
        {
            Ok(Some(WatchTerminal::task(task.id.to_string(), task.state)))
        }
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || super::is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}

/// Confirm a replayed settlement signal through the authoritative Task read.
pub(super) async fn settled_task(
    client: &Client,
    task_id: &TaskId,
    observed_at_ms: i64,
    end: Instant,
) -> Result<Option<WatchTerminal>, CliError> {
    if Instant::now() >= end {
        return Ok(None);
    }
    match tokio::time::timeout_at(end, client.get_task(task_id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if task.rounds.settled > 0
                && task
                    .rounds
                    .settled_received_at_ms
                    .is_none_or(|received| received >= observed_at_ms) =>
        {
            Ok(Some(WatchTerminal::round(
                task.id.to_string(),
                task.rounds.settled,
            )))
        }
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || super::is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}

/// Confirm replayed Worker offline and pending-approval signals through the Worker list.
pub(super) async fn worker_events(
    client: &Client,
    offline: &[WorkerId],
    pending: &[WorkerId],
    end: Instant,
) -> Result<Vec<WatchWorkerEvent>, CliError> {
    if (offline.is_empty() && pending.is_empty()) || Instant::now() >= end {
        return Ok(Vec::new());
    }
    let workers = match tokio::time::timeout_at(end, client.list_workers()).await {
        Ok(Ok(response)) => response.workers,
        Ok(Err(error)) if error.is_retryable() => return Ok(Vec::new()),
        Ok(Err(error)) => return Err(runtime(error)),
        Err(_) => return Ok(Vec::new()),
    };
    let mut events = Vec::new();
    for worker in workers {
        if worker.revoked {
            continue;
        }
        if offline.contains(&worker.worker_id)
            && worker.approval == WorkerApprovalStatus::Approved
            && !worker.online
        {
            events.push(WatchWorkerEvent::new(
                worker.worker_id.clone(),
                WatchWorkerEventKind::Offline,
            ));
        }
        if pending.contains(&worker.worker_id) && worker.approval == WorkerApprovalStatus::Pending {
            events.push(WatchWorkerEvent::new(
                worker.worker_id,
                WatchWorkerEventKind::PendingApproval,
            ));
        }
    }
    Ok(events)
}

/// Scan visible Inbox pages for messages created at or after `since_ms`.
pub(super) async fn inbox_since(
    client: &Client,
    since_ms: i64,
    end: Instant,
) -> Result<Vec<InboxMessage>, CliError> {
    let mut messages = Vec::new();
    let mut before: Option<String> = None;
    loop {
        if Instant::now() >= end {
            return Ok(messages);
        }
        let page = match tokio::time::timeout_at(
            end,
            client.list_messages(Some(MAX_INBOX_LIMIT as u8), before.as_deref()),
        )
        .await
        {
            Ok(Ok(page)) => page,
            Ok(Err(error)) if error.is_retryable() => return Ok(messages),
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => return Ok(messages),
        };
        let mut reached_older = false;
        for message in page.messages {
            if message.created_at_ms < since_ms {
                reached_older = true;
                break;
            }
            messages.push(message);
        }
        let repeated = matches!(
            (&before, &page.next_cursor),
            (Some(current), Some(next)) if current == next
        );
        if reached_older || repeated || page.next_cursor.is_none() {
            return Ok(messages);
        }
        before = page.next_cursor;
    }
}

/// Append an item only when not already present, preserving first-seen order.
pub(super) fn push_unique<T: PartialEq>(items: &mut Vec<T>, item: T) {
    if !items.contains(&item) {
        items.push(item);
    }
}

/// Newest Inbox cursor among matched messages.
pub(super) fn newest_inbox_cursor(messages: &[InboxMessage]) -> Option<String> {
    messages.first().map(|message| {
        InboxCursor {
            created_at_ms: message.created_at_ms,
            id: message.id.clone(),
        }
        .encode()
    })
}

/// Convert matched Inbox messages into the compact decision shape.
pub(super) fn watch_inbox_messages(messages: Vec<InboxMessage>) -> Vec<WatchInboxMessage> {
    messages.into_iter().map(WatchInboxMessage::from).collect()
}
