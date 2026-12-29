//! Shared operator Inbox routes: sender authority, Admin/Owner shared reads, Admin-only
//! marker, explicit decisions, one durable answer forwarded through Task Append,
//! withdrawal, bounded summary discovery, replay, validation, and invalidations.

use crate::common::*;
use futures::StreamExt;

/// A worker-tier caller and the Task it claimed.
pub(super) async fn worker_with_claimed_task(
    hub: &Hub,
    key: &str,
) -> (String, String, Socket, String, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, key)
        .await;
    (worker_id, credential, socket, connection, task_id)
}

async fn pair_owner(hub: &Hub) -> (String, String) {
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;
    (worker_id, credential)
}

/// An Owner-tier caller and the Task it claimed.
async fn owner_with_claimed_task(hub: &Hub) -> (String, String, Socket, String, String) {
    let (worker_id, credential) = pair_owner(hub).await;
    let (mut socket, connection) = hub.connect(&worker_id, &credential).await;
    hub.approve(&worker_id).await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "owner-inbox-task")
        .await;
    (worker_id, credential, socket, connection, task_id)
}

/// An approved Owner-tier Worker credential that does not need a live connection.
async fn owner_credentials(hub: &Hub) -> (String, String) {
    let (worker_id, credential) = pair_owner(hub).await;
    hub.approve(&worker_id).await;
    (worker_id, credential)
}

/// An Admin-issued API/CLI credential for one of the read/write tiers.
async fn api_credential(hub: &Hub, tier: &str) -> String {
    let (status, issued) = hub
        .post_admin(
            "/v1/admin/credentials",
            None,
            Some(&json!({"tier": tier}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{issued}");
    issued["credential"].as_str().unwrap().to_owned()
}

/// One Worker with two Slots and two Tasks it claimed, one per Slot.
async fn worker_with_two_claimed_tasks(
    hub: &Hub,
) -> (String, String, Socket, String, String, String) {
    let (worker_id, credential) = hub.pair().await;
    let inventory = json!({
        "slots": 2,
        "capabilities": ["shell"],
        "executors": [{"kind": "claude", "models": []}],
    });
    let (mut socket, connection) = hub
        .connect_with_inventory(&worker_id, &credential, inventory)
        .await;
    hub.approve(&worker_id).await;
    let first = hub
        .claim_one(&mut socket, &credential, &connection, "two-task-a")
        .await;
    let definition = json!({"title": "Second", "prompt": "p"}).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("two-task-b"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let second = created.1["task"]["id"].as_str().unwrap().to_owned();
    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], second);
    let claim = json!({"taskId": second, "slotId": "slot-2"}).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    (worker_id, credential, socket, connection, first, second)
}

/// Answer one `task.control` frame with an accepted Worker result.
async fn accept_control(socket: &mut Socket, worker_id: &str, frame: &Value) {
    let payload = frame["payload"].clone();
    let reply = json!({
        "taskId": payload["taskId"],
        "requestId": payload["requestId"],
        "operation": payload["operation"],
        "outcome": "accepted",
        "reason": null,
        "startsRound": false,
    });
    let result = json!({
        "kind": "task.control_result",
        "messageId": format!("msg_reply_{}", rand_suffix()),
        "workerId": worker_id,
        "sentAtMs": 1,
        "replyTo": frame["messageId"],
        "payload": reply,
    });
    send_json(socket, result).await;
}

fn spawn_slow_body_answer(
    hub: &Hub,
    path: String,
    token: String,
    key: &str,
    body_delay: Duration,
    body: String,
) -> tokio::task::JoinHandle<(u16, Value)> {
    let url = format!("{}{path}", hub.base);
    let key = key.to_owned();
    tokio::spawn(async move {
        let stream = futures::stream::unfold(
            (Some(body.into_bytes()), body_delay),
            |(bytes, delay)| async move {
                let bytes = bytes?;
                tokio::time::sleep(delay).await;
                Some((Ok::<_, std::io::Error>(bytes), (None, delay)))
            },
        );
        let request = reqwest::Client::new()
            .post(url)
            .bearer_auth(token)
            .header("Idempotency-Key", key)
            .body(reqwest::Body::wrap_stream(stream));
        send_inbox_request(request).await
    })
}

async fn next_control_within(socket: &mut Socket, bound: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let message = tokio::time::timeout(remaining, socket.next())
            .await
            .expect("timeout waiting for task.control")
            .expect("socket closed")
            .expect("worker frame read failed");
        match message {
            tokio_tungstenite::tungstenite::Message::Text(text) => {
                let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                if frame["kind"] == "task.control" {
                    return frame;
                }
            }
            tokio_tungstenite::tungstenite::Message::Close(_) => {
                panic!("socket closed before task.control frame")
            }
            _ => {}
        }
    }
}

fn spawn_inbox_request(
    hub: &Hub,
    method: &'static str,
    path: String,
    token: String,
    key: Option<String>,
    body: Option<String>,
) -> tokio::task::JoinHandle<(u16, Value)> {
    let url = format!("{}{path}", hub.base);
    tokio::spawn(async move {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let mut request = reqwest::Client::new()
            .request(method, url)
            .bearer_auth(token);
        if let Some(key) = key {
            request = request.header("Idempotency-Key", key);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        send_inbox_request(request).await
    })
}

async fn create_decision(
    hub: &Hub,
    credential: &str,
    task_id: &str,
    key: &str,
    choices: Value,
) -> Value {
    create_message(
        hub,
        credential,
        key,
        json!({
            "markdown": "How should we proceed?",
            "taskId": task_id,
            "decision": { "choices": choices },
        }),
    )
    .await
}

pub(super) async fn create_message(hub: &Hub, credential: &str, key: &str, body: Value) -> Value {
    let (status, message) = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(credential),
            Some(key),
            Some(&body.to_string()),
        )
        .await;
    assert_eq!(status, 201, "{message}");
    message
}

async fn send_inbox_request(request: reqwest::RequestBuilder) -> (u16, Value) {
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

mod authority;
mod decisions;
mod delivery;
mod listing;
