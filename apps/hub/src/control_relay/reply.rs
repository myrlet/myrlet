//! Worker replies, connection loss, and abandoned waiters.

use std::collections::VecDeque;
use std::sync::Arc;

use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlReply, TaskId,
    WorkerId,
};

use super::dispatch::{cleanup, promote};
use super::gate::WorkerGates;
use super::waiter::EntryKey;
use super::ControlRelay;

/// How one live entry was removed by its waiter.
pub(super) enum Abandoned {
    Absent,
    Waiting,
    Active { written: bool },
}

impl ControlRelay {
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
    pub(super) fn claim_write(&self, key: &EntryKey) -> bool {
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
    pub(super) fn abandon(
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
