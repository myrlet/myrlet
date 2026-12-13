//! Inbound Worker WSS frames: liveness heartbeats, cancellation answers, and live control
//! replies.
//!
//! The frame set is the closed 11-kind matrix (the nine base kinds plus the `task.control` /
//! `task.control_result` pair); `worker.hello` is consumed by the handshake, and inventory
//! arrives only by reconnect, so no frame mutates the stored inventory here.
//!
//! A `task.control_result` writes nothing: it is handed to the in-memory request waiting for
//! it ([`crate::control_relay`]) only when this session is still current and the reply
//! matches that request's `messageId`, `requestId`, `operation` and connection; any other
//! reply is ignored.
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
use protocol::{
    HubHeartbeatAckPayload, TaskCancelledAckPayload, TaskCancelledPayload, TaskControlReply,
    WorkerHeartbeatPayload, WorkerId, WorkerWireEnvelope, WorkerWireKind, WORKER_PROTOCOL_VERSION,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use store::StoreError;

use super::{build_hub_frame, send_message};
use crate::state::{now_ms, HubState};

/// Outcome of handling one inbound Worker WSS frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameOutcome {
    Accepted,
    Ignored,
    Close,
    /// The frame violated the protocol: close the session with `1008` and this reason.
    ProtocolError(&'static str),
}

/// Effect of one frame after the fencing decision, before any socket write.
#[derive(Debug, PartialEq)]
pub(super) enum Dispatched {
    /// Malformed, foreign, or otherwise inapplicable; no mutation and no reply.
    Ignored,
    /// The session was superseded before mutation: no mutation and no reply.
    Superseded,
    /// `worker.bye`: end the session after this frame.
    Close,
    /// The frame decoded as a known kind but its payload is invalid: close `1008`.
    ProtocolError(&'static str),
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
    deadline: tokio::time::Instant,
) -> FrameOutcome {
    let frame = match parse_envelope(text, worker_id) {
        Ok(frame) => frame,
        Err(outcome) => return outcome,
    };
    if frame.kind == WorkerWireKind::TaskControlResult {
        return control_result(
            state,
            worker_id,
            connection_id,
            frame.reply_to,
            frame.payload,
        );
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
        Dispatched::Ignored | Dispatched::Superseded => FrameOutcome::Ignored,
        Dispatched::Close => FrameOutcome::Close,
        Dispatched::ProtocolError(reason) => FrameOutcome::ProtocolError(reason),
        Dispatched::Reply { kind, payload } => {
            if let Some(frame) = build_hub_frame(kind, worker_id, now, payload) {
                if !send_message(socket, Message::Text(frame), deadline).await {
                    return FrameOutcome::Close;
                }
            }
            FrameOutcome::Accepted
        }
    }
}

/// Decode one inbound frame envelope, logging and classifying a malformed or foreign frame.
fn parse_envelope(text: &str, worker_id: &WorkerId) -> Result<WorkerWireEnvelope, FrameOutcome> {
    let frame = match serde_json::from_str::<WorkerWireEnvelope>(text) {
        Ok(frame) => frame,
        Err(error) => {
            tracing::warn!(%worker_id, error = %error, "worker frame is not valid JSON");
            return Err(FrameOutcome::ProtocolError(
                "worker frame is not valid JSON",
            ));
        }
    };
    if frame.v != WORKER_PROTOCOL_VERSION || &frame.worker_id != worker_id {
        tracing::warn!(
            %worker_id,
            "worker frame version or workerId does not match this session"
        );
        return Err(FrameOutcome::ProtocolError(
            "worker frame version or workerId does not match this session",
        ));
    }
    Ok(frame)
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
        WorkerWireKind::WorkerHeartbeat => {
            // The envelope carries `payload` as a generic value, so the typed payload's own
            // `deny_unknown_fields` only applies once it is decoded here. An unrecognized
            // heartbeat must not extend the lease.
            let Some(payload) = decode::<WorkerHeartbeatPayload>(payload) else {
                tracing::warn!(%worker_id, "worker.heartbeat payload is invalid");
                return Dispatched::ProtocolError("worker.heartbeat payload is invalid");
            };
            heartbeat(state, worker_id, connection_id, payload, now).await
        }
        WorkerWireKind::TaskCancelled => {
            cancelled(state, worker_id, connection_id, payload, now).await
        }
        WorkerWireKind::WorkerBye => Dispatched::Close,
        _ => Dispatched::Ignored,
    }
}

/// Record liveness **only** while this session is still current, then acknowledge.
///
/// A refused liveness write (for example a Worker revoked since it connected) closes the
/// session instead of answering `hub.heartbeat_ack`, so an untrusted session cannot stay
/// online on its unchanged in-memory connection. A transient Store failure is different:
/// nothing was committed, so no ACK is sent and the lease is not refreshed; the session
/// closes through the ordinary lease expiry if liveness cannot be recorded in time.
async fn heartbeat(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    payload: WorkerHeartbeatPayload,
    now: i64,
) -> Dispatched {
    let worker = worker_id.clone();
    let samples = payload.execution_states;
    // The observation replacement and the liveness write share the per-Worker fence, so a
    // superseded session can neither extend the lease nor publish a stale sample: the
    // sample is stored inside the fence, after the current-connection re-check. An oversized
    // or malformed observation refreshes neither.
    let recorded = state
        .fenced(worker_id, connection_id, || async move {
            let filtered = state
                .store
                .validate_execution_states(worker.clone(), samples)
                .await?;
            state.store.touch_worker_seen(worker, now).await?;
            // Every heartbeat replaces the sample, so an entry the Worker stopped reporting
            // is cleared rather than left as a stale `idle`.
            state.set_execution_states(worker_id, connection_id, Some(filtered));
            Ok::<_, StoreError>(())
        })
        .await;
    let Some(recorded) = recorded else {
        return Dispatched::Superseded;
    };
    match recorded {
        Ok(()) => heartbeat_ack(now),
        Err(error) => heartbeat_outcome(Err(error), worker_id, now),
    }
}

fn heartbeat_ack(now: i64) -> Dispatched {
    Dispatched::Reply {
        kind: WorkerWireKind::HubHeartbeatAck,
        payload: to_value(HubHeartbeatAckPayload {
            server_time_ms: now,
        }),
    }
}

/// Translate one liveness write result without claiming an uncommitted observation.
fn heartbeat_outcome(
    recorded: Result<(), StoreError>,
    worker_id: &WorkerId,
    now: i64,
) -> Dispatched {
    match recorded {
        Ok(()) => Dispatched::Reply {
            kind: WorkerWireKind::HubHeartbeatAck,
            payload: to_value(HubHeartbeatAckPayload {
                server_time_ms: now,
            }),
        },
        Err(StoreError::Unauthorized) => Dispatched::Close,
        Err(error) => {
            tracing::warn!(%error, %worker_id, "heartbeat liveness write failed; not acknowledging");
            Dispatched::Ignored
        }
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
        tracing::warn!(%worker_id, "task.cancelled payload is invalid");
        return Dispatched::ProtocolError("task.cancelled payload is invalid");
    };
    let worker = worker_id.clone();
    let report = cancelled.clone();
    let record = state
        .fenced(worker_id, connection_id, || async move {
            state
                .store
                .record_cancellation_report(worker, report, now)
                .await
        })
        .await;
    let Some(record) = record else {
        return Dispatched::Superseded;
    };
    // A store failure means the answer was not recorded; the Worker's durable report stays
    // unacked and replays. Log the cause so a revoked or failing Worker is not silent.
    let (recorded, event) = match record {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::warn!(%worker_id, %error, "task.cancelled was not recorded");
            (false, None)
        }
    };
    state.publish_event(event);
    Dispatched::Reply {
        kind: WorkerWireKind::TaskCancelledAck,
        payload: to_value(TaskCancelledAckPayload {
            task_id: cancelled.task_id,
            recorded,
        }),
    }
}

/// Hand one control reply to the request still waiting for it on this connection.
pub(super) fn control_result(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    reply_to: Option<String>,
    payload: Value,
) -> FrameOutcome {
    let Some(reply) = decode::<TaskControlReply>(payload) else {
        tracing::warn!(%worker_id, "task.control_result payload is invalid");
        return FrameOutcome::ProtocolError("task.control_result payload is invalid");
    };
    let Some(reply_to) = reply_to else {
        return FrameOutcome::Ignored;
    };
    if !state.is_current_connection(worker_id, connection_id) {
        return FrameOutcome::Ignored;
    }
    if state
        .control
        .deliver(worker_id, connection_id, &reply_to, reply)
    {
        FrameOutcome::Accepted
    } else {
        tracing::debug!(%worker_id, "ignoring a task.control_result that matches no outstanding request");
        FrameOutcome::Ignored
    }
}

fn to_value<T: serde::Serialize>(payload: T) -> Value {
    serde_json::to_value(payload).unwrap_or(Value::Null)
}

fn decode<T: DeserializeOwned>(payload: Value) -> Option<T> {
    serde_json::from_value(payload).ok()
}

#[cfg(test)]
mod tests;
