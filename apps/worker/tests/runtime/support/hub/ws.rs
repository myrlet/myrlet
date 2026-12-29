//! The stub WSS upgrade and its one frame pump.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use futures::{SinkExt, StreamExt};

use super::auth::bearer_ok;
use super::frames::hub_frame;
use super::server::HubState;

struct ActiveConnection(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl ActiveConnection {
    fn enter(counter: std::sync::Arc<std::sync::atomic::AtomicUsize>) -> Self {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for ActiveConnection {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub(super) async fn ws_handler(
    upgrade: WebSocketUpgrade,
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Response {
    state
        .ws_connections
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let _ = state.authorized.send(bearer_ok(&headers));
    upgrade.on_upgrade(move |socket| pump(socket, state))
}

pub(super) async fn pump(socket: WebSocket, state: HubState) {
    let _active = ActiveConnection::enter(std::sync::Arc::clone(&state.ws_active));
    let (mut sink, mut source) = socket.split();
    let mut outbound = state.outbound.lock().await;
    let mut disconnect = state.disconnect.subscribe();
    loop {
        tokio::select! {
            incoming = source.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                        // A short-lease scenario needs an inbound frame per heartbeat so the
                        // Worker's lease does not expire while the test observes isolation.
                        if state.ack_heartbeats && value["kind"] == "worker.heartbeat" {
                            let ack = hub_frame(
                                "hub.heartbeat_ack",
                                serde_json::json!({ "serverTimeMs": protocol::now_ms() }),
                            );
                            if let Ok(text) = serde_json::to_string(&ack) {
                                if sink.send(Message::Text(text)).await.is_err() {
                                    break;
                                }
                            }
                        }
                        let _ = state.frames.send(value);
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break,
            },
            _ = disconnect.recv() => break,
            outgoing = outbound.recv() => {
                let Some(value) = outgoing else { break };
                let Ok(text) = serde_json::to_string(&value) else { break };
                if sink.send(Message::Text(text)).await.is_err() {
                    break;
                }
                // Announce a delivered cancel so a test can synchronize on the frame having
                // left the Hub, not on a guessed delay.
                if value["kind"] == "task.cancel" {
                    if let Some(task_id) = value["payload"]["taskId"].as_str() {
                        let _ = state.cancel_sent.send(task_id.to_owned());
                    }
                }
            }
        }
    }
}
