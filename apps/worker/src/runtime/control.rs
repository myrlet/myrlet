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
//! The runtime checkpoints the adapter's request window under the same control lock
//! that orders dispatch. Recovery never sends a pending request to the adapter.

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
        self.apply_control(&request.task_id, request).await
    }

    /// Apply one live control request to this Worker's claimed execution for `task_id`.
    ///
    /// Hub-relayed requests and execution-local `done --close` share this one path, so the
    /// serialized driver's Close latch, drain, and settlement rules are identical.
    pub(super) async fn apply_control(
        &self,
        task_id: &protocol::TaskId,
        request: &TaskControlPayload,
    ) -> ControlAnswer {
        let entry = self.registry.get(task_id);
        let _guard = match &entry {
            Some(entry) => Some(entry.control.lock().await),
            None => None,
        };
        let Some(record) = self.store.get(task_id) else {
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
        // Only a shim can preserve native stdin across Worker restart. Other
        // adapters own their live request handling for the process lifetime.
        if record.shim_socket.is_none() {
            return bounded_control(adapter.as_ref(), execution_ref, request).await;
        }
        let intent = request.clone();
        let registration = super::blocking::run_store(Arc::clone(&self.store), move |store| {
            let mut retry = Some(unavailable(ControlReason::NoLiveExecution));
            store.update(&intent.task_id, |record| {
                retry = record.register_control(&intent);
            })?;
            Ok(retry)
        })
        .await;
        match registration {
            Ok(None) => {}
            Ok(Some(answer)) => return answer,
            Err(error) => {
                tracing::warn!(%task_id, %error, "control intent checkpoint failed");
                return uncertain_delivery();
            }
        }

        let answer = bounded_control(adapter.as_ref(), execution_ref, request).await;
        let request_id = request.request_id.clone();
        let checkpoint = answer.clone();
        match super::blocking::update_record(
            Arc::clone(&self.store),
            task_id.clone(),
            move |record| {
                record.record_control(&request_id, checkpoint);
            },
        )
        .await
        {
            Ok(Some(_)) => answer,
            Ok(None) => uncertain_delivery(),
            Err(error) => {
                tracing::warn!(%task_id, %error, "control answer checkpoint failed");
                uncertain_delivery()
            }
        }
    }
}

/// Sample every adapter instance bound to an active Task without waiting on native I/O.
///
/// Only the serialized driver's `control_available` flag is sampled — never an Execution
/// state — so a heartbeat carries freshness (the Task IDs whose native control channel is
/// currently usable) rather than a business transition. Adapters retired from the current
/// configuration remain reachable through their live Task entries after a reload.
pub(super) fn live_control_task_ids(core: &RuntimeCore) -> Vec<protocol::TaskId> {
    let registry = &core.registry;
    let control_lost = |task_id: &protocol::TaskId| {
        registry
            .get(task_id)
            .is_some_and(|entry| entry.control_lost())
    };
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for adapter in registry.adapters() {
        for task_id in adapter.live_control_task_ids(&control_lost) {
            if seen.insert(task_id.clone()) {
                ids.push(task_id);
            }
        }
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
