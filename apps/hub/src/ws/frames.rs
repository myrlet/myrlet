//! Inbound Worker WSS frames: liveness heartbeats, cancellation answers, and live control
//! replies.
//!
//! The frame set is the closed 11-kind matrix (the nine base kinds plus the `task.control` /
//! `task.control_result` pair); `worker.hello` is consumed by the handshake, while an optional
//! `inventory` field on the existing `worker.heartbeat` refreshes the stored inventory after
//! a hot-reload without reconnecting.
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
//! A heartbeat reads nothing from the Store. Its `liveTaskIds` freshness sample is kept in
//! memory as reported and is the only proof of a usable live interactive execution; it never
//! drives a business transition. Online state is the live connection itself; the stored
//! `last_seen_at_ms` is a display value written at admission, at most once per
//! [`LAST_SEEN_PERSIST_INTERVAL_MS`] while the session stays current, and once more when it
//! ends.
//!
//! The mutation is separated from the socket so the fencing decision can be exercised
//! without a live WebSocket.

use axum::extract::ws::{Message, WebSocket};
use protocol::{
    HubHeartbeatAckPayload, TaskCancelledAckPayload, TaskCancelledPayload, TaskControlReply,
    WorkerHeartbeatPayload, WorkerId, WorkerWireEnvelope, WorkerWireKind,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use store::StoreError;

use super::{build_hub_frame, frame_decode_reason, send_message};
use crate::state::{now_ms, HubState};
use crate::wakeup::request_wakeup;

/// The bounded number of live Task IDs one heartbeat may carry; one per interactive
/// execution, so a larger array is a protocol error.
const MAX_LIVE_TASK_IDS_PER_HEARTBEAT: usize = 256;

/// Minimum interval between stored `last_seen_at_ms` writes while a session stays current.
const LAST_SEEN_PERSIST_INTERVAL_MS: i64 = 60_000;

/// One session's liveness: the newest accepted heartbeat and the newest stored value.
#[derive(Debug)]
pub(super) struct Liveness {
    seen_at_ms: i64,
    persisted_at_ms: i64,
}

impl Liveness {
    /// Admission already stored `admitted_at_ms` as the Worker's last-seen time.
    pub(super) fn new(admitted_at_ms: i64) -> Self {
        Self {
            seen_at_ms: admitted_at_ms,
            persisted_at_ms: admitted_at_ms,
        }
    }

    fn persist_due(&self, now: i64) -> bool {
        now.saturating_sub(self.persisted_at_ms) >= LAST_SEEN_PERSIST_INTERVAL_MS
    }

    /// Store the newest accepted heartbeat once the session has ended. The write never
    /// lowers a newer value a replacement session stored, and a revoked Worker stores none.
    pub(super) async fn persist_final(self, state: &HubState, worker_id: &WorkerId) {
        if self.seen_at_ms <= self.persisted_at_ms {
            return;
        }
        match state
            .store
            .touch_worker_seen(worker_id.clone(), self.seen_at_ms)
            .await
        {
            Ok(()) | Err(StoreError::Unauthorized) => {}
            Err(error) => tracing::warn!(%error, %worker_id, "could not store last-seen time"),
        }
    }
}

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
    liveness: &mut Liveness,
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
        liveness,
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
            let reason = frame_decode_reason(
                &error,
                "worker frame is not valid JSON",
                "worker frame contains an unknown field",
                "worker frame is not a valid protocol frame",
            );
            // Serde's message can include arbitrary rejected field names and values.
            tracing::warn!(%worker_id, reason, line = error.line(), column = error.column(), "worker frame rejected");
            return Err(FrameOutcome::ProtocolError(reason));
        }
    };
    if &frame.worker_id != worker_id {
        tracing::warn!(
            %worker_id,
            "worker frame workerId does not match this session"
        );
        return Err(FrameOutcome::ProtocolError(
            "worker frame workerId does not match this session",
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
    liveness: &mut Liveness,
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
            heartbeat(state, worker_id, connection_id, payload, now, liveness).await
        }
        WorkerWireKind::TaskCancelled => {
            cancelled(state, worker_id, connection_id, payload, now).await
        }
        WorkerWireKind::WorkerBye => Dispatched::Close,
        _ => Dispatched::Ignored,
    }
}

/// Accept liveness **only** while this session is still current, then acknowledge.
///
/// The sample replaces this connection's previous one under the per-Worker fence, so a
/// superseded session can neither extend the lease nor publish a stale sample. When a
/// last-seen write is due and the Store refuses it (for example a Worker revoked since it
/// connected), the session closes instead of answering `hub.heartbeat_ack`. A transient
/// Store failure sends no ACK and does not refresh the lease; the session closes through
/// the ordinary lease expiry if liveness cannot be recorded in time.
async fn heartbeat(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    payload: WorkerHeartbeatPayload,
    now: i64,
    liveness: &mut Liveness,
) -> Dispatched {
    let WorkerHeartbeatPayload {
        live_task_ids,
        metrics,
        inventory,
    } = payload;
    if live_task_ids.len() > MAX_LIVE_TASK_IDS_PER_HEARTBEAT {
        tracing::warn!(
            %worker_id,
            reported = live_task_ids.len(),
            "worker.heartbeat carries too many liveTaskIds"
        );
        return Dispatched::ProtocolError("worker.heartbeat carries too many liveTaskIds");
    }
    if let Some(sample) = &metrics {
        if let Err(error) = sample.validate() {
            tracing::warn!(%worker_id, %error, "worker.heartbeat carries an invalid metric sample");
            return Dispatched::ProtocolError("worker.heartbeat carries an invalid metric sample");
        }
    }
    if let Some(inventory) = &inventory {
        if let Err(error) = inventory.validate_bounded() {
            tracing::warn!(%worker_id, %error, "worker.heartbeat carries an invalid inventory");
            return Dispatched::ProtocolError("worker.heartbeat carries an invalid inventory");
        }
    }
    let inventory_present = inventory.is_some();
    let persist = liveness.persist_due(now);
    let worker = worker_id.clone();
    let recorded = state
        .fenced(worker_id, connection_id, || async move {
            if persist {
                state.store.touch_worker_seen(worker.clone(), now).await?;
            }
            // Every heartbeat replaces the sample, so a Task the Worker stopped reporting is
            // cleared rather than left as a stale actionable `idle`.
            state.set_live_presence(worker_id, connection_id, Some(live_task_ids));
            // Record under the same fence so a superseded session can never write its sample
            // after a replacement connection forgot the snapshot.
            if let Some(sample) = metrics {
                state.metrics.record(worker_id.clone(), sample, now);
            }
            // A hot-reloaded inventory is latest-only like `worker.hello`: replace it under
            // the same fence, never from a superseded connection.
            let event = match inventory {
                Some(inventory) => state.store.record_inventory(worker, inventory, now).await?,
                None => None,
            };
            Ok::<_, StoreError>(event)
        })
        .await;
    let Some(recorded) = recorded else {
        return Dispatched::Superseded;
    };
    let event = match recorded {
        Ok(event) => event,
        Err(error) => return heartbeat_outcome(Err(error), worker_id, now),
    };
    liveness.seen_at_ms = now;
    if persist || inventory_present {
        liveness.persisted_at_ms = now;
    }
    if let Some(event) = event {
        state.publish_event(Some(event));
        request_wakeup(state);
    }
    heartbeat_outcome(Ok(()), worker_id, now)
}

/// Translate one liveness result without claiming an uncommitted observation.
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
    // Only an authoritative store outcome is acknowledged: `false` means a missing,
    // unauthorized, or non-cancelled (including already-terminal) Task, which the Worker
    // must retire. A transient store failure sends no ACK so the durable answer replays.
    let (recorded, event) = match record {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::warn!(%worker_id, %error, "task.cancelled was not recorded");
            match error {
                StoreError::Unauthorized => (false, None),
                _ => return Dispatched::Ignored,
            }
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
