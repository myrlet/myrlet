//! Per-Task control gates. One active request and a bounded waiting queue.

use std::collections::{HashMap, VecDeque};

use protocol::{ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskId, WorkerId};
use tokio::sync::{mpsc, oneshot};

use crate::state::Outbound;

/// One control request held by the per-Task gate.
pub(super) struct Pending {
    pub(super) request_id: String,
    pub(super) operation: ControlOperation,
    pub(super) message_id: String,
    pub(super) connection_id: String,
    pub(super) written: bool,
    /// The pre-encoded frame; taken when the entry becomes active and is queued.
    pub(super) frame: String,
    pub(super) tx: mpsc::Sender<Outbound>,
    pub(super) answer: oneshot::Sender<ControlAnswer>,
    /// Set on an Interrupt entry: its barrier sequence within this Task's gate.
    pub(super) interrupt_seq: Option<u64>,
    /// Set on an Append queued behind an Interrupt barrier: the Interrupt's sequence.
    pub(super) barrier: Option<u64>,
}

/// The bounded gate of one Task: one active request and up to
/// [`MAX_TASK_CONTROL_WAITERS`](protocol::MAX_TASK_CONTROL_WAITERS) waiting requests in arrival
/// order.
#[derive(Default)]
pub(super) struct Gate {
    pub(super) active: Option<Pending>,
    pub(super) waiting: VecDeque<Pending>,
    pub(super) next_interrupt_seq: u64,
}

impl Gate {
    /// Fail every waiting Append still bounded by an Interrupt barrier that did not
    /// confirm. Their frames were never written and must not execute later.
    pub(super) fn fail_barrier(&mut self, seq: u64) {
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

    pub(super) fn pending_count(&self) -> usize {
        usize::from(self.active.is_some()) + self.waiting.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.active.is_none() && self.waiting.is_empty()
    }
}

#[derive(Default)]
pub(super) struct WorkerGates {
    pub(super) gates: HashMap<TaskId, Gate>,
}

impl WorkerGates {
    pub(super) fn total(&self) -> usize {
        self.gates.values().map(Gate::pending_count).sum()
    }
}

#[derive(Default)]
pub(super) struct RelayState {
    pub(super) workers: HashMap<WorkerId, WorkerGates>,
}
