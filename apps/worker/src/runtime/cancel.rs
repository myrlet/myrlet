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
//! as the wait. Shutdown only signals and waits for owned process groups; it records no
//! cancellation answer, because the Hub never requested one. A later restart's process-identity
//! probe alone decides the true state.

use std::sync::Arc;
use std::time::Duration;

use myrlet_protocol::{
    CancelState, ExecutionRef, TaskCancelPayload, TaskCancelledPayload, TaskId, WorkerWireKind,
};
use myrlet_worker::{CancelReport, ExecutorAdapter, LocalTaskRecord};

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
        let entry = self.registry.entry(&cancel.task_id);
        // A Task still being launched has no execution to cancel yet: wait for its launch,
        // keeping the lease alive, so the answer is about the real execution.
        let launched = Arc::clone(&entry.admission).lock_owned();
        let _launched = self.heartbeat_until(sink, launched, heartbeat).await?;
        let _guard = entry.reconcile.lock().await;
        let Some(record) = self.store.get(&cancel.task_id) else {
            return self
                .send_cancelled(sink, &cancel.task_id, CancelState::Uncertain, cancel.reason)
                .await;
        };
        let state = match record.cancel.as_ref() {
            Some(cancel) => cancel.state,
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
                move |record| {
                    let acked = record.cancel.as_ref().is_some_and(|cancel| cancel.acked);
                    record.cancel = Some(CancelReport {
                        state,
                        reason,
                        acked,
                    });
                }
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
        self.heartbeat_until(sink, adapter.cancel(execution_ref), heartbeat)
            .await
    }

    /// Drive `future` to completion, sending a heartbeat every `heartbeat` meanwhile.
    async fn heartbeat_until<T>(
        &self,
        sink: &mut HubSink,
        future: impl std::future::Future<Output = T>,
        heartbeat: Duration,
    ) -> Result<T, RuntimeError> {
        tokio::pin!(future);
        loop {
            tokio::select! {
                value = &mut future => return Ok(value),
                () = tokio::time::sleep(heartbeat) => self.send_heartbeat(sink).await?,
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
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), |record| {
            if let Some(cancel) = &mut record.cancel {
                cancel.acked = true;
            }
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
            .is_some_and(|record| record.finish_acked())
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
        let mut cancelled = std::collections::HashSet::new();
        loop {
            // A launch still in flight may yet record an execution, so it is waited for too.
            let launching = self.admissions_in_flight();
            let pending: Vec<_> = self
                .running_executions()
                .into_iter()
                .filter(|record| !cancelled.contains(&record.task_id))
                .collect();
            if pending.is_empty() && !launching {
                return;
            }
            let now = tokio::time::Instant::now();
            if now >= cancel_at || budget.expired() {
                cancelled.extend(pending.iter().map(|record| record.task_id.clone()));
                if !pending.is_empty() {
                    self.cancel_executions(pending, budget).await;
                }
                if !launching || budget.expired() {
                    return;
                }
            }
            tokio::select! {
                () = tokio::time::sleep(DRAIN_POLL) => {}
                () = tokio::time::sleep_until(cancel_at), if now < cancel_at => {}
            }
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

    /// Tasks whose adapter execution is still owned locally: not ended and not cancelled.
    fn running_executions(&self) -> Vec<LocalTaskRecord> {
        self.store
            .load_all()
            .into_iter()
            .filter(|record| {
                record.execution_ref.is_some()
                    && !record.finish_pending()
                    && !record.finish_acked()
                    && record.cancel.is_none()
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
