//! Live Harness append control on the Worker: answer each `task.control` off the session
//! loop (`worker-protocol.md#live-harness-control`).
//!
//! Each request runs on its own spawned task and is serialized per Task by the entry's
//! `control` lock, never by `reconcile`, so cancellation, heartbeats and other Tasks never
//! wait on a slow native acknowledgement. Every adapter call is bounded by
//! [`NATIVE_CONTROL_BOUND_MS`] (plus a small margin). The answer goes back through the
//! session's own reply channel: an answer produced after its session ended is dropped,
//! never sent on a newer connection.
//!
//! Request-ID dedupe and native state rules belong to the adapter. The runtime only adds
//! what the adapter cannot know: whether a live execution exists here.

use std::sync::Arc;
use std::time::Duration;

use execution::{ExecutorAdapter, LocalTaskRecord, Probe};
use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlPayload,
    TaskControlReply, NATIVE_CONTROL_BOUND_MS,
};
use tokio::sync::mpsc;

use super::RuntimeCore;

/// Headroom over the adapter's own native bound before the runtime gives up on it; the sum
/// stays below the Hub's control reply timeout.
const CONTROL_MARGIN: Duration = Duration::from_millis(500);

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
            let reply = TaskControlReply::answering(&request, answer);
            if replies
                .send(ControlReplyOut { reply_to, reply })
                .await
                .is_err()
            {
                tracing::debug!(
                    task = %request.task_id,
                    "control answer dropped: its session ended"
                );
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
        let recovered_close = entry.as_ref().filter(|entry| {
            entry.is_recovered_manual_idle()
                && record.awaiting_manual_input()
                && request.operation == ControlOperation::Close
        });
        if let Some(entry) = recovered_close {
            // The restarted Worker holds no live native control for the idle Task, but an
            // authorized Close still finishes it once the old execution is proven gone (or
            // immediately when the recovery probe proved it already gone).
            let gone = record
                .execution_ref
                .as_ref()
                .is_none_or(|reference| super::recovery::probe(reference.as_str()) == Probe::Gone);
            if gone {
                self.conclude_handling(&record.task_id, protocol::RoundEndReason::Terminated)
                    .await;
            } else {
                entry.mark_finish_recovered_idle_requested();
            }
            return ControlAnswer {
                outcome: ControlOutcome::Accepted,
                delivery: None,
                reason: None,
                round_number: None,
                starts_round: false,
            };
        }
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
        let Some(adapter) = self.adapters.get(&record.executor_kind) else {
            return unavailable(ControlReason::ControlChannelLost);
        };
        bounded_control(adapter.as_ref(), execution_ref, request).await
    }
}

/// Sample each configured adapter once without waiting on native I/O.
///
/// Only the serialized driver's `control_available` flag is sampled — never an Execution
/// state — so a heartbeat carries freshness (the Task IDs whose native control channel is
/// currently usable) rather than a business transition.
pub(super) fn live_control_task_ids(core: &RuntimeCore) -> Vec<protocol::TaskId> {
    let registry = &core.registry;
    let control_lost = |task_id: &protocol::TaskId| {
        registry
            .get(task_id)
            .is_some_and(|entry| entry.control_lost())
    };
    let mut ids = Vec::new();
    for adapter in core.adapters.values() {
        ids.extend(adapter.live_control_task_ids(&control_lost));
    }
    ids
}

async fn bounded_control(
    adapter: &dyn ExecutorAdapter,
    execution_ref: &protocol::ExecutionRef,
    request: &TaskControlPayload,
) -> ControlAnswer {
    let bound = Duration::from_millis(NATIVE_CONTROL_BOUND_MS) + CONTROL_MARGIN;
    match tokio::time::timeout(bound, adapter.control(execution_ref, request)).await {
        Ok(answer) => answer,
        Err(_) => uncertain_delivery(),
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
