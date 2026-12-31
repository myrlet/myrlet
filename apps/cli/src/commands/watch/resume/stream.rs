//! Resumable Hub event-stream pump with independent transport and decision cursors.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use client::{Client, ClientError};
use protocol::{HubStreamEvent, EVENT_RESYNC_REQUIRED};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::super::Backoff;
use super::events::ResumeInterest;
use crate::CliError;

/// One routed item from the resumed event stream.
pub(super) enum ResumeMessage {
    Event(HubStreamEvent),
    Resync(HubStreamEvent),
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
pub(crate) struct EventResume {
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
    pub(crate) fn spawn(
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
    pub(crate) fn try_recv(&mut self) -> Option<HubStreamEvent> {
        if let Some(event) = self.pending.take() {
            if self.interest.accepts(&event) {
                return Some(event);
            }
            self.acknowledge(&event);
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
    pub(crate) fn acknowledge(&mut self, event: &HubStreamEvent) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if event.kind == EVENT_RESYNC_REQUIRED {
            state.resync_required = true;
            state.received_resync = None;
            self.resync_acknowledged = true;
        }
        state.decision_after = Some(event.event_seq);
        state.decision_epoch = Some(event.epoch_id.clone());
    }

    pub(crate) fn take_resync_acknowledged(&mut self) -> bool {
        std::mem::take(&mut self.resync_acknowledged)
    }

    /// Consume leading `resyncRequired` frames during final decoration, stopping before any
    /// ordinary frame so a later independent event stays for the next wait.
    ///
    /// Returns whether a leading resync was acknowledged and whether an ordinary or already
    /// buffered event stopped the walk before the pump position was consulted.
    pub(crate) fn finalize_leading_resync(&mut self) -> (bool, bool) {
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
                Ok(ResumeMessage::Event(event)) => {
                    saw_ordinary = true;
                    self.pending = Some(event);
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

    pub(crate) fn decision_position(&self) -> (Option<u64>, Option<String>) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (state.decision_after, state.decision_epoch.clone())
    }

    pub(crate) fn decision_cursor(&self) -> (Option<u64>, Option<String>, bool) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (
            state.decision_after,
            state.decision_epoch.clone(),
            state.resync_required,
        )
    }

    pub(crate) fn received_position(&self) -> (u64, Option<String>) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        (
            state.transport_after.unwrap_or(0),
            state.transport_epoch.clone(),
        )
    }

    pub(crate) fn take_diagnostic(&mut self) -> Option<String> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.permanent_error.take()
    }

    /// Absorb a pump-recorded resync marker when the message channel has not yielded it yet.
    pub(crate) fn absorb_received_resync(&mut self) -> bool {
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
    pub(crate) async fn pause(
        &mut self,
        deadline: Option<Instant>,
        delay: Duration,
    ) -> Result<(), CliError> {
        if self.pending.is_some() {
            return Ok(());
        }
        let wake_at = Instant::now() + delay;
        let wake_at = deadline.map_or(wake_at, |end| end.min(wake_at));
        while Instant::now() < wake_at {
            tokio::select! {
                message = self.rx.recv(), if !self.closed => {
                    let Some(message) = message else {
                        self.closed = true;
                        continue;
                    };
                    if let Some(event) = self.classify(message) {
                        self.pending = Some(event);
                        return Ok(());
                    }
                }
                _ = tokio::time::sleep_until(wake_at) => break,
            }
        }
        if deadline.is_some_and(|end| Instant::now() >= end) {
            Err(CliError::Timeout)
        } else {
            Ok(())
        }
    }
}

impl Drop for EventResume {
    fn drop(&mut self) {
        self.task.abort();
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
                tokio::time::sleep(backoff.next_delay()).await;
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
                    match tx.try_send(message) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Closed(_)) => return,
                        Err(mpsc::error::TrySendError::Full(message)) => {
                            // Backpressure can hide a later resync marker until after the
                            // decision. Warn now, keeping every queued event in order.
                            state
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .resync_required = true;
                            if tx.send(message).await.is_err() {
                                return;
                            }
                        }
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
        tokio::time::sleep(backoff.next_delay()).await;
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
