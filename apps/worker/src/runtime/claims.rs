//! Wakeup handling and Claim admission: pick a free Slot, register the Task durably, and
//! submit exactly once (the submission itself runs off the session loop, `admission.rs`).
//!
//! `hub.wakeup` is only a hint: it names a `taskId` and reserves nothing. The Worker picks
//! any locally free Slot and claims explicitly with `slotId`; the Hub resolves the Executor
//! kind from the Task's preference and this Worker's configured kinds, so the Worker leaves
//! `executorKind` to the Hub and adopts the kind in the committed reply.
//!
//! Claim attempt state lives in [`super::session_coordinator`]. A claim becomes `Attempting`
//! at the first poll of the reporter request — never at selection — and only when no token
//! is missing and drain has not won that race; until then it stays droppable.
//!
//! The module is split by responsibility: [`slot`] owns expiring Slot avoidance, [`diagnostic`]
//! builds bounded start-failure diagnostics, [`admit`] registers and launches a committed
//! claim, and this module owns wakeup/retry handling and start-outcome persistence.

use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use protocol::{ClaimTaskRequest, HubWakeupPayload, SlotId, TaskId};

use super::blocking;
use super::session_coordinator::PendingClaim;
use super::{RuntimeCore, RuntimeError};

mod admit;
mod diagnostic;
mod slot;

pub(crate) use diagnostic::{bounded_head, failure_diagnostic};
use slot::choose_slot;
pub(crate) use slot::SlotAvoidance;

/// How a claim request ended before it was ever driven: drain dropped the never-polled claim.
enum ClaimDropped {
    Drain,
}

impl RuntimeCore {
    pub(super) async fn handle_wakeup(
        self: &Arc<Self>,
        wakeup: HubWakeupPayload,
    ) -> Result<(), RuntimeError> {
        // A draining Worker takes no new work: the wakeup hint reserves nothing, so
        // ignoring it simply lets another eligible Worker claim the Task.
        if self.shutting_down.load(Ordering::SeqCst) || self.session.is_draining() {
            return Ok(());
        }
        if self.session.connection_id().is_none() {
            return Ok(());
        }
        // The coordinator's pending claim already covers the "request outstanding" case.
        if self.session.has_pending_claim() {
            return Ok(());
        }
        // A Task already registered is never claimed again (a replayed hint).
        if self.store.get(&wakeup.task_id).is_some() {
            return Ok(());
        }
        let Some(slot_id) = self.select_slot() else {
            return Ok(());
        };
        self.session.install(PendingClaim::new(ClaimTaskRequest {
            task_id: wakeup.task_id,
            slot_id,
            executor_kind: None,
            capabilities: Vec::new(),
        }));
        self.retry_pending_claim().await
    }

    /// Only the WSS session drives claims. Until the Hub gives a definite answer, keep the
    /// original Task and Slot and retry with the current connection token.
    pub(super) async fn retry_pending_claim(self: &Arc<Self>) -> Result<(), RuntimeError> {
        loop {
            // Select the attempt synchronously; whether it is actually sent is decided by the
            // first poll below.
            let Some(attempt) = self.session.begin_attempt() else {
                return Ok(());
            };
            let request = attempt.request.clone();
            let connection_id = attempt.connection_id.clone();
            let response = {
                let mut claim = std::pin::pin!(self.reporter.claim(Some(&connection_id), &request));
                let mut first_poll = true;
                let response = std::future::poll_fn(|context| {
                    // The first poll is the commit point: it either marks the claim
                    // `Attempting` or drops it because drain began in between. A claim dropped
                    // here is never polled.
                    if first_poll {
                        first_poll = false;
                        if !attempt.first_poll() {
                            return std::task::Poll::Ready(Err(ClaimDropped::Drain));
                        }
                    }
                    claim.as_mut().poll(context).map(Ok)
                })
                .await;
                match response {
                    Ok(response) => response,
                    Err(ClaimDropped::Drain) => return Ok(()),
                }
            };
            match response {
                Ok(response) => {
                    self.admit_claim(response).await;
                    return Ok(());
                }
                Err(error)
                    if error.is_retryable()
                        || matches!(error, worker_sdk::reporting::ReportError::Decode(_)) =>
                {
                    self.session.mark_outcome_unknown();
                    return Err(error.into());
                }
                Err(error @ worker_sdk::reporting::ReportError::StaleWrite(_)) => {
                    self.session.mark_outcome_unknown();
                    self.stale_write(&connection_id);
                    return Err(error.into());
                }
                Err(error) if error.is_context_too_large() => {
                    tracing::warn!(
                        %error,
                        task = %request.task_id,
                        "claim refused: the Task's complete Context exceeds the claim budget; \
                         shorten the Hub, Space, or Worker Prompt or edit the Task"
                    );
                    self.session.take_pending();
                    return Ok(());
                }
                Err(error) if error.is_slot_occupied() => {
                    self.session.take_pending();
                    self.avoid_slot(&request.slot_id);
                    tracing::warn!(
                        task = %request.task_id,
                        slot = %request.slot_id,
                        "slot is occupied on the Hub; avoiding it and trying another free slot"
                    );
                    if self.shutting_down.load(Ordering::SeqCst) || self.session.is_draining() {
                        return Ok(());
                    }
                    let Some(slot_id) = self.select_slot() else {
                        return Ok(());
                    };
                    self.session.install(PendingClaim::new(ClaimTaskRequest {
                        task_id: request.task_id,
                        slot_id,
                        executor_kind: request.executor_kind,
                        capabilities: request.capabilities,
                    }));
                    continue;
                }
                Err(error) => {
                    tracing::warn!(%error, task = %request.task_id, "claim was refused");
                    self.session.take_pending();
                    return Ok(());
                }
            }
        }
    }

    /// Persist a post-registration start failure and append the closing lifecycle reports.
    ///
    /// No Harness received the startup prompt, so no Round began: a zero-round `terminated`
    /// report carries the readable diagnostic, followed by Finish. The Hub moves the Task to
    /// terminal `failed`; the Slot is released once observing the group gone or the Finish
    /// acknowledgement lands.
    pub(super) async fn record_start_failure(&self, task_id: &TaskId, message: String) {
        self.record_start_outcome(task_id, message, true).await;
    }

    /// Persist the end of a spawned process that failed during native Session open. An
    /// explicit rejected/unanswered/undelivered open (`start_failure`) or an authoritative
    /// abnormal natural exit (`terminated` with unsuccessful status) becomes a zero-round
    /// `terminated`; clean exits and whole-execution timeouts keep the ordinary path.
    pub(super) async fn record_started_end(
        &self,
        task_id: &TaskId,
        message: String,
        reason: protocol::RoundEndReason,
        exit_success: Option<bool>,
        start_failure: bool,
    ) {
        let failed = start_failure
            || (reason == protocol::RoundEndReason::Terminated && exit_success == Some(false));
        self.record_start_outcome(task_id, message, failed).await;
    }

    async fn record_start_outcome(&self, task_id: &TaskId, message: String, failed: bool) {
        let diagnostic = failed.then(|| {
            self.store
                .get(task_id)
                .map(|record| failure_diagnostic(&record, Some(&message)))
                .unwrap_or_else(|| bounded_head(&message, protocol::MAX_FAILURE_DIAGNOSTIC_BYTES))
        });
        let now = crate::now_ms();
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            record.submit_error = Some(message);
            record.mark_finish_pending_at(now);
            record.group_observed_gone = true;
            if let Some(diagnostic) = diagnostic {
                record
                    .lifecycle
                    .enqueue(protocol::LifecycleEvent::Terminated { diagnostic }, now);
            }
            record
                .lifecycle
                .enqueue(protocol::LifecycleEvent::Finish, now);
        })
        .await
        {
            Ok(_) => {}
            Err(store_error) => tracing::warn!(
                task = %task_id,
                %store_error,
                "start-failure observation was not saved"
            ),
        }
        self.registry.entry(task_id).drop_activity();
    }

    /// A Hub-committed claim is not locally admitted yet. Drop the live token so the session
    /// loop reconnects with backoff and replays the preserved pending claim.
    fn retry_committed_admission(&self) {
        self.session.clear_connection();
        self.reconnect.notify_one();
    }

    /// The lowest free Slot within the current Slot count, skipping Slots the Hub recently
    /// refused as occupied.
    ///
    /// Scale-down stops new claims while occupied Slots already meet or exceed the new
    /// count; existing Tasks drain naturally and release their Slots without being killed.
    fn select_slot(&self) -> Option<SlotId> {
        choose_slot(
            self.slot_ids(),
            &self.store.occupied_slots(),
            &self.slot_avoidance,
            Instant::now(),
        )
    }

    fn avoid_slot(&self, slot: &SlotId) {
        self.slot_avoidance.avoid(slot, Instant::now());
    }

    pub(super) fn clear_slot_avoidance(&self) {
        self.slot_avoidance.clear();
    }

    pub(super) fn clear_avoided_slot(&self, slot: &SlotId) {
        self.slot_avoidance.clear_slot(slot);
    }
}
