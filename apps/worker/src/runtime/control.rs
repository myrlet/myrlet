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

use execution::{ExecutorAdapter, LocalTaskRecord};
use protocol::{
    ControlAnswer, ControlOutcome, ControlReason, TaskControlPayload, TaskControlReply,
    NATIVE_CONTROL_BOUND_MS,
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
        bounded_control(adapter.as_ref(), execution_ref, request).await
    }
}

/// One adapter control call within the native bound plus the runtime's margin.
/// The latest observation of each live manual execution, across every configured Executor.
///
/// This is in-memory only and never waits on native I/O, so it is safe to sample while the
/// session keeps its lease. An execution whose control was lost reports nothing.
pub(super) fn execution_states(core: &RuntimeCore) -> Vec<protocol::ExecutionStateSample> {
    let adapters: Vec<Arc<dyn ExecutorAdapter>> = {
        let state = core.state();
        state.adapters.values().cloned().collect()
    };
    let registry = &core.registry;
    let mut samples = Vec::new();
    for adapter in adapters {
        let control_lost = |task_id: &protocol::TaskId| {
            registry
                .get(task_id)
                .is_some_and(|entry| entry.control_lost())
        };
        for (task_id, state) in adapter.execution_states(&control_lost) {
            samples.push(protocol::ExecutionStateSample { task_id, state });
        }
    }
    samples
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
