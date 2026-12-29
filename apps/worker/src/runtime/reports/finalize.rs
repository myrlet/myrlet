//! End-of-handling finalization: the exit handler, the Slot disappearance probe, and the one
//! finalization boundary that settles an open Round and appends Finish durably.

use std::sync::Arc;

use execution::{LocalTaskRecord, Probe};
use protocol::{ExecutionRef, LifecycleEvent, RoundEndReason, TaskId};

use super::super::blocking;
use super::super::RuntimeCore;

/// How long finalization waits for a live driver to checkpoint its last observation. It sits
/// just above the driver's own persistence bound; a driver that cannot finish still yields to
/// the proven group disappearance instead of holding the Slot indefinitely.
const DRIVER_DRAIN_BOUND: std::time::Duration = std::time::Duration::from_secs(6);

impl RuntimeCore {
    /// Record end of handling, settle the open Round, and report Finish.
    pub(in crate::runtime) async fn run_exit_handler(self: Arc<Self>) {
        let receiver = self
            .on_exit_rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(mut receiver) = receiver else {
            return;
        };
        while let Some(ended) = receiver.recv().await {
            if !ended.group_gone {
                let entry = self.registry.entry(&ended.task_id);
                drop(entry.admission.lock().await);
                entry.clear_runner_managed();
                continue;
            }
            let entry = self.registry.entry(&ended.task_id);
            drop(entry.admission.lock().await);
            self.finalize_exit(
                &ended.task_id,
                ended.reason,
                ended.exit_success,
                Some(ended.execution_ref),
            )
            .await;
        }
    }

    /// Free a Slot whose group is now observed gone (e.g. an operator killed it by hand) and
    /// settle a cancel that could not prove termination when it was first answered.
    pub(in crate::runtime) async fn run_slot_probe(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(super::super::REPORT_POLL);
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
                if super::super::recovery::probe(execution_ref.as_str()) != Probe::Gone {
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
    pub(in crate::runtime) async fn conclude_handling(
        &self,
        task_id: &TaskId,
        reason: RoundEndReason,
        exit_success: Option<bool>,
    ) {
        self.finalize_exit(task_id, reason, exit_success, None)
            .await;
    }

    async fn finalize_exit(
        &self,
        task_id: &TaskId,
        reason: RoundEndReason,
        exit_success: Option<bool>,
        execution_ref: Option<ExecutionRef>,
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
            abnormal_zero_round.then(|| super::super::claims::failure_diagnostic(&record, None));
        let now = crate::now_ms();
        let entry = self.registry.entry(task_id);
        let one_shot = execution_ref.is_some();
        let update = move |record: &mut LocalTaskRecord| {
            // The driver has now had its bounded chance to checkpoint. Record the proven
            // end of handling here, at the single finalization boundary, so no caller can
            // mark it before the driver's last observation is durable.
            if let Some(identity) = execution_ref {
                record.execution_ref = Some(identity);
            }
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
        };
        self.save_closing(task_id, one_shot, update, move |record| {
            let task_id = &record.task_id;
            let boundaries = entry.activity_boundaries();
            for round in &record.rounds {
                if let Some(start_offset) = round.start_offset {
                    boundaries.begin(task_id.clone(), round.number, start_offset);
                    if let Some(end_offset) = round.end_offset {
                        boundaries.settle(task_id, round.number, end_offset);
                    }
                }
            }
            if reason == RoundEndReason::Terminated
                && exit_success == Some(false)
                && record.rounds.is_empty()
            {
                entry.drop_activity();
            }
        })
        .await;
    }

    pub(in crate::runtime) async fn save_closing(
        &self,
        task_id: &TaskId,
        one_shot: bool,
        update: impl FnOnce(&mut LocalTaskRecord) + Clone + Send + 'static,
        saved: impl FnOnce(LocalTaskRecord) + Send + 'static,
    ) {
        let store = Arc::clone(&self.store);
        let id = task_id.clone();
        let attempt =
            move || blocking::update_record(Arc::clone(&store), id.clone(), update.clone());
        match attempt().await {
            Ok(Some(record)) => saved(record),
            Ok(None) => (),
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "closing lifecycle reports were not saved");
                if !one_shot {
                    return;
                }
                tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(super::super::REPORT_POLL).await;
                        match attempt().await {
                            Ok(Some(record)) => return saved(record),
                            Ok(None) => return,
                            Err(_) => continue,
                        }
                    }
                });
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
}
