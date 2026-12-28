//! The HTTP-side waiter and the guard that discards a stale queued frame.

use std::sync::Arc;

use protocol::{ControlAnswer, ControlOutcome, ControlReason, TaskId, WorkerId};
use tokio::sync::oneshot;

use super::reply::Abandoned;
use super::ControlRelay;

#[derive(Clone)]
pub(super) struct EntryKey {
    pub(super) relay: Arc<ControlRelay>,
    pub(super) worker_id: WorkerId,
    pub(super) slot: TaskId,
    pub(super) message_id: String,
}

/// Rides with a queued `task.control` frame so the socket can discard a stale one.
pub struct ControlGuard {
    pub(super) key: EntryKey,
}

impl ControlGuard {
    /// Whether the frame may still be written; marks its entry written when it may.
    pub fn claim_write(&self) -> bool {
        self.key.relay.claim_write(&self.key)
    }
}

/// The HTTP side of one submitted request. Dropping it removes a still-pending entry, so an
/// abandoned request never lingers and its frame can never be queued or written later.
impl std::fmt::Debug for ControlWaiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlWaiter")
            .field("task_id", &self.task_id)
            .field("message_id", &self.message_id)
            .finish()
    }
}

pub struct ControlWaiter {
    pub(super) relay: Arc<ControlRelay>,
    pub(super) worker_id: WorkerId,
    pub(super) task_id: TaskId,
    pub(super) message_id: String,
    pub(super) receiver: Option<oneshot::Receiver<ControlAnswer>>,
}

impl ControlWaiter {
    pub(super) fn new(
        relay: &Arc<ControlRelay>,
        worker_id: &WorkerId,
        task_id: &TaskId,
        message_id: String,
        receiver: oneshot::Receiver<ControlAnswer>,
    ) -> Self {
        Self {
            relay: Arc::clone(relay),
            worker_id: worker_id.clone(),
            task_id: task_id.clone(),
            message_id,
            receiver: Some(receiver),
        }
    }

    /// Wait for the Worker answer within the relay's reply timeout.
    pub async fn wait(mut self) -> ControlAnswer {
        let Some(mut receiver) = self.receiver.take() else {
            return lost();
        };
        let timeout = self.relay.reply_timeout;
        match tokio::time::timeout(timeout, &mut receiver).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => lost(),
            Err(_) => match self
                .relay
                .abandon(&self.worker_id, &self.task_id, &self.message_id)
            {
                // The request timed out while still waiting behind the active request; its
                // frame was never written, so it was rejected before delivery.
                Abandoned::Waiting => {
                    ControlAnswer::bare(ControlOutcome::Rejected, ControlReason::ControlBusy)
                }
                Abandoned::Active { written: true } => {
                    ControlAnswer::bare(ControlOutcome::Uncertain, ControlReason::ReplyTimeout)
                }
                // The frame was queued but the socket never marked it written; dropping the
                // entry makes the stale frame discard, so nothing was delivered.
                Abandoned::Active { written: false } => {
                    ControlAnswer::bare(ControlOutcome::Unavailable, ControlReason::WorkerOffline)
                }
                // Settled concurrently with the timeout: the answer is already in the channel.
                Abandoned::Absent => receiver.try_recv().unwrap_or_else(|_| lost()),
            },
        }
    }
}

impl Drop for ControlWaiter {
    fn drop(&mut self) {
        self.relay
            .abandon(&self.worker_id, &self.task_id, &self.message_id);
    }
}

/// The entry vanished without an answer; its delivery cannot be known.
fn lost() -> ControlAnswer {
    ControlAnswer::bare(ControlOutcome::Uncertain, ControlReason::ConnectionChanged)
}
