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

use super::blocking::{self, BlockingError};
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
        let _guard = entry.reconcile.lock().await;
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
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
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
            tracing::warn!("shutdown deadline reached before uncertainty could be persisted");
            return;
        }
        // Reserve a bounded persistence window before signalling. The conservative uncertain
        // answer is durable before the cancellation result can become unknowable; a failed
        // cancellation therefore never needs a post-deadline fsync to preserve honest state.
        let reserve = remaining.min(Duration::from_millis(500));
        let persisted = match tokio::time::timeout(
            reserve,
            self.record_cancel_state(&records, CancelState::Uncertain),
        )
        .await
        {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                tracing::warn!(%error, "shutdown uncertainty could not be persisted");
                false
            }
            Err(_) => {
                tracing::warn!("shutdown uncertainty persistence exhausted its reserved budget");
                false
            }
        };
        if !persisted || budget.expired() {
            return;
        }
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
                let mut confirmed = Vec::new();
                for (record, state) in records.iter().zip(states) {
                    tracing::info!(
                        task = %record.task_id,
                        ?state,
                        "owned execution cancelled while shutting down"
                    );
                    if state == CancelState::Confirmed {
                        confirmed.push(record.clone());
                    }
                }
                // The conservative uncertain record is already durable. Upgrade confirmed
                // outcomes only while the same absolute deadline still leaves room.
                if !confirmed.is_empty() && !budget.remaining().is_zero() {
                    match tokio::time::timeout(
                        budget.remaining(),
                        self.record_cancel_state(&confirmed, CancelState::Confirmed),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            tracing::warn!(
                                %error,
                                "confirmed shutdown cancellation was not persisted"
                            )
                        }
                        Err(_) => {
                            tracing::warn!("confirmed shutdown cancellation persistence timed out")
                        }
                    }
                }
            }
            Err(_) => {
                tracing::warn!(
                    "shutdown deadline reached before cancellation was confirmed; \
                     recording honest uncertainty"
                );
                // The uncertain intent was written before the signal was sent.
            }
        }
    }

    /// Persist one conservative cancel observation for executions whose termination is not yet
    /// confirmed. This is never a terminal verdict and never a fabricated Finish.
    async fn record_cancel_state(
        &self,
        records: &[LocalTaskRecord],
        state: CancelState,
    ) -> Result<(), BlockingError> {
        for record in records {
            if state == CancelState::Uncertain && record.cancel_report.is_some() {
                continue;
            }
            blocking::update_record(
                Arc::clone(&self.store),
                record.task_id.clone(),
                move |record| {
                    apply_cancel_state(record, state);
                },
            )
            .await?;
        }
        Ok(())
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

/// Preserve a stronger observation already made by the group probe. A conservative shutdown
/// `Uncertain` write must never downgrade a durable `Confirmed` result.
fn apply_cancel_state(record: &mut LocalTaskRecord, state: CancelState) {
    if state == CancelState::Uncertain
        && matches!(record.cancel_report, Some((CancelState::Confirmed, _)))
    {
        return;
    }
    record.cancel_report = Some((state, None));
}

#[cfg(test)]
mod tests {
    use super::*;
    use myrlet_protocol::{SlotId, TaskId};
    use myrlet_worker::LocalTaskRecord;
    use std::path::PathBuf;

    fn record() -> LocalTaskRecord {
        LocalTaskRecord::new(
            TaskId::new("task_cancel_state"),
            SlotId::new("slot-1"),
            myrlet_protocol::inventory::ExecutorKind::Process,
            PathBuf::from("/private/task_cancel_state"),
        )
    }

    #[test]
    fn shutdown_uncertain_never_downgrades_a_confirmed_observation() {
        let mut record = record();
        record.cancel_report = Some((CancelState::Confirmed, Some("probe".to_owned())));

        apply_cancel_state(&mut record, CancelState::Uncertain);

        assert_eq!(
            record.cancel_report,
            Some((CancelState::Confirmed, Some("probe".to_owned())))
        );
    }
}
