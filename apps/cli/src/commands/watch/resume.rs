//! Resumable Hub event-stream pump for `watch --after-event`.
//!
//! The pump keeps the transport read position (`eventSeq`/`epochId`) for reconnects, while
//! the wait loop advances a separate decision cursor only after each event has been fully
//! classified and its authoritative check has completed. Events whose checks are still
//! unresolved stay at the front and are retried instead of being skipped.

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
    Resync(HubStreamEvent),
}

struct ResumeState {
    /// Transport position used only to reconnect the pump.
    transport_after: u64,
    transport_epoch: Option<String>,
    /// Last contiguous position whose event checks completed and whose matches are included.
    decision_after: u64,
    decision_epoch: Option<String>,
    /// Sticky warning recorded as soon as the pump receives any resync hint.
    resync_required: bool,
    /// Latest resync marker received by the pump, even before it is consumed.
    received_resync: Option<(u64, String)>,
}

/// Background event-stream reader with separate transport and decision cursors.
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
            transport_after: after_event,
            transport_epoch: None,
            decision_after: after_event,
            decision_epoch: None,
            resync_required: false,
            received_resync: None,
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
    fn try_recv(&mut self) -> Option<ResumeMessage> {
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

    /// Mark one consumed event as fully handled for the decision cursor.
    fn acknowledge(&mut self, event: &HubStreamEvent) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if event.kind == EVENT_RESYNC_REQUIRED {
            state.resync_required = true;
            state.received_resync = None;
        }
        state.decision_after = event.event_seq;
        state.decision_epoch = Some(event.epoch_id.clone());
    }

    fn decision_position(&self) -> (u64, Option<String>) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (state.decision_after, state.decision_epoch.clone())
    }

    fn decision_cursor(&self) -> (u64, Option<String>, bool) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (
            state.decision_after,
            state.decision_epoch.clone(),
            state.resync_required,
        )
    }

    /// Absorb a pump-recorded resync marker when the message channel has not yielded it yet.
    fn absorb_received_resync(&mut self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let Some((event_seq, epoch_id)) = state.received_resync.take() else {
            return false;
        };
        state.resync_required = true;
        state.decision_after = event_seq;
        state.decision_epoch = Some(epoch_id);
        true
    }

    /// Sleep for `delay` or until the next stream message arrives, whichever comes first.
    async fn pause(&mut self, deadline: Option<Instant>, delay: Duration) -> Result<(), CliError> {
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

/// Owns the optional pump plus the one front event currently awaiting resolution.
pub(super) struct ResumeDriver {
    resume: Option<EventResume>,
    pending: Option<HubStreamEvent>,
    /// Safe decision position held while acknowledged work (for example a slow Chat scan)
    /// is still unfinished; decoration reports this instead of advancing across the gap.
    held: Option<(u64, Option<String>)>,
}

impl ResumeDriver {
    pub(super) fn spawn(client: &Client, after_event: Option<u64>) -> Self {
        Self {
            resume: after_event.map(|seq| EventResume::spawn(client.clone(), seq)),
            pending: None,
            held: None,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.resume.is_some()
    }

    /// Hold the decision cursor at the current safe position before acknowledging an event
    /// whose related background work is still in progress.
    pub(super) fn hold_cursor(&mut self) {
        if self.held.is_some() {
            return;
        }
        if let Some(resume) = &self.resume {
            self.held = Some(resume.decision_position());
        }
    }

    pub(super) fn release_cursor(&mut self) {
        self.held = None;
    }

    pub(super) fn is_holding(&self) -> bool {
        self.held.is_some()
    }

    /// The next unclassified event, auto-acknowledging position-only `resyncRequired` hints.
    pub(super) fn front_event(&mut self) -> Option<HubStreamEvent> {
        if let Some(event) = &self.pending {
            return Some(event.clone());
        }
        let resume = self.resume.as_mut()?;
        loop {
            let message = resume.try_recv()?;
            match message {
                ResumeMessage::Resync(event) => {
                    self.held = None;
                    resume.acknowledge(&event);
                }
                ResumeMessage::Event(event) => {
                    self.pending = Some(event.clone());
                    return Some(event);
                }
            }
        }
    }

    /// The front event is fully handled; advance the safe decision cursor past it.
    pub(super) fn resolve(&mut self) {
        if let Some(event) = self.pending.take() {
            if let Some(resume) = self.resume.as_mut() {
                resume.acknowledge(&event);
            }
        }
    }

    pub(super) async fn pause(
        &mut self,
        deadline: Option<Instant>,
        delay: Duration,
    ) -> Result<(), CliError> {
        match self.resume.as_mut() {
            Some(resume) => resume.pause(deadline, delay).await,
            None => super::pause(deadline, delay).await,
        }
    }

    /// Consume any leading position-only resync marker before final decoration, without
    /// advancing past an unresolved ordinary frame held at the front.
    fn finalize_cursor(&mut self) {
        if self.pending.is_none() {
            let _ = self.front_event();
        }
        if self.pending.is_none() {
            if let Some(resume) = self.resume.as_mut() {
                if resume.absorb_received_resync() {
                    self.held = None;
                }
            }
        }
    }

    pub(super) fn decorate(&mut self, mut decision: WatchDecision) -> WatchDecision {
        self.finalize_cursor();
        if let Some(resume) = &self.resume {
            let (event_seq, epoch_id, resync_required) = resume.decision_cursor();
            if let Some((held_seq, held_epoch)) = self.held.clone() {
                decision.event_seq = Some(held_seq);
                decision.epoch_id = held_epoch;
            } else {
                decision.event_seq = Some(event_seq);
                decision.epoch_id = epoch_id;
            }
            decision.resync_required = resync_required;
        }
        decision
    }
}

/// Pause between wait polls while also waking on resumed stream activity.
pub(super) async fn pause_or_event(
    resume: &mut ResumeDriver,
    deadline: Option<Instant>,
    delay: Duration,
) -> Result<(), CliError> {
    resume.pause(deadline, delay).await
}

async fn pump(client: Client, tx: mpsc::Sender<ResumeMessage>, state: Arc<Mutex<ResumeState>>) {
    let mut backoff = Backoff::new();
    loop {
        if tx.is_closed() {
            return;
        }
        let (after_event, epoch) = {
            let state = state.lock().unwrap_or_else(|error| error.into_inner());
            (state.transport_after, state.transport_epoch.clone())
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
                        state.transport_after = event.event_seq;
                        state.transport_epoch = Some(event.epoch_id.clone());
                        if resync {
                            state.resync_required = true;
                            state.received_resync = Some((event.event_seq, event.epoch_id.clone()));
                        }
                    }
                    let message = if resync {
                        ResumeMessage::Resync(event)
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

/// Result of one authoritative check; transient failure leaves the event unresolved.
pub(super) enum Check<T> {
    Resolved(T),
    Unresolved,
}

/// A bounded time budget for one resumed-event authoritative check.
pub(super) fn check_end(deadline: Option<Instant>) -> Instant {
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    deadline.map_or(interval_end, |deadline| deadline.min(interval_end))
}

/// Whether a lifecycle hint is the report that actually entered the terminal `failed` state.
pub(super) fn is_failed_entry(event: &HubStreamEvent) -> bool {
    if event.kind != "task.lifecycle" && event.kind != "task.finished" {
        return false;
    }
    if event
        .payload
        .get("status")
        .and_then(serde_json::Value::as_str)
        != Some("failed")
    {
        return false;
    }
    match event
        .payload
        .get("enteredFailed")
        .and_then(serde_json::Value::as_bool)
    {
        Some(entered) => entered,
        // Older events without the flag: only a settle could have entered failed directly.
        None => {
            event
                .payload
                .get("kind")
                .and_then(serde_json::Value::as_str)
                != Some("finish")
        }
    }
}

/// Confirm a replayed failed-Task signal through the full Task read.
pub(super) async fn failed_task(
    client: &Client,
    task_id: &TaskId,
    end: Instant,
) -> Result<Check<Option<WatchTerminal>>, CliError> {
    if Instant::now() >= end {
        return Ok(Check::Unresolved);
    }
    match tokio::time::timeout_at(end, client.get_task(task_id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if matches!(task.state, TaskState::Execution(TaskStatus::Failed)) =>
        {
            Ok(Check::Resolved(Some(WatchTerminal::task(
                task.id.to_string(),
                task.state,
            ))))
        }
        Ok(Ok(_)) => Ok(Check::Resolved(None)),
        Ok(Err(error)) if error.is_retryable() || super::is_not_found(&error) => {
            Ok(Check::Unresolved)
        }
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(Check::Unresolved),
    }
}

/// Confirm a replayed settlement signal through the authoritative Task read.
pub(super) async fn settled_task(
    client: &Client,
    task_id: &TaskId,
    observed_at_ms: i64,
    end: Instant,
) -> Result<Check<Option<WatchTerminal>>, CliError> {
    if Instant::now() >= end {
        return Ok(Check::Unresolved);
    }
    match tokio::time::timeout_at(end, client.get_task(task_id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if task.rounds.settled > 0
                && task
                    .rounds
                    .settled_received_at_ms
                    .is_none_or(|received| received >= observed_at_ms) =>
        {
            Ok(Check::Resolved(Some(WatchTerminal::round(
                task.id.to_string(),
                task.rounds.settled,
            ))))
        }
        Ok(Ok(_)) => Ok(Check::Resolved(None)),
        Ok(Err(error)) if error.is_retryable() || super::is_not_found(&error) => {
            Ok(Check::Unresolved)
        }
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(Check::Unresolved),
    }
}

/// Confirm replayed Worker offline and pending-approval signals through the Worker list.
pub(super) async fn worker_events(
    client: &Client,
    offline: &[WorkerId],
    pending: &[WorkerId],
    end: Instant,
) -> Result<Check<Vec<WatchWorkerEvent>>, CliError> {
    if offline.is_empty() && pending.is_empty() {
        return Ok(Check::Resolved(Vec::new()));
    }
    if Instant::now() >= end {
        return Ok(Check::Unresolved);
    }
    let workers = match tokio::time::timeout_at(end, client.list_workers()).await {
        Ok(Ok(response)) => response.workers,
        Ok(Err(error)) if error.is_retryable() => return Ok(Check::Unresolved),
        Ok(Err(error)) => return Err(runtime(error)),
        Err(_) => return Ok(Check::Unresolved),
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
    Ok(Check::Resolved(events))
}

/// Incremental scan of Inbox pages for messages created at or after `since_ms` and newer
/// than an optional explicit cursor. Progress survives retries and partial deadlines.
pub(super) struct ResumeInboxScan {
    since_ms: i64,
    boundary: Option<InboxCursor>,
    scan_before: Option<String>,
    messages: Vec<InboxMessage>,
}

/// One bounded read step of [`ResumeInboxScan`].
pub(super) enum InboxScanStep {
    Progress,
    Retry,
    TimedOut,
    Complete(Vec<InboxMessage>),
}

impl ResumeInboxScan {
    pub(super) fn new(since_ms: i64, boundary: Option<InboxCursor>) -> Self {
        Self {
            since_ms,
            boundary,
            scan_before: None,
            messages: Vec::new(),
        }
    }

    /// Confirmed messages from completed pages, retained on retry or timeout.
    pub(super) fn messages(&self) -> &[InboxMessage] {
        &self.messages
    }

    pub(super) async fn next_step(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<InboxScanStep, CliError> {
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        if Instant::now() >= end {
            return Ok(
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    InboxScanStep::TimedOut
                } else {
                    InboxScanStep::Retry
                },
            );
        }
        let page = match tokio::time::timeout_at(
            end,
            client.list_messages(Some(MAX_INBOX_LIMIT as u8), self.scan_before.as_deref()),
        )
        .await
        {
            Ok(Ok(page)) => page,
            Ok(Err(error)) if error.is_retryable() => return Ok(InboxScanStep::Retry),
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                return Ok(
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        InboxScanStep::TimedOut
                    } else {
                        InboxScanStep::Retry
                    },
                )
            }
        };
        let mut reached_older = false;
        for message in page.messages {
            // An explicit resume cursor is the complete boundary; otherwise scan from the
            // event timestamp back to the beginning of the Inbox.
            let past_boundary = match &self.boundary {
                Some(cursor) => !inbox_is_newer(&message, cursor),
                None => message.created_at_ms < self.since_ms,
            };
            if past_boundary {
                reached_older = true;
                break;
            }
            self.messages.push(message);
        }
        let repeated = matches!(
            (&self.scan_before, &page.next_cursor),
            (Some(current), Some(next)) if current == next
        );
        if reached_older || repeated || page.next_cursor.is_none() {
            self.scan_before = None;
            return Ok(InboxScanStep::Complete(std::mem::take(&mut self.messages)));
        }
        self.scan_before = page.next_cursor;
        Ok(InboxScanStep::Progress)
    }
}

fn inbox_is_newer(message: &InboxMessage, cursor: &InboxCursor) -> bool {
    (message.created_at_ms, message.id.as_str()) > (cursor.created_at_ms, cursor.id.as_str())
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
