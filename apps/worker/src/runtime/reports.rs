//! Background reconciliation: Progress polls, Result polls, Activity uploads, and the
//! exit-driven Finish. Each report is independent, waits for a live connection token, never
//! writes a Harness-owned file, and never invents a terminal verdict.

use std::sync::{Arc, PoisonError};

use myrlet_protocol::activity::{ActivityUploadRequest, RunRecord, Usage};
use myrlet_protocol::inventory::ExecutorKind;
use myrlet_worker::activity::tail::ActivityCheckpoint;

use myrlet_protocol::{CancelState, TaskId};
use myrlet_worker::activity::RunFacts;
use myrlet_worker::process_group::Probe;
use myrlet_worker::LocalTaskRecord;
use tokio::task::JoinHandle;

use super::activity::ActivityTracker;
use super::progress::ProgressOutcome;
use super::{RuntimeCore, RuntimeError, PROGRESS_FALLBACK_POLL, REPORT_POLL};
use crate::reporting::ReportError;
use crate::wss::HubSink;

impl RuntimeCore {
    /// Spawn the exit handler, the report poller, and the Slot-reuse probe.
    pub(super) fn spawn_reports(
        self: Arc<Self>,
    ) -> (JoinHandle<()>, JoinHandle<()>, JoinHandle<()>) {
        let exit = tokio::spawn({
            let core = Arc::clone(&self);
            async move { core.run_exit_handler().await }
        });
        let poller = tokio::spawn({
            let core = Arc::clone(&self);
            async move { core.run_report_loop().await }
        });
        let probe = tokio::spawn({
            let core = Arc::clone(&self);
            async move { core.run_slot_probe().await }
        });
        (exit, poller, probe)
    }

    /// Re-send unacknowledged cancel reports and reconcile every retained Task.
    pub(super) async fn flush_pending(&self, sink: &mut HubSink) -> Result<(), RuntimeError> {
        if self.connection_id().is_none() {
            return Ok(());
        }
        for record in self.store.load_all() {
            if let Some((state, reason)) = record.cancel_report.clone() {
                if !record.cancel_acked {
                    self.send_cancelled(sink, &record.task_id, state, reason)
                        .await?;
                }
            }
            self.reconcile(&record.task_id).await;
        }
        Ok(())
    }

    /// Record end of handling, then relay the final Activity, Progress, Finish, and Result.
    async fn run_exit_handler(self: Arc<Self>) {
        let receiver = self
            .on_exit_rx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut receiver) = receiver else {
            return;
        };
        while let Some(ended) = receiver.recv().await {
            if let Err(error) = self.store.update(&ended.task_id, |record| {
                record.execution_ref = Some(ended.execution_ref.clone());
                record.finish_pending = true;
                record.group_observed_gone = true;
            }) {
                tracing::warn!(task = %ended.task_id, %error, "end of handling was not saved");
            }
            self.reconcile(&ended.task_id).await;
        }
    }

    /// Poll every retained Task for changed Result and new Activity, and reconcile Progress
    /// on the low-frequency fallback tick (a missed notification recovers from the file).
    async fn run_report_loop(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(REPORT_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut progress_ticker = tokio::time::interval(PROGRESS_FALLBACK_POLL);
        progress_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first interval tick is immediate; keep Progress on its own slower cadence.
        progress_ticker.tick().await;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if self.connection_id().is_none() {
                        continue;
                    }
                    for record in self.store.load_all() {
                        self.reconcile_reports(&record.task_id).await;
                    }
                }
                _ = progress_ticker.tick() => {
                    if self.connection_id().is_none() {
                        continue;
                    }
                    // One read per Task per tick inside reconciliation: a durable intent
                    // replays, a changed file sends, and an unchanged one writes nothing.
                    for record in self.store.load_all() {
                        match self.reconcile_progress(&record.task_id).await {
                            ProgressOutcome::Storage(error) => tracing::warn!(
                                task = %record.task_id,
                                %error,
                                "progress was not sent because its intent could not be saved"
                            ),
                            ProgressOutcome::ConfirmedUnsaved(error) => tracing::warn!(
                                task = %record.task_id,
                                %error,
                                "confirmed progress ack was not saved; it will replay"
                            ),
                            ProgressOutcome::StampExhausted => tracing::warn!(
                                task = %record.task_id,
                                "progress was not sent because its stamp cannot advance"
                            ),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    /// Free a Slot whose group is now observed gone (e.g. an operator killed it by hand) and
    /// settle a cancel that could not prove termination when it was first answered.
    async fn run_slot_probe(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(REPORT_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            for record in self.store.load_all() {
                let Some(execution_ref) = record.execution_ref.as_ref() else {
                    continue;
                };
                if record.group_observed_gone {
                    continue;
                }
                if super::recovery::probe(execution_ref.as_str()) != Probe::Gone {
                    continue;
                }
                let settled = self
                    .store
                    .update(&record.task_id, |record| {
                        record.group_observed_gone = true;
                        // Handling has ended whether or not anyone asked for it: an operator
                        // killed the group by hand and no exit handler will ever report it.
                        record.finish_pending = true;
                        if matches!(record.cancel_report, Some((state, _)) if state != CancelState::Confirmed)
                        {
                            let reason = record.cancel_report.as_ref().and_then(|(_, r)| r.clone());
                            record.cancel_report = Some((CancelState::Confirmed, reason));
                        }
                    })
                    .unwrap_or_else(|error| {
                        tracing::warn!(task = %record.task_id, %error, "observed-gone state was not saved");
                        None
                    });
                if settled.is_some() {
                    self.mark_ended(&record.task_id);
                }
            }
        }
    }

    /// Serialize all reconciliation of one Task behind its own lock, so the poll loop, the
    /// exit handler, the reconnect flush, and a manual command never overlap for one Task.
    async fn reconcile(&self, task_id: &TaskId) {
        let lock = self.reconciliation_lock(task_id);
        let _guard = lock.lock().await;
        let Some(connection_id) = self.connection_id() else {
            return;
        };
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        // Activity and Result converge before Finish, so the final flush is never late.
        // Progress runs last on this finish path so a slow Progress write can never delay the
        // Finish (or Result); the Hub still accepts Progress after `finished`/`cancelled`, and
        // an unacknowledged snapshot keeps replaying from its durable intent on later polls.
        self.upload_activity(&record, &connection_id).await;
        if record.finish_pending && !record.finish_acked {
            self.post_finish_if_pending(task_id, &connection_id).await;
        }
        self.sync_result(&record, &connection_id).await;
        match self.reconcile_progress_locked(task_id).await {
            ProgressOutcome::Storage(error) => {
                tracing::warn!(task = %task_id, %error, "progress intent was not saved; nothing sent")
            }
            ProgressOutcome::ConfirmedUnsaved(error) => {
                tracing::warn!(task = %task_id, %error, "confirmed progress ack was not saved")
            }
            ProgressOutcome::StampExhausted => {
                tracing::warn!(task = %task_id, "progress stamp cannot advance; nothing sent")
            }
            _ => {}
        }
    }

    /// Reconcile Result and Activity only; Progress has its own low-frequency fallback.
    async fn reconcile_reports(&self, task_id: &TaskId) {
        let lock = self.reconciliation_lock(task_id);
        let _guard = lock.lock().await;
        let Some(connection_id) = self.connection_id() else {
            return;
        };
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        self.upload_activity(&record, &connection_id).await;
        if record.finish_pending && !record.finish_acked {
            self.post_finish_if_pending(task_id, &connection_id).await;
        }
        self.sync_result(&record, &connection_id).await;
    }

    pub(super) fn reconciliation_lock(&self, task_id: &TaskId) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .reconciliation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            locks
                .entry(task_id.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    async fn post_finish_if_pending(&self, task_id: &TaskId, connection_id: &str) {
        match self.reporter.post_finish(connection_id, task_id).await {
            Ok(Some(_)) => {
                if let Err(error) = self
                    .store
                    .update(task_id, |record| record.finish_acked = true)
                {
                    tracing::warn!(task = %task_id, %error, "acknowledged Finish was not saved");
                }
                self.release_finished_adapter(task_id);
            }
            Ok(None) => {}
            Err(ReportError::StaleWrite(_)) => self.stale_write(connection_id),
            Err(error) => {
                // Finish is idempotent. Keep it pending for the next poll without tearing
                // down a live control socket (it may be carrying the cancellation ACK).
                tracing::debug!(%task_id, %error, "finish deferred until the next poll");
            }
        }
    }

    /// Upload the run record plus any newly parsed or still-pending Activity items.
    async fn upload_activity(&self, record: &LocalTaskRecord, connection_id: &str) {
        let prepared = {
            let mut trackers = self.activity.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(tracker) = trackers.get_mut(&record.task_id) else {
                return;
            };
            tracker.refresh(record.finish_pending);
            let (items, summary, checkpoint) = tracker.take();
            Prepared {
                request: ActivityUploadRequest {
                    run: self.run_record(record, tracker.facts()),
                    items,
                    harness_summary: summary,
                },
                checkpoint,
            }
        };
        if prepared.request.items.is_empty()
            && prepared.request.run.is_none()
            && prepared.request.harness_summary.is_none()
        {
            return;
        }
        match self
            .reporter
            .post_activity(connection_id, &record.task_id, &prepared.request)
            .await
        {
            Ok(_) => {
                self.activity
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_mut(&record.task_id)
                    .map(ActivityTracker::acknowledged);
                if let Err(error) = self.store.update(&record.task_id, |record| {
                    record.activity = prepared.checkpoint;
                }) {
                    tracing::warn!(task = %record.task_id, %error, "accepted Activity checkpoint was not saved");
                }
            }
            Err(error) => self.on_write_error(&record.task_id, connection_id, &error, "activity"),
        }
    }

    /// The Task's one run record, for a Harness Executor.
    fn run_record(&self, record: &LocalTaskRecord, facts: &RunFacts) -> Option<RunRecord> {
        if !matches!(
            record.executor_kind,
            ExecutorKind::Claude | ExecutorKind::Codex | ExecutorKind::Pi
        ) {
            return None;
        }
        let started_at_ms = self
            .started_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&record.task_id)
            .copied();
        Some(RunRecord {
            executor_kind: record.executor_kind,
            model: facts.model.clone(),
            session_id: facts.session_id.clone(),
            started_at_ms,
            ended_at_ms: record.finish_pending.then(crate::now_ms),
            usage: Some(Usage {
                input_tokens: facts.usage.input_tokens,
                output_tokens: facts.usage.output_tokens,
                cache_read_tokens: facts.usage.cache_read_tokens,
                cache_write_tokens: facts.usage.cache_write_tokens,
                reasoning_tokens: facts.usage.reasoning_tokens,
            }),
        })
    }

    /// Log a non-fatal write failure and reconnect on a superseded or ambiguous token.
    fn on_write_error(
        &self,
        task_id: &TaskId,
        connection_id: &str,
        error: &ReportError,
        action: &str,
    ) {
        if matches!(error, ReportError::StaleWrite(_)) || error.is_retryable() {
            self.stale_write(connection_id);
        }
        tracing::debug!(
            task = %task_id,
            %error,
            action,
            "report deferred until the next poll or reconnect"
        );
    }
}

/// One prepared Activity upload and the offset it will acknowledge.
struct Prepared {
    request: ActivityUploadRequest,
    checkpoint: ActivityCheckpoint,
}
