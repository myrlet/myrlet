//! Background reconciliation: Progress polls, Result polls, Activity uploads, and the
//! ordered lifecycle drain that ends with Finish. Each report is independent, waits for a
//! live connection token, and never writes a Harness-owned file.
//!
//! **Ordering boundary.** The serialized driver checkpoints each lifecycle transition
//! locally (`lifecycle.rs`) and only then acknowledges it. This module submits those
//! already-durable reports in order: the head of the queue only, one receipt at a time, so
//! the Hub can never observe a gap, a stale sequence, or a Finish before its Round settles.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use execution::{LocalTaskRecord, Probe};
use futures::{stream, StreamExt};
use protocol::{LifecycleEvent, RoundEndReason, TaskId};

use super::activity::ActivityDisposition;
use super::blocking;
use super::lifecycle::Flush;
use super::registry::TaskEntry;
use super::{RuntimeCore, PROGRESS_FALLBACK_POLL, REPORT_POLL};
use worker_sdk::reporting::ReportError;

/// How long finalization waits for a live driver to checkpoint its last observation. It sits
/// just above the driver's own persistence bound; a driver that cannot finish still yields to
/// the proven group disappearance instead of holding the Slot indefinitely.
const DRIVER_DRAIN_BOUND: std::time::Duration = std::time::Duration::from_secs(6);

impl RuntimeCore {
    /// Record end of handling, settle the open Round, and report Finish.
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
                        record.group_observed_gone = true;
                    }
                })
                .await
            {
                tracing::warn!(task = %ended.task_id, %error, "end of handling was not saved");
            }
            drop(admission);
            // The process group is proven gone: settle any Round the driver never settled,
            // then Finish. Both are durable before a single byte leaves the Worker.
            // `conclude_handling` is the one finalization boundary: it waits (bounded) for
            // the active driver's last checkpoint, then records the pending Finish, so this
            // path never closes the door on an observation the driver has not persisted.
            self.conclude_handling(&ended.task_id, ended.reason, ended.exit_success)
                .await;
            // Network and file reconciliation run on the existing bounded report loop.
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
                    // One read per live Task per tick inside reconciliation: a durable intent
                    // replays, a changed file sends, and an unchanged one writes nothing.
                    for task_id in self.store.work_ids() {
                        if self.store.get(&task_id).is_none_or(|r| {
                            r.finish_acknowledged_or_owed() || r.open_round().is_none()
                        }) {
                            continue;
                        }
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
                if entry.runner_managed() {
                    // The managed Runner still owns this execution's authoritative exit
                    // callback (reason and natural-exit status); a probe must not preempt it.
                    continue;
                }
                let Some(execution_ref) = self.store.pending_group_probe(&task_id) else {
                    continue;
                };
                if super::recovery::probe(execution_ref.as_str()) != Probe::Gone {
                    continue;
                }
                // The process group is gone, but the active driver may still be applying and
                // checkpointing its last native records. `conclude_handling` is the one
                // finalization boundary: it waits (bounded) for the driver before recording
                // the end of handling, so the same path used by the adapter exit cannot
                // settle the Round under the driver or append Finish before its final
                // Settle. The durable observed-gone flag it records also stops this probe
                // from selecting the Task again.
                self.conclude_handling(&task_id, RoundEndReason::Terminated, None)
                    .await;
            }
        }
    }

    /// Durably append the closing lifecycle reports: an explicit Settle for an open Round,
    /// or a zero-round `terminated` report when an abnormal exit happened before Round 1
    /// opened, then Finish. Both are observed facts; neither is invented when the Round
    /// already settled or the exit was an ordinary close.
    pub(super) async fn conclude_handling(
        &self,
        task_id: &TaskId,
        reason: RoundEndReason,
        exit_success: Option<bool>,
    ) {
        // A driver may still be checkpointing its final authoritative observation. Wait for
        // it (bounded) so finalization never overtakes it; no driver means immediate.
        if let Some(entry) = self.registry.get(task_id) {
            entry.await_driver_finished(DRIVER_DRAIN_BOUND).await;
        }
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        let process_result = self.process_result_text(&record);
        let observed_end_offset = std::fs::metadata(record.events_path())
            .ok()
            .map(|metadata| metadata.len());
        let reason = match (record.executor_kind, reason) {
            (protocol::ExecutorKind::Process, RoundEndReason::Terminated) => RoundEndReason::Closed,
            _ => reason,
        };
        let abnormal_zero_round = reason == RoundEndReason::Terminated
            && exit_success == Some(false)
            && record.open_round().is_none()
            && record.rounds.is_empty();
        let diagnostic =
            abnormal_zero_round.then(|| super::claims::failure_diagnostic(&record, None));
        let now = crate::now_ms();
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            // The driver has now had its bounded chance to checkpoint. Record the proven
            // end of handling here, at the single finalization boundary, so no caller can
            // mark it before the driver's last observation is durable.
            record.group_observed_gone = true;
            let zero_round = reason == RoundEndReason::Terminated
                && exit_success == Some(false)
                && record.open_round().is_none()
                && record.rounds.is_empty();
            if zero_round && record.submit_error.is_none() {
                record.submit_error = diagnostic.clone();
            }
            if record.finish_acked() {
                return;
            }
            record.mark_finish_pending_at(now);
            let open = record
                .rounds
                .iter()
                .rev()
                .find(|round| round.ended_at_ms.is_none())
                .map(|round| round.number);
            if let Some(number) = open {
                if let Some(round) = record
                    .rounds
                    .iter_mut()
                    .find(|round| round.number == number)
                {
                    round.ended_at_ms = Some(now);
                    if round.start_offset.is_some() && round.end_offset.is_none() {
                        round.end_offset = observed_end_offset;
                    }
                    if round.result_text.is_none() {
                        if let Some(text) = process_result.clone() {
                            round.result_text = Some(text);
                            round.result_pending = true;
                        }
                    }
                }
                let settle = LifecycleEvent::Settle {
                    round_number: number,
                    reason,
                };
                if !record
                    .lifecycle
                    .enqueue_before_trailing_finish(settle.clone(), now)
                {
                    record.lifecycle.enqueue(settle, now);
                }
            } else if let Some(diagnostic) = diagnostic {
                if !record.lifecycle_is_finishing() {
                    record
                        .lifecycle
                        .enqueue(LifecycleEvent::Terminated { diagnostic }, now);
                }
            }
            if !record.lifecycle_is_finishing() {
                record.lifecycle.enqueue(LifecycleEvent::Finish, now);
            }
        })
        .await
        {
            Ok(Some(record)) => {
                if let Some(entry) = self.registry.get(task_id) {
                    let boundaries = entry.activity_boundaries();
                    for round in &record.rounds {
                        if let Some(start_offset) = round.start_offset {
                            boundaries.begin(task_id.clone(), round.number, start_offset);
                            if let Some(end_offset) = round.end_offset {
                                boundaries.settle(task_id, round.number, end_offset);
                            }
                        }
                    }
                }
                if reason == RoundEndReason::Terminated
                    && exit_success == Some(false)
                    && record.rounds.is_empty()
                {
                    self.registry.entry(task_id).drop_activity();
                }
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "closing lifecycle reports were not saved");
            }
        }
    }

    /// Actual final stdout of a plain process, as Round-owned text. Harness output is not
    /// read from the Activity parser.
    fn process_result_text(&self, record: &LocalTaskRecord) -> Option<String> {
        if execution::HarnessKind::for_kind(record.executor_kind).is_some() {
            return None;
        }
        execution::process_output(&record.events_path())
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
        if record.settled() {
            return;
        }
        let ended = record.finish_pending();
        if ended && !record.finish_acknowledged_or_owed() {
            self.conclude_handling(task_id, RoundEndReason::Terminated, None)
                .await;
        }
        // Establish Round identity before sending observations that reference it.
        // Drain all currently queued transitions even for a live, reconnected Task.
        // Lifecycle reporting must not gate Activity. A failed or deferred head is left
        // for the next poll; Activity and Round facts still run.
        let lifecycle_head = async {
            // A finished Task has one drainer below. Two loops posting the same queue can
            // send Settle before Progress is read.
            if ended {
                return;
            }
            while self.store.get(task_id).is_some_and(|record| {
                record
                    .lifecycle
                    .head()
                    .is_some_and(|head| !matches!(head.event, LifecycleEvent::Finish))
            }) {
                self.publish_progress_before_settle(task_id).await;
                if !matches!(self.flush_lifecycle(task_id).await, Flush::Accepted) {
                    break;
                }
            }
        };
        let activity = async {
            // The last bounded window may take multiple uploads. Unavailable
            // telemetry never holds Finish indefinitely or delays Result.
            for _ in 0..if ended { 8 } else { 1 } {
                if self.upload_activity(&entry, &record, &connection_id).await {
                    break;
                }
            }
        };
        // The local Finish acknowledgment is persisted only after both final file observation
        // attempts. Result intent persistence happens here without a Hub upload, so a torn
        // final read is retried within its cutoff without making Finish wait on the network.
        let (files_observed, files_observed_rx) = tokio::sync::oneshot::channel();
        let files = async {
            let mut finish_ready = true;
            if !record.finish_acked() || record.result_pending.is_some() {
                finish_ready = self.sync_result(&record, &connection_id).await;
            }
            if record.open_round().is_some()
                && (with_progress || record.progress_pending().is_some())
            {
                self.reconcile_progress_locked(task_id).await.log(task_id);
            }
            let _ = files_observed.send(finish_ready);
        };
        let lifecycle = async {
            if !ended {
                return false;
            }
            // Do not persist the accepted Finish before those final observations are durable.
            // A failed final Result intent save holds only the local acknowledgment; the Hub
            // upload remains independent.
            let finish_ready = files_observed_rx.await.unwrap_or(false);
            self.drain_lifecycle(task_id, finish_ready).await
        };
        let round_facts = async {
            self.flush_round_facts(task_id, &connection_id).await;
        };
        let ((), acknowledged, (), ()) = tokio::join!(lifecycle_head, lifecycle, activity, files);
        round_facts.await;
        if acknowledged {
            if let Err(error) =
                blocking::update_record(self.store.clone(), task_id.clone(), |record| {
                    record.terminal_at_ms.get_or_insert_with(crate::now_ms);
                })
                .await
            {
                tracing::warn!(%task_id,%error,"terminal stamp was not saved");
            }
        }
        self.sync_deliverables(&record, &connection_id).await;
    }

    /// Copy finished per-Round tool metrics from Activity into the durable local Round so
    /// they travel with the Round Result/Usage report. Activity remains best-effort: an
    /// abandoned observation simply leaves the metrics unknown.
    async fn sync_round_tool_metrics(&self, task_id: &TaskId) {
        let Some(entry) = self.registry.get(task_id) else {
            return;
        };
        let metrics = entry
            .with_activity(|tracker| tracker.settled_tool_metrics())
            .unwrap_or_default();
        if metrics.is_empty() {
            return;
        }
        let now_ms = crate::now_ms();
        let result =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                for (number, raw) in metrics {
                    let Some(round) = record
                        .rounds
                        .iter_mut()
                        .find(|round| round.number == number)
                    else {
                        continue;
                    };
                    let Some(ended_at_ms) = round.ended_at_ms else {
                        continue;
                    };
                    let round_duration_ms =
                        u64::try_from(ended_at_ms.saturating_sub(round.started_at_ms)).unwrap_or(0);
                    let clamped = raw.clamp_duration_to(round_duration_ms);
                    let reported = (
                        Some(clamped.duration_ms),
                        Some(clamped.call_count),
                        Some(clamped.error_count),
                    );
                    let stored = (
                        round.tool_duration_ms,
                        round.tool_call_count,
                        round.tool_error_count,
                    );
                    if reported == stored {
                        continue;
                    }
                    round.tool_duration_ms = reported.0;
                    round.tool_call_count = reported.1;
                    round.tool_error_count = reported.2;
                    round.tool_observed_at_ms = Some(
                        round
                            .tool_observed_at_ms
                            .map_or(now_ms, |previous| now_ms.max(previous.saturating_add(1))),
                    );
                    round.tool_pending = true;
                }
            })
            .await;
        if let Err(error) = result {
            tracing::warn!(%task_id, %error, "Round tool metrics were not saved");
        }
    }

    /// Post pending Round Result text, Usage and tool metrics. A failure leaves the intent
    /// and does not affect lifecycle reporting.
    async fn flush_round_facts(&self, task_id: &TaskId, connection_id: &str) {
        self.sync_round_tool_metrics(task_id).await;
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        for round in record.rounds.clone() {
            if !round.result_pending && !round.usage_pending && !round.tool_pending {
                continue;
            }
            let observed_at_ms = round
                .tool_pending
                .then_some(round.tool_observed_at_ms)
                .flatten()
                .unwrap_or_else(|| round.ended_at_ms.unwrap_or_else(crate::now_ms));
            let report = protocol::RoundResultReport {
                observed_at_ms,
                text: round
                    .result_pending
                    .then(|| round.result_text.clone())
                    .flatten(),
                usage: round.usage_pending.then_some(round.usage).flatten(),
                tool_duration_ms: round
                    .tool_pending
                    .then_some(round.tool_duration_ms)
                    .flatten(),
                tool_call_count: round
                    .tool_pending
                    .then_some(round.tool_call_count)
                    .flatten(),
                tool_error_count: round
                    .tool_pending
                    .then_some(round.tool_error_count)
                    .flatten(),
            };
            let number = round.number;
            match self
                .reporter
                .post_round_result(Some(connection_id), task_id, number, &report)
                .await
            {
                Ok(_) => {
                    let _ = blocking::update_record(
                        self.store.clone(),
                        task_id.clone(),
                        move |record| {
                            if let Some(stored) =
                                record.rounds.iter_mut().find(|item| item.number == number)
                            {
                                if report.text.is_some() {
                                    stored.result_pending = false;
                                }
                                if report.usage.is_some() {
                                    stored.usage_pending = false;
                                }
                                if report.tool_duration_ms.is_some() {
                                    stored.tool_pending = false;
                                }
                            }
                        },
                    )
                    .await;
                }
                Err(error) => {
                    tracing::debug!(%task_id, number, %error, "round facts were not acknowledged");
                }
            }
        }
    }

    /// Submit the ordered lifecycle queue until it is drained, offline, or deferred.
    ///
    /// Returns `true` only when the queue is empty and the reported Finish was acknowledged,
    /// so the caller can release the Activity tracker. When `allow_finish` is false the
    /// queue drains through Settle but stops before Finish, so the local Finish
    /// acknowledgment waits for a final Result intent to be durably saved.
    async fn drain_lifecycle(&self, task_id: &TaskId, allow_finish: bool) -> bool {
        loop {
            let head_is_finish = self.store.get(task_id).is_some_and(|record| {
                record
                    .lifecycle
                    .head()
                    .is_some_and(|head| matches!(head.event, LifecycleEvent::Finish))
            });
            if head_is_finish && !allow_finish {
                return false;
            }
            self.publish_progress_before_settle(task_id).await;
            match self.flush_lifecycle(task_id).await {
                Flush::Drained => break,
                Flush::Accepted => continue,
                Flush::Deferred | Flush::Offline | Flush::Stale | Flush::NoTask => return false,
            }
        }
        let Some(record) = self.store.get(task_id) else {
            return false;
        };
        record.settled()
    }

    /// Post the current Round's Progress before the queued Settle.
    ///
    /// The Hub accepts Progress only while that Round is still open. The file is read here,
    /// after Begin has been acknowledged and before Settle is posted. A missing or rejected
    /// file does not delay Settle or Finish.
    async fn publish_progress_before_settle(&self, task_id: &TaskId) {
        let Some(round) = self.store.get(task_id).and_then(|record| {
            record.lifecycle.head().and_then(|head| match &head.event {
                LifecycleEvent::Settle { round_number, .. } => Some(*round_number),
                _ => None,
            })
        }) else {
            return;
        };
        self.reconcile_round_progress(task_id, round, false)
            .await
            .log(task_id);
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
        let call =
            self.reporter
                .post_activity(Some(connection_id), &record.task_id, &upload.request);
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
        if let Some(checkpoint) = upload.checkpoint.clone() {
            let path = record.task_dir.join("activity.json");
            if let Err(error) = execution::save_activity_checkpoint(&path, &checkpoint) {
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
