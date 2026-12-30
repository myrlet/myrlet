//! Worker WSS upgrade, `worker.hello` handshake, lease loop, and Hub frame encoding.
//!
//! The Hub keeps one current connection per Worker in memory. A `worker.hello` stores the
//! reported inventory. `hub.welcome` supplies the connection token before cancellation replay.

use std::collections::HashSet;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use protocol::{
    HubWelcomePayload, TaskId, WorkerHelloPayload, WorkerId, WorkerInventory, WorkerWireEnvelope,
    WorkerWireKind, MAX_RETAINED_TASK_IDS, MAX_WS_FRAME_BYTES,
};
use serde::Serialize;
use tokio::sync::mpsc;
use tracing::instrument::WithSubscriber;
use uuid::Uuid;

use crate::auth::require_worker;
use crate::config::HEARTBEAT_INTERVAL_MS;
use crate::error::ApiError;
use crate::state::{now_ms, HubState, LiveWorker, Outbound, CONNECTION_QUEUE};
use crate::wakeup::request_wakeup;
use protocol::LEASE_TTL_MS;
use replay::{replay_cancels, ReplayOutcome};

mod frames;
mod replay;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const SESSION_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// Keep tungstenite's raw TRACE payloads (including connection tokens and Task
/// inputs) out of the daemon's tracing bridge. Scope this to socket I/O polls.
async fn next_message(socket: &mut WebSocket) -> Option<Result<Message, axum::Error>> {
    futures::StreamExt::next(socket)
        .with_subscriber(tracing::Dispatch::none())
        .await
}

async fn write_message<S: futures::Sink<Message> + Unpin>(
    socket: &mut S,
    message: Message,
) -> Result<(), S::Error> {
    futures::SinkExt::send(socket, message)
        .with_subscriber(tracing::Dispatch::none())
        .await
}

/// A stalled send must not keep a session online past its lease.
async fn send_message(
    socket: &mut (impl futures::Sink<Message> + Unpin),
    message: Message,
    deadline: tokio::time::Instant,
) -> bool {
    matches!(
        tokio::time::timeout_at(deadline, write_message(socket, message)).await,
        Ok(Ok(()))
    )
}

/// `GET /v1/worker/connect`: reject non-Worker credentials before the upgrade runs.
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
    let Ok(permit) = state.stream_permits.clone().try_acquire_owned() else {
        return ApiError::service_unavailable().into_response();
    };
    // Bound the transport itself to the documented frame cap, so the Hub never buffers a
    // library-default 64 MiB message before applying the protocol limit.
    upgrade
        .max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            run(state, worker.worker_id, token, socket).await;
        })
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedHello {
    inventory: WorkerInventory,
    retained_task_ids: HashSet<TaskId>,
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
    let mut shutdown = state.shutdown_signal();
    let hello = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stopping| *stopping) => return,
        hello = read_hello(&mut socket, &worker_id) => hello,
    };
    let hello = match hello {
        Ok(hello) => hello,
        Err(reason) => {
            tracing::warn!(%worker_id, reason, "worker.hello rejected");
            close(&mut socket, 1008, reason).await;
            return;
        }
    };
    let ParsedHello {
        inventory,
        retained_task_ids,
    } = hello;
    let connection_id = format!("conn_{}", Uuid::new_v4().simple());
    let (tx, rx) = mpsc::channel(CONNECTION_QUEUE);
    let admitted_at_ms = now_ms();
    // Admission, inventory, and installation are one critical section with Admin rotate and
    // revoke (which commit under this same fence): the presented credential is revalidated
    // after the upgrade, and the stored inventory and current connection always come from
    // the same admitted session. Installing this session supersedes any older one: dropping
    // the previous sender closes that socket's queue, so its lease loop ends and closes.
    {
        let fence = state.fence(&worker_id).await;
        if state.is_shutting_down() {
            return;
        }
        let admitted = matches!(
            state.store.authenticate_worker(token).await,
            Ok(authenticated) if authenticated.worker_id == worker_id
        );
        if !admitted {
            drop(fence);
            close(&mut socket, 1008, "worker credential is no longer valid").await;
            return;
        }
        let inventory_event = match state
            .store
            .record_inventory(worker_id.clone(), inventory, admitted_at_ms)
            .await
        {
            Ok(event) => event,
            Err(error) => {
                tracing::warn!(%error, %worker_id, "worker connection refused");
                drop(fence);
                close(&mut socket, 1011, "connection refused").await;
                return;
            }
        };
        if !state.install_connection(
            worker_id.clone(),
            LiveWorker {
                connection_id: connection_id.clone(),
                tx,
            },
        ) {
            return;
        }
        // Publish the inventory hint only after this session is installed, so a subscriber
        // refreshing on it already reads the Worker as online.
        state.publish_event(inventory_event);
        drop(fence);
    }
    let welcome = HubWelcomePayload {
        worker_id,
        connection_id,
        heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS,
        lease_ttl_ms: LEASE_TTL_MS,
    };
    run_session(
        &state,
        socket,
        rx,
        welcome,
        retained_task_ids,
        admitted_at_ms,
    )
    .await;
}

async fn run_session(
    state: &HubState,
    mut socket: WebSocket,
    mut rx: mpsc::Receiver<Outbound>,
    welcome: HubWelcomePayload,
    retained_task_ids: HashSet<TaskId>,
    admitted_at_ms: i64,
) {
    let worker_id = &welcome.worker_id;
    let connection_id = &welcome.connection_id;
    if !send_welcome(&mut socket, &welcome).await {
        state.unregister_connection(worker_id, connection_id);
        return;
    }

    let replay = replay_cancels(
        state,
        worker_id,
        connection_id,
        &rx,
        retained_task_ids,
        &mut socket,
    )
    .await;
    let mut liveness = frames::Liveness::new(admitted_at_ms);
    let close_frame = match replay {
        Ok(ReplayOutcome::Complete) => {
            request_wakeup(state);
            lease_loop(
                state,
                worker_id,
                connection_id,
                &mut socket,
                &mut rx,
                &mut liveness,
            )
            .await
        }
        Ok(ReplayOutcome::Superseded) => {
            tracing::debug!(%worker_id, "cancel replay stopped: connection superseded");
            state.unregister_connection(worker_id, connection_id);
            return;
        }
        Err(error) => {
            // The next hello retries the durable cancellations.
            tracing::warn!(%error, %worker_id, "cancel replay failed; closing the session");
            (1011, "cancel replay failed")
        }
    };
    end_session(state, worker_id, connection_id, &mut socket, close_frame).await;
    liveness.persist_final(state, worker_id).await;
}

/// A stalled socket must never keep a departing Worker online.
async fn end_session(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    socket: &mut (impl futures::Sink<Message> + Unpin),
    (code, reason): (u16, &'static str),
) {
    state.unregister_connection(worker_id, connection_id);
    close(socket, code, reason).await;
}

async fn lease_loop(
    state: &HubState,
    worker_id: &WorkerId,
    connection_id: &str,
    socket: &mut WebSocket,
    rx: &mut mpsc::Receiver<Outbound>,
    liveness: &mut frames::Liveness,
) -> (u16, &'static str) {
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
                let renewed = tokio::time::Instant::now() + lease;
                match frames::handle_frame(state, socket, worker_id, connection_id, &text, renewed, liveness).await {
                    frames::FrameOutcome::Accepted => {
                        deadline = renewed;
                    }
                    frames::FrameOutcome::Ignored => {}
                    frames::FrameOutcome::Close => break,
                    frames::FrameOutcome::ProtocolError(reason) => {
                        return (1008, reason);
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
                if !send_message(socket, Message::Text(outbound.frame), deadline).await {
                    break;
                }
            }
            () = tokio::time::sleep_until(deadline) => {
                tracing::info!(%worker_id, "worker lease expired");
                break;
            }
        }
    }
    (1000, "connection closed")
}

async fn read_hello(
    socket: &mut WebSocket,
    expected: &WorkerId,
) -> Result<ParsedHello, &'static str> {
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
    tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake)
        .await
        .map_err(|_| "worker.hello timed out")?
}

/// Classify a `serde_json` decode failure so valid JSON rejected by the closed protocol
/// schema is not reported as malformed JSON.
pub(super) fn frame_decode_reason(
    error: &serde_json::Error,
    malformed_json: &'static str,
    unknown_field: &'static str,
    invalid_frame: &'static str,
) -> &'static str {
    match error.classify() {
        serde_json::error::Category::Syntax
        | serde_json::error::Category::Eof
        | serde_json::error::Category::Io => malformed_json,
        serde_json::error::Category::Data if error.to_string().starts_with("unknown field `") => {
            unknown_field
        }
        serde_json::error::Category::Data => invalid_frame,
    }
}

/// Decode one Worker handshake frame, keeping every rejection cause distinguishable so it
/// can be reported in both the close reason and the Hub log.
fn parse_hello(text: &str, expected: &WorkerId) -> Result<ParsedHello, &'static str> {
    let frame: WorkerWireEnvelope<WorkerHelloPayload> =
        serde_json::from_str(text).map_err(|error| {
            frame_decode_reason(
                &error,
                "worker.hello was not valid JSON",
                "worker.hello contains an unknown field",
                "worker.hello is not a valid protocol frame",
            )
        })?;
    if frame.kind != WorkerWireKind::WorkerHello {
        return Err("expected a worker.hello frame");
    }
    if &frame.worker_id != expected {
        return Err("worker.hello names a different worker");
    }
    if frame.payload.retained_task_ids.len() > MAX_RETAINED_TASK_IDS {
        return Err("worker.hello retainedTaskIds exceeds the maximum");
    }
    // The payload cap is measured on the encoded inventory, not on the frame:
    // `validate_bounded` enforces both the 256 KiB inventory bound and the structural
    // bounds (Slots, capabilities, Executor kinds, and model names).
    frame
        .payload
        .inventory
        .validate_bounded()
        .map_err(|_| "worker.hello inventory is invalid")?;
    Ok(ParsedHello {
        inventory: frame.payload.inventory,
        retained_task_ids: frame.payload.retained_task_ids.into_iter().collect(),
    })
}

async fn send_welcome(socket: &mut WebSocket, welcome: &HubWelcomePayload) -> bool {
    let deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
    match build_hub_frame(
        WorkerWireKind::HubWelcome,
        &welcome.worker_id,
        now_ms(),
        welcome,
    ) {
        Some(frame) => send_message(socket, Message::Text(frame), deadline).await,
        None => false,
    }
}

async fn close(
    socket: &mut (impl futures::Sink<Message> + Unpin),
    code: u16,
    reason: &'static str,
) {
    let frame = CloseFrame {
        code,
        reason: reason.into(),
    };
    let deadline = tokio::time::Instant::now() + SESSION_CLOSE_TIMEOUT;
    send_message(socket, Message::Close(Some(frame)), deadline).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKER: &str = "0000000000000000";

    fn hello(kind: &str, worker_id: &str, inventory: serde_json::Value) -> String {
        hello_with_retained(kind, worker_id, inventory, Vec::new())
    }

    fn hello_with_retained(
        kind: &str,
        worker_id: &str,
        inventory: serde_json::Value,
        retained_task_ids: Vec<String>,
    ) -> String {
        serde_json::json!({
            "kind": kind,
            "messageId": "msg_000000000000",
            "workerId": worker_id,
            "sentAtMs": 0,
            "payload": {
                "inventory": inventory,
                "retainedTaskIds": retained_task_ids,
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
        let expected = WorkerId::new(WORKER).unwrap();
        assert!(parse_hello(&hello("worker.hello", WORKER, inventory()), &expected).is_ok());
    }

    /// The structural cap counts wire entries before deduplication, while accepted
    /// duplicates collapse to one Task ID before cancellation replay reaches the Store.
    #[test]
    fn retained_task_ids_are_capped_then_deduplicated() {
        let expected = WorkerId::new(WORKER).unwrap();
        let retained = vec!["0000000000000000".to_string(); MAX_RETAINED_TASK_IDS];
        let parsed = parse_hello(
            &hello_with_retained("worker.hello", WORKER, inventory(), retained),
            &expected,
        )
        .unwrap();
        assert_eq!(parsed.retained_task_ids.len(), 1);

        let oversized = vec!["0000000000000000".to_string(); MAX_RETAINED_TASK_IDS + 1];
        assert!(matches!(
            parse_hello(
                &hello_with_retained("worker.hello", WORKER, inventory(), oversized),
                &expected,
            ),
            Err("worker.hello retainedTaskIds exceeds the maximum")
        ));
    }

    /// A `task.cancel` carrying the maximum accepted reason still fits one WSS frame, so
    /// the transport bound can never reject a cancellation the protocol accepted.
    #[test]
    fn a_maximum_length_cancel_reason_fits_one_wss_frame() {
        let worker_id = WorkerId::new(WORKER).unwrap();
        let payload = protocol::TaskCancelPayload {
            task_id: protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            reason: Some("x".repeat(protocol::MAX_CANCEL_REASON_BYTES)),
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
        let expected = WorkerId::new(WORKER).unwrap();
        let cases = [
            ("not-json".to_string(), "worker.hello was not valid JSON"),
            (
                hello("worker.heartbeat", WORKER, inventory()),
                "expected a worker.hello frame",
            ),
            (
                hello("worker.hello", "0000000000010000", inventory()),
                "worker.hello names a different worker",
            ),
            (
                hello(
                    "worker.hello",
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
                    WORKER,
                    serde_json::json!({
                        "slots": 1,
                        "capabilities": [],
                        "executors": [{
                            "kind": "claude",
                            "models": (0..=protocol::MAX_MODELS_PER_EXECUTOR)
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
                    WORKER,
                    serde_json::json!({
                        "slots": 1,
                        "capabilities": [],
                        "executors": [{
                            "kind": "claude",
                            "models": ["m".repeat(protocol::MAX_MODEL_NAME_BYTES + 1)],
                        }],
                    }),
                ),
                "worker.hello inventory is invalid",
            ),
        ];
        for (raw, reason) in cases {
            assert_eq!(parse_hello(&raw, &expected), Err(reason), "{raw}");
        }

        let mut obsolete: serde_json::Value =
            serde_json::from_str(&hello("worker.hello", WORKER, inventory())).unwrap();
        obsolete["v"] = serde_json::json!(1);
        assert_eq!(
            parse_hello(&obsolete.to_string(), &expected),
            Err("worker.hello contains an unknown field")
        );
    }
}
