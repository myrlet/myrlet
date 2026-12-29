//! Cancellation relay, Slot release, and the restart-safe drain.
//!
//! Cancellation is deliberately one-shot. The first `task.cancel` runs the adapter's
//! `cancel`; every later request re-sends the recorded answer instead of calling the adapter
//! again. `Confirmed` ends the group, `Failed` / `Unsupported` / `Uncertain` are recorded and
//! re-sent honestly. The answer retries after transport loss until the Hub acknowledges it;
//! a Hub ACK with `recorded: false` is an authoritative refusal (for example an already
//! terminal Task) that also retires the pending answer instead of retrying forever.
//!
//! Shutdown uses one absolute [`ShutdownBudget`]: cancellation began inside the same deadline
//! as the wait for non-Harness executions. Live per-Task shim and Harness process groups are
//! deliberately preserved for restart recovery and are never signalled by shutdown; only an
//! explicit Hub `task.cancel` (or Task timeout/Close) terminates them, and an explicit cancel
//! of a shim-backed execution still travels through `shim.sock`. Shutdown records no
//! cancellation answer, because the Hub never requested one. A later restart's process-identity
//! probe alone decides the true state.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use execution::{CancelReport, ExecutorAdapter, HarnessKind, LocalTaskRecord};
use protocol::{
    CancelState, ExecutionRef, TaskCancelPayload, TaskCancelledPayload, TaskId, WorkerWireKind,
};

use super::blocking;
use super::registry::TaskEntry;
use super::shutdown::{ShutdownBudget, ShutdownSummary};
use super::{RuntimeCore, RuntimeError};
use tokio::time::Interval;
use worker_sdk::wss::HubSink;

/// How often the drain wait re-reads the store for still-running executions.
const DRAIN_POLL: Duration = Duration::from_millis(100);

// TaskStore updates are disk-first. Keep only answers awaiting a successful write,
// scoped to the registry entry so a reused Task ID cannot inherit another runtime's answer.
// The session serializes cancel and ACK frames. Never hold this lock across I/O.
static UNSAVED: Mutex<Vec<(Weak<TaskEntry>, CancelReport)>> = Mutex::new(Vec::new());

fn unsaved_answer(entry: &Arc<TaskEntry>) -> Option<CancelReport> {
    let key = Arc::downgrade(entry);
    UNSAVED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(owner, _)| owner.ptr_eq(&key))
        .map(|(_, answer)| answer.clone())
}

fn set_unsaved_answer(entry: &Arc<TaskEntry>, answer: Option<CancelReport>) {
    let key = Arc::downgrade(entry);
    let mut pending = UNSAVED.lock().unwrap_or_else(PoisonError::into_inner);
    pending.retain(|(owner, _)| owner.strong_count() != 0 && !owner.ptr_eq(&key));
    if let Some(answer) = answer {
        pending.push((key, answer));
    }
}

impl RuntimeCore {
    /// Relay a Hub cancellation request and report what the backend answered.
    ///
    /// A repeated request (a reconnect replay or a duplicate frame) re-sends the immutable
    /// answer already recorded for this Task instead of cancelling again.
    ///
    /// Cleanup can take several seconds, so the WSS heartbeat keeps flowing while the
    /// adapter works; otherwise the Hub lease would expire mid-cancel and the report would
    /// be lost with the connection.
    pub(super) async fn handle_cancel(
        &self,
        sink: &mut HubSink,
        cancel: TaskCancelPayload,
        ticker: &mut Interval,
    ) -> Result<(), RuntimeError> {
        let entry = self.registry.entry(&cancel.task_id);
        // A Task still being launched has no execution to cancel yet: wait for its launch,
        // keeping the lease alive, so the answer is about the real execution.
        let launched = Arc::clone(&entry.admission).lock_owned();
        let _launched = self.heartbeat_while(ticker, sink, launched).await?;
        let Some(record) = self.store.get(&cancel.task_id) else {
            return self
                .send_cancelled(sink, &cancel.task_id, CancelState::Uncertain, cancel.reason)
                .await;
        };
        if let Some(answer) = record.cancel {
            return self
                .send_cancelled(sink, &record.task_id, answer.state, answer.reason)
                .await;
        }
        let answer = match unsaved_answer(&entry) {
            Some(answer) => answer,
            None => {
                let state = match (
                    record.execution_ref.as_ref(),
                    self.adapter_for_record(&record),
                ) {
                    (Some(execution_ref), Some(adapter)) => {
                        self.cancel_while_heartbeating(
                            sink,
                            adapter.as_ref(),
                            execution_ref,
                            ticker,
                        )
                        .await?
                    }
                    _ => CancelState::Uncertain,
                };
                CancelReport {
                    state,
                    reason: cancel.reason,
                    acked: false,
                }
            }
        };
        let saved = answer.clone();
        match blocking::update_record(
            Arc::clone(&self.store),
            record.task_id.clone(),
            move |record| {
                record.cancel = Some(saved);
            },
        )
        .await
        {
            Ok(_) => set_unsaved_answer(&entry, None),
            Err(error) => {
                set_unsaved_answer(&entry, Some(answer.clone()));
                tracing::warn!(task = %record.task_id, %error, "keeping cancel answer in memory");
            }
        }
        self.send_cancelled(sink, &record.task_id, answer.state, answer.reason)
            .await
    }

    /// Run one adapter cancel to completion while keeping the Hub lease alive.
    async fn cancel_while_heartbeating(
        &self,
        sink: &mut HubSink,
        adapter: &dyn ExecutorAdapter,
        execution_ref: &ExecutionRef,
        ticker: &mut Interval,
    ) -> Result<CancelState, RuntimeError> {
        self.heartbeat_while(ticker, sink, adapter.cancel(execution_ref))
            .await
    }

    pub(super) async fn send_cancelled(
        &self,
        sink: &mut HubSink,
        task_id: &TaskId,
        state: CancelState,
        reason: Option<String>,
    ) -> Result<(), RuntimeError> {
        let payload = TaskCancelledPayload {
            task_id: task_id.clone(),
            state,
            reason,
        };
        self.send_frame(sink, WorkerWireKind::TaskCancelled, None, payload)
            .await
    }

    /// Acknowledgment records delivery. Slot release still needs observed termination.
    ///
    /// Every Hub ACK retires the pending answer, including `recorded: false` for an
    /// authoritative refusal after the Task already became terminal: no later replay can
    /// change that outcome, so keeping the two-second retry alive would never converge.
    pub(super) async fn mark_cancel_acked(&self, task_id: &TaskId) {
        let entry = self.registry.get(task_id);
        let mut pending = entry.as_ref().and_then(unsaved_answer);
        if let Some(answer) = &mut pending {
            answer.acked = true;
        }
        let saved = pending.clone();
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            if record.cancel.is_none() {
                record.cancel = saved;
            }
            if let Some(cancel) = &mut record.cancel {
                cancel.acked = true;
            }
            if record.group_observed_gone && record.terminal_at_ms.is_none() {
                record.terminal_at_ms = Some(crate::now_ms());
            }
        })
        .await
        {
            Ok(_) => {
                if let Some(entry) = entry {
                    set_unsaved_answer(&entry, None);
                }
            }
            Err(error) => {
                if let Some(entry) = entry {
                    set_unsaved_answer(&entry, pending);
                }
                tracing::warn!(task = %task_id, %error, "acknowledged cancel was not saved")
            }
        }
    }

    pub(super) fn adapter_for_record(
        &self,
        record: &LocalTaskRecord,
    ) -> Option<Arc<dyn ExecutorAdapter>> {
        self.registry
            .get(&record.task_id)
            .and_then(|entry| entry.adapter())
            .or_else(|| self.adapter_for_key(&record.executor_key()))
            .or_else(|| {
                // Cancel for a recovered/existing execution only needs the process-group
                // path; it must work even when the configured Executor/alias was removed.
                record.execution_ref.as_ref().map(|_| {
                    Arc::new(execution::ProcessAdapter::new(None, Vec::new()))
                        as Arc<dyn ExecutorAdapter>
                })
            })
    }

    /// Wait for owned executions to end, then cancel what still runs, all inside one absolute
    /// [`ShutdownBudget`]. Never fabricates a finish report: an execution that is merely
    /// signalled stays honestly unresolved.
    ///
    /// The wait is for **local handling to end**, not for the Hub to acknowledge a Finish.
    /// Once the WSS session is gone the connection token is cleared, so a pending Finish
    /// cannot be posted at all; waiting for `finish_acked` here would stall for the whole
    /// shutdown budget.
    pub(super) async fn drain(&self) -> ShutdownSummary {
        let budget = ShutdownBudget::new(Duration::from_millis(self.shutdown_timeout_ms()));
        let cancel_at = budget.cancel_at();
        let mut cancelled = HashSet::new();
        let mut observed = HashSet::new();
        loop {
            // A launch still in flight may yet record an execution, so it is waited for too.
            let launching = self.admissions_in_flight();
            let running = self.running_executions();
            observed.extend(running.iter().map(|record| record.task_id.clone()));
            let pending: Vec<_> = running
                .into_iter()
                .filter(|record| !cancelled.contains(&record.task_id))
                .collect();
            if pending.is_empty() && !launching {
                return self.shutdown_summary(&observed, &cancelled);
            }
            let now = tokio::time::Instant::now();
            if now >= cancel_at || budget.expired() {
                cancelled.extend(pending.iter().map(|record| record.task_id.clone()));
                if !pending.is_empty() {
                    self.cancel_executions(pending, budget).await;
                }
                if !launching || budget.expired() {
                    return self.shutdown_summary(&observed, &cancelled);
                }
            }
            tokio::select! {
                () = tokio::time::sleep(DRAIN_POLL) => {}
                () = tokio::time::sleep_until(cancel_at), if now < cancel_at => {}
            }
        }
    }

    fn shutdown_summary(
        &self,
        observed: &HashSet<TaskId>,
        cancelled: &HashSet<TaskId>,
    ) -> ShutdownSummary {
        let active = self.active_execution_records();
        let unresolved: HashSet<_> = active
            .iter()
            .filter(|record| !preserved_on_shutdown(record))
            .map(|record| record.task_id.clone())
            .collect();
        ShutdownSummary {
            drained: observed.difference(&unresolved).count(),
            cancelled: cancelled.len(),
            preserved: active
                .iter()
                .filter(|record| preserved_on_shutdown(record))
                .count(),
            preserved_shims: active
                .iter()
                .filter(|record| preserved_shim(record))
                .count(),
            unresolved: unresolved.len(),
        }
    }

    /// Cancel every owned execution together, within the remaining budget. Shutdown records no
    /// cancellation answer: the Hub never asked, and a signalled execution whose group is not
    /// observed gone stays honestly unresolved.
    async fn cancel_executions(&self, records: Vec<LocalTaskRecord>, budget: ShutdownBudget) {
        let remaining = budget.remaining();
        if remaining.is_zero() {
            return;
        }
        // Every owned execution is cancelled together, so the wait is bounded by one
        // acknowledgement rather than growing with the number of Slots — and additionally by
        // the absolute deadline.
        let cancelled = tokio::time::timeout(
            remaining,
            futures::future::join_all(records.iter().map(|record| self.cancel_execution(record))),
        )
        .await;
        match cancelled {
            Ok(states) => {
                for (record, state) in records.iter().zip(states) {
                    tracing::info!(
                        task = %record.task_id,
                        ?state,
                        "owned execution cancelled while shutting down"
                    );
                }
            }
            Err(_) => {
                tracing::warn!("shutdown deadline reached before cancellation was confirmed");
            }
        }
    }

    /// A Hub answer alone does not prove the owned process group is gone.
    ///
    /// Live shim-backed / Harness executions are excluded: shutdown closes the Hub session and
    /// the local control surface but leaves them (and their shim) running so the next Worker
    /// process can reconnect `shim.sock`.
    fn running_executions(&self) -> Vec<LocalTaskRecord> {
        self.active_execution_records()
            .into_iter()
            .filter(|record| !preserved_on_shutdown(record))
            .collect()
    }

    fn active_execution_records(&self) -> Vec<LocalTaskRecord> {
        self.store
            .work_ids()
            .into_iter()
            .filter_map(|id| self.store.get(&id))
            .filter(|record| {
                record.execution_ref.is_some() && !record.finish_pending() && record.occupies_slot()
            })
            .collect()
    }

    async fn cancel_execution(&self, record: &LocalTaskRecord) -> CancelState {
        let Some(execution_ref) = record.execution_ref.as_ref() else {
            return CancelState::Uncertain;
        };
        let Some(adapter) = self.adapter_for_record(record) else {
            return CancelState::Uncertain;
        };
        adapter.cancel(execution_ref).await
    }
}

fn preserved_shim(record: &LocalTaskRecord) -> bool {
    record.shim_socket.is_some() || record.shim_pid.is_some()
}

/// Whether a live execution must survive Worker shutdown for restart recovery.
fn preserved_on_shutdown(record: &LocalTaskRecord) -> bool {
    preserved_shim(record) || HarnessKind::for_kind(record.executor_kind).is_some()
}
