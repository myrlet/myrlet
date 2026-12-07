//! Live Harness control on the Worker: answer each `task.control` off the session loop,
//! persist any wait deadline before the answer leaves, and own the bounded-wait expiry
//! (`worker-protocol.md#live-harness-control`, `#restart-recovery`).
//!
//! Each request runs on its own spawned task and is serialized per Task by the entry's
//! `control` lock, never by `reconcile`, so cancellation, heartbeats and other Tasks never
//! wait on a slow native confirmation. Every adapter call is bounded by
//! [`NATIVE_CONTROL_BOUND_MS`] (plus a small margin). The answer goes back through the
//! session's own reply channel: an answer produced after its session ended is dropped,
//! never sent on a newer connection.
//!
//! Request-ID dedupe and native state rules belong to the adapter. The runtime only adds
//! what the adapter cannot know: whether a live execution exists here, the durable wait
//! deadline, and the expiry timer that ends the execution through the adapter's `cancel`
//! without recording a Hub cancellation answer. Elapsed time alone never frees a Slot.
//!
//! The durable deadline follows the live control state the adapter reports, on every
//! answer and status read: a reported wait is persisted (never extended), a running
//! execution clears it, and anything else keeps it. An answer without a live state is
//! followed by a status read, and expiry re-reads the live state before ending the
//! execution, so a wait the machine holds is always bounded and a continuation the machine
//! observed is never killed by a stale deadline.

use std::sync::Arc;
use std::time::Duration;

use myrlet_protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, ExecutionCondition,
    ExecutionControlState, TaskControlPayload, TaskControlReply, TaskId, NATIVE_CONTROL_BOUND_MS,
};
use myrlet_worker::{ExecutorAdapter, LocalTaskRecord};
use tokio::sync::mpsc;

use super::blocking;
use super::registry::TaskEntry;
use super::RuntimeCore;

/// Headroom over the adapter's own native bound before the runtime gives up on it; the sum
/// stays below the Hub's control reply timeout.
const CONTROL_MARGIN: Duration = Duration::from_millis(500);
/// The request ID of the Worker's own status reads; status reads are never recorded.
const REFRESH_REQUEST_ID: &str = "myrlet-wait-refresh";

/// Depth of one session's control reply channel (the Hub relays at most 16 per Worker).
pub(super) const CONTROL_REPLY_QUEUE: usize = 64;

/// One answer waiting to be written on the session it was requested on.
pub(super) struct ControlReplyOut {
    /// The request frame's `messageId`.
    pub(super) reply_to: String,
    pub(super) reply: TaskControlReply,
}

pub(super) type ControlReplies = mpsc::Sender<ControlReplyOut>;

impl RuntimeCore {
    /// Answer one `task.control` on a task of its own and hand the reply to `replies`.
    pub(super) fn spawn_control(
        self: &Arc<Self>,
        reply_to: String,
        request: TaskControlPayload,
        replies: ControlReplies,
    ) {
        let core = Arc::clone(self);
        tokio::spawn(async move {
            let answer = core.answer_control(&request).await;
            // No live state came back, so the durable deadline may lag the machine: read it.
            let refresh = request.operation != ControlOperation::Status
                && answer.state.is_none()
                && answer.outcome == ControlOutcome::Uncertain;
            let reply = TaskControlReply::answering(&request, answer);
            if replies
                .send(ControlReplyOut { reply_to, reply })
                .await
                .is_err()
            {
                tracing::debug!(task = %request.task_id, "control answer dropped: its session ended");
            }
            if refresh {
                core.answer_control(&status_read(&request.task_id)).await;
            }
        });
    }

    async fn answer_control(self: &Arc<Self>, request: &TaskControlPayload) -> ControlAnswer {
        let entry = self.registry.get(&request.task_id);
        let _guard = match &entry {
            Some(entry) => Some(entry.control.lock().await),
            None => None,
        };
        let Some(record) = self.store.get(&request.task_id) else {
            return unavailable(ControlReason::NoLiveExecution);
        };
        if handling_ended(&record) {
            return unavailable(ControlReason::NoLiveExecution);
        }
        let (Some(entry), Some(execution_ref)) = (entry.as_ref(), record.execution_ref.as_ref())
        else {
            return unavailable(ControlReason::ControlChannelLost);
        };
        if entry.control_lost() {
            return unavailable(ControlReason::ControlChannelLost);
        }
        let Some(adapter) = entry.adapter() else {
            return unavailable(ControlReason::ControlChannelLost);
        };
        let mutating = request.operation != ControlOperation::Status;
        let stale = entry.wait_expired()
            || record
                .interactive_wait_deadline_ms
                .is_some_and(|deadline| deadline <= crate::now_ms());
        if mutating && stale && self.resolve_stale_wait(&record, entry).await {
            return ControlAnswer::bare(ControlOutcome::Rejected, ControlReason::WaitExpired);
        }
        let answer = bounded_control(adapter.as_ref(), execution_ref, request).await;
        self.persist_wait(&record, answer).await
    }

    /// Persist the wait deadline the answer's live state implies before the answer leaves.
    ///
    /// The exposed state is corrected to the persisted deadline. If the write fails the
    /// answer becomes `uncertain`, so an unpersisted wait is never exposed.
    async fn persist_wait(
        self: &Arc<Self>,
        record: &LocalTaskRecord,
        mut answer: ControlAnswer,
    ) -> ControlAnswer {
        let persisted = record.interactive_wait_deadline_ms;
        let Some(state) = answer.state.as_mut() else {
            return answer;
        };
        let deadline = next_deadline(persisted, state);
        if deadline != state.wait_deadline_ms {
            state.wait_deadline_ms = deadline;
            state.wait_remaining_ms = deadline.map(|at| (at - crate::now_ms()).max(0));
        }
        if deadline == persisted {
            return answer;
        }
        match self.save_deadline(&record.task_id, deadline).await {
            Ok(true) => answer,
            Ok(false) => unavailable(ControlReason::NoLiveExecution),
            Err(()) => {
                // The native wait is already in effect but its durable copy failed. The
                // answer stays `uncertain`, and an in-memory timer still bounds the wait so
                // a paused Task can never occupy its Slot indefinitely. The next answer or
                // status read retries the durable write. A Worker restart ends every
                // re-adopted interactive execution, which is the durability boundary here.
                if let Some(deadline) = deadline {
                    self.arm_wait_expiry(record.task_id.clone(), deadline);
                }
                uncertain_delivery()
            }
        }
    }

    /// Resolve a persisted deadline that looks expired against the live machine state.
    ///
    /// Returns `true` only when the machine still reports an expired wait (the request must
    /// be rejected). A continuation observed after the deadline was persisted, or a stale
    /// deadline whose clear failed earlier, is corrected here: the in-memory expiry flag is
    /// cleared and the persisted deadline is rewritten (best effort) so later controls are
    /// not blocked forever.
    async fn resolve_stale_wait(
        self: &Arc<Self>,
        record: &LocalTaskRecord,
        entry: &TaskEntry,
    ) -> bool {
        let live = live_state(entry, record).await;
        let current = live
            .as_ref()
            .and_then(|state| next_deadline(record.interactive_wait_deadline_ms, state));
        if current.is_some_and(|deadline| deadline <= crate::now_ms()) {
            return true;
        }
        entry.clear_wait_expired();
        if current != record.interactive_wait_deadline_ms {
            if let Err(()) = self.save_deadline(&record.task_id, current).await {
                if let Some(deadline) = current {
                    self.arm_wait_expiry(record.task_id.clone(), deadline);
                }
            }
        }
        false
    }

    /// Persist `deadline` and arm its expiry; `Ok(false)` when the Task is no longer held.
    async fn save_deadline(
        self: &Arc<Self>,
        task_id: &TaskId,
        deadline: Option<i64>,
    ) -> Result<bool, ()> {
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            record.interactive_wait_deadline_ms = deadline;
        })
        .await
        {
            Ok(Some(_)) => {
                if let Some(deadline) = deadline {
                    self.arm_wait_expiry(task_id.clone(), deadline);
                }
                Ok(true)
            }
            Ok(None) => Ok(false),
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "interactive wait deadline was not saved");
                Err(())
            }
        }
    }

    /// Sleep until `deadline_ms` (Worker clock), then end the wait if it is still due.
    pub(super) fn arm_wait_expiry(self: &Arc<Self>, task_id: TaskId, deadline_ms: i64) {
        let core = Arc::clone(self);
        tokio::spawn(async move {
            let wait = u64::try_from(deadline_ms - crate::now_ms()).unwrap_or(0);
            tokio::time::sleep(Duration::from_millis(wait)).await;
            core.expire_wait(&task_id, deadline_ms).await;
        });
    }

    /// End an expired wait: stop the owned execution through the adapter's `cancel` (this is
    /// local expiry, so no Hub cancellation answer is recorded), then clear the deadline.
    /// Finish and Slot release follow the ordinary group-gone rules.
    ///
    /// The live state is read first: a continuation the machine observed after the deadline
    /// was persisted (for example a Resume answered `uncertain` that later landed) clears the
    /// deadline instead of killing a running execution. An unreadable state ends it.
    async fn expire_wait(self: &Arc<Self>, task_id: &TaskId, fired_at_ms: i64) {
        let Some(entry) = self.registry.get(task_id) else {
            return;
        };
        let _guard = entry.control.lock().await;
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        // The persisted deadline may be missing (its write failed) or already cleared: the
        // timer's own deadline is still a valid bound for this wait.
        let deadline = match record.interactive_wait_deadline_ms {
            Some(deadline) if deadline > crate::now_ms() => {
                return; // a later deadline has its own timer
            }
            Some(deadline) => deadline,
            None => fired_at_ms,
        };
        if deadline > crate::now_ms() {
            return;
        }
        if !handling_ended(&record) {
            let live = live_state(&entry, &record).await;
            let current = live
                .as_ref()
                .and_then(|state| next_deadline(Some(deadline), state));
            if current.is_none() {
                tracing::info!(task = %task_id, "interactive wait ended by a native continuation");
                entry.clear_wait_expired();
                self.clear_deadline_best_effort(task_id).await;
                return;
            }
            if let Some(current) = current.filter(|current| *current > crate::now_ms()) {
                // The machine reports a later wait (for example a new Pause): persist and
                // arm it instead of ending an execution that is legitimately waiting.
                if let Err(()) = self.save_deadline(task_id, Some(current)).await {
                    self.arm_wait_expiry(task_id.clone(), current);
                }
                return;
            }
            entry.mark_wait_expired();
            match (
                record.execution_ref.as_ref(),
                self.adapter_for_record(&record),
            ) {
                (Some(execution_ref), Some(adapter)) => {
                    let state = adapter.cancel(execution_ref).await;
                    tracing::info!(task = %task_id, ?state, "interactive wait expired; ending the execution");
                }
                _ => {
                    tracing::warn!(task = %task_id, "interactive wait expired but the execution cannot be stopped")
                }
            }
        }
        self.clear_deadline_best_effort(task_id).await;
    }

    /// Clear the durable deadline; a failed clear is retried by the next control answer and
    /// never blocks a continuation by itself (stale deadlines are resolved against live state).
    async fn clear_deadline_best_effort(self: &Arc<Self>, task_id: &TaskId) {
        if let Err(()) = self.save_deadline(task_id, None).await {
            tracing::warn!(task = %task_id, "expired interactive wait deadline was not cleared");
        }
    }
}

/// The durable deadline implied by a live control state: a reported wait is persisted but
/// never extended (one Pause keeps one deadline), a running execution has no wait, and a
/// closing one keeps whatever bound it had until handling is observed ended.
fn next_deadline(persisted: Option<i64>, state: &ExecutionControlState) -> Option<i64> {
    match (state.wait_deadline_ms, state.condition) {
        (Some(live), _) => Some(persisted.map_or(live, |old| old.min(live))),
        (None, ExecutionCondition::Running) => None,
        (None, _) => persisted,
    }
}

/// One adapter control call within the native bound plus the runtime's margin.
async fn bounded_control(
    adapter: &dyn ExecutorAdapter,
    execution_ref: &myrlet_protocol::ExecutionRef,
    request: &TaskControlPayload,
) -> ControlAnswer {
    let bound = Duration::from_millis(NATIVE_CONTROL_BOUND_MS) + CONTROL_MARGIN;
    match tokio::time::timeout(bound, adapter.control(execution_ref, request)).await {
        Ok(answer) => answer,
        Err(_) => uncertain_delivery(),
    }
}

/// The execution's live control state, when its control channel answers.
async fn live_state(entry: &TaskEntry, record: &LocalTaskRecord) -> Option<ExecutionControlState> {
    if entry.control_lost() {
        return None;
    }
    let (adapter, execution_ref) = (entry.adapter()?, record.execution_ref.as_ref()?);
    bounded_control(
        adapter.as_ref(),
        execution_ref,
        &status_read(&record.task_id),
    )
    .await
    .state
}

/// The Worker's own status read of one Task.
fn status_read(task_id: &TaskId) -> TaskControlPayload {
    TaskControlPayload {
        task_id: task_id.clone(),
        request_id: REFRESH_REQUEST_ID.to_owned(),
        operation: ControlOperation::Status,
        message: None,
        delivery: None,
    }
}

/// Local handling already ended: Finish owed or accepted, or the group observed gone.
fn handling_ended(record: &LocalTaskRecord) -> bool {
    record.finish_pending() || record.finish_acked() || record.group_observed_gone
}

fn unavailable(reason: ControlReason) -> ControlAnswer {
    ControlAnswer::bare(ControlOutcome::Unavailable, reason)
}

fn uncertain_delivery() -> ControlAnswer {
    ControlAnswer::bare(
        ControlOutcome::Uncertain,
        ControlReason::NativeDeliveryUnknown,
    )
}
