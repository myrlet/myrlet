//! Inbound Worker WSS frames: liveness heartbeats and cancellation answers.
//!
//! The frame set is the closed 9-kind matrix; `worker.hello` is consumed by the handshake,
//! and inventory arrives only by reconnect, so no frame mutates the stored inventory here.
//!
//! Every state-mutating frame is fenced: it takes the per-Worker connection fence, re-checks
//! that this session is still the Worker's current connection, and performs its one Hub
//! mutation under that same fence. A session superseded by `register_connection` while the
//! frame was already read therefore performs no heartbeat write, cancellation mutation, or
//! reply-driven ACK transition (`worker-protocol.md#current-connection`).
//!
//! The mutation is separated from the socket so the fencing decision can be exercised
//! without a live WebSocket.

use axum::extract::ws::{Message, WebSocket};
use myrlet_protocol::{
    HubHeartbeatAckPayload, TaskCancelledAckPayload, TaskCancelledPayload, WorkerId,
    WorkerWireEnvelope, WorkerWireKind, WORKER_PROTOCOL_VERSION,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{build_hub_frame, send_message};
use crate::state::{now_ms, HubState};

/// Outcome of handling one inbound Worker WSS frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameOutcome {
    Accepted,
    Ignored,
    Close,
}

/// Effect of one frame after the fencing decision, before any socket write.
#[derive(Debug, PartialEq)]
pub(super) enum Dispatched {
    /// Accepted with no reply (e.g. an out-of-matrix population kind).
    Accepted,
    /// Malformed, foreign, or otherwise inapplicable; no mutation and no reply.
    Ignored,
    /// The session was superseded before mutation: no mutation and no reply.
    Superseded,
    /// `worker.bye`: end the session after this frame.
    Close,
    /// The session is current; the Hub mutated and should acknowledge with this frame.
    Reply {
        kind: WorkerWireKind,
        payload: Value,
    },
}

/// Apply one authenticated, current-connection Worker frame to the socket.
pub(super) async fn handle_frame(
    state: &HubState,
    socket: &mut WebSocket,
    worker_id: &WorkerId,
    connection_id: &str,
    text: &str,
) -> FrameOutcome {
    let Ok(frame) = serde_json::from_str::<WorkerWireEnvelope>(text) else {
        return FrameOutcome::Ignored;
    };
    if frame.v != WORKER_PROTOCOL_VERSION || &frame.worker_id != worker_id {
        return FrameOutcome::Ignored; // a foreign frame never mutates Hub state
    }
    let now = now_ms();
    match dispatch(
        state,
        worker_id,
        connection_id,
        frame.kind,
        frame.payload,
        now,
    )
    .await
    {
        Dispatched::Accepted => FrameOutcome::Accepted,
        Dispatched::Ignored | Dispatched::Superseded => FrameOutcome::Ignored,
        Dispatched::Close => FrameOutcome::Close,
        Dispatched::Reply { kind, payload } => {
            if let Some(frame) = build_hub_frame(kind, worker_id, now, payload) {
                if send_message(socket, Message::Text(frame)).await.is_err() {
                    return FrameOutcome::Close;
                }
            }
            FrameOutcome::Accepted
        }
    }
}

/// Decide and (when current) perform the one Hub mutation a frame implies.
///
/// The fence is held only for the current-connection re-check and the mutation; the reply is
/// written later by [`handle_frame`], so a slow socket never blocks a newer connection's
/// `register_connection`.
pub(super) async fn dispatch(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    kind: WorkerWireKind,
    payload: Value,
    now: i64,
) -> Dispatched {
    match kind {
        WorkerWireKind::WorkerHeartbeat => heartbeat(state, worker_id, connection_id, now).await,
        WorkerWireKind::TaskCancelled => {
            cancelled(state, worker_id, connection_id, payload, now).await
        }
        WorkerWireKind::WorkerBye => Dispatched::Close,
        _ => Dispatched::Accepted,
    }
}

/// Record liveness **only** while this session is still current, then acknowledge.
async fn heartbeat(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    now: i64,
) -> Dispatched {
    let worker = worker_id.clone();
    let recorded = fenced_mutation(state, worker_id, connection_id, || async move {
        state.store.touch_worker_seen(worker, now).await
    })
    .await;
    let Some(seen) = recorded else {
        return Dispatched::Superseded;
    };
    if seen.is_err() {
        tracing::debug!("worker heartbeat could not be recorded");
    }
    Dispatched::Reply {
        kind: WorkerWireKind::HubHeartbeatAck,
        payload: to_value(HubHeartbeatAckPayload {
            server_time_ms: now,
        }),
    }
}

/// Record the cancellation answer **only** while this session is still current.
async fn cancelled(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    payload: Value,
    now: i64,
) -> Dispatched {
    let Some(cancelled) = decode::<TaskCancelledPayload>(payload) else {
        return Dispatched::Ignored;
    };
    let worker = worker_id.clone();
    let report = cancelled.clone();
    let record = fenced_mutation(state, worker_id, connection_id, || async move {
        state
            .store
            .record_cancellation_report(worker, report, now)
            .await
    })
    .await;
    let Some(record) = record else {
        return Dispatched::Superseded;
    };
    let (recorded, event) = record.unwrap_or((false, None));
    state.publish_event(event);
    Dispatched::Reply {
        kind: WorkerWireKind::TaskCancelledAck,
        payload: to_value(TaskCancelledAckPayload {
            task_id: cancelled.task_id,
            recorded,
        }),
    }
}

/// Run one Hub mutation under the per-Worker fence, but only when `connection_id` is still
/// the Worker's current connection at the moment the fence is held. `None` means a newer
/// connection was installed, so the frame must have no effect.
///
/// The re-check and the mutation share one critical section with
/// `HubState::register_connection`; the future produced by `mutate` is polled under the
/// fence, so installation cannot interleave between the check and the write.
async fn fenced_mutation<T, F, Fut>(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    mutate: F,
) -> Option<T>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = T>,
{
    let _fence = state.fence(worker_id).await;
    if !state.is_current_connection(worker_id, connection_id) {
        return None;
    }
    Some(mutate().await)
}

fn to_value<T: serde::Serialize>(payload: T) -> Value {
    serde_json::to_value(payload).unwrap_or(Value::Null)
}

fn decode<T: DeserializeOwned>(payload: Value) -> Option<T> {
    serde_json::from_value(payload).ok()
}

#[cfg(test)]
mod tests;
