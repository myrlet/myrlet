//! In-memory relay of live Task control requests to the claiming Worker
//! (`worker-protocol.md#live-harness-control`).
//!
//! Live control requests are serialized per Task through a small bounded in-memory gate:
//! at most one request frame for a Task is outstanding to its Worker at a time, and at most
//! [`MAX_TASK_CONTROL_WAITERS`](protocol::MAX_TASK_CONTROL_WAITERS) later requests wait briefly
//! behind it, each with its own stable `requestId` and reply. Requests are never merged into a
//! synthetic batch. The existing per-Worker aggregate safety bound
//! [`MAX_PENDING_CONTROLS_PER_WORKER`](protocol::MAX_PENDING_CONTROLS_PER_WORKER) caps all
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

mod dispatch;
mod gate;
mod reply;
mod submit;
mod waiter;

#[cfg(test)]
mod tests;

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use gate::RelayState;

#[cfg(test)]
use crate::state::Outbound;
#[cfg(test)]
use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlPayload,
    TaskControlReply, TaskId, WorkerId, MAX_PENDING_CONTROLS_PER_WORKER, MAX_TASK_CONTROL_WAITERS,
};
#[cfg(test)]
use std::sync::Arc;

pub use waiter::{ControlGuard, ControlWaiter};

/// The in-memory per-Task control gate of every Worker.
pub struct ControlRelay {
    reply_timeout: Duration,
    state: Mutex<RelayState>,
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
}
