//! Resumable Hub event-stream pump for `watch --after-event`.
//!
//! The pump keeps the transport read position (`eventSeq`/`epochId`) for reconnects, while
//! the wait loop advances a separate decision cursor only after each event has been fully
//! classified and its authoritative check has completed. Events whose checks are still
//! unresolved stay at the front and are retried instead of being skipped.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use client::{Client, ClientError};
use protocol::{
    HubStreamEvent, InboxCursor, InboxMessage, TaskId, TaskReadResponse, TaskState, TaskStatus,
    WorkerApprovalStatus, WorkerId, EVENT_RESYNC_REQUIRED, MAX_INBOX_LIMIT,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{runtime, Backoff, TARGET_POLL_INTERVAL};
use crate::output::{
    WatchCondition, WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerEvent,
    WatchWorkerEventKind,
};
use crate::CliError;

/// One routed item from the resumed event stream.
pub(super) enum ResumeMessage {
    Event(HubStreamEvent),
    Resync(HubStreamEvent),
}

/// Which resumed stream frames can wake a wait. Everything else is acknowledged in
/// sequence without interrupting the ordinary polling cadence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResumeInterest {
    Settled,
    Any,
    Attention,
}

impl ResumeInterest {
    fn accepts(self, event: &HubStreamEvent) -> bool {
        match self {
            Self::Settled => is_settlement(event),
            Self::Any => is_settlement(event) || event.kind == "inbox.changed",
            Self::Attention => {
                is_failed_entry(event)
                    || event.kind == "task.failed"
                    || event.kind == "inbox.changed"
                    || event.kind == "inbox.attention_required"
                    || event.kind == "chat.owner_mentioned"
                    || is_worker_offline(event)
                    || event.kind == "worker.offline"
                    || is_worker_pending(event)
                    || event.kind == "worker.pending_approval"
            }
        }
    }
}

/// Whether one stream frame is a Round-settlement invalidation.
pub(super) fn is_settlement(event: &HubStreamEvent) -> bool {
    event.kind == "task.lifecycle"
        && event
            .payload
            .get("kind")
            .and_then(serde_json::Value::as_str)
            == Some("settle")
}

fn is_worker_offline(event: &HubStreamEvent) -> bool {
    event.kind == "worker.presence"
        && event
            .payload
            .get("online")
            .and_then(serde_json::Value::as_bool)
            == Some(false)
}

fn is_worker_pending(event: &HubStreamEvent) -> bool {
    event.kind == "worker.paired"
        && event
            .payload
            .get("approval")
            .and_then(serde_json::Value::as_str)
            == Some("pending")
}

struct ResumeState {
    /// Transport position used only to reconnect the pump.
    transport_after: Option<u64>,
    transport_epoch: Option<String>,
    /// Last contiguous position whose event checks completed and whose matches are included.
    decision_after: Option<u64>,
    decision_epoch: Option<String>,
    /// Sticky warning recorded as soon as the pump receives any resync hint.
    resync_required: bool,
    /// Latest resync marker received by the pump, even before it is consumed.
    received_resync: Option<(u64, String)>,
    /// Safe diagnostic recorded when the pump cannot resume this stream again.
    permanent_error: Option<String>,
    /// Explicit `--after-event` resume failures are surfaced; an optional live wake falls back
    /// silently to authoritative polling while preserving `resyncRequired`.
    explicit_resume: bool,
}

/// Background event-stream reader with separate transport and decision cursors.
pub(super) struct EventResume {
    rx: mpsc::Receiver<ResumeMessage>,
    /// At most one relevant frame pulled from the bounded channel but not yet resolved.
    pending: Option<HubStreamEvent>,
    state: Arc<Mutex<ResumeState>>,
    interest: ResumeInterest,
    task: JoinHandle<()>,
    closed: bool,
    resync_acknowledged: bool,
}

impl EventResume {
    /// Open a resumable subscription, live-only when no initial cursor is supplied.
    pub(super) fn spawn(
        client: Client,
        after_event: Option<u64>,
        epoch: Option<String>,
        interest: ResumeInterest,
    ) -> Self {
        let explicit_resume = after_event.is_some();
        let (transport_epoch, decision_epoch) = if explicit_resume {
            (epoch.clone(), epoch)
        } else {
            (None, None)
        };
        let state = Arc::new(Mutex::new(ResumeState {
            transport_after: after_event,
            transport_epoch,
            decision_after: after_event,
            decision_epoch,
            resync_required: false,
            received_resync: None,
            permanent_error: None,
            explicit_resume,
        }));
        let (tx, rx) = mpsc::channel(256);
        let task = tokio::spawn(pump(client, tx, state.clone()));
        Self {
            rx,
            pending: None,
            state,
            interest,
            task,
            closed: false,
            resync_acknowledged: false,
        }
    }

    /// Next relevant event, auto-acknowledging position-only and uninteresting frames in order.
    fn try_recv(&mut self) -> Option<HubStreamEvent> {
        if let Some(event) = self.pending.take() {
            return Some(event);
        }
        if self.closed {
            return None;
        }
        loop {
            match self.rx.try_recv() {
                Ok(message) => {
                    if let Some(event) = self.classify(message) {
                        return Some(event);
                    }
                }
                Err(mpsc::error::TryRecvError::Empty) => return None,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.closed = true;
                    return None;
                }
            }
        }
    }

    /// Classify one received message; return only frames that should wake the wait.
    fn classify(&mut self, message: ResumeMessage) -> Option<HubStreamEvent> {
        match message {
            ResumeMessage::Resync(event) => {
                self.acknowledge(&event);
                None
            }
            ResumeMessage::Event(event) => {
                if self.interest.accepts(&event) {
                    Some(event)
                } else {
                    self.acknowledge(&event);
                    None
                }
            }
        }
    }

    /// Mark one consumed event as fully handled for the decision cursor.
    fn acknowledge(&mut self, event: &HubStreamEvent) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if event.kind == EVENT_RESYNC_REQUIRED {
            state.resync_required = true;
            state.received_resync = None;
            self.resync_acknowledged = true;
        }
        state.decision_after = Some(event.event_seq);
        state.decision_epoch = Some(event.epoch_id.clone());
    }

    fn take_resync_acknowledged(&mut self) -> bool {
        std::mem::take(&mut self.resync_acknowledged)
    }

    /// Consume leading `resyncRequired` frames during final decoration, stopping before any
    /// ordinary frame so a later independent event stays for the next wait.
    ///
    /// Returns whether a leading resync was acknowledged and whether an ordinary or already
    /// buffered event stopped the walk before the pump position was consulted.
    fn finalize_leading_resync(&mut self) -> (bool, bool) {
        if self.pending.is_some() {
            return (false, true);
        }
        if self.closed {
            return (false, false);
        }
        let mut saw_ordinary = false;
        loop {
            match self.rx.try_recv() {
                Ok(ResumeMessage::Resync(event)) => self.acknowledge(&event),
                Ok(ResumeMessage::Event(_)) => {
                    saw_ordinary = true;
                    break;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.closed = true;
                    break;
                }
            }
        }
        (self.take_resync_acknowledged(), saw_ordinary)
    }

    fn decision_position(&self) -> (Option<u64>, Option<String>) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (state.decision_after, state.decision_epoch.clone())
    }

    fn decision_cursor(&self) -> (Option<u64>, Option<String>, bool) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (
            state.decision_after,
            state.decision_epoch.clone(),
            state.resync_required,
        )
    }

    fn received_position(&self) -> (u64, Option<String>) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (
            state.transport_after.unwrap_or(0),
            state.transport_epoch.clone(),
        )
    }

    fn take_diagnostic(&mut self) -> Option<String> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.permanent_error.take()
    }

    /// Absorb a pump-recorded resync marker when the message channel has not yielded it yet.
    fn absorb_received_resync(&mut self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let Some((event_seq, epoch_id)) = state.received_resync.take() else {
            return false;
        };
        state.resync_required = true;
        state.decision_after = Some(event_seq);
        state.decision_epoch = Some(epoch_id);
        true
    }

    /// Sleep for `delay` or until the next stream message arrives, whichever comes first.
    ///
    /// Irrelevant and resync frames are acknowledged in order without ending the delay early,
    /// and a pending relevant frame keeps the bounded channel full behind it.
    async fn pause(&mut self, deadline: Option<Instant>, delay: Duration) -> Result<(), CliError> {
        if self.pending.is_some() {
            return Ok(());
        }
        let wake_at = (Instant::now() + delay).min(deadline.unwrap_or(Instant::now() + delay));
        loop {
            if self.closed {
                tokio::time::sleep_until(wake_at).await;
                return if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    Err(CliError::Timeout)
                } else {
                    Ok(())
                };
            }
            if Instant::now() >= wake_at {
                return if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    Err(CliError::Timeout)
                } else {
                    Ok(())
                };
            }
            tokio::select! {
                message = self.rx.recv() => {
                    match message {
                        Some(message) => {
                            if let Some(event) = self.classify(message) {
                                self.pending = Some(event);
                                return Ok(());
                            }
                        }
                        None => self.closed = true,
                    }
                }
                _ = tokio::time::sleep_until(wake_at) => {
                    return if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        Err(CliError::Timeout)
                    } else {
                        Ok(())
                    };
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
    held: Option<(Option<u64>, Option<String>)>,
}

impl ResumeDriver {
    pub(super) fn spawn(
        client: &Client,
        after_event: Option<u64>,
        epoch: Option<String>,
        interest: ResumeInterest,
    ) -> Self {
        Self {
            resume: after_event
                .map(|seq| EventResume::spawn(client.clone(), Some(seq), epoch, interest)),
            pending: None,
            held: None,
        }
    }

    /// Always attach a live wake stream; `--until attention` uses this even without a cursor
    /// so unified high-signal notifications wake the authoritative poll immediately.
    pub(super) fn spawn_attention(
        client: &Client,
        after_event: Option<u64>,
        epoch: Option<String>,
    ) -> Self {
        Self {
            resume: Some(EventResume::spawn(
                client.clone(),
                after_event,
                epoch,
                ResumeInterest::Attention,
            )),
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
        let event = resume.try_recv();
        if resume.take_resync_acknowledged() {
            self.held = None;
        }
        if let Some(event) = event {
            self.pending = Some(event.clone());
            return Some(event);
        }
        None
    }

    /// The front event is fully handled; advance the safe decision cursor past it.
    pub(super) fn resolve(&mut self) {
        if let Some(event) = self.pending.take() {
            if let Some(resume) = self.resume.as_mut() {
                resume.acknowledge(&event);
            }
        }
    }

    /// Transport position the pump has already read, used to recognize frames covered by a scan.
    pub(super) fn received_position(&self) -> (u64, Option<String>) {
        self.resume
            .as_ref()
            .map(EventResume::received_position)
            .unwrap_or((0, None))
    }

    /// One-shot safe diagnostic for a permanently failed stream pump.
    pub(super) fn take_diagnostic(&mut self) -> Option<String> {
        self.resume.as_mut().and_then(EventResume::take_diagnostic)
    }

    pub(super) async fn pause(
        &mut self,
        deadline: Option<Instant>,
        delay: Duration,
    ) -> Result<(), CliError> {
        match self.resume.as_mut() {
            Some(resume) if self.pending.is_none() => {
                let result = resume.pause(deadline, delay).await;
                if resume.take_resync_acknowledged() {
                    self.held = None;
                }
                result
            }
            Some(_) => super::pause(deadline, delay).await,
            None => super::pause(deadline, delay).await,
        }
    }

    /// Consume any leading position-only resync marker before final decoration, without
    /// advancing past an unresolved ordinary frame held at the front.
    fn finalize_cursor(&mut self) {
        if self.pending.is_some() {
            return;
        }
        let Some(resume) = self.resume.as_mut() else {
            return;
        };
        let (resync_acknowledged, saw_ordinary) = resume.finalize_leading_resync();
        if resync_acknowledged {
            self.held = None;
        }
        if self.pending.is_none() && !saw_ordinary && resume.absorb_received_resync() {
            self.held = None;
        }
    }

    pub(super) fn decorate(&mut self, mut decision: WatchDecision) -> WatchDecision {
        self.finalize_cursor();
        if let Some(resume) = &self.resume {
            let (event_seq, epoch_id, resync_required) = resume.decision_cursor();
            if let Some((held_seq, held_epoch)) = self.held.clone() {
                decision.event_seq = held_seq;
                decision.epoch_id = held_epoch;
            } else {
                decision.event_seq = event_seq;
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
        let opened = match after_event {
            Some(after_event) => {
                client
                    .open_events(Some(after_event), epoch.as_deref())
                    .await
            }
            None => client.open_events(None, None).await,
        };
        let mut stream = match opened {
            Ok(stream) => stream,
            Err(error) if error.is_retryable() => {
                tokio::time::sleep(backoff.take()).await;
                continue;
            }
            Err(error) => {
                stop_permanently(&state, &error);
                return;
            }
        };
        let mut delivered = false;
        loop {
            match stream.next().await {
                Some(Ok(event)) => {
                    let resync = event.kind == EVENT_RESYNC_REQUIRED;
                    {
                        let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
                        state.transport_after = Some(event.event_seq);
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
                Some(Err(error)) => {
                    stop_permanently(&state, &error);
                    return;
                }
                None => break,
            }
        }
        if delivered {
            backoff.reset();
        }
        tokio::time::sleep(backoff.take()).await;
    }
}

/// Record why replay is no longer available without echoing Hub payloads or credentials.
fn stop_permanently(state: &Arc<Mutex<ResumeState>>, error: &ClientError) {
    let reason = match error {
        ClientError::Http { status, .. } => {
            format!("event resume stream is unavailable (HTTP {status})")
        }
        ClientError::Unauthorized(_) => "event resume stream authorization was rejected".to_owned(),
        ClientError::Decode(_) => "event resume stream could not be decoded".to_owned(),
        ClientError::StreamOverflow => "event resume stream exceeded its frame bound".to_owned(),
        _ => "event resume stream is unavailable".to_owned(),
    };
    let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
    state.resync_required = true;
    if state.explicit_resume {
        state.permanent_error.get_or_insert_with(|| {
            format!(
                "{reason}; continuing authoritative polling and full reconciliation is required"
            )
        });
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

/// Extract the Task ID from a failed Task hint, accepting both the legacy lifecycle
/// invalidation payload and the unified `task.failed` notification body.
pub(super) fn failed_event_task_id(event: &HubStreamEvent) -> Option<TaskId> {
    if event.kind == "task.failed" {
        return notification_field(event, "task_id", "taskId")
            .and_then(|raw| TaskId::new(raw).ok());
    }
    if !is_failed_entry(event) {
        return None;
    }
    event
        .payload
        .get("taskId")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| TaskId::new(raw).ok())
}

/// Extract the Worker ID from a Worker-offline hint, accepting either event shape.
pub(super) fn worker_offline_id(event: &HubStreamEvent) -> Option<WorkerId> {
    if event.kind == "worker.offline" {
        return notification_field(event, "worker_id", "workerId")
            .and_then(|raw| WorkerId::new(raw).ok());
    }
    if !is_worker_offline(event) {
        return None;
    }
    event
        .payload
        .get("workerId")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| WorkerId::new(raw).ok())
}

/// Extract the Worker ID from a pending-approval hint, accepting either event shape.
pub(super) fn worker_pending_id(event: &HubStreamEvent) -> Option<WorkerId> {
    if event.kind == "worker.pending_approval" {
        return notification_field(event, "worker_id", "workerId")
            .and_then(|raw| WorkerId::new(raw).ok());
    }
    if !is_worker_pending(event) {
        return None;
    }
    event
        .payload
        .get("workerId")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| WorkerId::new(raw).ok())
}

/// Read one unified notification data field, tolerating tests that flatten `data` and the
/// legacy camelCase spelling.
fn notification_field<'a>(event: &'a HubStreamEvent, snake: &str, camel: &str) -> Option<&'a str> {
    let data = event.payload.get("data").unwrap_or(&event.payload);
    data.get(snake)
        .or_else(|| data.get(camel))
        .and_then(serde_json::Value::as_str)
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
            if task.archived_at_ms.is_none()
                && matches!(task.state, TaskState::Execution(TaskStatus::Failed)) =>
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
            if task.archived_at_ms.is_none()
                && task.rounds.settled > 0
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

/// In-progress Inbox resume scan paired with the transport position observed when it began.
pub(super) struct ActiveInboxScan {
    scan: ResumeInboxScan,
    since_ms: i64,
    uses_boundary: bool,
    read_through: (u64, Option<String>),
}

impl ActiveInboxScan {
    pub(super) fn new(
        since_ms: i64,
        boundary: Option<InboxCursor>,
        read_through: (u64, Option<String>),
    ) -> Self {
        let uses_boundary = boundary.is_some();
        Self {
            scan: ResumeInboxScan::new(since_ms, boundary),
            since_ms,
            uses_boundary,
            read_through,
        }
    }

    pub(super) fn messages(&self) -> &[InboxMessage] {
        self.scan.messages()
    }

    pub(super) async fn next_step(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<InboxScanStep, CliError> {
        self.scan.next_step(client, deadline).await
    }

    /// Coverage proven by a completed walk; incomplete scans never produce coverage.
    pub(super) fn coverage(&self) -> CompletedInboxScan {
        CompletedInboxScan {
            since_ms: self.since_ms,
            uses_boundary: self.uses_boundary,
            read_through_seq: self.read_through.0,
            read_through_epoch: self.read_through.1.clone(),
        }
    }
}

/// Range already walked by a completed Inbox scan during this decision.
///
/// A later consecutive `inbox.changed` frame is covered only when it was already read by
/// the pump before the scan started (so its change preceded the first page request), shares
/// the scan's epoch, and falls inside the scanned timestamp range (or the scan used an
/// explicit Inbox cursor, which covers every timestamp).
#[derive(Clone, Debug)]
pub(super) struct CompletedInboxScan {
    since_ms: i64,
    uses_boundary: bool,
    read_through_seq: u64,
    read_through_epoch: Option<String>,
}

impl CompletedInboxScan {
    pub(super) fn covers(&self, event: &HubStreamEvent) -> bool {
        (self.uses_boundary || event.created_at_ms >= self.since_ms)
            && self.read_through_epoch.as_deref() == Some(event.epoch_id.as_str())
            && event.event_seq <= self.read_through_seq
    }
}

fn inbox_is_newer(message: &InboxMessage, cursor: &InboxCursor) -> bool {
    (message.created_at_ms, message.id.as_str()) > (cursor.created_at_ms, cursor.id.as_str())
}

/// Newest Inbox cursor among matched messages.
pub(super) fn newest_inbox_message_cursor(messages: &[InboxMessage]) -> Option<InboxCursor> {
    messages
        .iter()
        .max_by(|left, right| {
            (left.created_at_ms, left.id.as_str()).cmp(&(right.created_at_ms, right.id.as_str()))
        })
        .map(|message| InboxCursor {
            created_at_ms: message.created_at_ms,
            id: message.id.clone(),
        })
}

/// Encoded newest Inbox cursor among matched messages.
pub(super) fn newest_inbox_cursor(messages: &[InboxMessage]) -> Option<String> {
    newest_inbox_message_cursor(messages).map(|cursor| cursor.encode())
}

/// Add a confirmed Round match unless the same `(Task, Round)` is already present.
pub(super) fn push_unique_round(terminals: &mut Vec<WatchTerminal>, terminal: WatchTerminal) {
    let duplicate = terminals.iter().any(|existing| {
        existing.id == terminal.id
            && matches!(
                (&existing.condition, &terminal.condition),
                (
                    WatchCondition::Round { round: left },
                    WatchCondition::Round { round: right }
                ) if left == right
            )
    });
    if !duplicate {
        terminals.push(terminal);
    }
}

/// Convert matched Inbox messages into the compact decision shape.
pub(super) fn watch_inbox_messages(messages: Vec<InboxMessage>) -> Vec<WatchInboxMessage> {
    messages.into_iter().map(WatchInboxMessage::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::HubEventEnvelope;

    fn event(kind: &str, payload: serde_json::Value) -> HubStreamEvent {
        HubStreamEvent::new(
            HubEventEnvelope {
                kind: kind.to_owned(),
                created_at_ms: 100,
                payload,
            },
            1,
            "epoch-1".to_owned(),
        )
    }

    #[test]
    fn attention_interest_accepts_the_unified_high_signal_notifications() {
        for kind in [
            "inbox.attention_required",
            "chat.owner_mentioned",
            "task.failed",
            "worker.offline",
            "worker.pending_approval",
        ] {
            assert!(
                ResumeInterest::Attention.accepts(&event(kind, serde_json::json!({}))),
                "attention must wake on {kind}"
            );
        }
        assert!(!ResumeInterest::Attention.accepts(&event("task.finished", serde_json::json!({}))));
    }

    #[test]
    fn unified_notification_ids_are_read_from_the_webhook_body_data() {
        let task_id = "ABCDEFGHJKMNPQRS";
        let worker_id = "0000000000000000";
        assert_eq!(
            failed_event_task_id(&event(
                "task.failed",
                serde_json::json!({"data": {"task_id": task_id}})
            ))
            .unwrap()
            .as_str(),
            task_id
        );
        assert_eq!(
            worker_offline_id(&event(
                "worker.offline",
                serde_json::json!({"data": {"worker_id": worker_id}})
            ))
            .unwrap()
            .as_str(),
            worker_id
        );
        assert_eq!(
            worker_pending_id(&event(
                "worker.pending_approval",
                serde_json::json!({"data": {"worker_id": worker_id}})
            ))
            .unwrap()
            .as_str(),
            worker_id
        );
    }
}
