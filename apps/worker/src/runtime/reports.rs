//! Background reconciliation: Progress polls, Result polls, Activity uploads, and the
//! ordered lifecycle drain that ends with Finish. Each report is independent, waits for a
//! live connection token, and never writes a Harness-owned file.
//!
//! **Ordering boundary.** The serialized driver checkpoints each lifecycle transition
//! locally (`lifecycle.rs`) and only then acknowledges it. This module submits those
//! already-durable reports in order: the head of the queue only, one receipt at a time, so
//! the Hub can never observe a gap, a stale sequence, or a Finish before its Round settles.
//!
//! The module is split by responsibility: [`finalize`] owns end-of-handling settlement and
//! Finish, [`round_facts`] owns independent Round Result/Usage/tool-metric uploads,
//! [`activity`] owns bounded Activity upload and checkpoints, and this module owns the report
//! loop and per-Task reconciliation ordering.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use futures::{stream, StreamExt};
use protocol::{LifecycleEvent, RoundEndReason, TaskId};

use super::blocking;
use super::lifecycle::Flush;
use super::{RuntimeCore, PROGRESS_FALLBACK_POLL, REPORT_POLL};

mod activity;
mod finalize;
mod round_facts;

impl RuntimeCore {
    /// A bounded pass over live and unsettled Tasks, independent of WSS.
    pub(in crate::runtime) async fn run_report_loop(self: Arc<Self>) {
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
                        core.reconcile_task(&id).await;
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

    /// The shared lock, connection, and record lookup for one reconciliation pass.
    async fn reconcile_task(&self, task_id: &TaskId) {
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
            if record.open_round().is_some() && record.progress_pending().is_some() {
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
}
