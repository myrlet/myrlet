//! In-memory relay of live Task control requests to the claiming Worker
//! (`worker-protocol.md#live-harness-control`).
//!
//! Each outstanding request is one pending entry keyed by `(workerId, taskId)` and whether it
//! is a status read: at most one mutating request and one status read per Task, and
//! [`MAX_PENDING_CONTROLS_PER_WORKER`] entries per Worker. A status read never makes a
//! mutating request busy (Web polling cannot turn a user's Pause into `controlBusy`), nor
//! the reverse; the Worker serializes them per Task. An entry records the request
//! frame's `messageId`, the connection it was queued on, and whether its frame was written
//! to the socket. It lives only here and is removed when it is answered, times out, its
//! connection ends, or its waiter is dropped. Nothing is persisted.
//!
//! **Stale discard.** The queued frame carries a [`ControlGuard`]; the socket loop asks it
//! before writing. A frame whose entry is already gone is discarded, so a request the
//! Client already saw as `uncertain` is never delivered late. The written flag is set under
//! the same lock as removal, so "written" and "removed" are totally ordered.
//!
//! **Connection fencing.** A reply is accepted only from the connection the request was
//! queued on, matching `replyTo`, `requestId` and `operation`. When that connection ends
//! or is replaced, an unwritten entry answers `unavailable` (`workerOffline`, nothing was
//! sent) and a written one `uncertain` (`connectionChanged`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use myrlet_protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlPayload,
    TaskControlReply, TaskId, WorkerId, MAX_PENDING_CONTROLS_PER_WORKER,
};
use tokio::sync::oneshot;

/// One outstanding request.
struct Pending {
    request_id: String,
    operation: ControlOperation,
    message_id: String,
    connection_id: String,
    written: bool,
    answer: oneshot::Sender<ControlAnswer>,
}

/// One Task's request slot: its status read, or its one mutating request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Slot {
    task_id: TaskId,
    read: bool,
}

impl Slot {
    fn of(task_id: &TaskId, operation: ControlOperation) -> Self {
        Self {
            task_id: task_id.clone(),
            read: operation == ControlOperation::Status,
        }
    }
}

/// The pending control entries of every Worker.
pub struct ControlRelay {
    reply_timeout: Duration,
    pending: Mutex<HashMap<WorkerId, HashMap<Slot, Pending>>>,
}

impl ControlRelay {
    /// A relay that waits `reply_timeout` for each Worker answer.
    pub fn new(reply_timeout: Duration) -> Self {
        Self {
            reply_timeout,
            pending: Mutex::default(),
        }
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<WorkerId, HashMap<Slot, Pending>>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Register one request about to be queued on `connection_id` as frame `message_id`.
    ///
    /// The busy checks run here, before any frame exists, so a refused request sends
    /// nothing.
    pub(crate) fn begin(
        self: &Arc<Self>,
        worker_id: &WorkerId,
        connection_id: &str,
        request: &TaskControlPayload,
        message_id: &str,
    ) -> Result<(ControlGuard, ControlWaiter), ControlAnswer> {
        let mut entries = self.entries();
        let worker = entries.entry(worker_id.clone()).or_default();
        let slot = Slot::of(&request.task_id, request.operation);
        if let Some(existing) = worker.get(&slot) {
            let reason = if existing.request_id == request.request_id {
                (ControlOutcome::Uncertain, ControlReason::RequestInFlight)
            } else {
                (ControlOutcome::Rejected, ControlReason::ControlBusy)
            };
            return Err(ControlAnswer::bare(reason.0, reason.1));
        }
        if worker.len() >= MAX_PENDING_CONTROLS_PER_WORKER {
            return Err(ControlAnswer::bare(
                ControlOutcome::Rejected,
                ControlReason::ControlBusy,
            ));
        }
        let (answer, receiver) = oneshot::channel();
        worker.insert(
            slot.clone(),
            Pending {
                request_id: request.request_id.clone(),
                operation: request.operation,
                message_id: message_id.to_owned(),
                connection_id: connection_id.to_owned(),
                written: false,
                answer,
            },
        );
        let key = EntryKey {
            relay: Arc::clone(self),
            worker_id: worker_id.clone(),
            slot,
            message_id: message_id.to_owned(),
        };
        Ok((
            ControlGuard { key: key.clone() },
            ControlWaiter {
                key,
                receiver: Some(receiver),
            },
        ))
    }

    /// Deliver one Worker reply received on `connection_id`; `false` means it matched no
    /// outstanding request and was ignored.
    pub(crate) fn deliver(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        reply_to: &str,
        reply: TaskControlReply,
    ) -> bool {
        let mut entries = self.entries();
        let Some(worker) = entries.get_mut(worker_id) else {
            return false;
        };
        let slot = Slot::of(&reply.task_id, reply.operation);
        let matches = worker.get(&slot).is_some_and(|pending| {
            pending.message_id == reply_to
                && pending.connection_id == connection_id
                && pending.request_id == reply.request_id
                && pending.operation == reply.operation
        });
        if !matches {
            return false;
        }
        let Some(pending) = worker.remove(&slot) else {
            return false;
        };
        if worker.is_empty() {
            entries.remove(worker_id);
        }
        let _ = pending.answer.send(ControlAnswer {
            outcome: reply.outcome,
            delivery: reply.delivery,
            reason: reply.reason,
            state: reply.state,
        });
        true
    }

    /// Settle every entry queued on a connection that ended or was replaced.
    pub(crate) fn connection_ended(&self, worker_id: &WorkerId, connection_id: &str) {
        let mut entries = self.entries();
        let Some(worker) = entries.get_mut(worker_id) else {
            return;
        };
        let ended: Vec<Slot> = worker
            .iter()
            .filter(|(_, pending)| pending.connection_id == connection_id)
            .map(|(slot, _)| slot.clone())
            .collect();
        for slot in ended {
            if let Some(pending) = worker.remove(&slot) {
                let answer = if pending.written {
                    ControlAnswer::bare(ControlOutcome::Uncertain, ControlReason::ConnectionChanged)
                } else {
                    ControlAnswer::bare(ControlOutcome::Unavailable, ControlReason::WorkerOffline)
                };
                let _ = pending.answer.send(answer);
            }
        }
        if worker.is_empty() {
            entries.remove(worker_id);
        }
    }

    /// Mark the frame written if its entry is still pending; `false` means discard it.
    fn claim_write(&self, key: &EntryKey) -> bool {
        let mut entries = self.entries();
        match entries
            .get_mut(&key.worker_id)
            .and_then(|worker| worker.get_mut(&key.slot))
        {
            Some(pending) if pending.message_id == key.message_id => {
                pending.written = true;
                true
            }
            _ => false,
        }
    }

    /// Remove the entry if it is still the one `key` names.
    fn remove(&self, key: &EntryKey) -> bool {
        let mut entries = self.entries();
        let Some(worker) = entries.get_mut(&key.worker_id) else {
            return false;
        };
        let same = worker
            .get(&key.slot)
            .is_some_and(|pending| pending.message_id == key.message_id);
        if same {
            worker.remove(&key.slot);
        }
        if worker.is_empty() {
            entries.remove(&key.worker_id);
        }
        same
    }

    /// Number of outstanding entries for one Worker.
    pub fn pending_for(&self, worker_id: &WorkerId) -> usize {
        self.entries().get(worker_id).map_or(0, HashMap::len)
    }
}

#[derive(Clone)]
struct EntryKey {
    relay: Arc<ControlRelay>,
    worker_id: WorkerId,
    slot: Slot,
    message_id: String,
}

/// Rides with a queued `task.control` frame so the socket can discard a stale one.
pub struct ControlGuard {
    key: EntryKey,
}

impl ControlGuard {
    /// Whether the frame may still be written; marks its entry written when it may.
    pub fn claim_write(&self) -> bool {
        self.key.relay.claim_write(&self.key)
    }
}

/// The HTTP side of one pending entry. Dropping it removes the entry, so an abandoned
/// request never lingers and its queued frame is discarded.
pub struct ControlWaiter {
    key: EntryKey,
    receiver: Option<oneshot::Receiver<ControlAnswer>>,
}

impl ControlWaiter {
    /// Wait for the Worker answer within the relay's reply timeout.
    pub async fn wait(mut self) -> ControlAnswer {
        let Some(mut receiver) = self.receiver.take() else {
            return lost();
        };
        let timeout = self.key.relay.reply_timeout;
        match tokio::time::timeout(timeout, &mut receiver).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => lost(),
            Err(_) => {
                if self.key.relay.remove(&self.key) {
                    return ControlAnswer::bare(
                        ControlOutcome::Uncertain,
                        ControlReason::ReplyTimeout,
                    );
                }
                // Settled concurrently with the timeout: the answer is already in the channel.
                receiver.try_recv().unwrap_or_else(|_| lost())
            }
        }
    }
}

impl Drop for ControlWaiter {
    fn drop(&mut self) {
        self.key.relay.remove(&self.key);
    }
}

/// The entry vanished without an answer; its delivery cannot be known.
fn lost() -> ControlAnswer {
    ControlAnswer::bare(ControlOutcome::Uncertain, ControlReason::ConnectionChanged)
}

#[cfg(test)]
mod tests;
