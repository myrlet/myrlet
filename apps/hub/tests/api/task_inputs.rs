//! Durable Task inputs: `POST /v1/tasks/{id}/control` followUp persistence, batching,
//! correlation, settlement, exceptional outcomes, state matrix, and authorization.

use crate::common::*;

async fn lifecycle(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    report: Value,
) -> (u16, Value) {
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/lifecycle"),
        credential,
        connection,
        &report.to_string(),
    )
    .await
}

fn report(seq: u64, event: Value) -> Value {
    json!({ "seq": seq, "observedAtMs": 1_000 + seq as i64, "event": event })
}

/// Enroll a Worker, claim a Task, and open Round 1 so the Task is `running`.
async fn running_task(hub: &Hub) -> (String, String, Socket, String, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let definition = json!({
        "title": "Inputs",
        "prompt": "run",
        "execution": { "completionPolicy": "manual" },
    })
    .to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("input-task"), Some(&definition))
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
    let (status, body) = lifecycle(
        hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    (worker_id, credential, socket, connection, task_id)
}

fn follow_up(request_id: &str, message: &str) -> String {
    json!({
        "requestId": request_id,
        "operation": "append",
        "message": message,
    })
    .to_string()
}

async fn post_control(
    hub: &Hub,
    task_id: &str,
    token: &str,
    body: &str,
) -> tokio::task::JoinHandle<(u16, Value)> {
    let url = format!("{}/v1/tasks/{task_id}/control", hub.base);
    let token = token.to_owned();
    let body = body.to_owned();
    tokio::spawn(async move {
        let response = reqwest::Client::new()
            .post(url)
            .bearer_auth(token)
            .body(body)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let value = response.json().await.unwrap_or(Value::Null);
        (status, value)
    })
}

async fn next_task_control(socket: &mut Socket) -> Value {
    loop {
        let frame = read_frame(socket).await;
        if frame["kind"] == "task.control" {
            return frame;
        }
    }
}

fn control_result(
    worker_id: &str,
    reply_to: &str,
    task_id: &str,
    request_id: &str,
    outcome: &str,
    extra: Value,
) -> Value {
    let mut payload = json!({
        "taskId": task_id,
        "requestId": request_id,
        "operation": "append",
        "outcome": outcome,
        "startsRound": false,
    });
    if let Some(object) = extra.as_object() {
        for (key, value) in object {
            payload[key] = value.clone();
        }
    }
    json!({
        "kind": "task.control_result",
        "messageId": format!("msg_reply_{request_id}"),
        "workerId": worker_id,
        "sentAtMs": 2,
        "replyTo": reply_to,
        "payload": payload,
    })
}

async fn get_inputs(hub: &Hub, task_id: &str) -> Vec<Value> {
    let (status, body) = hub.get_admin(&format!("/v1/tasks/{task_id}/inputs")).await;
    assert_eq!(status, 200, "{body}");
    body["inputs"].as_array().cloned().unwrap_or_default()
}

async fn wait_input_status(hub: &Hub, task_id: &str, input_id: &str, expected: &str) -> Value {
    for _ in 0..100 {
        for input in get_inputs(hub, task_id).await {
            if input["id"] == input_id && input["status"] == expected {
                return input;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "input {input_id} did not reach {expected}: {:?}",
        get_inputs(hub, task_id).await
    );
}

#[tokio::test]
async fn follow_up_persists_batches_delivers_correlates_and_settles() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, connection, task_id) = running_task(&hub).await;

    let request = post_control(&hub, &task_id, ADMIN, &follow_up("req_1", "continue here")).await;
    let frame = next_task_control(&mut socket).await;
    let batch_id = frame["payload"]["requestId"].as_str().unwrap().to_string();
    assert_eq!(
        batch_id, "req_1",
        "a one-input batch keeps the input requestId"
    );
    assert_eq!(frame["payload"]["operation"], "append");
    assert_eq!(frame["payload"]["delivery"], "followUp");
    assert_eq!(frame["payload"]["afterRound"], 1);
    assert_eq!(frame["payload"]["message"], "continue here");
    let message_id = frame["messageId"].as_str().unwrap();
    send_json(
        &mut socket,
        control_result(
            &worker_id,
            message_id,
            &task_id,
            &batch_id,
            "accepted",
            json!({ "delivery": "followUp", "roundNumber": 1, "startsRound": false }),
        ),
    )
    .await;
    let (status, body) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(body["delivery"], "followUp");
    assert_eq!(body["inputStatus"], "delivered");
    assert_eq!(body["batchId"], batch_id);
    assert_eq!(body["targetRoundNumber"], 1);

    let inputs = get_inputs(&hub, &task_id).await;
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["status"], "delivered");
    assert_eq!(inputs[0]["requestId"], "req_1");
    assert_eq!(inputs[0]["message"], "continue here");
    assert_eq!(inputs[0]["batchId"], batch_id);
    assert_eq!(inputs[0]["targetRoundNumber"], 1);

    // Settling the correlated target Round settles every delivered row of that batch.
    let (status, body) = lifecycle(
        &hub,
        _credential.as_str(),
        &connection,
        &task_id,
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let settled = get_inputs(&hub, &task_id).await;
    assert_eq!(settled[0]["status"], "settled");
    assert!(settled[0].get("settledAtMs").is_some());
}

#[tokio::test]
async fn inputs_are_accepted_pending_for_held_queued_and_starting_states() {
    let hub = start().await;

    // held: accepted pending and does not alter dependency readiness or status.
    let prereq = json!({ "title": "Prereq", "prompt": "p" }).to_string();
    let prereq = hub
        .post_admin("/v1/tasks", Some("prereq"), Some(&prereq))
        .await;
    let prereq_id = prereq.1["task"]["id"].as_str().unwrap().to_string();
    let held = json!({
        "title": "Held",
        "prompt": "p",
        "dependencies": [{ "taskId": prereq_id }],
    })
    .to_string();
    let held = hub.post_admin("/v1/tasks", Some("held"), Some(&held)).await;
    assert_eq!(held.1["task"]["status"], "held", "{}", held.1);
    let held_id = held.1["task"]["id"].as_str().unwrap().to_string();
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{held_id}/control"),
            None,
            Some(&follow_up("req_held", "later")),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(body["inputStatus"], "pending");
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{held_id}")).await.1["task"]["status"],
        "held",
        "accepting an input never changes status or dependency readiness"
    );
    // Cancelling the prerequisite leaves the held input pending.
    let cancelled = hub
        .request(
            "POST",
            &format!("/v1/tasks/{prereq_id}/cancel"),
            Some(ADMIN),
            Some("cancel-prereq"),
            Some("{}"),
        )
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);
    assert_eq!(get_inputs(&hub, &held_id).await[0]["status"], "pending");
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{held_id}")).await.1["task"]["status"],
        "held"
    );

    // queued: accepted pending without creating a claim or changing status.
    let queued = json!({ "title": "Queued", "prompt": "p" }).to_string();
    let queued = hub
        .post_admin("/v1/tasks", Some("queued"), Some(&queued))
        .await;
    assert_eq!(queued.1["task"]["status"], "queued");
    let queued_id = queued.1["task"]["id"].as_str().unwrap().to_string();
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{queued_id}/control"),
            None,
            Some(&follow_up("req_queued", "queued work")),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(body["inputStatus"], "pending");
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{queued_id}")).await.1["task"]["status"],
        "queued"
    );

    // starting: claimed Task with no Round yet retains the input pending.
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task = json!({ "title": "Starting", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("starting"), Some(&task))
        .await;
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
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/control"),
            None,
            Some(&follow_up("req_starting", "wait for execution")),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(body["inputStatus"], "pending");
    let _ = (worker_id, credential);
}

#[tokio::test]
async fn draft_closing_finished_and_cancelled_reject_new_inputs() {
    let hub = start().await;

    // draft rejects both the unified append path and the direct inputs route.
    let draft = json!({ "title": "Draft" }).to_string();
    let draft = hub
        .post_admin("/v1/tasks/drafts", Some("draft"), Some(&draft))
        .await;
    assert_eq!(draft.0, 201, "{}", draft.1);
    let draft_id = draft.1["id"].as_str().unwrap().to_string();
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{draft_id}/control"),
            None,
            Some(&follow_up("req_draft", "no")),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "rejected");
    assert_eq!(body["reason"], "taskNotLive");
    let direct = hub
        .post_admin(
            &format!("/v1/tasks/{draft_id}/inputs"),
            None,
            Some(&json!({"requestId":"req_draft2","message":"no"}).to_string()),
        )
        .await;
    assert_eq!(direct.0, 409, "{}", direct.1);
    assert_eq!(direct.1["error"], "InvalidTransition");
    assert!(get_inputs(&hub, &draft_id).await.is_empty());

    // closing rejects new inputs.
    let (worker_id, credential, socket, connection, running_id) = running_task(&hub).await;
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &running_id,
        report(2, json!({ "kind": "closing" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{running_id}/control"),
            None,
            Some(&follow_up("req_closing", "no")),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "rejected");
    assert_eq!(body["reason"], "closing");
    assert!(get_inputs(&hub, &running_id).await.is_empty());

    // finished rejects new inputs (settle the open Round with reason closed first).
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &running_id,
        report(
            3,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "closed" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &running_id,
        report(4, json!({ "kind": "finish" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{running_id}/control"),
            None,
            Some(&follow_up("req_finished", "no")),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "rejected");
    assert_eq!(body["reason"], "taskNotLive");
    let _ = (worker_id, socket);

    // cancelled rejects new inputs.
    let queued = json!({ "title": "Cancel", "prompt": "p" }).to_string();
    let queued = hub
        .post_admin("/v1/tasks", Some("cancel"), Some(&queued))
        .await;
    let cancelled_id = queued.1["task"]["id"].as_str().unwrap().to_string();
    let cancelled = hub
        .request(
            "POST",
            &format!("/v1/tasks/{cancelled_id}/cancel"),
            Some(ADMIN),
            Some("cancel-it"),
            Some("{}"),
        )
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{cancelled_id}/control"),
            None,
            Some(&follow_up("req_cancelled", "no")),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "rejected");
    assert_eq!(body["reason"], "taskNotLive");
}

#[tokio::test]
async fn offline_inputs_batch_together_on_reconnect_and_keep_identity() {
    let hub = start().await;
    let (worker_id, credential, socket, _connection, task_id) = running_task(&hub).await;
    let worker = WorkerId::new(&worker_id);
    drop(socket);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while hub.state().is_online(&worker) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!hub.state().is_online(&worker));

    let first = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/control"),
            None,
            Some(&follow_up("req_a", "first message")),
        )
        .await;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first.1["outcome"], "accepted");
    assert_eq!(first.1["inputStatus"], "pending");
    let second = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/control"),
            None,
            Some(&follow_up("req_b", "second message")),
        )
        .await;
    assert_eq!(second.0, 200, "{}", second.1);
    assert_eq!(second.1["inputStatus"], "pending");

    // Both pending inputs have no batch identity while no connection can receive them.
    let pending = get_inputs(&hub, &task_id).await;
    assert_eq!(pending.len(), 2);
    for input in &pending {
        assert_eq!(input["status"], "pending");
        assert!(input.get("batchId").is_none());
    }

    // Reconnecting wakes the Task and drains both inputs as one shared batch.
    let (mut socket, _new_connection) = hub.connect(&worker_id, &credential).await;
    let frame = next_task_control(&mut socket).await;
    let batch_id = frame["payload"]["requestId"].as_str().unwrap().to_string();
    assert!(batch_id == "req_a" || batch_id == "req_b", "{batch_id}");
    let combined = frame["payload"]["message"].as_str().unwrap();
    assert!(combined.contains("first message"), "{combined}");
    assert!(combined.contains("second message"), "{combined}");
    assert!(combined.contains("\n\n---\n\n"), "{combined}");
    let message_id = frame["messageId"].as_str().unwrap();
    send_json(
        &mut socket,
        control_result(
            &worker_id,
            message_id,
            &task_id,
            &batch_id,
            "accepted",
            json!({ "delivery": "followUp", "roundNumber": 1, "startsRound": false }),
        ),
    )
    .await;
    let first = wait_input_status(
        &hub,
        &task_id,
        first.1["inputId"].as_str().unwrap(),
        "delivered",
    )
    .await;
    let second = wait_input_status(
        &hub,
        &task_id,
        second.1["inputId"].as_str().unwrap(),
        "delivered",
    )
    .await;
    assert_eq!(first["batchId"], batch_id);
    assert_eq!(second["batchId"], batch_id);
    assert!(
        first["id"] != second["id"],
        "each input remains identifiable"
    );
    assert_eq!(first["requestId"], "req_a");
    assert_eq!(second["requestId"], "req_b");
}

#[tokio::test]
async fn uncertain_batch_requires_resolution_and_does_not_block_later_inputs() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, _connection, task_id) = running_task(&hub).await;

    let request = post_control(&hub, &task_id, ADMIN, &follow_up("req_uncertain", "maybe")).await;
    let frame = next_task_control(&mut socket).await;
    let batch_id = frame["payload"]["requestId"].as_str().unwrap().to_string();
    let message_id = frame["messageId"].as_str().unwrap();
    send_json(
        &mut socket,
        control_result(
            &worker_id,
            message_id,
            &task_id,
            &batch_id,
            "uncertain",
            json!({ "reason": "nativeDeliveryUnknown", "delivery": "followUp" }),
        ),
    )
    .await;
    let (status, body) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "uncertain");
    assert_eq!(body["inputStatus"], "uncertain");
    assert_eq!(body["reason"], "nativeDeliveryUnknown");
    let uncertain_id = body["inputId"].as_str().unwrap().to_string();
    assert_eq!(get_inputs(&hub, &task_id).await[0]["status"], "uncertain");

    // A later independent input is not blocked by the uncertain batch.
    let request = post_control(&hub, &task_id, ADMIN, &follow_up("req_next", "next")).await;
    let frame = next_task_control(&mut socket).await;
    let next_batch = frame["payload"]["requestId"].as_str().unwrap().to_string();
    assert_ne!(next_batch, batch_id);
    let message_id = frame["messageId"].as_str().unwrap();
    send_json(
        &mut socket,
        control_result(
            &worker_id,
            message_id,
            &task_id,
            &next_batch,
            "accepted",
            json!({ "delivery": "followUp", "roundNumber": 1, "startsRound": false }),
        ),
    )
    .await;
    let (status, body) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(body["inputStatus"], "delivered");
    let next_id = body["inputId"].as_str().unwrap().to_string();

    // Explicit Owner resolution of the uncertain batch: confirm consumed settles it only.
    let path = format!("/v1/tasks/{task_id}/inputs/batches/{batch_id}/resolve");
    let resolved = hub
        .post_admin(&path, None, Some(r#"{"resolution":"confirmConsumed"}"#))
        .await;
    assert_eq!(resolved.0, 200, "{}", resolved.1);
    assert_eq!(resolved.1["resolution"], "confirmConsumed");
    assert_eq!(resolved.1["inputs"][0]["status"], "settled");
    let settled = wait_input_status(&hub, &task_id, &uncertain_id, "settled").await;
    assert_eq!(settled["resolution"], "confirmConsumed");
    // The later input remains untouched.
    let still_delivered = wait_input_status(&hub, &task_id, &next_id, "delivered").await;
    assert_eq!(still_delivered["status"], "delivered");
    // Resolving the same batch again is refused once it is no longer uncertain.
    let again = hub
        .post_admin(&path, None, Some(r#"{"resolution":"discard"}"#))
        .await;
    assert_eq!(again.0, 409, "{}", again.1);
    assert_eq!(again.1["error"], "InvalidTransition");
}

#[tokio::test]
async fn unsupported_follow_up_is_a_failed_outcome_and_process_is_not_interactive() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, _connection, task_id) = running_task(&hub).await;

    let request = post_control(&hub, &task_id, ADMIN, &follow_up("req_unsupported", "now")).await;
    let frame = next_task_control(&mut socket).await;
    let batch_id = frame["payload"]["requestId"].as_str().unwrap().to_string();
    let message_id = frame["messageId"].as_str().unwrap();
    send_json(
        &mut socket,
        control_result(
            &worker_id,
            message_id,
            &task_id,
            &batch_id,
            "unsupported",
            json!({ "reason": "notSupported", "delivery": "followUp" }),
        ),
    )
    .await;
    let (status, body) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "unsupported");
    assert_eq!(body["inputStatus"], "failed");
    assert_eq!(body["reason"], "notSupported");
    assert_eq!(get_inputs(&hub, &task_id).await[0]["status"], "failed");

    // A claimed Process executor can never accept a Follow-up: definitive failed outcome.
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
        .claim_one(&mut socket, &credential, &connection, "process-input")
        .await;
    let (status, body) = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/control"),
            None,
            Some(&follow_up("req_process", "cannot")),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "unsupported");
    assert_eq!(body["reason"], "notInteractive");
    assert_eq!(body["inputStatus"], "failed");
}

#[tokio::test]
async fn source_task_provenance_is_validated_and_cross_space_auth_applies() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let source_def = json!({ "title": "Source", "prompt": "p" }).to_string();
    let source = hub
        .post_admin("/v1/tasks", Some("source"), Some(&source_def))
        .await;
    let source_id = source.1["task"]["id"].as_str().unwrap().to_string();
    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&source_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);

    // A target Task in General accepts the Worker's Task-originated input with provenance.
    let target_def = json!({ "title": "Target", "prompt": "p" }).to_string();
    let target = hub
        .post_admin("/v1/tasks", Some("target"), Some(&target_def))
        .await;
    let target_id = target.1["task"]["id"].as_str().unwrap().to_string();
    let body = json!({
        "requestId": "req_from_task",
        "operation": "append",
        "message": "from the source task",
        "sourceTaskId": source_id,
    })
    .to_string();
    let (status, response) = hub
        .request(
            "POST",
            &format!("/v1/tasks/{target_id}/control"),
            Some(&credential),
            None,
            Some(&body),
        )
        .await;
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["outcome"], "accepted");
    let inputs = get_inputs(&hub, &target_id).await;
    assert_eq!(inputs[0]["sourceTaskId"], source_id);
    assert_eq!(inputs[0]["createdByWorkerId"], worker_id);
    assert_eq!(inputs[0]["status"], "pending");

    // The Worker may read inputs for a Task in a Space it may read.
    let (status, listed) = hub
        .request(
            "GET",
            &format!("/v1/tasks/{target_id}/inputs"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["inputs"][0]["id"], inputs[0]["id"]);

    // The direct inputs route persists the same durable row form.
    let direct_body = json!({ "requestId": "req_direct", "message": "direct input" }).to_string();
    let (status, created) = hub
        .request(
            "POST",
            &format!("/v1/tasks/{target_id}/inputs"),
            Some(&credential),
            None,
            Some(&direct_body),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(created["requestId"], "req_direct");
    assert_eq!(created["status"], "pending");
    // Repeating the same requestId with different content is a conflict, not a duplicate.
    let conflicting = json!({ "requestId": "req_direct", "message": "different" }).to_string();
    let (status, conflict) = hub
        .request(
            "POST",
            &format!("/v1/tasks/{target_id}/inputs"),
            Some(&credential),
            None,
            Some(&conflicting),
        )
        .await;
    assert_eq!(status, 409, "{conflict}");
    assert_eq!(conflict["error"], "IdempotencyConflict");

    // A Worker cannot spoof a source Task it does not actively claim.
    let other_def = json!({ "title": "Other", "prompt": "p" }).to_string();
    let other = hub
        .post_admin("/v1/tasks", Some("other"), Some(&other_def))
        .await;
    let other_id = other.1["task"]["id"].as_str().unwrap().to_string();
    let spoof = json!({
        "requestId": "req_spoof",
        "operation": "append",
        "message": "spoofed",
        "sourceTaskId": other_id,
    })
    .to_string();
    let (status, response) = hub
        .request(
            "POST",
            &format!("/v1/tasks/{target_id}/control"),
            Some(&credential),
            None,
            Some(&spoof),
        )
        .await;
    assert_eq!(status, 403, "{response}");
    assert_eq!(get_inputs(&hub, &target_id).await.len(), 2);

    // A Worker with no collaborate grant on the target Task's Space is refused.
    let restricted = json!({ "id": "restricted", "name": "Restricted" }).to_string();
    let created = hub.post_admin("/v1/spaces", None, Some(&restricted)).await;
    assert_eq!(created.0, 201, "{}", created.1);
    let restricted_task = json!({
        "title": "Restricted target",
        "prompt": "p",
        "spaceId": "restricted",
    })
    .to_string();
    let restricted_task = hub
        .post_admin(
            "/v1/tasks",
            Some("restricted-target"),
            Some(&restricted_task),
        )
        .await;
    let restricted_id = restricted_task.1["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, response) = hub
        .request(
            "POST",
            &format!("/v1/tasks/{restricted_id}/control"),
            Some(&credential),
            None,
            Some(&body),
        )
        .await;
    assert_eq!(status, 403, "{response}");
    assert_eq!(response["error"], "NotTaskOwner");
    assert!(get_inputs(&hub, &restricted_id).await.is_empty());
    // Input reads also follow Task read visibility: the Worker sees nothing (404).
    let (status, _) = hub
        .request(
            "GET",
            &format!("/v1/tasks/{restricted_id}/inputs"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn idle_follow_up_starts_the_next_round_without_requeue_or_claim_release() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection, task_id) = running_task(&hub).await;
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let idle = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(idle.1["task"]["status"], "idle", "{}", idle.1);
    assert_eq!(idle.1["task"]["claimedWorkerId"], worker_id);
    assert!(idle.1["task"]["claimReleasedAtMs"].is_null());

    let request = post_control(&hub, &task_id, ADMIN, &follow_up("req_idle", "next round")).await;
    let frame = next_task_control(&mut socket).await;
    let batch_id = frame["payload"]["requestId"].as_str().unwrap().to_string();
    assert_eq!(frame["payload"]["afterRound"], 1);
    let message_id = frame["messageId"].as_str().unwrap();
    // Idle start acceptance names the anticipated next Round and startsRound true.
    send_json(
        &mut socket,
        control_result(
            &worker_id,
            message_id,
            &task_id,
            &batch_id,
            "accepted",
            json!({ "delivery": "followUp", "roundNumber": 2, "startsRound": true }),
        ),
    )
    .await;
    let (status, body) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(body["inputStatus"], "delivered");
    assert_eq!(body["targetRoundNumber"], 2);

    // Idle delivery retains the existing claim, Slot and execution; acceptance alone does
    // not create a Round or change the Task status.
    let still_idle = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(still_idle.1["task"]["status"], "idle", "{}", still_idle.1);
    assert_eq!(still_idle.1["task"]["claimedWorkerId"], worker_id);
    assert!(still_idle.1["task"]["claimReleasedAtMs"].is_null());

    // Native execution evidence opens Round 2 with the batch identity as its requestId.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            3,
            json!({
                "kind": "begin",
                "roundNumber": 2,
                "requestId": batch_id,
            }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            4,
            json!({ "kind": "settle", "roundNumber": 2, "reason": "idle" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let settled = get_inputs(&hub, &task_id).await;
    assert_eq!(settled[0]["status"], "settled");
    assert_eq!(settled[0]["targetRoundNumber"], 2);
}

#[tokio::test]
async fn after_round_gate_keeps_input_pending_until_that_round_exists() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection, task_id) = running_task(&hub).await;

    let body = json!({
        "requestId": "req_later",
        "operation": "append",
        "message": "after round two",
        "afterRound": 2,
    })
    .to_string();
    let (status, response) = hub
        .post_admin(&format!("/v1/tasks/{task_id}/control"), None, Some(&body))
        .await;
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["outcome"], "accepted");
    assert_eq!(response["inputStatus"], "pending");
    let input_id = response["inputId"].as_str().unwrap().to_string();
    assert!(response.get("batchId").is_none());

    // Round 1 settles idle and Round 2 opens from Idle.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            3,
            json!({ "kind": "begin", "roundNumber": 2, "requestId": "opener_2" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    // The Begin lifecycle wake drains the now-eligible input.
    let frame = next_task_control(&mut socket).await;
    assert_eq!(frame["payload"]["afterRound"], 2);
    assert_eq!(frame["payload"]["message"], "after round two");
    let batch_id = frame["payload"]["requestId"].as_str().unwrap().to_string();
    let message_id = frame["messageId"].as_str().unwrap();
    send_json(
        &mut socket,
        control_result(
            &worker_id,
            message_id,
            &task_id,
            &batch_id,
            "accepted",
            json!({ "delivery": "followUp", "roundNumber": 2, "startsRound": false }),
        ),
    )
    .await;
    let delivered = wait_input_status(&hub, &task_id, &input_id, "delivered").await;
    assert_eq!(delivered["afterRound"], 2);
    assert_eq!(delivered["targetRoundNumber"], 2);
}
