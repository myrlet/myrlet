//! Background reconciliation: Progress polls, Result polls, Activity uploads, and the
//! exit-driven Finish. Each report is independent, waits for a live connection token, never
//! writes a Harness-owned file, and never invents a terminal verdict.
//!
//! Per-Task state is reached through the registry: the Activity tracker lives
//! in the Task's own entry, and only that Task's reconciliation lock is taken.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use execution::LocalTaskRecord;
use execution::Probe;
use futures::{stream, StreamExt};
use protocol::TaskId;

use super::activity::ActivityDisposition;
use super::blocking;
use super::registry::TaskEntry;
use super::{RuntimeCore, PROGRESS_FALLBACK_POLL, REPORT_POLL};
use worker_sdk::reporting::ReportError;

impl RuntimeCore {
    /// Record end of handling, then relay the final Activity, Progress, Finish, and Result.
    pub(super) async fn run_exit_handler(self: Arc<Self>) {
        let receiver = self
            .on_exit_rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(mut receiver) = receiver else {
            return;
        };
        while let Some(ended) = receiver.recv().await {
            let entry = self.registry.entry(&ended.task_id);
            let admission = entry.admission.lock().await;
            if let Err(error) =
                blocking::update_record(Arc::clone(&self.store), ended.task_id.clone(), {
                    let execution_ref = ended.execution_ref.clone();
                    move |record| {
                        record.execution_ref = Some(execution_ref);
                        record.mark_finish_pending_at(crate::now_ms());
                        record.group_observed_gone = true;
                    }
                })
                .await
            {
                tracing::warn!(task = %ended.task_id, %error, "end of handling was not saved");
            }
            drop(admission);
            self.reconcile(&ended.task_id).await;
        }
    }

    /// A bounded pass over live and unsettled Tasks, independent of WSS.
    pub(super) async fn run_report_loop(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(REPORT_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut progress_ticker = tokio::time::interval(PROGRESS_FALLBACK_POLL);
        progress_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first interval tick is immediate; keep Progress on its own slower cadence.
        progress_ticker.tick().await;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if self.session.connection_id().is_none() {
                        continue;
                    }
                    let core = &self;
                    stream::iter(self.store.work_ids()).for_each_concurrent(4, |id| async move {
                        core.reconcile_with(&id,false).await;
                    }).await;
                }
                _ = progress_ticker.tick() => {
                    if self.session.connection_id().is_none() {
                        continue;
                    }
                    // One read per Task per tick inside reconciliation: a durable intent
                    // replays, a changed file sends, and an unchanged one writes nothing.
                    for task_id in self.store.work_ids() {
                        if self.store.get(&task_id).is_none_or(|r|r.finish_acked() && r.progress_pending.is_none()) {continue;}
                        let outcome = self.reconcile_progress(&task_id).await;
                        outcome.log(&task_id);
                    }
                }
            }
        }
    }

    /// Free a Slot whose group is now observed gone (e.g. an operator killed it by hand) and
    /// settle a cancel that could not prove termination when it was first answered.
    pub(super) async fn run_slot_probe(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(REPORT_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            for task_id in self.store.work_ids() {
                if self.store.pending_group_probe(&task_id).is_none() {
                    continue;
                }
                let entry = self.registry.entry(&task_id);
                let _guard = entry.reconcile.lock().await;
                let Some(execution_ref) = self.store.pending_group_probe(&task_id) else {
                    continue;
                };
                if super::recovery::probe(execution_ref.as_str()) != Probe::Gone {
                    continue;
                }
                let settled = blocking::update_record(
                    Arc::clone(&self.store),
                    task_id.clone(),
                    super::recovery::settle_observed_gone,
                )
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(task = %task_id, %error, "observed-gone state was not saved");
                    None
                });
                if settled.is_some() {
                    self.mark_ended(&task_id).await;
                }
            }
        }
    }

    /// Serialize all reconciliation of one Task behind its own lock, so the poll loop, the
    /// exit handler, and a manual command never overlap for one Task.
    async fn reconcile(&self, task_id: &TaskId) {
        self.reconcile_with(task_id, true).await;
    }

    /// The shared lock, connection, and record lookup for both reconciliation paths.
    async fn reconcile_with(&self, task_id: &TaskId, with_progress: bool) {
        // A shutdown makes no new Hub report: the drain records what it observed locally and
        // the process exits without fabricating a Finish, even if a connection token is still
        // present while the socket closes.
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        let Some(connection_id) = self.session.connection_id() else {
            return;
        };
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        // Keep Finish locally pending through both final file observations. If we
        // stop after Hub acceptance, an idempotent replay completes the pass.
        if record.settled() {
            return;
        }
        let finish = record.finish_pending();
        let activity = async {
            // The last bounded window may take multiple uploads. Unavailable
            // telemetry never holds Finish indefinitely or delays Result.
            for _ in 0..if finish { 4 } else { 1 } {
                if self.upload_activity(&entry, &record, &connection_id).await {
                    break;
                }
            }
        };
        let files = async {
            if !record.finish_acked() || record.result_pending.is_some() {
                self.sync_result(&record, &connection_id).await;
            }
            if with_progress || finish || record.progress_pending.is_some() {
                self.reconcile_progress_locked(task_id).await.log(task_id);
            }
        };
        let handling = async {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), activity).await;
            if !finish {
                return false;
            }
            entry.drop_activity();
            match self.reporter.post_finish(&connection_id, task_id).await {
                Ok(_) => true,
                Err(ReportError::StaleWrite(_)) => {
                    self.stale_write(&connection_id);
                    false
                }
                Err(error) => {
                    tracing::debug!(%task_id,%error,"Finish deferred");
                    false
                }
            }
        };
        let (acknowledged, ()) = tokio::join!(handling, files);
        if acknowledged {
            if let Err(error) =
                blocking::update_record(self.store.clone(), task_id.clone(), |record| {
                    record.mark_finish_acked();
                    record.terminal_at_ms.get_or_insert_with(crate::now_ms);
                })
                .await
            {
                tracing::warn!(%task_id,%error,"Finish acknowledgement was not saved");
            }
        }
        self.sync_deliverables(&record, &connection_id).await;
    }

    /// One bounded best-effort attempt. Never replay gaps.
    async fn upload_activity(
        &self,
        entry: &Arc<TaskEntry>,
        record: &LocalTaskRecord,
        connection_id: &str,
    ) -> bool {
        let upload = entry
            .with_activity(|tracker| {
                tracker.refresh(record.finish_pending());
                if tracker.is_drained() {
                    return None;
                }
                let run = tracker.run_record(record);
                tracker.take_batch(Some(run), MAX_ACTIVITY_REQUEST_BYTES)
            })
            .flatten();
        let Some(upload) = upload else {
            return entry.activity_drained();
        };
        let call = self
            .reporter
            .post_activity(connection_id, &record.task_id, &upload.request);
        let disposition = match tokio::time::timeout(std::time::Duration::from_secs(2), call).await
        {
            Ok(Ok(_)) => ActivityDisposition::Accepted,
            failed => {
                if matches!(failed, Ok(Err(ReportError::StaleWrite(_)))) {
                    self.stale_write(connection_id);
                }
                tracing::debug!(task=%record.task_id,"dropping unavailable Activity batch");
                ActivityDisposition::Rejected
            }
        };
        if let Some(checkpoint) = upload.checkpoint {
            if let Err(error) = blocking::update_record(
                Arc::clone(&self.store),
                record.task_id.clone(),
                move |record| record.activity = checkpoint,
            )
            .await
            {
                tracing::warn!(
                    task = %record.task_id,
                    %error,
                    ?disposition,
                    "Activity checkpoint was not saved"
                );
                return false;
            }
        }
        entry.with_activity(|tracker| {
            tracker.settle(
                disposition,
                upload.covered,
                upload.request.run,
                record.finish_pending(),
            )
        });
        entry.activity_drained()
    }
}

/// Conservative per-request Activity budget, below the shared Hub request-body bound.
const MAX_ACTIVITY_REQUEST_BYTES: usize = protocol::MAX_REQUEST_BODY_BYTES - 16 * 1024;
