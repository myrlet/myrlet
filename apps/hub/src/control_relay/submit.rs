//! Admission of one live control request into a Task gate.

use std::collections::VecDeque;
use std::sync::Arc;

use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlPayload, WorkerId,
    MAX_PENDING_CONTROLS_PER_WORKER, MAX_TASK_CONTROL_WAITERS,
};
use tokio::sync::{mpsc, oneshot};

use super::dispatch::{activate, cleanup};
use super::gate::Pending;
use super::waiter::ControlWaiter;
use super::ControlRelay;
use crate::state::Outbound;

impl ControlRelay {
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
}
