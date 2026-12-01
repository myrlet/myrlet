//! Cancellation relay, Slot release, and the restart-safe drain.
//!
//! Every committed Task keeps the adapter that admitted it in the registry entry, so a
//! `worker.yaml` reload never strands a running execution's cancellation or reporting path.
//! That pin is bounded by the Task's own lifecycle: the reference is released once the Hub
//! accepts the Finish or a cancel answer, and never grows with completed work.
//!
//! Cancellation is deliberately one-shot. The first `task.cancel` runs the adapter's
//! `cancel`; every later request re-sends the recorded answer instead of calling the adapter
//! again. `Confirmed` ends the group, `Failed` / `Unsupported` / `Uncertain` are recorded and
//! re-sent honestly.
//!
//! Shutdown uses one absolute [`ShutdownBudget`]: cancellation began inside the same deadline
//! as the wait, and a cancel that cannot be confirmed before that deadline is reported as
//! `uncertain`, never as a fabricated terminal outcome.

use std::sync::Arc;
use std::time::Duration;

use myrlet_protocol::{
    CancelState, ExecutionRef, TaskCancelPayload, TaskCancelledPayload, TaskId, WorkerWireKind,
};
use myrlet_worker::{ExecutorAdapter, LocalTaskRecord};

use super::blocking;
use super::shutdown::ShutdownBudget;
use super::{RuntimeCore, RuntimeError};
use crate::wss::HubSink;

/// How often the drain wait re-reads the store for still-running executions.
const DRAIN_POLL: Duration = Duration::from_millis(100);

impl RuntimeCore {
    /// Relay a Hub cancellation request and report what the backend answered.
    ///
    /// A repeated request (a reconnect replay or a duplicate frame) re-sends the answer
    /// already recorded for this Task instead of cancelling again.
    ///
    /// Cleanup can take several seconds, so the WSS heartbeat keeps flowing while the
    /// adapter works; otherwise the Hub lease would expire mid-cancel and the report would
    /// be lost with the connection.
    pub(super) async fn handle_cancel(
        &self,
        sink: &mut HubSink,
        cancel: TaskCancelPayload,
        heartbeat: Duration,
    ) -> Result<(), RuntimeError> {
        let Some(record) = self.store.get(&cancel.task_id) else {
            return self
                .send_cancelled(sink, &cancel.task_id, CancelState::Uncertain, cancel.reason)
                .await;
        };
        let state = match record.cancel_report.clone() {
            Some((state, _)) => state,
            None => match (
                record.execution_ref.as_ref(),
                self.adapter_for_record(&record),
            ) {
                (Some(execution_ref), Some(adapter)) => {
                    self.cancel_while_heartbeating(sink, adapter.as_ref(), execution_ref, heartbeat)
                        .await?
                }
                _ => CancelState::Uncertain,
            },
        };
        let reason = cancel.reason;
        if let Err(error) =
            blocking::update_record(Arc::clone(&self.store), record.task_id.clone(), {
                let reason = reason.clone();
                move |record| record.cancel_report = Some((state, reason))
            })
            .await
        {
            tracing::warn!(task = %record.task_id, %error, "cancel answer was not saved");
        }
        self.send_cancelled(sink, &record.task_id, state, reason)
            .await
    }

    /// Run one adapter cancel to completion while keeping the Hub lease alive.
    async fn cancel_while_heartbeating(
        &self,
        sink: &mut HubSink,
        adapter: &dyn ExecutorAdapter,
        execution_ref: &ExecutionRef,
        heartbeat: Duration,
    ) -> Result<CancelState, RuntimeError> {
        let cancel = adapter.cancel(execution_ref);
        tokio::pin!(cancel);
        loop {
            tokio::select! {
                state = &mut cancel => return Ok(state),
                () = tokio::time::sleep(heartbeat) => self.heartbeat_now(sink).await?,
            }
        }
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

    /// The Hub stored a cancel report; handling has ended for this Task, so it no longer
    /// needs its pinned adapter. Slot reuse is a separate rule ([`LocalTaskRecord::occupies_slot`]):
    /// an unconfirmed cancellation keeps the Slot but never the adapter, which would otherwise
    /// stay leaked until a Finish that can no longer come.
    pub(super) async fn mark_cancel_acked(&self, task_id: &TaskId, recorded: bool) {
        if !recorded {
            return;
        }
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), |record| {
            record.cancel_acked = true;
            if record.group_observed_gone && record.terminal_at_ms.is_none() {
                record.terminal_at_ms = Some(crate::now_ms());
            }
        })
        .await
        {
            Ok(Some(_)) => self.release_adapter(task_id),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "acknowledged cancel was not saved")
            }
        }
    }

    /// A Hub-confirmed Finish, or a replayed one, ends this Task's adapter need.
    pub(super) fn release_finished_adapter(&self, task_id: &TaskId) {
        if self
            .store
            .get(task_id)
            .is_some_and(|record| record.finish_acked)
        {
            self.release_adapter(task_id);
        }
    }

    /// Release the pinned adapter for one Task, if this process holds one.
    pub(super) fn release_adapter(&self, task_id: &TaskId) {
        if let Some(entry) = self.registry.get(task_id) {
            entry.release_adapter();
        }
    }

    /// Adapter for one Task: the one that admitted it, else the configured adapter for its
    /// recorded Executor kind.
    pub(super) fn adapter_for_record(
        &self,
        record: &LocalTaskRecord,
    ) -> Option<Arc<dyn ExecutorAdapter>> {
        self.registry
            .get(&record.task_id)
            .and_then(|entry| entry.adapter())
            .or_else(|| self.state().adapters.get(&record.executor_kind).cloned())
    }

    /// Wait for owned executions to end, then cancel what still runs, all inside one absolute
    /// [`ShutdownBudget`]. Never fabricates a finish report: an execution that is merely
    /// signalled stays honestly unresolved.
    ///
    /// The wait is for **local handling to end**, not for the Hub to acknowledge a Finish.
    /// Once the WSS session is gone the connection token is cleared, so a pending Finish
    /// cannot be posted at all; waiting for `finish_acked` here would stall for the whole
    /// shutdown budget.
    pub(super) async fn drain(&self) {
        let budget = ShutdownBudget::new(Duration::from_millis(self.shutdown_timeout_ms()));
        let cancel_at = budget.cancel_at();
        loop {
            let pending = self.running_executions();
            if pending.is_empty() {
                return;
            }
            let now = tokio::time::Instant::now();
            if now >= cancel_at || budget.expired() {
                self.cancel_executions(pending, budget).await;
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(DRAIN_POLL) => {}
                () = tokio::time::sleep_until(cancel_at) => {}
            }
        }
    }

    /// Cancel every owned execution together, within the remaining budget. A cancel that the
    /// deadline cuts short is recorded as `uncertain`, never as a confirmed termination.
    async fn cancel_executions(&self, records: Vec<LocalTaskRecord>, budget: ShutdownBudget) {
        let remaining = budget.remaining();
        if remaining.is_zero() {
            self.record_uncertain(&records).await;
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
                let mut unconfirmed = Vec::new();
                for (record, state) in records.iter().zip(states) {
                    tracing::info!(
                        task = %record.task_id,
                        ?state,
                        "owned execution cancelled while shutting down"
                    );
                    if state != CancelState::Confirmed {
                        unconfirmed.push(record.clone());
                    }
                }
                self.record_uncertain(&unconfirmed).await;
            }
            Err(_) => {
                tracing::warn!(
                    "shutdown deadline reached before cancellation was confirmed; \
                     recording honest uncertainty"
                );
                self.record_uncertain(&records).await;
            }
        }
    }

    /// Persist an honest `uncertain` cancel answer for executions the deadline could not
    /// confirm. This is the recorded observation; it is never a terminal verdict and never a
    /// fabricated Finish. The durable cancel report keeps the answer replayable.
    async fn record_uncertain(&self, records: &[LocalTaskRecord]) {
        for record in records {
            if record.cancel_report.is_some() {
                continue;
            }
            if let Err(error) =
                blocking::update_record(Arc::clone(&self.store), record.task_id.clone(), |record| {
                    record.cancel_report = Some((CancelState::Uncertain, None));
                })
                .await
            {
                tracing::warn!(
                    task = %record.task_id,
                    %error,
                    "shutdown uncertainty was not recorded"
                );
            }
        }
    }

    /// Tasks whose adapter execution is still owned locally: not ended and not cancelled.
    fn running_executions(&self) -> Vec<LocalTaskRecord> {
        self.store
            .load_all()
            .into_iter()
            .filter(|record| {
                record.execution_ref.is_some()
                    && !record.finish_pending
                    && !record.finish_acked
                    && record.cancel_report.is_none()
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
