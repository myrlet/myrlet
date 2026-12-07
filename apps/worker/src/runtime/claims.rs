//! Wakeup handling and Claim admission: pick a free Slot, register the Task durably, and
//! submit exactly once.
//!
//! `hub.wakeup` is only a hint: it names a `taskId` and reserves nothing. The Worker picks
//! any locally free Slot and claims explicitly with `slotId`; the Hub resolves the Executor
//! kind from the Task's preference and this Worker's configured kinds, so the Worker leaves
//! `executorKind` to the Hub and adopts the kind in the committed reply.
//!
//! Claim attempt state lives in [`super::session_coordinator`]. A claim becomes `Attempting`
//! at the first poll of the reporter request — never at selection — and only when no token
//! is missing and drain has not won that race; until then it stays droppable.

use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use myrlet_protocol::{ClaimTaskRequest, ClaimTaskResponse, HubWakeupPayload, SlotId, TaskId};
use myrlet_worker::ActivityCheckpoint;
use myrlet_worker::ActivityTailer;
use myrlet_worker::{build_startup_prompt, HarnessKind, LocalTaskRecord, SubmitRequest};

use super::activity::ActivityTracker;
use super::blocking;
use super::context;
use super::session_coordinator::{AdapterSnapshot, PendingClaim};
use super::{RuntimeCore, RuntimeError};

/// How a claim request ended before it was ever driven: drain dropped the never-polled claim.
enum ClaimDropped {
    Drain,
}

impl RuntimeCore {
    pub(super) async fn handle_wakeup(&self, wakeup: HubWakeupPayload) -> Result<(), RuntimeError> {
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
        let Some((slot_id, adapters)) = self.select_slot() else {
            return Ok(());
        };
        self.session.install(PendingClaim::new(
            ClaimTaskRequest {
                task_id: wakeup.task_id,
                slot_id,
                executor_kind: None,
            },
            adapters,
        ));
        self.retry_pending_claim().await
    }

    /// Only the WSS session drives claims. Until the Hub gives a definite answer, keep the
    /// original Task and Slot and retry with the current connection token.
    ///
    /// [`SessionCoordinator::begin_attempt`] only *selects* the attempt and captures the
    /// connection token; it commits nothing. The claim becomes `Attempting` at the first poll
    /// of the reporter request, under the same lock that sets drain. If drain won that race,
    /// the first poll drops the claim and the reporter future is never polled at all:
    ///
    /// - A claim that was already attempted (outcome unknown) is always replayed — it may
    ///   have committed, so abandoning it would leak a delivery.
    /// - A never-attempted claim is dropped when drain is observed before its first poll,
    ///   without touching the Hub.
    /// - If no connection token exists, the claim stays unsent, so drain can still drop it.
    pub(super) async fn retry_pending_claim(&self) -> Result<(), RuntimeError> {
        // Select the attempt synchronously; whether it is actually sent is decided by the
        // first poll below.
        let Some(attempt) = self.session.begin_attempt() else {
            return Ok(());
        };
        let request = &attempt.request;
        let mut claim = std::pin::pin!(self.reporter.claim(&attempt.connection_id, request));
        let mut first_poll = true;
        let response = std::future::poll_fn(|context| {
            // The first poll is the commit point: it either marks the claim `Attempting` or
            // drops it because drain began in between. A claim dropped here is never polled.
            if first_poll {
                first_poll = false;
                if !attempt.first_poll() {
                    return std::task::Poll::Ready(Err(ClaimDropped::Drain));
                }
            }
            claim.as_mut().poll(context).map(Ok)
        })
        .await;
        let response = match response {
            Ok(response) => response,
            Err(ClaimDropped::Drain) => return Ok(()),
        };
        match response {
            Ok(Some(response)) => self.admit_claim(response).await,
            Ok(None) => {
                self.session.take_pending();
            }
            Err(error)
                if error.is_retryable()
                    || matches!(error, crate::reporting::ReportError::Decode(_)) =>
            {
                // The outcome is unknown: keep the same Task, Slot, and pinned adapter so
                // the session replays this claim after reconnecting. An undecodable success
                // reply is also unknown — the Hub may have committed it.
                self.session.mark_outcome_unknown();
                return Err(error.into());
            }
            Err(error @ crate::reporting::ReportError::StaleWrite(_)) => {
                self.session.mark_outcome_unknown();
                self.stale_write(&attempt.connection_id);
                return Err(error.into());
            }
            Err(error) if error.is_context_too_large() => {
                // A definite refusal: nothing was committed, so the pending claim is cleared
                // like any other refusal, but the cause is actionable. The Hub stops hinting
                // this Task to this Worker until the Context fits again.
                tracing::warn!(
                    %error,
                    task = %request.task_id,
                    "claim refused: the Task's complete Context exceeds the claim budget; \
                     shorten the Hub, Space, or Worker Prompt or edit the Task"
                );
                self.session.take_pending();
            }
            Err(error) => {
                tracing::warn!(%error, task = %request.task_id, "claim was refused");
                self.session.take_pending();
            }
        };
        Ok(())
    }

    /// Durably register the committed Task, then submit exactly once.
    async fn admit_claim(&self, response: ClaimTaskResponse) {
        let ClaimTaskResponse { task, context } = response;
        let Some((pending_request, adapters)) = self.session.pending_admission() else {
            tracing::warn!(task = %task.id, "committed claim has no pending admission");
            return;
        };
        if pending_request.task_id != task.id {
            tracing::warn!(
                task = %task.id,
                pending = %pending_request.task_id,
                "committed claim reply does not match the pending Task"
            );
            // The reply cannot be admitted, but it may have committed the original claim.
            // Treat the mismatch like any other ambiguous admission failure so the pending
            // claim is not stranded in `Attempting` and later wakeups are not ignored.
            self.session.mark_outcome_unknown();
            self.retry_committed_admission();
            return;
        }
        let Some(slot_id) = task.slot_id.clone() else {
            tracing::warn!(task = %task.id, "committed claim carries no slot");
            self.retry_committed_admission();
            return;
        };
        // The Hub resolves the Executor kind and writes it onto the committed Task, and the
        // Worker must run that kind. Resolve the adapter only from the snapshot captured when
        // this claim was selected: a `worker.yaml` reload while the claim was in flight must
        // never substitute a different kind's adapter.
        let Some(kind) = task.executor_kind else {
            tracing::warn!(task = %task.id, "committed claim resolved no executor kind");
            self.retry_committed_admission();
            return;
        };
        let adapter = adapters.adapter(kind);
        let task_dir =
            match blocking::prepare_task_dir(Arc::clone(&self.store), task.id.clone()).await {
                Ok(dir) => dir,
                Err(error) => {
                    tracing::warn!(%error, task = %task.id, "task directory is unusable");
                    self.retry_committed_admission();
                    return;
                }
            };
        let mut record = LocalTaskRecord::new(task.id.clone(), slot_id, kind, task_dir.clone());
        record.claim_context_snapshot = Some(context);
        record.task_definition = Some(task.task.clone());
        let events_path = record.events_path();
        // The claim is already committed at the Hub, so registration before submission is
        // what makes a replayed claim reply safe: a known `taskId` is never run twice.
        match blocking::register_record(Arc::clone(&self.store), record).await {
            Ok(true) => {}
            Ok(false) => {
                tracing::debug!(task = %task.id, "replayed claim reply ignored");
                self.session.take_pending();
                return;
            }
            Err(error) => {
                tracing::warn!(%error, task = %task.id, "task could not be registered");
                self.retry_committed_admission();
                return;
            }
        }
        // Registration is durable, so replay is no longer needed: a later replayed claim reply
        // finds the local Task and cannot launch a second execution.
        self.session.take_pending();
        let Some(adapter) = adapter else {
            // The Hub committed this kind from the inventory reported with the claim, but the
            // snapshot no longer offers it. Launching another kind would make the Task and
            // Activity metadata lie, so this is a local start failure that converges through
            // the ordinary Finish path.
            tracing::warn!(
                task = %task.id,
                kind = kind.as_str(),
                "committed executor kind is absent from the claim-time adapter snapshot"
            );
            self.record_start_failure(
                &task.id,
                format!(
                    "executor kind {} was not advertised when the claim was sent",
                    kind.as_str()
                ),
            )
            .await;
            return;
        };
        // Pin the adapter that admits this Task, so a later `worker.yaml` reload keeps its
        // cancellation path even when the configuration changes.
        let entry = self.registry.entry(&task.id);
        entry.pin_adapter(Arc::clone(&adapter));
        let (hub_url, hub_ca_file) = {
            let state = self.state();
            (state.config.hub.clone(), state.config.hub_ca_file.clone())
        };
        // Render the complete Context once before launching anything: a Harness must never
        // start without a Context the local CLI can return in full. The record cannot change
        // after this point, so the rendered Context is exactly what `myrlet context` reads.
        let complete = match self.store.get(&task.id) {
            Some(record) => context::build_context(&record),
            None => Err("the registered Task record disappeared".to_string()),
        };
        let complete =
            complete.and_then(|context| context::context_fits(&context).map(|()| context));
        match complete {
            Ok(_) => {}
            Err(diagnostic) => {
                tracing::warn!(task = %task.id, %diagnostic, "complete Context does not fit");
                self.record_start_failure(&task.id, diagnostic).await;
                return;
            }
        }
        let mut request = SubmitRequest {
            task_id: task.id.clone(),
            task: task.task,
            task_dir: task_dir.clone(),
            executor_kind: kind,
            startup_prompt: String::new(),
            hub_url: Some(hub_url),
            hub_ca_file,
        };
        // Compose the one byte-stable bootstrap exactly once, so every Harness receives the
        // same minimal prompt with this Task's registered ID.
        request.startup_prompt = build_startup_prompt(&request);
        let started_at_ms = crate::now_ms();
        if let Err(error) = blocking::update_record(Arc::clone(&self.store), task.id.clone(), {
            move |record| record.started_at_ms = Some(started_at_ms)
        })
        .await
        {
            tracing::warn!(
                task = %task.id,
                %error,
                "observed start time was not saved"
            );
        }
        if let Some(harness) = HarnessKind::for_kind(kind) {
            entry.seed_activity(ActivityTracker::new(
                ActivityTailer::new(harness, ActivityCheckpoint::fresh()),
                events_path,
            ));
        }
        entry.set_started_at(started_at_ms);
        match adapter.submit(request, self.on_exit.clone()).await {
            Ok(execution_ref) => {
                if let Err(error) = blocking::update_record(
                    Arc::clone(&self.store),
                    task.id.clone(),
                    move |record| record.execution_ref = Some(execution_ref),
                )
                .await
                {
                    // The Harness was started, but its identity now exists only in memory. If
                    // this process exits before the end-of-handling event is saved, a restart
                    // cannot prove the group: the record stays without an `execution_ref`, the
                    // Slot stays occupied, and recovery reports it as uncertain rather than
                    // inventing a Finish or a cancellation answer.
                    tracing::warn!(
                        task = %task.id,
                        %error,
                        "execution reference was not saved; process identity is unproven after a restart"
                    );
                }
            }
            Err(error) => {
                // Registration already happened, so the claim stands; this local start
                // failure is reported as the end of handling through the ordinary Finish
                // path, never as a fabricated success/failure verdict.
                tracing::warn!(
                    task = %task.id,
                    kind = kind.as_str(),
                    %error,
                    "adapter submission failed after registration; converging handling"
                );
                self.record_start_failure(&task.id, error.to_string()).await;
            }
        }
    }

    /// Persist a post-registration start failure and drop any seeded Activity.
    ///
    /// The local observation is kept for diagnosis and the Task converges through the
    /// ordinary Finish path. No Harness received the startup prompt, so no Activity or
    /// archive is uploaded, and the Slot is released once observing the group gone or the
    /// Finish acknowledgement lands.
    async fn record_start_failure(&self, task_id: &TaskId, message: String) {
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            record.submit_error = Some(message);
            record.mark_finish_pending_at(crate::now_ms());
            record.group_observed_gone = true;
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

    /// The lowest free Slot and the exact adapters advertised by the configuration that
    /// selected it, from one configuration read and one store read. `None` means no Slot is
    /// free or no Executor is configured.
    fn select_slot(&self) -> Option<(SlotId, AdapterSnapshot)> {
        let state = self.state();
        let occupied = self.store.occupied_slots();
        let slot_id = state
            .config
            .slot_ids()
            .into_iter()
            .find(|slot_id| !occupied.contains(slot_id))?;
        // A claim is only selected while an Executor is configured; the snapshot is the map
        // `worker.hello` advertised for this configuration.
        state.config.resolve_kind(None)?;
        Some((slot_id, AdapterSnapshot::new(state.adapters.clone())))
    }
}
