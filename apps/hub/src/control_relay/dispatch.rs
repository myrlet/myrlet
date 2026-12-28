//! Activate one queued control frame and drop empty gates.

use std::sync::Arc;

use protocol::{ControlAnswer, ControlOutcome, ControlReason, TaskId, WorkerId};

use super::gate::{Gate, Pending, RelayState};
use super::waiter::{ControlGuard, EntryKey};
use super::ControlRelay;
use crate::state::Outbound;

/// Queue the frame of `entry` as the active request of its Task.
pub(super) fn activate(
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
pub(super) fn promote(
    relay: &Arc<ControlRelay>,
    worker_id: &WorkerId,
    task_id: &TaskId,
    gate: &mut Gate,
) {
    while gate.active.is_none() {
        let Some(entry) = gate.waiting.pop_front() else {
            return;
        };
        activate(relay, worker_id, task_id, gate, entry);
    }
}

/// Drop empty Task gates and Workers from the relay.
pub(super) fn cleanup(state: &mut RelayState, worker_id: &WorkerId) {
    if let Some(worker) = state.workers.get_mut(worker_id) {
        worker.gates.retain(|_, gate| !gate.is_empty());
        if worker.gates.is_empty() {
            state.workers.remove(worker_id);
        }
    }
}
