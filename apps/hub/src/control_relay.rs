//! In-memory relay of live Task control requests to the claiming Worker
//! (`worker-protocol.md#live-harness-control`).
//!
//! Live control requests are serialized per Task through a small bounded in-memory gate:
//! at most one request frame for a Task is outstanding to its Worker at a time, and at most
//! [`MAX_TASK_CONTROL_WAITERS`] later requests wait briefly behind it, each with its own
//! stable `requestId` and reply. Requests are never merged into a synthetic batch. The
//! existing per-Worker aggregate safety bound [`MAX_PENDING_CONTROLS_PER_WORKER`] caps all
//! active and waiting entries per Worker.
//!
//! Each active entry records the request frame's `messageId`, the connection it was queued
//! on, and whether its frame was written to the socket. It lives only here and is removed
//! when answered, timed out, its connection ends, or its waiter is dropped. Nothing is
//! persisted; a Hub restart discards every waiter.
//!
//! **Stale discard.** The queued frame carries a [`ControlGuard`]; the socket loop asks it
//! before writing. A frame whose entry is already gone (timed out, cancelled, or preempted)
//! is discarded, so it is never delivered late. A waiting entry has no frame queued until it
//! becomes active. A timeout before the frame is written answers `unavailable`
//! (`workerOffline`), while a timeout after it was written answers `uncertain`
//! (`replyTimeout`).
//!
//! **Connection fencing.** A reply is accepted only from the connection the request was
//! queued on, matching `replyTo`, `requestId` and `operation`. When that connection ends or
//! is replaced, an unwritten entry answers `unavailable` (`workerOffline`), a written one
//! `uncertain` (`connectionChanged`), and waiting entries bound to it answer `unavailable`
//! (`workerOffline`). No waiting frame is moved to a replacement connection.
//!
//! **Interrupt barrier.** An incoming `interrupt` preempts every waiting Append whose frame
//! has not been written (and an active Append whose frame is still unwritten) with
//! `rejected` (`supersededByInterrupt`). It becomes a barrier: Append requests arriving
//! behind it wait until the Interrupt is confirmed `accepted`; if the Interrupt is
//! unsupported, rejected, uncertain, timed out, abandoned, or cut off by connection loss,
//! those waiting Appends fail without delivery (`interruptFailed`). An already-written
//! Append retains its original answer semantics.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlPayload,
    TaskControlReply, TaskId, WorkerId, MAX_PENDING_CONTROLS_PER_WORKER, MAX_TASK_CONTROL_WAITERS,
};
use tokio::sync::{mpsc, oneshot};

use crate::state::Outbound;

/// One control request held by the per-Task gate.
struct Pending {
    request_id: String,
    operation: ControlOperation,
    message_id: String,
    connection_id: String,
    written: bool,
    /// The pre-encoded frame; taken when the entry becomes active and is queued.
    frame: String,
    tx: mpsc::Sender<Outbound>,
    answer: oneshot::Sender<ControlAnswer>,
    /// Set on an Interrupt entry: its barrier sequence within this Task's gate.
    interrupt_seq: Option<u64>,
    /// Set on an Append queued behind an Interrupt barrier: the Interrupt's sequence.
    barrier: Option<u64>,
}

/// The bounded gate of one Task: one active request and up to [`MAX_TASK_CONTROL_WAITERS`]
/// waiting requests in arrival order.
#[derive(Default)]
struct Gate {
    active: Option<Pending>,
    waiting: VecDeque<Pending>,
    next_interrupt_seq: u64,
}

impl Gate {
    /// Fail every waiting Append still bounded by an Interrupt barrier that did not
    /// confirm. Their frames were never written and must not execute later.
    fn fail_barrier(&mut self, seq: u64) {
        let mut kept = VecDeque::with_capacity(self.waiting.len());
        while let Some(waiting) = self.waiting.pop_front() {
            if waiting.barrier == Some(seq) && waiting.operation == ControlOperation::Append {
                let _ = waiting.answer.send(ControlAnswer::bare(
                    ControlOutcome::Rejected,
                    ControlReason::InterruptFailed,
                ));
            } else {
                kept.push_back(waiting);
            }
        }
        self.waiting = kept;
    }

    fn pending_count(&self) -> usize {
        usize::from(self.active.is_some()) + self.waiting.len()
    }

    fn is_empty(&self) -> bool {
        self.active.is_none() && self.waiting.is_empty()
    }
}

#[derive(Default)]
struct WorkerGates {
    gates: HashMap<TaskId, Gate>,
}

impl WorkerGates {
    fn total(&self) -> usize {
        self.gates.values().map(Gate::pending_count).sum()
    }
}

#[derive(Default)]
struct RelayState {
    workers: HashMap<WorkerId, WorkerGates>,
}

/// The in-memory per-Task control gate of every Worker.
pub struct ControlRelay {
    reply_timeout: Duration,
    state: Mutex<RelayState>,
}

/// How one live entry was removed by its waiter.
enum Abandoned {
    Absent,
    Waiting,
    Active { written: bool },
}

impl ControlRelay {
    /// A relay that waits `reply_timeout` for each Worker answer.
    pub fn new(reply_timeout: Duration) -> Self {
        Self {
            reply_timeout,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RelayState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Submit one control request for `worker_id` on its current connection.
    ///
    /// The request becomes the Task's active request immediately when the gate is free and
    /// its frame is queued on `tx`; otherwise it waits bounded behind the active request.
    /// A refused request sends nothing.
    pub(crate) fn submit(
        self: &Arc<Self>,
        worker_id: &WorkerId,
        connection_id: &str,
        tx: mpsc::Sender<Outbound>,
        request: &TaskControlPayload,
        message_id: &str,
        frame: String,
    ) -> Result<ControlWaiter, ControlAnswer> {
        let mut state = self.lock();
        let worker = state.workers.entry(worker_id.clone()).or_default();
        if worker.total() >= MAX_PENDING_CONTROLS_PER_WORKER {
            drop(state);
            cleanup(&mut self.lock(), worker_id);
            return Err(ControlAnswer::bare(
                ControlOutcome::Rejected,
                ControlReason::ControlBusy,
            ));
        }
        let gate = worker.gates.entry(request.task_id.clone()).or_default();
        let in_flight = gate
            .active
            .as_ref()
            .is_some_and(|pending| pending.request_id == request.request_id)
            || gate
                .waiting
                .iter()
                .any(|pending| pending.request_id == request.request_id);
        if in_flight {
            drop(state);
            cleanup(&mut self.lock(), worker_id);
            return Err(ControlAnswer::bare(
                ControlOutcome::Uncertain,
                ControlReason::RequestInFlight,
            ));
        }
        let (answer, receiver) = oneshot::channel();
        let mut entry = Pending {
            request_id: request.request_id.clone(),
            operation: request.operation,
            message_id: message_id.to_owned(),
            connection_id: connection_id.to_owned(),
            written: false,
            frame,
            tx,
            answer,
            interrupt_seq: None,
            barrier: None,
        };
        if request.operation == ControlOperation::Interrupt {
            // Decide first whether this Interrupt fits: it either becomes active (the gate
            // is free, or its active Append frame is still unwritten and preempted) or it
            // waits behind an active request with room for one more waiter. A refused
            // Interrupt must not preempt or fail any existing Append.
            let preempts_active = gate.active.as_ref().is_some_and(|active| {
                active.operation == ControlOperation::Append && !active.written
            });
            if gate.active.is_some()
                && !preempts_active
                && gate.waiting.len() >= MAX_TASK_CONTROL_WAITERS
            {
                return Err(ControlAnswer::bare(
                    ControlOutcome::Rejected,
                    ControlReason::ControlBusy,
                ));
            }
            // Preempt every queued Append whose frame was never written.
            let mut kept = VecDeque::with_capacity(gate.waiting.len());
            while let Some(waiting) = gate.waiting.pop_front() {
                if waiting.operation == ControlOperation::Append {
                    let _ = waiting.answer.send(ControlAnswer::bare(
                        ControlOutcome::Rejected,
                        ControlReason::SupersededByInterrupt,
                    ));
                } else {
                    kept.push_back(waiting);
                }
            }
            gate.waiting = kept;
            if preempts_active {
                if let Some(active) = gate.active.take() {
                    let _ = active.answer.send(ControlAnswer::bare(
                        ControlOutcome::Rejected,
                        ControlReason::SupersededByInterrupt,
                    ));
                }
            }
            gate.next_interrupt_seq += 1;
            entry.interrupt_seq = Some(gate.next_interrupt_seq);
            if gate.active.is_none() {
                let message_id = entry.message_id.clone();
                activate(self, worker_id, &request.task_id, gate, entry);
                drop(state);
                cleanup(&mut self.lock(), worker_id);
                return Ok(ControlWaiter::new(
                    self,
                    worker_id,
                    &request.task_id,
                    message_id,
                    receiver,
                ));
            }
            let message_id = entry.message_id.clone();
            // Queue the Interrupt barrier right after any already waiting Interrupts and
            // ahead of queued Close requests.
            let position = gate
                .waiting
                .iter()
                .position(|pending| pending.operation != ControlOperation::Interrupt)
                .unwrap_or(gate.waiting.len());
            gate.waiting.insert(position, entry);
            drop(state);
            return Ok(ControlWaiter::new(
                self,
                worker_id,
                &request.task_id,
                message_id,
                receiver,
            ));
        }

        // An Append that arrives while an Interrupt is active or waiting is held behind
        // that barrier; a Close keeps its ordinary arrival order.
        if request.operation == ControlOperation::Append {
            let latest_interrupt = gate
                .waiting
                .iter()
                .rev()
                .find_map(|pending| pending.interrupt_seq)
                .or_else(|| {
                    gate.active
                        .as_ref()
                        .filter(|pending| pending.operation == ControlOperation::Interrupt)
                        .and_then(|pending| pending.interrupt_seq)
                });
            entry.barrier = latest_interrupt;
        }
        let message_id = entry.message_id.clone();
        if gate.active.is_none() && gate.waiting.is_empty() {
            activate(self, worker_id, &request.task_id, gate, entry);
            drop(state);
            cleanup(&mut self.lock(), worker_id);
            return Ok(ControlWaiter::new(
                self,
                worker_id,
                &request.task_id,
                message_id,
                receiver,
            ));
        }
        if gate.waiting.len() >= MAX_TASK_CONTROL_WAITERS {
            return Err(ControlAnswer::bare(
                ControlOutcome::Rejected,
                ControlReason::ControlBusy,
            ));
        }
        gate.waiting.push_back(entry);
        drop(state);
        Ok(ControlWaiter::new(
            self,
            worker_id,
            &request.task_id,
            message_id,
            receiver,
        ))
    }

    /// Deliver one Worker reply received on `connection_id`; `false` means it matched no
    /// outstanding active request and was ignored.
    pub(crate) fn deliver(
        self: &Arc<Self>,
        worker_id: &WorkerId,
        connection_id: &str,
        reply_to: &str,
        reply: TaskControlReply,
    ) -> bool {
        let mut state = self.lock();
        let Some(worker) = state.workers.get_mut(worker_id) else {
            return false;
        };
        let Some(gate) = worker.gates.get_mut(&reply.task_id) else {
            return false;
        };
        let matches = gate.active.as_ref().is_some_and(|active| {
            active.message_id == reply_to
                && active.connection_id == connection_id
                && active.request_id == reply.request_id
                && active.operation == reply.operation
        });
        if !matches {
            return false;
        }
        let Some(active) = gate.active.take() else {
            return false;
        };
        let _ = active.answer.send(ControlAnswer {
            outcome: reply.outcome,
            reason: reply.reason,
            round_number: reply.round_number,
            starts_round: reply.starts_round,
        });
        if active.operation == ControlOperation::Interrupt {
            let seq = active.interrupt_seq.unwrap_or(0);
            if reply.outcome == ControlOutcome::Accepted {
                for waiting in gate.waiting.iter_mut() {
                    if waiting.barrier == Some(seq) {
                        waiting.barrier = None;
                    }
                }
            } else {
                gate.fail_barrier(seq);
            }
        }
        promote(self, worker_id, &reply.task_id, gate);
        drop(state);
        cleanup(&mut self.lock(), worker_id);
        true
    }

    /// Settle every entry bound to a connection that ended or was replaced.
    pub(crate) fn connection_ended(self: &Arc<Self>, worker_id: &WorkerId, connection_id: &str) {
        let mut state = self.lock();
        let Some(worker) = state.workers.get_mut(worker_id) else {
            return;
        };
        let task_ids: Vec<TaskId> = worker.gates.keys().cloned().collect();
        let mut answers = Vec::new();
        for task_id in &task_ids {
            let Some(gate) = worker.gates.get_mut(task_id) else {
                continue;
            };
            let mut failed_barriers = Vec::new();
            if gate
                .active
                .as_ref()
                .is_some_and(|active| active.connection_id == connection_id)
            {
                if let Some(active) = gate.active.take() {
                    if let Some(seq) = active.interrupt_seq {
                        failed_barriers.push(seq);
                    }
                    let answer = if active.written {
                        ControlAnswer::bare(
                            ControlOutcome::Uncertain,
                            ControlReason::ConnectionChanged,
                        )
                    } else {
                        ControlAnswer::bare(
                            ControlOutcome::Unavailable,
                            ControlReason::WorkerOffline,
                        )
                    };
                    answers.push((active.answer, answer));
                }
            }
            let mut kept = VecDeque::with_capacity(gate.waiting.len());
            while let Some(waiting) = gate.waiting.pop_front() {
                if waiting.connection_id == connection_id {
                    if let Some(seq) = waiting.interrupt_seq {
                        failed_barriers.push(seq);
                    }
                    answers.push((
                        waiting.answer,
                        ControlAnswer::bare(
                            ControlOutcome::Unavailable,
                            ControlReason::WorkerOffline,
                        ),
                    ));
                } else {
                    kept.push_back(waiting);
                }
            }
            gate.waiting = kept;
            for seq in failed_barriers {
                gate.fail_barrier(seq);
            }
            promote(self, worker_id, task_id, gate);
        }
        drop(state);
        for (answer, reply) in answers {
            let _ = answer.send(reply);
        }
        cleanup(&mut self.lock(), worker_id);
    }

    /// Mark the frame written if its entry is still the active one; `false` means discard.
    fn claim_write(&self, key: &EntryKey) -> bool {
        let mut state = self.lock();
        match state
            .workers
            .get_mut(&key.worker_id)
            .and_then(|worker| worker.gates.get_mut(&key.slot))
            .and_then(|gate| gate.active.as_mut())
        {
            Some(active) if active.message_id == key.message_id => {
                active.written = true;
                true
            }
            _ => false,
        }
    }

    /// Remove one active or waiting entry whose waiter gave up.
    fn abandon(
        self: &Arc<Self>,
        worker_id: &WorkerId,
        task_id: &TaskId,
        message_id: &str,
    ) -> Abandoned {
        let mut state = self.lock();
        let Some(worker) = state.workers.get_mut(worker_id) else {
            return Abandoned::Absent;
        };
        let Some(gate) = worker.gates.get_mut(task_id) else {
            return Abandoned::Absent;
        };
        if let Some(position) = gate
            .waiting
            .iter()
            .position(|pending| pending.message_id == message_id)
        {
            let removed = gate.waiting.remove(position).expect("position exists");
            if let Some(seq) = removed.interrupt_seq {
                gate.fail_barrier(seq);
            }
            drop(state);
            cleanup(&mut self.lock(), worker_id);
            return Abandoned::Waiting;
        }
        if gate
            .active
            .as_ref()
            .is_some_and(|active| active.message_id == message_id)
        {
            let mut written = false;
            if let Some(active) = gate.active.take() {
                written = active.written;
                if let Some(seq) = active.interrupt_seq {
                    gate.fail_barrier(seq);
                }
                drop(active.answer);
            }
            if written {
                // The Worker may still hold the written frame, so the next queued request
                // must not be promoted into a second outstanding frame for this Task. First
                // fail the barriers of any queued Interrupts: an Append behind one of them
                // must not become a retryable ControlBusy and later bypass the unconfirmed
                // Interrupt. Every remaining waiter is unwritten and definitely not delivered.
                let interrupt_seqs: Vec<u64> = gate
                    .waiting
                    .iter()
                    .filter_map(|waiting| waiting.interrupt_seq)
                    .collect();
                for seq in interrupt_seqs {
                    gate.fail_barrier(seq);
                }
                while let Some(waiting) = gate.waiting.pop_front() {
                    let _ = waiting.answer.send(ControlAnswer::bare(
                        ControlOutcome::Rejected,
                        ControlReason::ControlBusy,
                    ));
                }
            } else {
                promote(self, worker_id, task_id, gate);
            }
            drop(state);
            cleanup(&mut self.lock(), worker_id);
            return Abandoned::Active { written };
        }
        Abandoned::Absent
    }

    /// Number of controlled requests (active and waiting) for one Worker.
    pub fn pending_for(&self, worker_id: &WorkerId) -> usize {
        self.lock()
            .workers
            .get(worker_id)
            .map_or(0, WorkerGates::total)
    }
}

/// Queue the frame of `entry` as the active request of its Task.
fn activate(
    relay: &Arc<ControlRelay>,
    worker_id: &WorkerId,
    task_id: &TaskId,
    gate: &mut Gate,
    mut entry: Pending,
) {
    let key = EntryKey {
        relay: Arc::clone(relay),
        worker_id: worker_id.clone(),
        slot: task_id.clone(),
        message_id: entry.message_id.clone(),
    };
    let frame = std::mem::take(&mut entry.frame);
    if entry
        .tx
        .try_send(Outbound {
            frame,
            control: Some(ControlGuard { key }),
        })
        .is_err()
    {
        let seq = entry.interrupt_seq;
        let _ = entry.answer.send(ControlAnswer::bare(
            ControlOutcome::Unavailable,
            ControlReason::WorkerOffline,
        ));
        if let Some(seq) = seq {
            gate.fail_barrier(seq);
        }
        return;
    }
    gate.active = Some(entry);
}

/// Promote waiting entries until one becomes active or none remain.
fn promote(relay: &Arc<ControlRelay>, worker_id: &WorkerId, task_id: &TaskId, gate: &mut Gate) {
    while gate.active.is_none() {
        let Some(entry) = gate.waiting.pop_front() else {
            return;
        };
        activate(relay, worker_id, task_id, gate, entry);
    }
}

/// Drop empty Task gates and Workers from the relay.
fn cleanup(state: &mut RelayState, worker_id: &WorkerId) {
    if let Some(worker) = state.workers.get_mut(worker_id) {
        worker.gates.retain(|_, gate| !gate.is_empty());
        if worker.gates.is_empty() {
            state.workers.remove(worker_id);
        }
    }
}

#[derive(Clone)]
struct EntryKey {
    relay: Arc<ControlRelay>,
    worker_id: WorkerId,
    slot: TaskId,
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
    relay: Arc<ControlRelay>,
    worker_id: WorkerId,
    task_id: TaskId,
    message_id: String,
    receiver: Option<oneshot::Receiver<ControlAnswer>>,
}

impl ControlWaiter {
    fn new(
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

#[cfg(test)]
mod tests;
