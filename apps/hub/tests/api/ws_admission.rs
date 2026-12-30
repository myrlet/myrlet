use std::time::Duration;

use crate::common::*;
use futures::{SinkExt, StreamExt};
use protocol::MAX_RETAINED_TASK_IDS;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

fn inventory() -> Value {
    json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "claude", "models": []}],
    })
}

fn handshake_status(error: WsError) -> u16 {
    match error {
        WsError::Http(response) => response.status().as_u16(),
        other => panic!("expected an HTTP handshake rejection, got {other:?}"),
    }
}

async fn wait_for_available_permits(hub: &Hub, expected: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if hub.state().stream_permits.available_permits() == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("WSS permit was not released");
}

#[tokio::test]
async fn active_wss_upgrades_are_capped_after_auth_and_release_their_permit() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let initial = hub.state().stream_permits.available_permits();
    let mut held = Vec::new();
    while let Ok(permit) = hub.state().stream_permits.clone().try_acquire_owned() {
        held.push(permit);
    }
    assert_eq!(held.len(), initial);
    assert!(initial > 0);

    // Authentication runs before admission, so an invalid credential is still 401 at capacity.
    assert_eq!(
        handshake_status(
            *hub.connect_with("not-a-worker-credential")
                .await
                .unwrap_err()
        ),
        401
    );
    assert_eq!(
        handshake_status(*hub.connect_with(&credential).await.unwrap_err()),
        503
    );
    assert_eq!(hub.state().stream_permits.available_permits(), 0);

    // A failed post-upgrade handshake drops its permit with the upgrade task.
    drop(held.pop().expect("one held permit"));
    let mut socket = hub
        .connect_with(&credential)
        .await
        .expect("the released permit admits an upgrade");
    let invalid_hello = json!({
        "kind": "worker.hello",
        "messageId": "msg_invalid",
        "workerId": "0000000000000001",
        "sentAtMs": 1,
        "payload": {
            "inventory": inventory(),
            "retainedTaskIds": [],
        },
    });
    socket
        .send(Message::Text(invalid_hello.to_string()))
        .await
        .unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "invalid worker.hello must end the session");
    drop(socket);
    wait_for_available_permits(&hub, 1).await;

    // A normal session holds the final permit and releases it on disconnect.
    let (socket, _connection) = hub.connect(&worker_id, &credential).await;
    assert_eq!(hub.state().stream_permits.available_permits(), 0);
    drop(socket);
    wait_for_available_permits(&hub, 1).await;
    assert_eq!(held.len(), initial - 1);
}

async fn send_hello(hub: &Hub, worker_id: &str, credential: &str, retained: Vec<String>) -> Socket {
    let mut socket = hub
        .connect_with(credential)
        .await
        .expect("WSS handshake should reach worker.hello");
    let hello = json!({
        "kind": "worker.hello",
        "messageId": "msg_hello",
        "workerId": worker_id,
        "sentAtMs": 1,
        "payload": {
            "inventory": inventory(),
            "retainedTaskIds": retained,
        },
    });
    socket.send(Message::Text(hello.to_string())).await.unwrap();
    socket
}

#[tokio::test]
async fn retained_task_ids_are_capped_before_store_admission() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let initial = hub.state().stream_permits.available_permits();
    let retained = vec!["0000000000000000".to_string(); MAX_RETAINED_TASK_IDS + 1];
    let mut socket = send_hello(&hub, &worker_id, &credential, retained).await;

    let close = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Close(frame))) => break frame.expect("close frame"),
                Some(Ok(_)) => {}
                Some(Err(error)) => panic!("session failed before close frame: {error}"),
                None => panic!("session ended without a close frame"),
            }
        }
    })
    .await
    .expect("oversized retainedTaskIds must close the session");
    assert_eq!(u16::from(close.code), 1008);
    assert_eq!(
        close.reason.to_string(),
        "worker.hello retainedTaskIds exceeds the maximum"
    );
    assert_eq!(hub.state().stream_permits.available_permits(), initial);
    let (status, worker) = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(status, 200);
    assert_eq!(worker["worker"]["online"], false);

    // The wire bound is inclusive; duplicates collapse before cancellation replay.
    let retained = vec!["0000000000000000".to_string(); MAX_RETAINED_TASK_IDS];
    let (socket, _connection) = hub
        .connect_with_retained(&worker_id, &credential, retained)
        .await;
    drop(socket);
}
