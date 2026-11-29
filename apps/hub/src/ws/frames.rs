//! Inbound Worker WSS frames: liveness heartbeats and cancellation answers.
//!
//! The frame set is the closed 9-kind matrix; `worker.hello` is consumed by the handshake,
//! and inventory arrives only by reconnect, so no frame mutates the stored inventory here.

use axum::extract::ws::WebSocket;
use myrlet_protocol::{
    HubHeartbeatAckPayload, TaskCancelledAckPayload, TaskCancelledPayload, WorkerId,
    WorkerWireEnvelope, WorkerWireKind, WORKER_PROTOCOL_VERSION,
};
use serde::de::DeserializeOwned;

use super::send_frame;
use crate::state::{now_ms, HubState};

/// Outcome of handling one inbound Worker WSS frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameOutcome {
    Accepted,
    Ignored,
    Close,
}

/// Apply one authenticated, current-connection Worker frame.
pub(super) async fn handle_frame(
    state: &HubState,
    socket: &mut WebSocket,
    worker_id: &WorkerId,
    text: &str,
) -> FrameOutcome {
    let Ok(frame) = serde_json::from_str::<WorkerWireEnvelope>(text) else {
        return FrameOutcome::Ignored;
    };
    if frame.v != WORKER_PROTOCOL_VERSION || &frame.worker_id != worker_id {
        return FrameOutcome::Ignored; // a foreign frame never mutates Hub state
    }
    let now = now_ms();
    let session = Session {
        state,
        socket,
        worker_id,
    };
    if session.dispatch(frame.kind, frame.payload, now).await {
        FrameOutcome::Accepted
    } else {
        FrameOutcome::Close
    }
}

/// One connection's reply channel plus its fencing identity.
struct Session<'a> {
    state: &'a HubState,
    socket: &'a mut WebSocket,
    worker_id: &'a WorkerId,
}

impl Session<'_> {
    async fn dispatch(self, kind: WorkerWireKind, payload: serde_json::Value, now: i64) -> bool {
        match kind {
            WorkerWireKind::WorkerHeartbeat => self.heartbeat(now).await,
            WorkerWireKind::TaskCancelled => self.cancelled(payload, now).await,
            WorkerWireKind::WorkerBye => false,
            _ => true,
        }
    }

    async fn reply<T: serde::Serialize>(&mut self, kind: WorkerWireKind, payload: T) -> bool {
        send_frame(self.socket, kind, self.worker_id, payload).await
    }

    async fn heartbeat(mut self, now: i64) -> bool {
        let seen = self
            .state
            .store
            .touch_worker_seen(self.worker_id.clone(), now)
            .await;
        if seen.is_err() {
            tracing::debug!("worker heartbeat could not be recorded");
        }
        self.reply(
            WorkerWireKind::HubHeartbeatAck,
            HubHeartbeatAckPayload {
                server_time_ms: now,
            },
        )
        .await;
        true
    }

    async fn cancelled(mut self, payload: serde_json::Value, now: i64) -> bool {
        let Some(cancelled) = decode::<TaskCancelledPayload>(payload) else {
            return true;
        };
        let record = self
            .state
            .store
            .record_cancellation_report(self.worker_id.clone(), cancelled.clone(), now)
            .await;
        let (recorded, event) = record.unwrap_or((false, None));
        self.state.publish_event(event);
        self.reply(
            WorkerWireKind::TaskCancelledAck,
            TaskCancelledAckPayload {
                task_id: cancelled.task_id,
                recorded,
            },
        )
        .await;
        true
    }
}

fn decode<T: DeserializeOwned>(payload: serde_json::Value) -> Option<T> {
    serde_json::from_value(payload).ok()
}
