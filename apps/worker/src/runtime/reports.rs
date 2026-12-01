//! Background reconciliation: Progress polls, Result polls, Activity uploads, and the
//! exit-driven Finish. Each report is independent, waits for a live connection token, never
//! writes a Harness-owned file, and never invents a terminal verdict.
//!
//! Per-Task state is reached through the registry: the Activity tracker and start stamp live
//! in the Task's own entry, and only that Task's reconciliation lock is taken.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use myrlet_protocol::activity::ActivityUploadRequest;
use myrlet_worker::activity::tail::ActivityCheckpoint;

use myrlet_protocol::{CancelState, TaskId};
use myrlet_worker::process_group::Probe;
use myrlet_worker::LocalTaskRecord;
use tokio::task::JoinHandle;

use super::blocking;
use super::progress::ProgressOutcome;
use super::registry::TaskEntry;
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(mut receiver) = receiver else {
            return;
        };
        while let Some(ended) = receiver.recv().await {
            if let Err(error) =
                blocking::update_record(Arc::clone(&self.store), ended.task_id.clone(), {
                    let execution_ref = ended.execution_ref.clone();
                    move |record| {
                        record.execution_ref = Some(execution_ref);
                        record.finish_pending = true;
                        record.group_observed_gone = true;
                    }
                })
                .await
            {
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
                let Some(_) = record.execution_ref.as_ref() else {
                    continue;
                };
                if record.group_observed_gone {
                    continue;
                }
                let entry = self.registry.entry(&record.task_id);
                let _guard = entry.reconcile.lock().await;
                let Some(record) = self.store.get(&record.task_id) else {
                    continue;
                };
                if record.group_observed_gone {
                    continue;
                }
                let Some(execution_ref) = record.execution_ref.as_ref() else {
                    continue;
                };
                if super::recovery::probe(execution_ref.as_str()) != Probe::Gone {
                    continue;
                }
                let settled = blocking::update_record(
                    Arc::clone(&self.store),
                    record.task_id.clone(),
                    |record| {
                        record.group_observed_gone = true;
                        // Handling has ended whether or not anyone asked for it: an operator
                        // killed the group by hand and no exit handler will ever report it.
                        record.finish_pending = true;
                        if matches!(record.cancel_report, Some((state, _)) if state != CancelState::Confirmed)
                        {
                            let reason = record.cancel_report.as_ref().and_then(|(_, r)| r.clone());
                            record.cancel_report = Some((CancelState::Confirmed, reason));
                        }
                    },
                )
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(task = %record.task_id, %error, "observed-gone state was not saved");
                    None
                });
                if settled.is_some() {
                    self.mark_ended(&record.task_id).await;
                }
            }
        }
    }

    /// Serialize all reconciliation of one Task behind its own lock, so the poll loop, the
    /// exit handler, the reconnect flush, and a manual command never overlap for one Task.
    async fn reconcile(&self, task_id: &TaskId) {
        // A shutdown makes no new Hub report: the drain records what it observed locally and
        // the process exits without fabricating a Finish, even if a connection token is still
        // present while the socket closes.
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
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
        let activity_ready = self.upload_activity(&entry, &record, &connection_id).await;
        if record.finish_pending && !record.finish_acked && activity_ready {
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
        self.release_start_if_settled(&entry, task_id);
    }

    /// Reconcile Result and Activity only; Progress has its own low-frequency fallback.
    async fn reconcile_reports(&self, task_id: &TaskId) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        let Some(connection_id) = self.connection_id() else {
            return;
        };
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        let activity_ready = self.upload_activity(&entry, &record, &connection_id).await;
        if record.finish_pending && !record.finish_acked && activity_ready {
            self.post_finish_if_pending(task_id, &connection_id).await;
        }
        self.sync_result(&record, &connection_id).await;
        self.release_start_if_settled(&entry, task_id);
    }

    /// Release the Harness start stamp once the final Activity/run-record upload has converged
    /// and the Finish is acknowledged. Checking this on every reconciliation (not only right
    /// after the Finish ack) covers the case where the ack landed on a poll whose final
    /// Activity upload had not yet converged: the stamp is then released on the later poll
    /// that drains it. This is what makes a normally completed Task pruneable in-process.
    fn release_start_if_settled(&self, entry: &Arc<TaskEntry>, task_id: &TaskId) {
        if entry.started_at().is_some()
            && entry.activity_drained()
            && self
                .store
                .get(task_id)
                .is_some_and(|record| record.finish_acked)
        {
            entry.release_started_at();
        }
    }

    async fn post_finish_if_pending(&self, task_id: &TaskId, connection_id: &str) {
        match self.reporter.post_finish(connection_id, task_id).await {
            Ok(Some(_)) => {
                if let Err(error) =
                    blocking::update_record(Arc::clone(&self.store), task_id.clone(), |record| {
                        record.finish_acked = true;
                        if record.terminal_at_ms.is_none() {
                            record.terminal_at_ms = Some(crate::now_ms());
                        }
                    })
                    .await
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

    /// Upload the run record plus an ordered, size-bounded prefix of the pending Activity
    /// items. Successive polls drain the rest; the durable checkpoint advances only once the
    /// queue is fully drained, so a partially drained backlog re-parses from the last
    /// accepted offset after a restart and re-upserts those `seq`s idempotently.
    async fn upload_activity(
        &self,
        entry: &Arc<TaskEntry>,
        record: &LocalTaskRecord,
        connection_id: &str,
    ) -> bool {
        let started_at_ms = entry.started_at();
        let prepared = entry
            .with_activity(|tracker| {
                tracker.refresh(record.finish_pending);
                if tracker.is_drained() {
                    return None;
                }
                let run = tracker.run_record(record, started_at_ms);
                let upload = tracker.take_batch(run.as_ref(), MAX_ACTIVITY_REQUEST_BYTES)?;
                Some(Prepared {
                    request: ActivityUploadRequest {
                        run,
                        items: upload.items,
                        harness_summary: tracker.summary(),
                    },
                    acknowledged: upload.acknowledged,
                    checkpoint: upload.drained.then_some(upload.checkpoint),
                    final_payload: record.finish_pending,
                })
            })
            .flatten();
        let Some(prepared) = prepared else {
            return entry.activity_drained();
        };
        if prepared.request.items.is_empty()
            && prepared.request.run.is_none()
            && prepared.request.harness_summary.is_none()
        {
            return entry.activity_drained();
        }
        match self
            .reporter
            .post_activity(connection_id, &record.task_id, &prepared.request)
            .await
        {
            Ok(_) => {
                // The checkpoint becomes durable only for the final batch that empties the
                // queue. An earlier partial batch keeps the last accepted offset; a restart
                // then re-parses and re-upserts already-uploaded `seq`s idempotently.
                if let Some(checkpoint) = prepared.checkpoint {
                    if let Err(error) = blocking::update_record(
                        Arc::clone(&self.store),
                        record.task_id.clone(),
                        move |record| record.activity = checkpoint,
                    )
                    .await
                    {
                        tracing::warn!(task = %record.task_id, %error, "accepted Activity checkpoint was not saved");
                        return false;
                    }
                }
                entry.with_activity(|tracker| {
                    TaskEntry::acknowledge_activity(
                        tracker,
                        prepared.acknowledged,
                        prepared.final_payload,
                    )
                });
                entry.activity_drained()
            }
            Err(error) => {
                self.on_write_error(&record.task_id, connection_id, &error, "activity");
                false
            }
        }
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

/// One prepared Activity upload: an ordered prefix, the checkpoint to persist only once that
/// prefix drains the queue, and whether this is the finalized payload.
struct Prepared {
    request: ActivityUploadRequest,
    acknowledged: usize,
    checkpoint: Option<ActivityCheckpoint>,
    final_payload: bool,
}

/// Conservative per-request Activity budget, below the Hub's fixed 2 MiB request-body bound.
const MAX_ACTIVITY_REQUEST_BYTES: usize = 2 * 1024 * 1024 - 16 * 1024;
