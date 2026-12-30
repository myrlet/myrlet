//! Live append control relay: `POST /v1/tasks/{id}/control` through the Hub to a fake
//! Worker socket (`hub-api.md#live-task-control`).
//!
//! The Hub authorizes and validates, relays one `task.control` on the claiming Worker's
//! current connection, and answers with the correlated `task.control_result`. Nothing is
//! persisted: the event log does not advance.

use crate::common::*;

const APPEND: &str =
    r#"{"requestId":"req_append","operation":"append","message":"Also the changelog."}"#;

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

/// One Worker `task.control_result` frame.
fn control_result(worker_id: &str, reply_to: Option<&str>, payload: Value) -> Value {
    let mut frame = json!({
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
        "kind": "worker.heartbeat",
        "messageId": format!("msg_hb_{}", rand_suffix()),
        "workerId": worker_id,
        "sentAtMs": 1,
        "payload": {},
    })
}

/// An enrolled Worker holding one claimed `claude` Task in `general`.
async fn claimed(hub: &Hub) -> (String, String, Socket, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "control-task")
        .await;
    (worker_id, credential, socket, task_id)
}

async fn restricted_space(hub: &Hub, id: &str) {
    let body = json!({ "id": id, "name": "Restricted" }).to_string();
    let (status, response) = hub.post_admin("/v1/spaces", None, Some(&body)).await;
    assert_eq!(status, 201, "{response}");
}

async fn grant_access(hub: &Hub, space: &str, worker_id: &str, level: &str) {
    let body = json!({ "level": level }).to_string();
    let (status, response) = hub
        .request(
            "PUT",
            &format!("/v1/spaces/{space}/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(&body),
        )
        .await;
    assert_eq!(status, 200, "{response}");
}

/// An approved Worker with only `collaborate` in a restricted Space holding a claimed Task.
async fn claimed_in_restricted_space(
    hub: &Hub,
    space: &str,
    policy: &str,
) -> (String, String, Socket, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    restricted_space(hub, space).await;
    grant_access(hub, space, &worker_id, "collaborate").await;
    let definition = json!({
        "title": "Verify",
        "prompt": "run the suite",
        "spaceId": space,
        "execution": { "completionPolicy": policy },
    })
    .to_string();
    let created = hub
        .post_admin("/v1/tasks", Some(policy), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["task"]["id"].as_str().unwrap().to_string();
    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    (worker_id, credential, socket, task_id)
}

#[tokio::test]
async fn control_needs_task_write_authority_and_a_valid_body() {
    let hub = start().await;
    let (_worker_id, _credential, _socket, task_id) =
        claimed_in_restricted_space(&hub, "ops", "auto").await;
    let path = format!("/v1/tasks/{task_id}/control");

    // A Worker without read visibility cannot tell this Task from a missing ID.
    let (stranger_id, stranger_credential) = hub.pair().await;
    hub.approve(&stranger_id).await;
    let denied = hub
        .request(
            "POST",
            &path,
            Some(&stranger_credential),
            None,
            Some(APPEND),
        )
        .await;
    let missing = hub
        .request(
            "POST",
            "/v1/tasks/ZZZZZZZZZZZZZZZZ/control",
            Some(&stranger_credential),
            None,
            Some(APPEND),
        )
        .await;
    assert_eq!(denied.0, 404, "{}", denied.1);
    assert_eq!(missing.0, 404, "{}", missing.1);
    assert_eq!(
        denied.1, missing.1,
        "an inaccessible Task is concealed as missing"
    );

    // Read visibility alone still does not authorize live control.
    grant_access(&hub, "ops", &stranger_id, "read").await;
    let read_only = hub
        .request(
            "POST",
            &path,
            Some(&stranger_credential),
            None,
            Some(APPEND),
        )
        .await;
    assert_eq!(read_only.0, 403, "{}", read_only.1);
    assert_eq!(read_only.1["error"], "NotTaskOwner");

    // The live status read is gone: a GET is not a route.
    let (_other_id, other_credential) = hub.pair().await;
    let (status, _) = hub.get_as(&path, &other_credential).await;
    assert_eq!(status, 405);

    for malformed in [
        r#"{"requestId":"has space","operation":"append","message":"x"}"#,
        r#"{"requestId":"req_1","operation":"append","message":"   "}"#,
    ] {
        let (status, body) = hub.post_admin(&path, None, Some(malformed)).await;
        assert_eq!(status, 400, "{malformed}: {body}");
        assert_eq!(body["error"], "InvalidInput", "{malformed}: {body}");
    }
    // Undecodable bodies keep the Hub's ordinary JSON-decode rejection.
    for undecodable in [
        r#"{"requestId":"req_1","operation":"append"}"#,
        r#"{"requestId":"req_1","operation":"unknown"}"#,
        r#"{"requestId":"req_1","operation":"append","message":"x","delivery":"followUp"}"#,
        r#"{"requestId":"req_1","operation":"close","message":"x"}"#,
        r#"{"requestId":"req_1","operation":"append","message":"x","extra":true}"#,
        "not json",
    ] {
        let (status, body) = hub.post_admin(&path, None, Some(undecodable)).await;
        assert_eq!(status, 400, "{undecodable}: {body}");
    }
}

#[tokio::test]
async fn a_task_that_has_no_live_claim_is_rejected_without_a_worker() {
    let hub = start().await;
    let task_id = queued_task(&hub, "queued-control", "Queued").await;
    let path = format!("/v1/tasks/{task_id}/control");
    let (status, body) = hub.post_admin(&path, None, Some(APPEND)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "rejected");
    assert_eq!(body["reason"], "taskNotLive");
    assert_eq!(body["requestId"], "req_append");
    assert_eq!(body["operation"], "append");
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
        .post_admin(&format!("/v1/tasks/{task_id}/control"), None, Some(APPEND))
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
    let worker = WorkerId::new(&worker_id).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.state().is_online(&worker) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !hub.state().is_online(&worker),
        "the closed session is unregistered"
    );
    let (status, body) = hub
        .post_admin(&format!("/v1/tasks/{task_id}/control"), None, Some(APPEND))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "unavailable");
    assert_eq!(body["reason"], "workerOffline");
}

#[tokio::test]
async fn abrupt_peer_close_clears_live_presence_metrics_and_pending_control() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed_policy(&hub, "manual").await;
    let worker = WorkerId::new(worker_id.clone()).unwrap();

    send_json(
        &mut socket,
        json!({
            "kind": "worker.heartbeat",
            "messageId": "msg_hb_cleanup",
            "workerId": worker_id,
            "sentAtMs": 1,
            "payload": {
                "liveTaskIds": [task_id],
                "metrics": {
                    "sampleSeq": 1,
                    "sampledAtMs": 1_000,
                    "intervalMs": 10_000,
                    "scope": "container",
                    "cpu": { "usageCores": 0.5 },
                    "memory": { "usedBytes": 1024 },
                    "disk": { "readBytesPerSecond": 0.0 }
                }
            }
        }),
    )
    .await;
    let ack = read_frame(&mut socket).await;
    assert_eq!(ack["kind"], "hub.heartbeat_ack");

    let task = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(task.1["task"]["workerOnline"], true);
    assert_eq!(task.1["task"]["controlAvailable"], true);
    let worker_view = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(worker_view.1["worker"]["online"], true);
    assert_eq!(worker_view.1["worker"]["metrics"]["freshness"], "fresh");

    // Relay one live control request, then close the transport without a WebSocket Close
    // frame while the reply is still pending.
    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["taskId"], task_id);
    assert_eq!(hub.state().control.pending_for(&worker), 1);
    drop(socket);

    let (status, body, _) = tokio::time::timeout(Duration::from_secs(5), request)
        .await
        .expect("the pending control request settles after the abrupt close")
        .unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "uncertain");
    assert_eq!(body["reason"], "connectionChanged");

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.state().is_online(&worker) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!hub.state().is_online(&worker));
    assert!(hub.state().current_connection(&worker).is_none());
    assert!(hub.state().live_controls().is_empty());
    assert_eq!(hub.state().control.pending_for(&worker), 0);

    let worker_view = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(worker_view.1["worker"]["online"], false);
    assert_eq!(
        worker_view.1["worker"]["metrics"]["freshness"],
        "neverReported"
    );
    assert!(worker_view.1["worker"]["metrics"]["latest"].is_null());
    let task = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(task.1["task"]["workerOnline"], false);
    assert_eq!(task.1["task"]["controlAvailable"], false);
}

#[tokio::test]
async fn a_correlated_reply_round_trips_and_nothing_is_persisted() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let mut changes = hub.state().events.subscribe();

    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["taskId"], task_id);
    assert_eq!(frame["payload"]["requestId"], "req_append");
    assert_eq!(frame["payload"]["operation"], "append");
    assert_eq!(frame["payload"]["message"], "Also the changelog.");
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_append", "operation": "append",
        "outcome": "accepted", "reason": null, "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert!(body["reason"].is_null());
    assert!(body.get("state").is_none(), "append carries no live state");

    assert!(matches!(
        changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "starting");
    assert_eq!(
        hub.state()
            .control
            .pending_for(&WorkerId::new(&worker_id).unwrap()),
        0
    );
}

#[tokio::test]
async fn control_relays_use_their_own_permits_without_holding_command_permits() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let command_capacity = hub.state().command_permits.available_permits();
    let relay_capacity = hub.state().control_relay_permits.available_permits();

    let first = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let frame = next_control(&mut socket).await;
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity,
        "a pending Worker relay must release the shared command permit"
    );
    assert_eq!(
        hub.state().control_relay_permits.available_permits(),
        relay_capacity - 1
    );

    let held = hub
        .state()
        .control_relay_permits
        .clone()
        .try_acquire_many_owned((relay_capacity - 1) as u32)
        .unwrap();
    let second_body =
        r#"{"requestId":"req_control_saturated","operation":"append","message":"second"}"#;
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/control"),
            None,
            Some(second_body),
        )
        .await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(hub.state().control_relay_permits.available_permits(), 0);
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity
    );

    drop(held);
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_append", "operation": "append",
        "outcome": "accepted", "reason": null, "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = first.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(
        hub.state().control_relay_permits.available_permits(),
        relay_capacity
    );
}

#[tokio::test]
async fn a_second_request_for_a_busy_task_is_refused() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let first = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let frame = next_control(&mut socket).await;
    let path = format!("/v1/tasks/{task_id}/control");

    let (_, same) = hub.post_admin(&path, None, Some(APPEND)).await;
    assert_eq!(same["outcome"], "uncertain");
    assert_eq!(same["reason"], "requestInFlight");
    // A concurrent request with another ID now waits briefly behind the active request
    // instead of receiving controlBusy, and is relayed after the first settles.
    let other = r#"{"requestId":"req_other","operation":"append","message":"other"}"#;
    let waiting = spawn_request(&hub, "POST", &task_id, ADMIN, Some(other));
    let worker = WorkerId::new(&worker_id).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while hub.state().control.pending_for(&worker) != 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the second control request never queued");
    assert!(
        !waiting.is_finished(),
        "the second request waits behind the first"
    );
    // Answer the first; the waiting request then relays as its own frame.
    let reply = json!({
        "taskId": task_id, "requestId": "req_append", "operation": "append",
        "outcome": "accepted", "startsRound": false,
    });
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (_, first_body, _) = first.await.unwrap();
    assert_eq!(first_body["outcome"], "accepted");
    let second_frame = next_control(&mut socket).await;
    assert_eq!(second_frame["payload"]["requestId"], "req_other");
    let second_id = second_frame["messageId"].as_str().unwrap().to_owned();
    let second_reply = json!({
        "taskId": task_id, "requestId": "req_other", "operation": "append",
        "outcome": "accepted", "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&second_id), second_reply),
    )
    .await;
    let (_, waiting_body, _) = waiting.await.unwrap();
    assert_eq!(waiting_body["outcome"], "accepted");
    assert_eq!(
        hub.state()
            .control
            .pending_for(&WorkerId::new(&worker_id).unwrap()),
        0
    );
    return;
}

#[tokio::test]
async fn a_replaced_connection_answers_connection_changed() {
    let hub = start().await;
    let (worker_id, credential, mut socket, task_id) = claimed(&hub).await;
    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let frame = next_control(&mut socket).await;
    // The frame was written; a newer session for the same Worker supersedes this one.
    let (_newer, _connection) = hub.connect(&worker_id, &credential).await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "uncertain");
    assert_eq!(body["reason"], "connectionChanged");

    // A late reply on the superseded socket is never accepted.
    let reply = json!({
        "taskId": task_id, "requestId": "req_append", "operation": "append", "outcome": "accepted",
        "startsRound": false,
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
        hub.state()
            .control
            .pending_for(&WorkerId::new(&worker_id).unwrap()),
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
    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let frame = next_control(&mut socket).await;
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let base = json!({
        "taskId": task_id, "requestId": "req_append", "operation": "append", "outcome": "accepted",
        "startsRound": false,
    });
    let mut wrong_request = base.clone();
    wrong_request["requestId"] = json!("req_other");
    let mut wrong_task = base.clone();
    wrong_task["taskId"] = json!("ABCDEFGHJKMNPQRT");
    for (reply_to, payload) in [
        (Some("msg_not_the_request"), base.clone()),
        (None, base.clone()),
        (Some(message_id.as_str()), wrong_request),
        (Some(message_id.as_str()), wrong_task),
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
        hub.state()
            .control
            .pending_for(&WorkerId::new(&worker_id).unwrap()),
        0
    );
}

const CLOSE: &str = r#"{"requestId":"req_close","operation":"close"}"#;

/// A claimed interactive Task with an explicit completion policy.
async fn claimed_policy(hub: &Hub, policy: &str) -> (String, String, Socket, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let definition = json!({
        "title": "Verify",
        "prompt": "run the suite",
        "execution": { "completionPolicy": policy },
    })
    .to_string();
    let created = hub
        .post_admin("/v1/tasks", Some(policy), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["task"]["id"].as_str().unwrap().to_string();
    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["payload"]["taskId"], task_id);
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    (worker_id, credential, socket, task_id)
}

#[tokio::test]
async fn close_relays_one_correlated_request_with_write_authority() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) =
        claimed_in_restricted_space(&hub, "close-ops", "auto").await;
    let path = format!("/v1/tasks/{task_id}/control");

    // A Worker-tier credential without visibility cannot distinguish this Task from a
    // missing one; an owner-tier Worker holds Task management authority regardless of Task owner.
    let (stranger_id, stranger_credential) = hub.pair().await;
    hub.approve(&stranger_id).await;
    let (status, _) = hub
        .request("POST", &path, Some(&stranger_credential), None, Some(CLOSE))
        .await;
    assert_eq!(status, 404);

    let mut changes = hub.state().events.subscribe();
    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(CLOSE));
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "close");
    assert_eq!(frame["payload"]["taskId"], task_id);
    assert_eq!(frame["payload"]["requestId"], "req_close");
    assert!(frame["payload"].get("message").is_none());
    assert!(frame["payload"].get("delivery").is_none());
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_close", "operation": "close", "outcome": "accepted",
        "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert!(matches!(
        changes.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "starting");
}

#[tokio::test]
async fn malformed_close_payloads_are_invalid_input() {
    let hub = start().await;
    let (_worker_id, _credential, _socket, task_id) = claimed(&hub).await;
    let path = format!("/v1/tasks/{task_id}/control");
    for malformed in [
        r#"{"requestId":"req_1","operation":"close","message":"not close"}"#,
        r#"{"requestId":"req_1","operation":"close","afterRound":1}"#,
        r#"{"requestId":"req_1","operation":"interrupt","message":"no"}"#,
        r#"{"requestId":"has space","operation":"close"}"#,
    ] {
        let (status, body) = hub.post_admin(&path, None, Some(malformed)).await;
        assert_eq!(status, 400, "{malformed}: {body}");
        assert_eq!(body["error"], "InvalidInput", "{malformed}: {body}");
    }
    // An append still requires a message.
    let (status, body) = hub
        .post_admin(
            &path,
            None,
            Some(r#"{"requestId":"req_2","operation":"append"}"#),
        )
        .await;
    assert_eq!(status, 400, "{body}");
}

/// A `liveTaskIds` sample is freshness data: it sets `controlAvailable` only on the full read
/// of the named Task, and an omitted entry clears it so a stale actionable idle never
/// survives. The AsyncTask status itself never changes from a heartbeat.
#[tokio::test]
async fn a_heartbeat_live_task_ids_drives_control_available_only() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, manual_task) = claimed_policy(&hub, "manual").await;

    // A heartbeat naming the Worker's own Task marks live control without changing status.
    send_json(
        &mut socket,
        json!({
            "kind": "worker.heartbeat",
            "messageId": "msg_hb", "workerId": worker_id, "sentAtMs": 1,
            "payload": { "liveTaskIds": [manual_task] },
        }),
    )
    .await;
    let shown = hub.get_admin(&format!("/v1/tasks/{manual_task}")).await;
    assert_eq!(shown.1["task"]["controlAvailable"], true);
    assert_eq!(shown.1["task"]["workerOnline"], true);
    assert_eq!(
        shown.1["task"]["status"], "starting",
        "a heartbeat never drives a business transition"
    );

    // An omitted sample clears control availability rather than leaving a stale `idle`.
    send_json(&mut socket, heartbeat(&worker_id)).await;
    let shown = hub.get_admin(&format!("/v1/tasks/{manual_task}")).await;
    assert_eq!(shown.1["task"]["controlAvailable"], false);

    // A foreign Task (not claimed by this Worker) is never shown as control-available.
    let foreign = hub
        .post_admin(
            "/v1/tasks",
            Some("foreign"),
            Some(&json!({"title":"foreign","prompt":"p"}).to_string()),
        )
        .await
        .1["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    send_json(
        &mut socket,
        json!({
            "kind": "worker.heartbeat",
            "messageId": "msg_hb2", "workerId": worker_id, "sentAtMs": 1,
            "payload": { "liveTaskIds": [foreign, manual_task] },
        }),
    )
    .await;
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{foreign}")).await.1["task"]["controlAvailable"],
        false
    );
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{manual_task}")).await.1["task"]["controlAvailable"],
        true
    );

    // A superseded connection's sample is never read: reconnecting clears the old entry.
    let _ = hub.connect(&worker_id, _credential.as_str()).await;
    let shown = hub.get_admin(&format!("/v1/tasks/{manual_task}")).await;
    assert_eq!(
        shown.1["task"]["controlAvailable"], false,
        "a replaced connection's freshness is discarded"
    );
    assert!(hub.state().live_controls().is_empty());
}

#[tokio::test]
async fn a_close_reply_on_a_superseded_connection_does_not_acknowledge() {
    let hub = start().await;
    let (worker_id, credential, mut socket, task_id) = claimed(&hub).await;
    let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(CLOSE));
    let frame = next_control(&mut socket).await;
    let _ = hub.connect(&worker_id, &credential).await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "uncertain");
    assert_eq!(body["reason"], "connectionChanged");
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_close", "operation": "close", "outcome": "accepted",
        "startsRound": false,
    });
    let _ = futures::SinkExt::send(
        &mut socket,
        tokio_tungstenite::tungstenite::Message::Text(
            control_result(&worker_id, Some(&message_id), reply).to_string(),
        ),
    )
    .await;
    assert_eq!(
        hub.state()
            .control
            .pending_for(&WorkerId::new(&worker_id).unwrap()),
        0
    );
}

/// A heartbeat from a superseded connection is fenced out: it neither refreshes the lease nor
/// replaces the current connection's live-presence sample, even though both fenced writes
/// race the replacement.
#[tokio::test]
async fn a_superseded_connection_cannot_publish_live_presence() {
    let hub = start().await;
    let (worker_id, credential, mut old_socket, task_id) = claimed_policy(&hub, "manual").await;
    let worker = WorkerId::new(&worker_id).unwrap();
    let target = TaskId::new(&task_id).unwrap();

    // The current connection reports a usable live control channel for the Task.
    let old_connection = hub
        .state()
        .current_connection(&worker)
        .expect("a live connection");
    send_json(
        &mut old_socket,
        json!({
            "kind": "worker.heartbeat",
            "messageId": "msg_first", "workerId": worker_id, "sentAtMs": 1,
            "payload": { "liveTaskIds": [task_id] },
        }),
    )
    .await;
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["controlAvailable"],
        true
    );

    // A newer connection supersedes it and stops reporting the Task as live.
    let (mut new_socket, new_connection) = hub.connect(&worker_id, &credential).await;
    send_json(
        &mut new_socket,
        json!({
            "kind": "worker.heartbeat",
            "messageId": "msg_second", "workerId": worker_id, "sentAtMs": 1,
            "payload": { "liveTaskIds": [] },
        }),
    )
    .await;
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["controlAvailable"],
        false
    );

    // The stale connection's late heartbeat cannot restore the replacement's presence.
    send_json(
        &mut old_socket,
        json!({
            "kind": "worker.heartbeat",
            "messageId": "msg_third", "workerId": worker_id, "sentAtMs": 1,
            "payload": { "liveTaskIds": [task_id] },
        }),
    )
    .await;
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["controlAvailable"],
        false,
        "a superseded connection's sample is never written"
    );
    assert!(!hub
        .state()
        .has_live_control(&worker, &old_connection, &target));
    assert!(!hub
        .state()
        .has_live_control(&worker, &new_connection, &target));
}

/// A Worker with `collaborate` on the Task's Space may Append and Close another live Task;
/// `read` and `execute` grants alone cannot. A Task in another restricted Space stays out
/// of reach even though the Worker collaborates on `general`.
#[tokio::test]
async fn collaborate_grant_allows_append_and_close_but_lower_grants_do_not() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    restricted_space(&hub, "collab").await;
    grant_access(&hub, "collab", &worker_id, "read").await;
    let definition = json!({
        "title": "Collaborative",
        "prompt": "p",
        "spaceId": "collab",
    })
    .to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("collab-task"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["task"]["id"].as_str().unwrap().to_string();

    // Read access does not admit a claim.
    let claim = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claim.0, 403, "{}", claim.1);
    assert_eq!(claim.1["error"], "Forbidden");

    let path = format!("/v1/tasks/{task_id}/control");
    let append = r#"{"requestId":"req_collab_append","operation":"append","message":"Continue."}"#;
    // Read alone cannot control a live Task even before it is claimed.
    let denied = hub
        .request("POST", &path, Some(&credential), None, Some(append))
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    assert_eq!(denied.1["error"], "NotTaskOwner");

    // Collaborate includes claim admission and live Append/Interrupt/Close control.
    grant_access(&hub, "collab", &worker_id, "collaborate").await;
    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], task_id);
    let claim = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claim.0, 200, "{}", claim.1);
    let request = spawn_request(&hub, "POST", &task_id, &credential, Some(append));
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "append");
    assert_eq!(frame["payload"]["requestId"], "req_collab_append");
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_collab_append", "operation": "append",
        "outcome": "accepted", "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");

    let close = r#"{"requestId":"req_collab_close","operation":"close"}"#;
    let request = spawn_request(&hub, "POST", &task_id, &credential, Some(close));
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "close");
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_collab_close", "operation": "close",
        "outcome": "accepted", "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");

    // A Task in another restricted Space is not reachable through general collaboration.
    restricted_space(&hub, "elsewhere").await;
    let other_task = hub
        .post_admin(
            "/v1/tasks",
            Some("elsewhere-task"),
            Some(
                &json!({
                    "title": "Elsewhere",
                    "prompt": "p",
                    "spaceId": "elsewhere",
                })
                .to_string(),
            ),
        )
        .await
        .1["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let denied = hub
        .request(
            "POST",
            &format!("/v1/tasks/{other_task}/control"),
            Some(&credential),
            None,
            Some(close),
        )
        .await;
    assert_eq!(denied.0, 404, "{}", denied.1);
    assert_eq!(denied.1["error"], "NotFound");
}

#[tokio::test]
async fn append_is_refused_locally_while_closing_and_repeated_close_relays() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let _path = format!("/v1/tasks/{task_id}/control");

    // The Worker already announced Closing through its lifecycle; the Hub's Task is closing.
    hub.set_task_status(&task_id, "closing").await;
    let append = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let (status, body, _) = append.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        (body["outcome"].as_str(), body["reason"].as_str()),
        (Some("rejected"), Some("closing"))
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), next_control(&mut socket))
            .await
            .is_err(),
        "a closing Task's Append is never relayed"
    );

    // Close remains available while closing and is idempotent on repetition.
    for request_id in ["req_close_1", "req_close_2"] {
        let body = json!({ "requestId": request_id, "operation": "close" }).to_string();
        let request = spawn_request(&hub, "POST", &task_id, ADMIN, Some(&body));
        let frame = next_control(&mut socket).await;
        assert_eq!(frame["payload"]["requestId"], request_id);
        let message_id = frame["messageId"].as_str().unwrap().to_owned();
        let reply = json!({
            "taskId": task_id, "requestId": request_id, "operation": "close",
            "outcome": "accepted", "startsRound": false,
        });
        send_json(
            &mut socket,
            control_result(&worker_id, Some(&message_id), reply),
        )
        .await;
        let (status, answer, _) = request.await.unwrap();
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["outcome"], "accepted");
    }
}

#[tokio::test]
async fn concurrent_appends_serialize_through_one_task_gate() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let first = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let frame = next_control(&mut socket).await;
    let first_id = frame["messageId"].as_str().unwrap().to_owned();
    let second_body = r#"{"requestId":"req_second","operation":"append","message":"second"}"#;
    let second = spawn_request(&hub, "POST", &task_id, ADMIN, Some(second_body));
    // While the first reply is pending, the second request waits without a frame.
    assert!(
        tokio::time::timeout(Duration::from_millis(120), next_control(&mut socket))
            .await
            .is_err()
    );
    let reply = json!({
        "taskId": task_id, "requestId": "req_append", "operation": "append",
        "outcome": "accepted", "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&first_id), reply),
    )
    .await;
    assert_eq!(first.await.unwrap().1["outcome"], "accepted");
    // The second is then relayed as its own independent frame and request ID.
    let second_frame = next_control(&mut socket).await;
    assert_eq!(second_frame["payload"]["requestId"], "req_second");
    assert_eq!(second_frame["payload"]["message"], "second");
    let second_id = second_frame["messageId"].as_str().unwrap().to_owned();
    let second_reply = json!({
        "taskId": task_id, "requestId": "req_second", "operation": "append",
        "outcome": "accepted", "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&second_id), second_reply),
    )
    .await;
    assert_eq!(second.await.unwrap().1["outcome"], "accepted");
}

#[tokio::test]
async fn a_draining_worker_still_receives_control_for_its_claimed_task() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let (status, body) = hub
        .patch_admin(
            &format!("/v1/workers/{worker_id}"),
            Some(r#"{"draining":true}"#),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["draining"], true);

    // Append still relays to the draining Worker's current connection.
    let append = spawn_request(&hub, "POST", &task_id, ADMIN, Some(APPEND));
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "append");
    assert_eq!(frame["payload"]["requestId"], "req_append");
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_append", "operation": "append",
        "outcome": "accepted", "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = append.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");

    // Close also relays; draining only refuses new claims.
    let close = spawn_request(&hub, "POST", &task_id, ADMIN, Some(CLOSE));
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "close");
    assert_eq!(frame["payload"]["requestId"], "req_close");
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_close", "operation": "close",
        "outcome": "accepted", "startsRound": false,
    });
    send_json(
        &mut socket,
        control_result(&worker_id, Some(&message_id), reply),
    )
    .await;
    let (status, body, _) = close.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
}
