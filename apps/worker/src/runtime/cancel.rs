//! Cancellation relay, Slot release, and the restart-safe drain.
//!
//! Every committed Task keeps the adapter that admitted it in `task_adapters`, so a
//! `worker.yaml` reload never strands a running execution's cancellation or reporting path.
//! That registry is bounded by the Task's own lifecycle: the reference is released once the
//! Hub accepts the Finish, and never grows with completed work.
//!
//! Cancellation is deliberately one-shot. The first `task.cancel` runs the adapter's
//! `cancel`; every later request re-sends the recorded answer instead of calling the adapter
//! again. `Confirmed` ends the group, `Failed` / `Unsupported` / `Uncertain` are recorded and
//! re-sent honestly.

use std::sync::Arc;
use std::time::Duration;

use myrlet_protocol::{
    CancelState, ExecutionRef, TaskCancelPayload, TaskCancelledPayload, TaskId, WorkerWireKind,
};
use myrlet_worker::process_group::CANCEL_ACK_BOUND;
use myrlet_worker::{ExecutorAdapter, LocalTaskRecord};

use super::{RuntimeCore, RuntimeError};
use crate::wss::HubSink;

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
        if let Err(error) = self.store.update(&record.task_id, |record| {
            record.cancel_report = Some((state, reason.clone()));
        }) {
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
    pub(super) fn mark_cancel_acked(&self, task_id: &TaskId, recorded: bool) {
        if !recorded {
            return;
        }
        match self.store.update(task_id, |record| {
            record.cancel_acked = true;
            if record.group_observed_gone && record.terminal_at_ms.is_none() {
                record.terminal_at_ms = Some(crate::now_ms());
            }
        }) {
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

    /// Adapter for one Task: the one that admitted it, else the configured adapter for its
    /// recorded Executor kind.
    pub(super) fn adapter_for_record(
        &self,
        record: &LocalTaskRecord,
    ) -> Option<Arc<dyn ExecutorAdapter>> {
        self.pinned_adapter(&record.task_id)
            .or_else(|| self.state().adapters.get(&record.executor_kind).cloned())
    }

    /// Wait for owned executions to end, then cancel what still runs. Never fabricates a
    /// finish report: an execution that is merely signalled stays honestly unresolved.
    ///
    /// The wait is for **local handling to end**, not for the Hub to acknowledge a Finish.
    /// Once the WSS session is gone the connection token is cleared, so a pending Finish
    /// cannot be posted at all; waiting for `finish_acked` here would stall for the whole
    /// shutdown budget.
    pub(super) async fn drain(&self) {
        let budget = Duration::from_millis(self.shutdown_timeout_ms());
        let cancel_from = tokio::time::Instant::now() + budget.saturating_sub(CANCEL_ACK_BOUND);
        loop {
            let pending = self.running_executions();
            if pending.is_empty() {
                return;
            }
            if tokio::time::Instant::now() >= cancel_from {
                // Every owned execution is cancelled together, so the wait is bounded by
                // one acknowledgement rather than growing with the number of Slots.
                futures::future::join_all(
                    pending.iter().map(|record| self.cancel_execution(record)),
                )
                .await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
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

    async fn cancel_execution(&self, record: &LocalTaskRecord) {
        let Some(execution_ref) = record.execution_ref.as_ref() else {
            return;
        };
        let Some(adapter) = self.adapter_for_record(record) else {
            return;
        };
        let state = adapter.cancel(execution_ref).await;
        tracing::info!(
            task = %record.task_id,
            ?state,
            "owned execution cancelled while shutting down"
        );
    }
}
