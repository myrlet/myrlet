//! Wakeup handling and Claim admission: pick a free Slot, register the Task durably, and
//! submit exactly once.
//!
//! `hub.wakeup` is only a hint: it names a `taskId` and reserves nothing. The Worker picks
//! any locally free Slot and claims explicitly with `slotId`; the Hub resolves the Executor
//! kind from the Task's preference and this Worker's configured kinds, so the Worker leaves
//! `executorKind` to the Hub and adopts the kind in the committed reply.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use myrlet_protocol::{ClaimTaskRequest, ClaimTaskResponse, HubWakeupPayload, SlotId};
use myrlet_worker::activity::tail::ActivityCheckpoint;
use myrlet_worker::ActivityTailer;
use myrlet_worker::{
    build_startup_prompt, ExecutorAdapter, HarnessKind, LocalTaskRecord, SubmitRequest,
};

use super::activity::ActivityTracker;
use super::{PendingClaim, RuntimeCore, RuntimeError};

impl RuntimeCore {
    pub(super) async fn handle_wakeup(&self, wakeup: HubWakeupPayload) -> Result<(), RuntimeError> {
        // A draining Worker takes no new work: the wakeup hint reserves nothing, so
        // ignoring it simply lets another eligible Worker claim the Task.
        if self.shutting_down.load(Ordering::SeqCst) || self.is_draining() {
            return Ok(());
        }
        if self.connection_id().is_none() {
            return Ok(());
        }
        if self
            .pending_claim
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
            || self.claim_in_flight.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        // A Task already registered is never claimed again (a replayed hint).
        if self.store.get(&wakeup.task_id).is_some() {
            return Ok(());
        }
        let Some((slot_id, adapter)) = self.select_slot() else {
            return Ok(());
        };
        *self
            .pending_claim
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(PendingClaim {
            request: ClaimTaskRequest {
                task_id: wakeup.task_id,
                slot_id,
                executor_kind: None,
            },
            adapter,
            sent: false,
        });
        self.retry_pending_claim().await
    }

    /// Only the WSS session drives claims. Until the Hub gives a definite answer, keep the
    /// original Task and Slot and retry with the current connection token.
    ///
    /// Whether a claim may be sent is decided in one short critical section under the
    /// `pending_claim` lock. Once that decision is made the HTTP call runs outside the lock,
    /// so a slow request never blocks `begin_drain`. The ordering guarantee:
    ///
    /// - A claim that was already sent (`sent == true`, an uncertain outcome) is always
    ///   replayed — it may have committed, so abandoning it would leak a delivery.
    /// - A never-sent claim is dropped once drain has begun, without touching the Hub.
    /// - Otherwise the claim is marked `sent` and dispatched; from that instant drain can no
    ///   longer cancel it, and an uncertain failure keeps the usual retry/recovery path.
    pub(super) async fn retry_pending_claim(&self) -> Result<(), RuntimeError> {
        // Decide under the lock, then release it before the network call. `begin_drain` sets
        // `draining` under this same lock, so the decision and the transition are ordered.
        let decision = {
            let mut pending = self
                .pending_claim
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match pending.as_mut() {
                None => None,
                Some(claim) if self.is_draining() && !claim.sent => {
                    // Drain began before this claim ever reached the Hub: drop it. Nothing
                    // was committed, so there is no delivery to recover.
                    *pending = None;
                    None
                }
                Some(claim) => {
                    claim.sent = true;
                    Some(claim.request.clone())
                }
            }
        };
        let Some(request) = decision else {
            return Ok(());
        };
        let Some(connection_id) = self.connection_id() else {
            return Ok(());
        };
        self.claim_in_flight.store(true, Ordering::SeqCst);
        let response = self.reporter.claim(&connection_id, &request).await;
        self.claim_in_flight.store(false, Ordering::SeqCst);
        match response {
            Ok(Some(response)) => self.admit_claim(response).await,
            Ok(None) => {}
            Err(error) if error.is_retryable() => {
                // The outcome is unknown: keep the same Task, Slot, and pinned adapter so
                // the session replays this claim after reconnecting.
                return Err(error.into());
            }
            Err(error @ crate::reporting::ReportError::StaleWrite(_)) => {
                self.stale_write(&connection_id);
                return Err(error.into());
            }
            Err(error) => tracing::warn!(%error, task = %request.task_id, "claim was refused"),
        }
        // A definite answer (admitted, lost the race, or refused) resolves the claim.
        self.clear_pending_claim();
        Ok(())
    }

    /// Durably register the committed Task, then submit exactly once.
    async fn admit_claim(&self, response: ClaimTaskResponse) {
        let task = response.task;
        let Some(slot_id) = task.slot_id.clone() else {
            tracing::warn!(task = %task.id, "committed claim carries no slot");
            return;
        };
        let pending = self
            .pending_claim
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // The Hub resolves the Executor kind and writes it onto the committed Task, and the
        // Worker must run that kind. The adapter pinned at claim time is only a reuse for
        // the default kind; when the Hub resolved another reported kind, select it so the
        // `executionRef`, the Activity kind, and the startup prompt all match the claim.
        let Some(kind) = task.executor_kind else {
            tracing::warn!(task = %task.id, "committed claim resolved no executor kind");
            return;
        };
        let default_kind = self.state().config.resolve_kind(None);
        let adapter = match pending
            .as_ref()
            .filter(|_| default_kind == Some(kind))
            .map(|pending| Arc::clone(&pending.adapter))
            .or_else(|| self.state().adapters.get(&kind).cloned())
        {
            Some(adapter) => adapter,
            None => {
                tracing::warn!(task = %task.id, kind = kind.as_str(), "no configured executor");
                return;
            }
        };
        let task_dir = match self.store.task_dir(&task.id) {
            Ok(dir) => dir,
            Err(error) => {
                tracing::warn!(%error, task = %task.id, "task directory is unusable");
                return;
            }
        };
        let record = LocalTaskRecord::new(task.id.clone(), slot_id, kind, task_dir.clone());
        // The claim is already committed at the Hub, so registration before submission is
        // what makes a replayed claim reply safe: a known `taskId` is never run twice.
        match self.store.register_if_absent(record) {
            Ok(true) => {}
            Ok(false) => {
                tracing::debug!(task = %task.id, "replayed claim reply ignored");
                return;
            }
            Err(error) => {
                tracing::warn!(%error, task = %task.id, "task could not be registered");
                return;
            }
        }
        // Pin the adapter that admits this Task, so a later `worker.yaml` reload keeps its
        // cancellation path even when the configuration changes.
        self.task_adapters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(task.id.clone(), Arc::clone(&adapter));
        let request = SubmitRequest {
            task_id: task.id.clone(),
            task: task.task,
            task_dir: task_dir.clone(),
            executor_kind: kind,
            startup_prompt: String::new(),
        };
        // Build the prompt once, so Activity `seq 0` is byte-identical to what the Harness
        // receives.
        let startup_prompt = build_startup_prompt(&request);
        let request = SubmitRequest {
            startup_prompt: startup_prompt.clone(),
            ..request
        };
        if let Err(error) = self.store.update(&task.id, |record| {
            record.startup_prompt = startup_prompt.clone();
        }) {
            tracing::warn!(task = %task.id, %error, "startup prompt was not saved");
        }
        if let Some(harness) = HarnessKind::for_kind(kind) {
            self.activity
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    task.id.clone(),
                    ActivityTracker::new(
                        ActivityTailer::new(harness, ActivityCheckpoint::fresh()),
                        task_dir.join("events.jsonl"),
                        startup_prompt,
                    ),
                );
        }
        self.started_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(task.id.clone(), crate::now_ms());
        match adapter.submit(request, self.on_exit.clone()).await {
            Ok(execution_ref) => {
                if let Err(error) = self.store.update(&task.id, |record| {
                    record.execution_ref = Some(execution_ref);
                }) {
                    tracing::warn!(task = %task.id, %error, "execution reference was not saved");
                }
            }
            Err(error) => {
                // Registration already happened, so the claim stands; this local start
                // failure is reported as the end of handling through the ordinary Finish
                // path, never as a fabricated success/failure verdict. The observation is
                // kept on the local record for diagnosis, and the Slot is released once the
                // Finish is acknowledged.
                tracing::warn!(
                    task = %task.id,
                    kind = kind.as_str(),
                    %error,
                    "adapter submission failed after registration; converging handling"
                );
                match self.store.update(&task.id, |record| {
                    record.submit_error = Some(error.to_string());
                    record.finish_pending = true;
                    record.group_observed_gone = true;
                }) {
                    Ok(Some(_)) => {}
                    Ok(None) => {}
                    Err(store_error) => tracing::warn!(
                        task = %task.id,
                        %store_error,
                        "start-failure observation was not saved"
                    ),
                }
                // No Harness ever received the startup prompt, so nothing was executed to
                // capture: drop the seeded Activity tracker instead of uploading `seq 0`.
                self.activity
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&task.id);
            }
        }
    }

    /// A Claim resolved without a Task: release the pinned adapter.
    fn clear_pending_claim(&self) {
        *self
            .pending_claim
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The lowest free Slot and the adapter that would admit it, from one configuration
    /// read and one store read. `None` means no Slot is free or no Executor is configured.
    fn select_slot(&self) -> Option<(SlotId, Arc<dyn ExecutorAdapter>)> {
        let state = self.state();
        let occupied = self.store.occupied_slots();
        let slot_id = state
            .config
            .slot_ids()
            .into_iter()
            .find(|slot_id| !occupied.contains(slot_id))?;
        let kind = state.config.resolve_kind(None)?;
        let adapter = state.adapters.get(&kind).cloned()?;
        Some((slot_id, adapter))
    }
}
