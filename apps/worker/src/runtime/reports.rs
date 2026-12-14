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
use super::lifecycle::{self, Flush};
use super::registry::TaskEntry;
use super::{RuntimeCore, PROGRESS_FALLBACK_POLL, REPORT_POLL};
use worker_sdk::reporting::ReportError;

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
                        record.mark_finish_pending_at(crate::now_ms());
                    }
                })
                .await
            {
                tracing::warn!(task = %ended.task_id, %error, "end of handling was not saved");
            }
            drop(admission);
            // The process group is proven gone: settle any Round the driver never settled,
            // then Finish. Both are durable before a single byte leaves the Worker.
            self.conclude_handling(&ended.task_id, ended.reason).await;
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
                    self.conclude_handling(&task_id, RoundEndReason::Terminated)
                        .await;
                    self.mark_ended(&task_id).await;
                }
            }
        }
    }

    /// Durably append the closing lifecycle reports: an explicit Settle for an open Round,
    /// then Finish. Both are observed facts; neither is invented when the Round already
    /// settled or never began.
    pub(super) async fn conclude_handling(&self, task_id: &TaskId, reason: RoundEndReason) {
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        let open = record.open_round().map(|round| round.number);
        if open.is_none() && record.lifecycle_is_finishing() {
            return;
        }
        let output = open.and_then(|n| {
            self.registry
                .get(task_id)
                .and_then(|entry| {
                    entry
                        .with_activity(|tracker| tracker.latest_assistant(n))
                        .flatten()
                })
                .map(Box::new)
                .or_else(|| self.final_output(&record))
        });
        let reason = match (record.executor_kind, reason) {
            (protocol::ExecutorKind::Process, RoundEndReason::Terminated) => RoundEndReason::Closed,
            _ => reason,
        };
        let usage = open.and_then(|n| {
            self.registry
                .get(task_id)?
                .with_activity(|tracker| tracker.round_usage(n))?
        });
        let progress = open.and_then(|number| {
            let state = record.round_progress(number);
            if let execution::LocalProgress::Report(snapshot) =
                execution::read_local_progress(&record.round_progress_path(number))
            {
                let observed_at_ms =
                    super::intent::next_stamp(state.and_then(|s| s.last_observed_ms), None)?;
                Some(protocol::ProgressReportRequest {
                    round_number: number,
                    observed_at_ms,
                    report: snapshot.document,
                })
            } else {
                state?.pending.as_ref().map(|intent| intent.report())
            }
        });
        let now = crate::now_ms();
        if let Err(error) =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                if record.finish_acknowledged_or_owed() {
                    return;
                }
                if let Some(round) = record
                    .rounds
                    .last_mut()
                    .filter(|round| round.ended_at_ms.is_none())
                {
                    round.ended_at_ms = Some(now);
                    round.usage = usage;
                    round.output_seq = output.as_ref().map(|item| item.seq);
                    record.round_progress.clear();
                    record.lifecycle.enqueue(
                        LifecycleEvent::Settle {
                            round_number: round.number,
                            reason,
                            output,
                            usage,
                            progress,
                        },
                        now,
                    );
                }
                record.lifecycle.enqueue(LifecycleEvent::Finish, now);
            })
            .await
        {
            tracing::warn!(task = %task_id, %error, "closing lifecycle reports were not saved");
        }
    }

    /// The real final output of a non-Harness execution, as a canonical Output Activity item.
    ///
    /// A Harness Round's canonical output is captured by its serialized driver (the real latest
    /// complete assistant message); a plain process reports its own actual final output.
    fn final_output(&self, record: &LocalTaskRecord) -> Option<Box<protocol::ActivityItem>> {
        if execution::HarnessKind::for_kind(record.executor_kind).is_some() {
            return None;
        }
        let bytes = std::fs::read(record.events_path()).ok()?;
        let text = lifecycle::process_final_output(&bytes)?;
        let mut item = protocol::ActivityItem::new(
            0,
            protocol::ActivityData::Output(protocol::OutputData { text }),
        );
        item.round_number = record.next_round_number().checked_sub(1);
        Some(Box::new(item))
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
            self.conclude_handling(task_id, RoundEndReason::Terminated)
                .await;
        }
        // Establish Round identity before sending observations that reference it.
        // Drain all currently queued transitions even for a live, reconnected Task.
        while self.store.get(task_id).is_some_and(|r| {
            r.lifecycle
                .head()
                .is_some_and(|head| !matches!(head.event, LifecycleEvent::Finish))
        }) {
            if !matches!(self.flush_lifecycle(task_id).await, Flush::Accepted) {
                return;
            }
        }
        let activity = async {
            // The last bounded window may take multiple uploads. Unavailable
            // telemetry never holds Finish indefinitely or delays Result.
            for _ in 0..if ended { 8 } else { 1 } {
                if self.upload_activity(&entry, &record, &connection_id).await {
                    break;
                }
            }
        };
        let files = async {
            if !record.finish_acked() || record.result_pending.is_some() {
                self.sync_result(&record, &connection_id).await;
            }
            if record.open_round().is_some()
                && (with_progress || record.progress_pending().is_some())
            {
                self.reconcile_progress_locked(task_id).await.log(task_id);
            }
        };
        let lifecycle = async {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), activity).await;
            if !ended {
                // A live Task still submits ordered reports (Begin/Settle/Closing) promptly.
                return false;
            }
            // Activity first, then the ordered queue: the Hub stores the Round's output and
            // Activity before Finish commits.
            self.drain_lifecycle(task_id).await
        };
        let (acknowledged, ()) = tokio::join!(lifecycle, files);
        if acknowledged {
            entry.drop_activity();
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

    /// Submit the ordered lifecycle queue until it is drained, offline, or deferred.
    ///
    /// Returns `true` only when the queue is empty and the reported Finish was acknowledged,
    /// so the caller can release the Activity tracker.
    async fn drain_lifecycle(&self, task_id: &TaskId) -> bool {
        loop {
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
                move |record| lifecycle::merge_activity(&mut record.activity, checkpoint),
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
