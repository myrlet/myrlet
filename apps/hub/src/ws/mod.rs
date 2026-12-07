//! Worker WSS upgrade, `worker.hello` handshake, lease loop, and Hub frame encoding.
//!
//! The Hub keeps one current connection per Worker in memory. A `worker.hello` stores the
//! reported inventory and replays unacknowledged cancellations before `hub.welcome` hands
//! out the opaque `connectionId` every Worker HTTP write must present.

use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use myrlet_protocol::{
    HubWelcomePayload, TaskCancelPayload, WorkerHelloPayload, WorkerId, WorkerWireEnvelope,
    WorkerWireKind, MAX_WS_FRAME_BYTES, WORKER_PROTOCOL_VERSION,
};
use serde::Serialize;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::auth::require_worker;
use crate::config::HEARTBEAT_INTERVAL_MS;
use crate::error::ApiError;
use crate::state::{now_ms, HubState, LiveWorker, Outbound, CONNECTION_QUEUE};
use crate::wakeup::spawn_wakeup;
use myrlet_protocol::LEASE_TTL_MS;

mod frames;

const HANDSHAKE_TIMEOUT_MS: u64 = 10_000;

/// Read the next inbound frame, if the peer is still connected.
pub(super) async fn next_message(socket: &mut WebSocket) -> Option<Result<Message, axum::Error>> {
    futures::StreamExt::next(socket).await
}

/// Write one outbound frame.
pub(super) async fn send_message(
    socket: &mut WebSocket,
    message: Message,
) -> Result<(), axum::Error> {
    futures::SinkExt::send(socket, message).await
}

/// `GET /v1/workers/connect`: reject non-Worker credentials before the upgrade runs.
pub async fn connect_worker(
    State(state): State<HubState>,
    headers: HeaderMap,
    upgrade: Option<WebSocketUpgrade>,
) -> Response {
    let worker = match require_worker(&state, &headers).await {
        Ok(worker) => worker,
        Err(error) => return error.into_response(),
    };
    // The bearer is revalidated at `worker.hello` inside the per-Worker fence: an Admin
    // rotate or revoke may commit while this upgrade waits for the handshake.
    let Some(token) = crate::auth::extract_bearer(&headers) else {
        return ApiError::unauthorized().into_response();
    };
    let token = token.to_string();
    let Some(upgrade) = upgrade else {
        return ApiError::bad_request("a WebSocket upgrade request is required").into_response();
    };
    // Bound the transport itself to the documented frame cap, so the Hub never buffers a
    // library-default 64 MiB message before applying the protocol limit.
    upgrade
        .max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| run(state, worker.worker_id, token, socket))
}

/// Encode one Hub frame envelope for a Worker session.
pub fn build_hub_frame<T: Serialize>(
    kind: WorkerWireKind,
    worker_id: &WorkerId,
    sent_at_ms: i64,
    payload: T,
) -> Option<String> {
    encode_hub_frame(kind, worker_id, sent_at_ms, &new_message_id(), payload)
}

/// A fresh random frame `messageId`.
pub fn new_message_id() -> String {
    format!("msg_{}", Uuid::new_v4().simple())
}

/// Encode one Hub frame envelope with a caller-chosen `messageId`, so a request can be
/// correlated with the reply that names it in `replyTo`.
pub fn encode_hub_frame<T: Serialize>(
    kind: WorkerWireKind,
    worker_id: &WorkerId,
    sent_at_ms: i64,
    message_id: &str,
    payload: T,
) -> Option<String> {
    let envelope = WorkerWireEnvelope {
        v: WORKER_PROTOCOL_VERSION.to_string(),
        kind,
        message_id: message_id.to_owned(),
        worker_id: worker_id.clone(),
        slot_id: None,
        sent_at_ms,
        reply_to: None,
        payload,
    };
    match serde_json::to_string(&envelope) {
        Ok(frame) => Some(frame),
        Err(error) => {
            tracing::error!(%error, "could not encode a hub frame");
            None
        }
    }
}

async fn run(state: HubState, worker_id: WorkerId, token: String, mut socket: WebSocket) {
    let hello = match read_hello(&mut socket, &worker_id).await {
        Ok(hello) => hello,
        Err(reason) => {
            tracing::warn!(%worker_id, reason, "worker.hello rejected");
            close(&mut socket, 1008, reason).await;
            return;
        }
    };
    let WorkerHelloPayload {
        inventory,
        retained_task_ids,
    } = hello;
    let connection_id = format!("conn_{}", Uuid::new_v4().simple());
    let (tx, mut rx) = mpsc::channel(CONNECTION_QUEUE);
    // Admission, inventory, and installation are one critical section with Admin rotate and
    // revoke (which commit under this same fence): the presented credential is revalidated
    // after the upgrade, and the stored inventory and current connection always come from
    // the same admitted session. Installing this session supersedes any older one: dropping
    // the previous sender closes that socket's queue, so its lease loop ends and closes.
    {
        let fence = state.fence(&worker_id).await;
        let admitted = matches!(
            state.store.authenticate_worker(token).await,
            Ok(authenticated) if authenticated.worker_id == worker_id
        );
        if !admitted {
            drop(fence);
            close(&mut socket, 1008, "worker credential is no longer valid").await;
            return;
        }
        match state
            .store
            .record_inventory(worker_id.clone(), inventory, now_ms())
            .await
        {
            Ok(event) => state.publish_event(event),
            Err(error) => {
                tracing::warn!(%error, %worker_id, "worker connection refused");
                drop(fence);
                close(&mut socket, 1011, "connection refused").await;
                return;
            }
        };
        state.install_connection(
            worker_id.clone(),
            LiveWorker {
                connection_id: connection_id.clone(),
                tx,
            },
        );
        drop(fence);
    }
    let welcome = HubWelcomePayload {
        hub_id: state.hub_id.clone(),
        worker_id: worker_id.clone(),
        connection_id: connection_id.clone(),
        heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS,
        lease_ttl_ms: LEASE_TTL_MS,
    };
    if send_frame(&mut socket, WorkerWireKind::HubWelcome, &worker_id, welcome).await {
        match replay_cancels(&state, &worker_id, retained_task_ids, &mut socket).await {
            Ok(()) => {
                spawn_wakeup(&state);
                lease_loop(&state, &worker_id, &connection_id, &mut socket, &mut rx).await;
            }
            Err(error) => {
                // The cancellation replay never fit the socket: return so this session
                // closes and the Worker retries, where `worker.hello` replays again.
                tracing::warn!(%error, %worker_id, "cancel replay failed; closing the session");
            }
        }
    }
    state.unregister_connection(&worker_id, &connection_id);
}

/// Replay one `task.cancel` for each retained Task whose cancellation is still unacknowledged.
///
/// Frames are written straight to the socket in store order: the outbound queue is not yet
/// drained here, so queueing them would drop every replay past [`CONNECTION_QUEUE`].
async fn replay_cancels(
    state: &HubState,
    worker_id: &WorkerId,
    retained_task_ids: Vec<myrlet_protocol::TaskId>,
    socket: &mut WebSocket,
) -> Result<(), axum::Error> {
    if retained_task_ids.is_empty() {
        return Ok(());
    }
    let cancels = match state
        .store
        .unacknowledged_cancels(worker_id.clone(), retained_task_ids)
        .await
    {
        Ok(cancels) => cancels,
        Err(error) => {
            tracing::warn!(%error, %worker_id, "could not replay pending cancels");
            return Ok(());
        }
    };
    for (task_id, reason) in cancels {
        let payload = TaskCancelPayload { task_id, reason };
        let Some(frame) = build_hub_frame(WorkerWireKind::TaskCancel, worker_id, now_ms(), payload)
        else {
            continue;
        };
        send_message(socket, Message::Text(frame)).await?;
    }
    Ok(())
}

async fn lease_loop(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    socket: &mut WebSocket,
    rx: &mut mpsc::Receiver<Outbound>,
) {
    let lease = Duration::from_millis(LEASE_TTL_MS);
    let mut deadline = tokio::time::Instant::now() + lease;
    loop {
        // A superseded connection never acts again: drop its frames and close it.
        if !state.is_current_connection(worker_id, connection_id) {
            break;
        }
        tokio::select! {
            incoming = next_message(socket) => {
                let Some(Ok(message)) = incoming else { break };
                let text = match message {
                    Message::Text(text) => text,
                    Message::Close(_) => break,
                    _ => continue,
                };
                match frames::handle_frame(state, socket, worker_id, connection_id, &text).await {
                    frames::FrameOutcome::Accepted => {
                        deadline = tokio::time::Instant::now() + lease;
                    }
                    frames::FrameOutcome::Ignored => {}
                    frames::FrameOutcome::Close => break,
                    frames::FrameOutcome::ProtocolError(reason) => {
                        close(socket, 1008, reason).await;
                        return;
                    }
                }
            }
            outgoing = rx.recv() => {
                let Some(outbound) = outgoing else { break };
                // A live control frame whose pending entry is gone (timed out, abandoned,
                // or its connection changed) is discarded, never delivered late.
                if !outbound.writable() {
                    continue;
                }
                if send_message(socket, Message::Text(outbound.frame)).await.is_err() {
                    break;
                }
            }
            () = tokio::time::sleep_until(deadline) => {
                tracing::info!(%worker_id, "worker lease expired");
                break;
            }
        }
    }
    close(socket, 1000, "connection closed").await;
}

async fn read_hello(
    socket: &mut WebSocket,
    expected: &WorkerId,
) -> Result<WorkerHelloPayload, &'static str> {
    let handshake = async {
        loop {
            let message = next_message(socket)
                .await
                .ok_or("connection closed before worker.hello")?
                .map_err(|_| "worker.hello could not be read")?;
            let text = match message {
                Message::Text(text) => text,
                Message::Close(_) => return Err("connection closed before worker.hello"),
                _ => continue,
            };
            return parse_hello(&text, expected);
        }
    };
    let timeout = Duration::from_millis(HANDSHAKE_TIMEOUT_MS);
    match tokio::time::timeout(timeout, handshake).await {
        Ok(result) => result,
        Err(_) => Err("worker.hello timed out"),
    }
}

/// Decode one Worker handshake frame, keeping every rejection cause distinguishable so it
/// can be reported in both the close reason and the Hub log.
fn parse_hello(text: &str, expected: &WorkerId) -> Result<WorkerHelloPayload, &'static str> {
    let frame: WorkerWireEnvelope<WorkerHelloPayload> =
        serde_json::from_str(text).map_err(|_| "worker.hello was not valid JSON")?;
    if frame.kind != WorkerWireKind::WorkerHello {
        return Err("expected a worker.hello frame");
    }
    if &frame.worker_id != expected {
        return Err("worker.hello names a different worker");
    }
    if frame.v != WORKER_PROTOCOL_VERSION {
        return Err("worker.hello protocol version mismatch");
    }
    // The payload cap is measured on the encoded inventory, not on the frame:
    // `validate_bounded` enforces both the 256 KiB inventory bound and the structural
    // bounds (Slots, capabilities, Executor kinds, and model names).
    frame
        .payload
        .inventory
        .validate_bounded()
        .map_err(|_| "worker.hello inventory is invalid")?;
    Ok(frame.payload)
}

pub(super) async fn send_frame<T: Serialize>(
    socket: &mut WebSocket,
    kind: WorkerWireKind,
    worker_id: &WorkerId,
    payload: T,
) -> bool {
    match build_hub_frame(kind, worker_id, now_ms(), payload) {
        Some(frame) => send_message(socket, Message::Text(frame)).await.is_ok(),
        None => false,
    }
}

async fn close(socket: &mut WebSocket, code: u16, reason: &'static str) {
    let frame = CloseFrame {
        code,
        reason: reason.into(),
    };
    let _ = send_message(socket, Message::Close(Some(frame))).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKER: &str = "wkr_000000000000";

    fn hello(kind: &str, version: &str, worker_id: &str, inventory: serde_json::Value) -> String {
        serde_json::json!({
            "v": version,
            "kind": kind,
            "messageId": "msg_000000000000",
            "workerId": worker_id,
            "sentAtMs": 0,
            "payload": {
                "inventory": inventory,
                "retainedTaskIds": [],
            },
        })
        .to_string()
    }

    fn inventory() -> serde_json::Value {
        serde_json::json!({
            "slots": 1,
            "capabilities": [],
            "executors": [{"kind": "claude", "models": []}],
        })
    }

    /// A valid handshake is accepted.
    #[test]
    fn a_valid_hello_is_accepted() {
        let expected = WorkerId::new(WORKER);
        assert!(parse_hello(
            &hello("worker.hello", WORKER_PROTOCOL_VERSION, WORKER, inventory()),
            &expected
        )
        .is_ok());
    }

    /// A `task.cancel` carrying the maximum accepted reason still fits one WSS frame, so
    /// the transport bound can never reject a cancellation the protocol accepted.
    #[test]
    fn a_maximum_length_cancel_reason_fits_one_wss_frame() {
        let worker_id = WorkerId::new(WORKER);
        let payload = TaskCancelPayload {
            task_id: myrlet_protocol::TaskId::new("task_1"),
            reason: Some("x".repeat(myrlet_protocol::MAX_CANCEL_REASON_BYTES)),
        };
        let frame = build_hub_frame(WorkerWireKind::TaskCancel, &worker_id, 0, payload)
            .expect("a maximum-length cancel frame encodes");
        assert!(
            frame.len() <= MAX_WS_FRAME_BYTES,
            "{} > {MAX_WS_FRAME_BYTES}",
            frame.len()
        );
    }

    /// Each rejection cause keeps a distinct reason for the close frame and the log.
    #[test]
    fn hello_rejections_keep_distinct_reasons() {
        let expected = WorkerId::new(WORKER);
        let cases = [
            ("not-json".to_string(), "worker.hello was not valid JSON"),
            (
                hello(
                    "worker.heartbeat",
                    WORKER_PROTOCOL_VERSION,
                    WORKER,
                    inventory(),
                ),
                "expected a worker.hello frame",
            ),
            (
                hello(
                    "worker.hello",
                    WORKER_PROTOCOL_VERSION,
                    "wkr_000000000001",
                    inventory(),
                ),
                "worker.hello names a different worker",
            ),
            (
                hello("worker.hello", "myrlet.worker/0", WORKER, inventory()),
                "worker.hello protocol version mismatch",
            ),
            (
                hello(
                    "worker.hello",
                    WORKER_PROTOCOL_VERSION,
                    WORKER,
                    serde_json::json!({
                        "slots": 1,
                        "capabilities": ["not a capability"],
                        "executors": [{"kind": "claude", "models": []}],
                    }),
                ),
                "worker.hello inventory is invalid",
            ),
            (
                hello(
                    "worker.hello",
                    WORKER_PROTOCOL_VERSION,
                    WORKER,
                    serde_json::json!({
                        "slots": 1,
                        "capabilities": [],
                        "executors": [{
                            "kind": "claude",
                            "models": (0..=myrlet_protocol::MAX_MODELS_PER_EXECUTOR)
                                .map(|index| format!("model-{index}"))
                                .collect::<Vec<_>>(),
                        }],
                    }),
                ),
                "worker.hello inventory is invalid",
            ),
            (
                hello(
                    "worker.hello",
                    WORKER_PROTOCOL_VERSION,
                    WORKER,
                    serde_json::json!({
                        "slots": 1,
                        "capabilities": [],
                        "executors": [{
                            "kind": "claude",
                            "models": ["m".repeat(myrlet_protocol::MAX_MODEL_NAME_BYTES + 1)],
                        }],
                    }),
                ),
                "worker.hello inventory is invalid",
            ),
        ];
        for (raw, reason) in cases {
            assert_eq!(parse_hello(&raw, &expected), Err(reason), "{raw}");
        }
    }
}
