//! Live Task control relay: `POST`/`GET /v1/tasks/{id}/control` through the Hub to a fake
//! Worker socket (`hub-api.md#live-task-control`).
//!
//! The Hub authorizes and validates, relays one `task.control` on the claiming Worker's
//! current connection, and answers with the correlated `task.control_result`. Nothing is
//! persisted: the event log does not advance.

use crate::common::*;

const PAUSE: &str = r#"{"requestId":"req_pause","operation":"pause"}"#;

/// Send one control request on a background task so the test can play the Worker.
fn spawn_request(
    hub: &Hub,
    method: &'static str,
    task_id: &str,
    token: &str,
    body: Option<&str>,
) -> tokio::task::JoinHandle<(u16, Value, std::time::Instant)> {
    let url = format!("{}/v1/tasks/{task_id}/control", hub.base);
    let token = token.to_owned();
    let body = body.map(str::to_owned);
    tokio::spawn(async move {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let mut request = reqwest::Client::new()
            .request(method, url)
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let value = response.json().await.unwrap_or(Value::Null);
        (status, value, std::time::Instant::now())
    })
}

/// Read Hub frames until the next `task.control`, skipping wakeup hints.
async fn next_control(socket: &mut Socket) -> Value {
    loop {
        let frame = read_frame(socket).await;
        if frame["kind"] == "task.control" {
            return frame;
        }
    }
}

/// One Worker `task.control_result` frame.
fn control_result(worker_id: &str, reply_to: Option<&str>, payload: Value) -> Value {
    let mut frame = json!({
        "v": WORKER_PROTOCOL_VERSION,
        "kind": "task.control_result",
        "messageId": format!("msg_reply_{}", rand_suffix()),
        "workerId": worker_id,
        "sentAtMs": 1,
        "payload": payload,
    });
    if let Some(reply_to) = reply_to {
        frame["replyTo"] = json!(reply_to);
    }
    frame
}

fn heartbeat(worker_id: &str) -> Value {
    json!({
        "v": WORKER_PROTOCOL_VERSION,
        "kind": "worker.heartbeat",
        "messageId": format!("msg_hb_{}", rand_suffix()),
        "workerId": worker_id,
        "sentAtMs": 1,
        "payload": {},
    })
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

fn paused_state() -> Value {
    json!({
        "capabilities": { "pause": true, "resume": true, "steer": false, "followUp": true, "pauseStopsTools": true },
        "condition": "paused", "turnActive": false, "waitDeadlineMs": 9_000_000, "waitRemainingMs": 1_800_000,
        "queuedMessages": 0, "heldMessages": 0
    })
}

/// An enrolled Worker holding one claimed `claude` Task.
async fn claimed(hub: &Hub) -> (String, String, Socket, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "control-task")
        .await;
    (worker_id, credential, socket, task_id)
}

async fn event_cursor(hub: &Hub) -> u64 {
    hub.store().latest_seq().await.unwrap()
}

#[tokio::test]
async fn control_needs_task_write_authority_and_a_valid_body() {
    let hub = start().await;
    let (_worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let path = format!("/v1/tasks/{task_id}/control");

    // The claiming `worker`-tier credential has no coordination authority.
    let (status, body) = hub
        .request("POST", &path, Some(&credential), None, Some(PAUSE))
        .await;
    assert_eq!(status, 403, "{body}");

    // An `owner`-tier Worker that does not own the Task is refused as well.
    let (owner_id, owner_credential) = hub.pair().await;
    hub.set_tier(&owner_id, "owner").await;
    let (status, body) = hub
        .request("POST", &path, Some(&owner_credential), None, Some(PAUSE))
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "NotTaskOwner", "{body}");

    // Another `worker`-tier Worker cannot even see the Task's live status.
    let (_other_id, other_credential) = hub.pair().await;
    let (status, _) = hub
        .request("GET", &path, Some(&other_credential), None, None)
        .await;
    assert_eq!(status, 404);

    for malformed in [
        r#"{"requestId":"has space","operation":"pause"}"#,
        r#"{"requestId":"req_1","operation":"status"}"#,
        r#"{"requestId":"req_1","operation":"append"}"#,
        r#"{"requestId":"req_1","operation":"pause","message":"no"}"#,
    ] {
        let (status, body) = hub.post_admin(&path, None, Some(malformed)).await;
        assert_eq!(status, 400, "{malformed}: {body}");
        assert_eq!(body["error"], "InvalidInput", "{malformed}: {body}");
    }
    // An undecodable body keeps the Hub's ordinary JSON-decode rejection.
    for undecodable in [
        r#"{"requestId":"req_1","operation":"pause","extra":true}"#,
        "not json",
    ] {
        let (status, body) = hub.post_admin(&path, None, Some(undecodable)).await;
        assert_eq!(status, 400, "{undecodable}: {body}");
    }
}

#[tokio::test]
async fn a_task_that_is_not_dispatched_is_rejected_without_a_worker() {
    let hub = start().await;
    let task_id = queued_task(&hub, "queued-control", "Queued").await;
    let path = format!("/v1/tasks/{task_id}/control");
    let (status, body) = hub.post_admin(&path, None, Some(PAUSE)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "rejected");
    assert_eq!(body["reason"], "taskNotDispatched");
    assert_eq!(body["requestId"], "req_pause");
    assert_eq!(body["operation"], "pause");
    let (status, body) = hub.get_admin(&path).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["operation"], "status");
    assert_eq!(body["reason"], "taskNotDispatched");
    assert!(body["requestId"].as_str().unwrap().starts_with("hub_"));
}

#[tokio::test]
async fn a_process_executor_is_not_interactive() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let inventory = json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "process", "models": []}],
    });
    let (mut socket, connection) = hub
        .connect_with_inventory(&worker_id, &credential, inventory)
        .await;
    hub.approve(&worker_id).await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "process-control")
        .await;
    let (status, body) = hub
        .post_admin(&format!("/v1/tasks/{task_id}/control"), None, Some(PAUSE))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "unsupported");
    assert_eq!(body["reason"], "notInteractive");
}

#[tokio::test]
async fn an_offline_claiming_worker_is_unavailable() {
    let hub = start().await;
    let (worker_id, _credential, socket, task_id) = claimed(&hub).await;
    drop(socket);
    let worker = WorkerId::new(&worker_id);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.state().is_online(&worker) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !hub.state().is_online(&worker),
        "the closed session is unregistered"
    );
    let (status, body) = hub
        .post_admin(&format!("/v1/tasks/{task_id}/control"), None, Some(PAUSE))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "unavailable");
    assert_eq!(body["reason"], "workerOffline");
}

#[tokio::test]
async fn a_correlated_reply_round_trips_and_nothing_is_persisted() {
    let hub = start().await;
    let (worker_id, credential, mut socket, task_id) = claimed(&hub).await;
    let before = event_cursor(&hub).await;

    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(PAUSE));
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["taskId"], task_id);
    assert_eq!(frame["payload"]["requestId"], "req_pause");
    assert_eq!(frame["payload"]["operation"], "pause");
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_pause", "operation": "pause",
        "outcome": "accepted", "state": paused_state(),
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(body["state"]["condition"], "paused");
    assert_eq!(body["state"]["waitDeadlineMs"], 9_000_000);

    // The claiming Worker may read its own Task's live status.
    let status_read = spawn_request(&hub, "GET", &task_id, &credential, None);
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "status");
    let request_id = frame["payload"]["requestId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": request_id, "operation": "status",
        "outcome": "accepted", "state": paused_state(),
    });
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = status_read.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["requestId"], request_id);
    assert_eq!(body["state"]["condition"], "paused");

    assert_eq!(
        event_cursor(&hub).await,
        before,
        "a control request writes no event"
    );
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "dispatched");
    assert_eq!(
        hub.state().control.pending_for(&WorkerId::new(&worker_id)),
        0
    );
}

#[tokio::test]
async fn a_second_request_for_a_busy_task_is_refused() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let first = spawn_request(&hub, "POST", &task_id, ADMIN, Some(PAUSE));
    let frame = next_control(&mut socket).await;
    let path = format!("/v1/tasks/{task_id}/control");

    let (_, same) = hub.post_admin(&path, None, Some(PAUSE)).await;
    assert_eq!(same["outcome"], "uncertain");
    assert_eq!(same["reason"], "requestInFlight");
    let other = r#"{"requestId":"req_other","operation":"resume"}"#;
    let (_, busy) = hub.post_admin(&path, None, Some(other)).await;
    assert_eq!(busy["outcome"], "rejected");
    assert_eq!(busy["reason"], "controlBusy");

    let reply = json!({
        "taskId": task_id, "requestId": "req_pause", "operation": "pause",
        "outcome": "rejected", "reason": "alreadyPaused",
    });
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (_, body, _) = first.await.unwrap();
    assert_eq!(body["reason"], "alreadyPaused");
}

#[tokio::test]
async fn a_replaced_connection_answers_connection_changed() {
    let hub = start().await;
    let (worker_id, credential, mut socket, task_id) = claimed(&hub).await;
    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(PAUSE));
    let frame = next_control(&mut socket).await;
    // The frame was written; a newer session for the same Worker supersedes this one.
    let (_newer, _connection) = hub.connect(&worker_id, &credential).await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "uncertain");
    assert_eq!(body["reason"], "connectionChanged");

    // A late reply on the superseded socket is never accepted.
    let reply = json!({
        "taskId": task_id, "requestId": "req_pause", "operation": "pause", "outcome": "accepted",
    });
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let _ = futures::SinkExt::send(
        &mut socket,
        tokio_tungstenite::tungstenite::Message::Text(
            control_result(&worker_id, Some(&message_id), reply).to_string(),
        ),
    )
    .await;
    assert_eq!(
        hub.state().control.pending_for(&WorkerId::new(&worker_id)),
        0
    );
}

/// Uses the real 15 s control reply timeout (the Hub has no test-time knob); the stale-frame
/// discard itself is covered by the relay unit tests.
#[tokio::test]
async fn mismatched_replies_are_ignored_until_the_reply_timeout() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let started = std::time::Instant::now();
    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(PAUSE));
    let frame = next_control(&mut socket).await;
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let base = json!({
        "taskId": task_id, "requestId": "req_pause", "operation": "pause", "outcome": "accepted",
    });
    let mut wrong_request = base.clone();
    wrong_request["requestId"] = json!("req_other");
    let mut wrong_operation = base.clone();
    wrong_operation["operation"] = json!("resume");
    for (reply_to, payload) in [
        (Some("msg_not_the_request"), base.clone()),
        (None, base.clone()),
        (Some(message_id.as_str()), wrong_request),
        (Some(message_id.as_str()), wrong_operation),
    ] {
        send_json(&mut socket, control_result(&worker_id, reply_to, payload)).await;
    }
    // Keep the lease alive so the session outlives the reply timeout.
    let keepalive = async {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            send_json(&mut socket, heartbeat(&worker_id)).await;
        }
    };
    let (status, body, finished) = tokio::select! {
        result = request => result.unwrap(),
        () = keepalive => unreachable!(),
    };
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "uncertain");
    assert_eq!(body["reason"], "replyTimeout");
    assert!(
        finished.duration_since(started) >= Duration::from_millis(14_500),
        "the Hub waits its fixed reply timeout"
    );
    assert_eq!(
        hub.state().control.pending_for(&WorkerId::new(&worker_id)),
        0
    );
}
