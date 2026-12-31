//! The optional resume pump owner plus its front event and held decision cursor.

use std::time::Duration;

use client::Client;
use protocol::HubStreamEvent;
use tokio::time::Instant;

use super::events::ResumeInterest;
use super::inbox::ActiveInboxScan;
use super::stream::EventResume;
use crate::output::WatchDecision;
use crate::CliError;

/// Owns the optional pump plus the one front event currently awaiting resolution.
pub(crate) struct ResumeDriver {
    resume: Option<EventResume>,
    /// Remaining pages for the CLI to stream into the same decision.
    pub(crate) inbox_tail: Option<ActiveInboxScan>,
    pending: Option<HubStreamEvent>,
    /// Safe decision position held while acknowledged work (for example a slow Chat scan)
    /// is still unfinished; decoration reports this instead of advancing across the gap.
    held: Option<(Option<u64>, Option<String>)>,
}

impl ResumeDriver {
    pub(crate) fn spawn(
        client: &Client,
        after_event: Option<u64>,
        epoch: Option<String>,
        interest: ResumeInterest,
    ) -> Self {
        Self {
            resume: after_event
                .map(|seq| EventResume::spawn(client.clone(), Some(seq), epoch, interest)),
            pending: None,
            inbox_tail: None,
            held: None,
        }
    }

    /// Always attach a live wake stream; `--until attention` uses this even without a cursor
    /// so unified high-signal notifications wake the authoritative poll immediately.
    pub(crate) fn spawn_attention(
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
            inbox_tail: None,
            held: None,
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.resume.is_some()
    }

    /// Hold the decision cursor at the current safe position before acknowledging an event
    /// whose related background work is still in progress.
    pub(crate) fn hold_cursor(&mut self) {
        if self.held.is_some() {
            return;
        }
        if let Some(resume) = &self.resume {
            self.held = Some(resume.decision_position());
        }
    }

    pub(crate) fn release_cursor(&mut self) {
        self.held = None;
    }

    pub(crate) fn is_holding(&self) -> bool {
        self.held.is_some()
    }

    /// The next unclassified event, auto-acknowledging position-only `resyncRequired` hints.
    pub(crate) fn front_event(&mut self) -> Option<HubStreamEvent> {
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
    pub(crate) fn resolve(&mut self) {
        if let Some(event) = self.pending.take() {
            if let Some(resume) = self.resume.as_mut() {
                resume.acknowledge(&event);
            }
        }
    }

    /// Transport position the pump has already read, used to recognize frames covered by a scan.
    pub(crate) fn received_position(&self) -> (u64, Option<String>) {
        self.resume
            .as_ref()
            .map(EventResume::received_position)
            .unwrap_or((0, None))
    }

    /// One-shot safe diagnostic for a permanently failed stream pump.
    pub(crate) fn take_diagnostic(&mut self) -> Option<String> {
        self.resume.as_mut().and_then(EventResume::take_diagnostic)
    }

    pub(crate) async fn pause(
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
            Some(_) => super::super::pause(deadline, delay).await,
            None => super::super::pause(deadline, delay).await,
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

    pub(crate) fn decorate(&mut self, mut decision: WatchDecision) -> WatchDecision {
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
pub(crate) async fn pause_or_event(
    resume: &mut ResumeDriver,
    deadline: Option<Instant>,
    delay: Duration,
) -> Result<(), CliError> {
    resume.pause(deadline, delay).await
}
