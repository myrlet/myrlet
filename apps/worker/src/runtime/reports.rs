//! Background reconciliation: Progress polls, Result polls, Activity uploads, and the
//! exit-driven Finish. Each report is independent, waits for a live connection token, never
//! writes a Harness-owned file, and never invents a terminal verdict.
//!
//! Per-Task state is reached through the registry: the Activity tracker and start stamp live
//! in the Task's own entry, and only that Task's reconciliation lock is taken.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use myrlet_protocol::TaskId;
use myrlet_worker::LocalTaskRecord;
use myrlet_worker::Probe;
use tokio::task::JoinHandle;
use tokio::time::Interval;

use super::blocking;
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
    ///
    /// Each per-Task reconcile is driven through the shared heartbeat helper, so a large
    /// reconnect backlog or one slow upload no longer lets the Hub lease expire mid-flush.
    pub(super) async fn flush_pending(
        &self,
        sink: &mut HubSink,
        ticker: &mut Interval,
    ) -> Result<(), RuntimeError> {
        if self.session.connection_id().is_none() {
            return Ok(());
        }
        for record in self.store.load_all() {
            if let Some(cancel) = &record.cancel {
                if !cancel.acked {
                    self.send_cancelled(sink, &record.task_id, cancel.state, cancel.reason.clone())
                        .await?;
                }
            }
            self.heartbeat_while(ticker, sink, self.reconcile(&record.task_id))
                .await?;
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
                        record.mark_finish_pending_at(crate::now_ms());
                        record.group_observed_gone = true;
                        // Handling ended, so no interactive wait remains to expire.
                        record.interactive_wait_deadline_ms = None;
                    }
                })
                .await
            {
                tracing::warn!(task = %ended.task_id, %error, "end of handling was not saved");
            }
            self.reconcile(&ended.task_id).await;
        }
    }

    /// Poll every retained Task, including a settled record still kept for the archive
    /// lifecycle, for changed Result and new Activity, and reconcile Progress on the
    /// low-frequency fallback tick (a missed notification recovers from the file).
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
                    if self.session.connection_id().is_none() {
                        continue;
                    }
                    // A Finish ACK settles delivery, not future local file observations,
                    // so settled records stay in the poll set; an unchanged file is a no-op.
                    for task_id in self.store.task_ids() {
                        self.reconcile_reports(&task_id).await;
                    }
                }
                _ = progress_ticker.tick() => {
                    if self.session.connection_id().is_none() {
                        continue;
                    }
                    // One read per Task per tick inside reconciliation: a durable intent
                    // replays, a changed file sends, and an unchanged one writes nothing.
                    for task_id in self.store.task_ids() {
                        let outcome = self.reconcile_progress(&task_id).await;
                        outcome.log(&task_id);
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
            for task_id in self.store.task_ids() {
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
        let Some(connection_id) = self.session.connection_id() else {
            return;
        };
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        // Ordering guarantee: Finish reports that local handling ended; it is not a barrier
        // for the independent Result sync (`harness-integration.md`: Result sync is
        // independent of Progress and Finish). The cases are deliberate:
        // - an explicit `done` only requests Result reconciliation and never authorizes Finish;
        // - an observed exit posts Finish here, and the final Result attempt below may land
        //   after it, with its durable intent replaying on a later poll or after a restart;
        // - a missing/empty Result clears the Hub copy and an unreadable file is retried,
        //   and neither blocks Finish;
        // - a transient Result upload failure keeps its intent, so Finish still proceeds.
        // Making Result delivery a prerequisite for Finish would be a contract change.
        // Progress runs last on this finish path so a slow Progress write can never delay the
        // Finish (or Result); the Hub still accepts Progress after `finished`/`cancelled`, and
        // an unacknowledged snapshot keeps replaying from its durable intent on later polls.
        let activity_ready = self.upload_activity(&entry, &record, &connection_id).await;
        if record.finish_pending() && !record.finish_acked() && activity_ready {
            self.post_finish_if_pending(task_id, &connection_id).await;
        }
        self.sync_result(&record, &connection_id).await;
        self.sync_deliverables(&record, &connection_id).await;
        self.sync_archive(&entry, &record, &connection_id).await;
        let outcome = self.reconcile_progress_locked(task_id).await;
        outcome.log(task_id);
        self.release_start_if_settled(&entry, task_id);
    }

    /// Reconcile Result and Activity only; Progress has its own low-frequency fallback.
    async fn reconcile_reports(&self, task_id: &TaskId) {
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
        let activity_ready = self.upload_activity(&entry, &record, &connection_id).await;
        if record.finish_pending() && !record.finish_acked() && activity_ready {
            self.post_finish_if_pending(task_id, &connection_id).await;
        }
        self.sync_result(&record, &connection_id).await;
        self.sync_deliverables(&record, &connection_id).await;
        self.sync_archive(&entry, &record, &connection_id).await;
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
                .is_some_and(|record| record.finish_acked())
        {
            entry.release_started_at();
        }
    }

    async fn post_finish_if_pending(&self, task_id: &TaskId, connection_id: &str) {
        match self.reporter.post_finish(connection_id, task_id).await {
            Ok(Some(_)) => {
                if let Err(error) =
                    blocking::update_record(Arc::clone(&self.store), task_id.clone(), |record| {
                        record.mark_finish_acked();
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
        if upload.request.items.is_empty()
            && upload.request.run.is_none()
            && upload.request.summary.is_none()
        {
            return entry.activity_drained();
        }
        // A Session this execution started fresh is admitted only once its ID is observed in
        // the Harness output, and it must be recorded locally *before* that ID reaches the Hub
        // in the run record. A restored Session was already recorded before launch.
        if let Some(session_id) = upload
            .request
            .run
            .as_ref()
            .and_then(|run| run.session_id.clone())
        {
            let known = record.native_session_id.as_deref() == Some(session_id.as_str());
            if !known {
                let persisted = session_id.clone();
                if let Err(error) = blocking::update_record(
                    Arc::clone(&self.store),
                    record.task_id.clone(),
                    move |record| record.native_session_id = Some(persisted),
                )
                .await
                {
                    tracing::warn!(
                        task = %record.task_id,
                        %error,
                        "observed Session ID was not recorded; deferring its run record"
                    );
                    return false;
                }
            }
        }
        match self
            .reporter
            .post_activity(connection_id, &record.task_id, &upload.request)
            .await
        {
            Ok(_) => {
                // The checkpoint becomes durable only for the final batch that empties the
                // queue. An earlier partial batch keeps the last accepted offset; a restart
                // then re-parses and re-upserts already-uploaded `seq`s idempotently.
                if let Some(checkpoint) = upload.checkpoint {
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
                    tracker.acknowledged(upload.acknowledged, record.finish_pending())
                });
                entry.activity_drained()
            }
            Err(error) => {
                if matches!(
                    self.on_write_error(&record.task_id, connection_id, &error, "activity"),
                    WriteErrorDisposition::Discard
                ) {
                    // The Hub will never accept this payload (a non-retryable 4xx). Drop the
                    // batch exactly as an accepted one would be dropped, so the tracker can
                    // drain and Finish is never blocked forever; the omission stays visible at
                    // warn level. Persist a drained checkpoint so a restart does not replay the
                    // same permanently rejected events.
                    if let Some(checkpoint) = upload.checkpoint {
                        if let Err(error) = blocking::update_record(
                            Arc::clone(&self.store),
                            record.task_id.clone(),
                            move |record| record.activity = checkpoint,
                        )
                        .await
                        {
                            tracing::warn!(task = %record.task_id, %error, "rejected Activity checkpoint was not saved");
                            return false;
                        }
                    }
                    entry.with_activity(|tracker| {
                        tracker.acknowledged(upload.acknowledged, record.finish_pending())
                    });
                    return entry.activity_drained();
                }
                false
            }
        }
    }

    /// Classify a non-fatal write failure: only a superseded token drops the live session.
    /// Retryable failures keep the durable intent or in-memory queue for the next poll, and a
    /// permanent 4xx rejection of an Activity batch is reported at warn level so the caller
    /// can discard it instead of blocking Finish forever.
    fn on_write_error(
        &self,
        task_id: &TaskId,
        connection_id: &str,
        error: &ReportError,
        action: &str,
    ) -> WriteErrorDisposition {
        if matches!(error, ReportError::StaleWrite(_)) {
            self.stale_write(connection_id);
            tracing::debug!(
                task = %task_id,
                %error,
                action,
                "report deferred until reconnect with the current token"
            );
            return WriteErrorDisposition::Retry;
        }
        if matches!(
            error,
            ReportError::Response { status, .. }
                if (400..500).contains(status) && *status != 408 && *status != 429
        ) {
            tracing::warn!(
                task = %task_id,
                %error,
                action,
                "the Hub permanently rejected this report; the batch is discarded so Finish is not blocked"
            );
            return WriteErrorDisposition::Discard;
        }
        tracing::debug!(
            task = %task_id,
            %error,
            action,
            "report deferred until the next poll"
        );
        WriteErrorDisposition::Retry
    }
}

/// What a failed Hub write means for the retained intent or queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteErrorDisposition {
    /// Keep the intent/queue and retry on the next poll.
    Retry,
    /// The Hub permanently rejected this payload; retrying it cannot succeed.
    Discard,
}

/// Conservative per-request Activity budget, below the shared Hub request-body bound.
const MAX_ACTIVITY_REQUEST_BYTES: usize = myrlet_protocol::MAX_REQUEST_BODY_BYTES - 16 * 1024;
