//! Shared operator Inbox routes: sender authority, Admin/Owner shared reads, Admin-only
//! marker, explicit decisions, one durable answer forwarded through Task Append,
//! withdrawal, bounded summary discovery, replay, validation, and invalidations.

use crate::common::*;
use futures::StreamExt;

/// A worker-tier caller and the Task it claimed.
async fn worker_with_claimed_task(hub: &Hub) -> (String, String, Socket, String, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "inbox-task")
        .await;
    (worker_id, credential, socket, connection, task_id)
}

/// An Owner-tier caller and the Task it claimed.
async fn owner_with_claimed_task(hub: &Hub) -> (String, String, Socket, String, String) {
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;
    let (mut socket, connection) = hub.connect(&worker_id, &credential).await;
    hub.approve(&worker_id).await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "owner-inbox-task")
        .await;
    (worker_id, credential, socket, connection, task_id)
}

/// An approved Owner-tier Worker credential that does not need a live connection.
async fn owner_credentials(hub: &Hub) -> (String, String) {
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;
    hub.approve(&worker_id).await;
    (worker_id, credential)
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

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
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
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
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
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    })
}

async fn create_decision(
    hub: &Hub,
    credential: &str,
    task_id: &str,
    key: &str,
    choices: Value,
) -> (u16, Value) {
    hub.request(
        "POST",
        "/v1/inbox",
        Some(credential),
        Some(key),
        Some(
            &json!({
                "markdown": "How should we proceed?",
                "taskId": task_id,
                "decision": { "choices": choices },
            })
            .to_string(),
        ),
    )
    .await
}

async fn assert_no_control_frame(socket: &mut Socket) {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return;
        }
        match tokio::time::timeout(remaining, read_frame(socket)).await {
            Err(_) => return,
            Ok(frame) => assert_ne!(
                frame["kind"], "task.control",
                "unexpected task.control frame: {frame}"
            ),
        }
    }
}

#[tokio::test]
async fn authentication_runs_before_any_body_is_parsed() {
    let hub = start().await;
    let malformed = hub
        .request("POST", "/v1/inbox", None, Some("k"), Some("{"))
        .await;
    assert_eq!(malformed.0, 401, "{}", malformed.1);
    assert_eq!(malformed.1["error"], "Unauthorized");

    let unknown_query = hub
        .request(
            "GET",
            "/v1/inbox?bogus=1",
            Some("not-a-credential"),
            None,
            None,
        )
        .await;
    assert_eq!(unknown_query.0, 401);
}

#[tokio::test]
async fn worker_sender_needs_its_own_claimed_task_and_cannot_read_shared_inbox() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;

    let created = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k1"),
            Some(&json!({ "markdown": "hello", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["markdown"], "hello");
    assert_eq!(created.1["taskId"], task_id);
    assert_eq!(created.1["senderWorkerId"], _worker_id);
    assert!(created.1["readAtMs"].is_null());
    assert!(created.1.get("decision").is_none());
    assert!(created.1.get("answer").is_none());
    assert!(created.1.get("withdrawnAtMs").is_none());
    let message_id = created.1["id"].as_str().unwrap().to_owned();
    assert!(message_id.starts_with("msg_"), "{message_id}");

    // Without a Task reference a worker-tier sender is refused.
    let unreferenced = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k2"),
            Some(r#"{"markdown":"no task"}"#),
        )
        .await;
    assert_eq!(unreferenced.0, 400, "{}", unreferenced.1);

    // The caller cannot supply or override the authenticated Worker identity.
    let forged = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("forged"),
            Some(
                &json!({
                    "markdown": "forged",
                    "taskId": task_id,
                    "senderWorkerId": "0000000000000000",
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(forged.0, 400, "{}", forged.1);

    // A Task it did not claim is concealed, not revealed.
    let unclaimed = queued_task(&hub, "other-task", "Other").await;
    let foreign = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k3"),
            Some(&json!({ "markdown": "x", "taskId": unclaimed }).to_string()),
        )
        .await;
    assert_eq!(foreign.0, 404, "{}", foreign.1);
    assert_eq!(foreign.1["error"], "NotFound");

    // Ordinary Worker-tier callers cannot read or answer the shared Inbox, including
    // messages they sent themselves.
    for (method, path, key, body) in [
        ("GET", "/v1/inbox".to_owned(), None, None),
        ("GET", format!("/v1/inbox/{message_id}"), None, None),
        ("GET", "/v1/inbox/summary".to_owned(), None, None),
        (
            "POST",
            format!("/v1/inbox/{message_id}/answer"),
            Some("answer-worker".to_owned()),
            Some(r#"{"text":"nope"}"#.to_owned()),
        ),
    ] {
        let denied = hub
            .request(
                method,
                &path,
                Some(&credential),
                key.as_deref(),
                body.as_deref(),
            )
            .await;
        assert_eq!(denied.0, 403, "{method} {path}: {}", denied.1);
        assert_eq!(
            denied.1["error"], "Forbidden",
            "{method} {path}: {}",
            denied.1
        );
    }

    // Admin reads everything; reads never mark the message.
    let admin_read = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(admin_read.0, 200, "{}", admin_read.1);
    assert!(admin_read.1["readAtMs"].is_null());
}

#[tokio::test]
async fn owner_reads_shared_inbox_and_answers_through_existing_task_append() {
    let hub = start().await;
    let (sender_worker, sender_credential, mut sender_socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let (owner_id, owner_credential) = owner_credentials(&hub).await;

    let created = create_decision(
        &hub,
        &sender_credential,
        &task_id,
        "decision-1",
        json!([
            {"id": "publish", "label": "Publish now"},
            {"id": "wait", "label": "Wait until tomorrow"}
        ]),
    )
    .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let message_id = created.1["id"].as_str().unwrap().to_owned();
    assert_eq!(
        created.1["decision"]["choices"].as_array().unwrap().len(),
        2
    );

    // Owner-tier reads the shared Inbox from another Worker without resolving the decision.
    let page = hub
        .request("GET", "/v1/inbox", Some(&owner_credential), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    assert_eq!(page.1["messages"].as_array().unwrap().len(), 1);
    let detail = hub
        .request(
            "GET",
            &format!("/v1/inbox/{message_id}"),
            Some(&owner_credential),
            None,
            None,
        )
        .await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert!(detail.1.get("answer").is_none());
    assert!(detail.1.get("withdrawnAtMs").is_none());

    let summary = hub
        .request(
            "GET",
            "/v1/inbox/summary",
            Some(&owner_credential),
            None,
            None,
        )
        .await;
    assert_eq!(summary.0, 200, "{}", summary.1);
    assert_eq!(summary.1["tasks"][0]["taskId"], task_id);
    assert_eq!(summary.1["tasks"][0]["pendingDecisionCount"], 1);
    assert_eq!(summary.1["tasks"][0]["unreadNoticeCount"], 0);

    // Submitting a supported choice forwards one attributed Append to the originating Task.
    let answer_path = format!("/v1/inbox/{message_id}/answer");
    let request = spawn_inbox_request(
        &hub,
        "POST",
        answer_path.clone(),
        owner_credential.clone(),
        Some("answer-1".to_owned()),
        Some(r#"{"choiceId":"publish"}"#.to_owned()),
    );
    let frame = next_control(&mut sender_socket).await;
    assert_eq!(frame["payload"]["taskId"], task_id);
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{message_id}"));
    assert_eq!(frame["payload"]["operation"], "append");
    let appended = frame["payload"]["message"].as_str().unwrap();
    assert!(appended.contains(&message_id), "{appended}");
    assert!(appended.contains(&owner_id), "{appended}");
    assert!(appended.contains("publish"), "{appended}");
    assert!(appended.contains("Publish now"), "{appended}");
    accept_control(&mut sender_socket, &sender_worker, &frame).await;
    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{answered}");
    assert_eq!(answered["answer"]["choiceId"], "publish");
    assert_eq!(answered["answer"]["answeredBy"]["kind"], "worker");
    assert_eq!(answered["answer"]["answeredBy"]["workerId"], owner_id);
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    assert_eq!(
        answered["answer"]["appendResult"]["requestId"],
        format!("inbox_{message_id}")
    );
    assert!(answered["answer"]["appendResult"]["taskId"] == task_id);

    // Replay returns the original committed message and sends no second Append.
    let replay = hub
        .request(
            "POST",
            &answer_path,
            Some(&owner_credential),
            Some("answer-1"),
            Some(r#"{"choiceId":"publish"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1, answered);
    assert_no_control_frame(&mut sender_socket).await;

    // Conflicting duplicate answers and key reuse with a different body are rejected.
    let conflict = hub
        .request(
            "POST",
            &answer_path,
            Some(&owner_credential),
            Some("answer-2"),
            Some(r#"{"choiceId":"wait"}"#),
        )
        .await;
    assert_eq!(conflict.0, 409, "{}", conflict.1);
    assert_eq!(conflict.1["error"], "InboxAlreadyAnswered");
    let key_reuse = hub
        .request(
            "POST",
            &answer_path,
            Some(&owner_credential),
            Some("answer-1"),
            Some(r#"{"choiceId":"wait"}"#),
        )
        .await;
    assert_eq!(key_reuse.0, 409, "{}", key_reuse.1);
    assert_eq!(key_reuse.1["error"], "IdempotencyConflict");
    assert_no_control_frame(&mut sender_socket).await;

    // Marking the shared read marker never reopens or clears the recorded answer.
    let marked = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{message_id}"),
            Some(ADMIN),
            Some("mark-read"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(marked.0, 200, "{}", marked.1);
    assert!(marked.1["readAtMs"].is_i64());
    assert_eq!(marked.1["answer"]["choiceId"], "publish");
    let summary = hub
        .request(
            "GET",
            "/v1/inbox/summary",
            Some(&owner_credential),
            None,
            None,
        )
        .await;
    assert_eq!(summary.0, 200, "{}", summary.1);
    assert!(summary.1["tasks"].as_array().unwrap().is_empty());

    // A second independent open question can be answered with free text by Admin.
    let second = create_decision(&hub, &sender_credential, &task_id, "decision-2", json!([])).await;
    assert_eq!(second.0, 201, "{}", second.1);
    let second_id = second.1["id"].as_str().unwrap().to_owned();
    let second_path = format!("/v1/inbox/{second_id}/answer");
    let request = spawn_inbox_request(
        &hub,
        "POST",
        second_path,
        ADMIN.to_owned(),
        Some("admin-free-text".to_owned()),
        Some(r#"{"text":"Send it to staging first, then ask me again."}"#.to_owned()),
    );
    let frame = next_control(&mut sender_socket).await;
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{second_id}"));
    let appended = frame["payload"]["message"].as_str().unwrap();
    assert!(appended.contains("Admin"), "{appended}");
    assert!(
        appended.contains("Send it to staging first, then ask me again."),
        "{appended}"
    );
    accept_control(&mut sender_socket, &sender_worker, &frame).await;
    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{answered}");
    assert_eq!(
        answered["answer"]["text"],
        "Send it to staging first, then ask me again."
    );
    assert_eq!(answered["answer"]["answeredBy"]["kind"], "admin");
    assert!(answered["answer"]["answeredBy"].get("workerId").is_none());
}

#[tokio::test]
async fn concurrent_conflicting_answers_send_one_append_and_keep_one_answer() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let created = create_decision(
        &hub,
        &credential,
        &task_id,
        "decision-concurrent",
        json!([
            {"id": "a", "label": "Choice A"},
            {"id": "b", "label": "Choice B"}
        ]),
    )
    .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let message_id = created.1["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/inbox/{message_id}/answer");
    let first = spawn_inbox_request(
        &hub,
        "POST",
        path.clone(),
        ADMIN.to_owned(),
        Some("answer-a".to_owned()),
        Some(r#"{"choiceId":"a"}"#.to_owned()),
    );
    let second = spawn_inbox_request(
        &hub,
        "POST",
        path.clone(),
        ADMIN.to_owned(),
        Some("answer-b".to_owned()),
        Some(r#"{"choiceId":"b"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame).await;
    let one = first.await.unwrap();
    let two = second.await.unwrap();
    let (winner_status, winner) = if one.0 == 200 { &one } else { &two };
    let (loser_status, loser) = if one.0 == 200 { &two } else { &one };
    assert_eq!(*winner_status, 200, "{winner}");
    assert_eq!(*loser_status, 409, "{loser}");
    assert_eq!(loser["error"], "InboxAlreadyAnswered");
    let recorded = winner["answer"]["choiceId"].as_str().unwrap();
    assert!(recorded == "a" || recorded == "b");
    assert_no_control_frame(&mut socket).await;

    // The recorded answer is durable and a retry cannot replace it.
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["choiceId"], recorded);
}

#[tokio::test]
async fn independent_open_questions_on_one_task_answer_concurrently() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let first = create_decision(&hub, &credential, &task_id, "q1", json!([])).await;
    assert_eq!(first.0, 201, "{}", first.1);
    let second = create_decision(&hub, &credential, &task_id, "q2", json!([])).await;
    assert_eq!(second.0, 201, "{}", second.1);
    let first_id = first.1["id"].as_str().unwrap().to_owned();
    let second_id = second.1["id"].as_str().unwrap().to_owned();

    let request_one = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{first_id}/answer"),
        ADMIN.to_owned(),
        Some("q1-answer".to_owned()),
        Some(r#"{"text":"first answer"}"#.to_owned()),
    );
    let request_two = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{second_id}/answer"),
        ADMIN.to_owned(),
        Some("q2-answer".to_owned()),
        Some(r#"{"text":"second answer"}"#.to_owned()),
    );
    let frame_one = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame_one).await;
    let frame_two = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame_two).await;
    let one = request_one.await.unwrap();
    let two = request_two.await.unwrap();
    assert_eq!(one.0, 200, "{}", one.1);
    assert_eq!(two.0, 200, "{}", two.1);
    assert_eq!(one.1["answer"]["text"], "first answer");
    assert_eq!(two.1["answer"]["text"], "second answer");
    let mut request_ids = vec![
        frame_one["payload"]["requestId"]
            .as_str()
            .unwrap()
            .to_owned(),
        frame_two["payload"]["requestId"]
            .as_str()
            .unwrap()
            .to_owned(),
    ];
    request_ids.sort();
    let mut expected = vec![format!("inbox_{first_id}"), format!("inbox_{second_id}")];
    expected.sort();
    assert_eq!(request_ids, expected);
}

#[tokio::test]
async fn closed_task_answer_surfaces_existing_control_outcome_without_reopening() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let created = create_decision(&hub, &credential, &task_id, "q-closed", json!([])).await;
    assert_eq!(created.0, 201, "{}", created.1);
    let message_id = created.1["id"].as_str().unwrap().to_owned();
    hub.set_task_status(&task_id, "finished").await;
    let answered = hub
        .request(
            "POST",
            &format!("/v1/inbox/{message_id}/answer"),
            Some(ADMIN),
            Some("closed-answer"),
            Some(r#"{"text":"after finish"}"#),
        )
        .await;
    assert_eq!(answered.0, 200, "{}", answered.1);
    assert_eq!(answered.1["answer"]["appendResult"]["outcome"], "rejected");
    assert_eq!(
        answered.1["answer"]["appendResult"]["reason"],
        "taskNotLive"
    );
    assert_no_control_frame(&mut socket).await;
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["text"], "after finish");
    let status = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(status.0, 200, "{}", status.1);
    assert_eq!(status.1["task"]["status"], "finished");
}

#[tokio::test]
async fn withdrawal_is_sender_only_and_blocks_late_answers() {
    let hub = start().await;
    let (_worker_id, credential, socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let (owner_id, owner_credential) = owner_credentials(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "withdraw-me",
        json!([{"id": "yes", "label": "Yes"}]),
    )
    .await;
    assert_eq!(decision.0, 201, "{}", decision.1);
    let message_id = decision.1["id"].as_str().unwrap().to_owned();
    let notice = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("notice-withdraw"),
            Some(&json!({"markdown":"FYI", "taskId": task_id}).to_string()),
        )
        .await;
    assert_eq!(notice.0, 201, "{}", notice.1);
    let notice_id = notice.1["id"].as_str().unwrap().to_owned();
    drop(socket);

    // Owner and Admin can read but cannot withdraw another Worker's request.
    for token in [owner_credential.as_str(), ADMIN] {
        let denied = hub
            .request(
                "PATCH",
                &format!("/v1/inbox/{message_id}"),
                Some(token),
                Some("owner-withdraw"),
                Some(r#"{"withdraw":true}"#),
            )
            .await;
        assert_eq!(denied.0, 403, "{}", denied.1);
        assert_eq!(denied.1["error"], "Forbidden");
    }
    // A notice is not a decision request and cannot be withdrawn.
    let notice_withdraw = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{notice_id}"),
            Some(&credential),
            Some("notice-withdraw-key"),
            Some(r#"{"withdraw":true}"#),
        )
        .await;
    assert_eq!(notice_withdraw.0, 400, "{}", notice_withdraw.1);

    // The original sender can withdraw after disconnect; no live connection is required.
    let withdrawn = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{message_id}"),
            Some(&credential),
            Some("withdraw-1"),
            Some(r#"{"withdraw":true}"#),
        )
        .await;
    assert_eq!(withdrawn.0, 200, "{}", withdrawn.1);
    let stamp = withdrawn.1["withdrawnAtMs"]
        .as_i64()
        .expect("withdrawnAtMs");
    assert!(withdrawn.1.get("answer").is_none());
    let repeated = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{message_id}"),
            Some(&credential),
            Some("withdraw-2"),
            Some(r#"{"withdraw":true}"#),
        )
        .await;
    assert_eq!(repeated.0, 200, "{}", repeated.1);
    assert_eq!(repeated.1["withdrawnAtMs"], stamp);

    // A late answer is rejected and nothing is sent to the Task.
    let late = hub
        .request(
            "POST",
            &format!("/v1/inbox/{message_id}/answer"),
            Some(&owner_credential),
            Some("late-answer"),
            Some(r#"{"choiceId":"yes"}"#),
        )
        .await;
    assert_eq!(late.0, 409, "{}", late.1);
    assert_eq!(late.1["error"], "InboxWithdrawn");
    let detail = hub
        .request(
            "GET",
            &format!("/v1/inbox/{message_id}"),
            Some(&owner_credential),
            None,
            None,
        )
        .await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["withdrawnAtMs"], stamp);
    assert!(detail.1.get("answer").is_none());
    let _ = owner_id;
}

#[tokio::test]
async fn invalid_answer_shapes_and_unsupported_choices_are_invalid_input() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "shape-decision",
        json!([{"id": "publish", "label": "Publish now"}]),
    )
    .await;
    assert_eq!(decision.0, 201, "{}", decision.1);
    let id = decision.1["id"].as_str().unwrap();
    let path = format!("/v1/inbox/{id}/answer");
    for (key, body) in [
        ("empty", r#"{}"#),
        ("both", r#"{"choiceId":"publish","text":"x"}"#),
        ("unsupported", r#"{"choiceId":"other"}"#),
        ("blank", r#"{"text":"   "}"#),
    ] {
        let (status, response) = hub.post_admin(&path, Some(key), Some(body)).await;
        assert_eq!(status, 400, "{body}: {response}");
        assert_eq!(response["error"], "InvalidInput");
    }
    // Free text is always accepted; the literal word "Other" is just text, never a choice ID.
    let request = spawn_inbox_request(
        &hub,
        "POST",
        path,
        ADMIN.to_owned(),
        Some("other-literally".to_owned()),
        Some(r#"{"text":"Other"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame).await;
    let (status, response) = request.await.unwrap();
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["answer"]["text"], "Other");
    assert!(response["answer"].get("choiceId").is_none());
    // Bad request bodies on create reject unknown fields and invalid decision choice shapes.
    for body in [
        r#"{"markdown":"q","taskId":"ABCDEFGHJKMNPQRS","decision":{"choices":[{"id":"id with space","label":"x"}]}}"#,
        r#"{"markdown":"q","taskId":"ABCDEFGHJKMNPQRS","decision":{"choices":[{"id":"a","label":" "}]}}"#,
        r#"{"markdown":"q","taskId":"ABCDEFGHJKMNPQRS","decision":{"choices":[{"id":"a","label":"x"},{"id":"a","label":"y"}]}}"#,
    ] {
        let (status, response) = hub
            .request(
                "POST",
                "/v1/inbox",
                Some(&credential),
                Some("bad-decision"),
                Some(body),
            )
            .await;
        assert_eq!(status, 400, "{body}: {response}");
        assert_eq!(response["error"], "InvalidInput");
    }
}

#[tokio::test]
async fn summary_is_bounded_across_pages_and_routine_notices_never_pending() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "beyond-page-decision",
        json!([{"id": "yes", "label": "Yes"}]),
    )
    .await;
    assert_eq!(decision.0, 201, "{}", decision.1);
    let decision_id = decision.1["id"].as_str().unwrap().to_owned();
    tokio::time::sleep(Duration::from_millis(5)).await;
    for index in 0..25 {
        let created = hub
            .request(
                "POST",
                "/v1/inbox",
                Some(&credential),
                Some(&format!("notice-{index}")),
                Some(&json!({"markdown":"routine FYI", "taskId": task_id}).to_string()),
            )
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
    }
    let page = hub
        .request("GET", "/v1/inbox?limit=20", Some(ADMIN), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    assert!(
        page.1["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|message| message["id"] != decision_id.as_str()),
        "the decision must be beyond the first ordinary Inbox page"
    );

    let summary = hub
        .request("GET", "/v1/inbox/summary", Some(ADMIN), None, None)
        .await;
    assert_eq!(summary.0, 200, "{}", summary.1);
    assert_eq!(summary.1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(summary.1["tasks"][0]["taskId"], task_id);
    assert_eq!(summary.1["tasks"][0]["pendingDecisionCount"], 1);
    assert_eq!(summary.1["tasks"][0]["unreadNoticeCount"], 25);
    assert!(summary.1["tasks"][0].get("markdown").is_none());

    // Reading the decision itself leaves it pending; shared Inbox still locates it by ID.
    hub.request(
        "PATCH",
        &format!("/v1/inbox/{decision_id}"),
        Some(ADMIN),
        Some("mark-decision"),
        Some(r#"{"read":true}"#),
    )
    .await;
    let located = hub.get_admin(&format!("/v1/inbox/{decision_id}")).await;
    assert_eq!(located.0, 200, "{}", located.1);
    assert_eq!(located.1["id"], decision_id);
    let summary_after = hub
        .request("GET", "/v1/inbox/summary", Some(ADMIN), None, None)
        .await;
    assert_eq!(summary_after.0, 200, "{}", summary_after.1);
    assert_eq!(summary_after.1["tasks"][0]["pendingDecisionCount"], 1);

    for query in ["?limit=0", "?limit=101", "?cursor=nope", "?bogus=1"] {
        let bad = hub
            .request(
                "GET",
                &format!("/v1/inbox/summary{query}"),
                Some(ADMIN),
                None,
                None,
            )
            .await;
        assert_eq!(bad.0, 400, "{query}: {}", bad.1);
        assert_eq!(bad.1["error"], "InvalidInput", "{query}: {}", bad.1);
    }
}

#[tokio::test]
async fn owner_inbox_listing_sees_shared_messages() {
    let hub = start().await;
    let (_owner_id, owner_credential, _owner_socket, _owner_connection, owner_task_id) =
        owner_with_claimed_task(&hub).await;
    let (_worker_id, worker_credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;

    let worker_message = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&worker_credential),
            Some("kw"),
            Some(&json!({ "markdown": "from worker", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(worker_message.0, 201, "{}", worker_message.1);
    let owner_message = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&owner_credential),
            Some("ko"),
            Some(&json!({ "markdown": "from owner", "taskId": owner_task_id }).to_string()),
        )
        .await;
    assert_eq!(owner_message.0, 201, "{}", owner_message.1);

    // Owner-tier reads the shared Inbox, including messages from other Workers.
    let owner_page = hub
        .request("GET", "/v1/inbox", Some(&owner_credential), None, None)
        .await;
    assert_eq!(owner_page.0, 200, "{}", owner_page.1);
    let owner_messages = owner_page.1["messages"].as_array().unwrap();
    assert_eq!(owner_messages.len(), 2, "{}", owner_page.1);
    assert!(owner_messages
        .iter()
        .any(|message| message["markdown"] == "from worker"));
    assert!(owner_messages
        .iter()
        .any(|message| message["markdown"] == "from owner"));

    // Admin sees both Worker-originated messages and Owner messages.
    let admin_page = hub
        .request("GET", "/v1/inbox", Some(ADMIN), None, None)
        .await;
    assert_eq!(admin_page.0, 200, "{}", admin_page.1);
    assert_eq!(admin_page.1["messages"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn only_admin_marks_and_content_never_edits() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let created = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("c1"),
            Some(&json!({ "markdown": "note", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let id = created.1["id"].as_str().unwrap().to_owned();

    let worker_mark = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{id}"),
            Some(&credential),
            Some("m1"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(worker_mark.0, 403, "{}", worker_mark.1);
    assert_eq!(worker_mark.1["error"], "Forbidden");

    // A missing message ID returns the same Admin-only refusal, not an existence-revealing 404.
    let missing_mark = hub
        .request(
            "PATCH",
            "/v1/inbox/msg_00000000000000000000000000000000",
            Some(&credential),
            Some("m-missing"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(missing_mark.0, 403, "{}", missing_mark.1);
    assert_eq!(missing_mark.1["error"], "Forbidden");

    let admin_write = hub
        .post_admin(
            "/v1/inbox",
            Some("admin-send"),
            Some(&json!({ "markdown": "admin cannot send", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(admin_write.0, 403, "{}", admin_write.1);

    let admin_mark = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{id}"),
            Some(ADMIN),
            Some("mark"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(admin_mark.0, 200, "{}", admin_mark.1);
    assert!(admin_mark.1["readAtMs"].is_i64(), "{}", admin_mark.1);

    // Inbox content is immutable after creation: replace and append are rejected.
    for body in [r#"{"markdown":"note v2"}"#, r#"{"append":"more"}"#] {
        let edited = hub
            .request(
                "PATCH",
                &format!("/v1/inbox/{id}"),
                Some(&credential),
                Some("edit"),
                Some(body),
            )
            .await;
        assert_eq!(edited.0, 400, "{body}: {}", edited.1);
    }
    let unchanged = hub.get_admin(&format!("/v1/inbox/{id}")).await;
    assert_eq!(unchanged.1["markdown"], "note");
    assert!(unchanged.1["readAtMs"].is_i64());
    assert!(unchanged.1.get("updatedAtMs").is_none());

    // Exactly one member is required and unknown fields are rejected.
    for body in [
        r#"{"read":false,"markdown":"a"}"#,
        r#"{"read":false,"withdraw":true}"#,
        r#"{"withdraw":false}"#,
        r#"{"sender":"x"}"#,
    ] {
        let bad = hub
            .request(
                "PATCH",
                &format!("/v1/inbox/{id}"),
                Some(&credential),
                Some("bad"),
                Some(body),
            )
            .await;
        assert_eq!(bad.0, 400, "{body}: {}", bad.1);
    }
}

#[tokio::test]
async fn replay_returns_the_original_message_without_duplicating_it() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let body = json!({ "markdown": "once", "taskId": task_id }).to_string();
    let first = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("same"),
            Some(&body),
        )
        .await;
    assert_eq!(first.0, 201, "{}", first.1);
    let second = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("same"),
            Some(&body),
        )
        .await;
    assert_eq!(second.0, 201, "{}", second.1);
    assert_eq!(first.1["id"], second.1["id"]);
    assert_eq!(first.1["senderWorkerId"], second.1["senderWorkerId"]);
    assert_eq!(first.1["taskId"], second.1["taskId"]);
    assert_eq!(first.1["markdown"], second.1["markdown"]);

    let list = hub
        .request("GET", "/v1/inbox", Some(ADMIN), None, None)
        .await;
    assert_eq!(list.0, 200, "{}", list.1);
    assert_eq!(list.1["messages"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn listing_is_bounded_newest_first_and_rejects_bad_queries() {
    let hub = start().await;
    let (_owner_id, credential, _socket, _connection, task_id) =
        owner_with_claimed_task(&hub).await;
    for (index, markdown) in ["one", "two", "three"].iter().enumerate() {
        let created = hub
            .request(
                "POST",
                "/v1/inbox",
                Some(&credential),
                Some(&format!("k{index}")),
                Some(&json!({ "markdown": markdown, "taskId": task_id }).to_string()),
            )
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
    }

    let page = hub
        .request("GET", "/v1/inbox?limit=2", Some(&credential), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    let messages = page.1["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    // Submissions can share the same clock tick. The opaque ID breaks ties.
    let key = |message: &Value| {
        (
            message["createdAtMs"].as_i64().unwrap(),
            message["id"].as_str().unwrap().to_owned(),
        )
    };
    assert!(key(&messages[0]) > key(&messages[1]));
    let cursor = page.1["nextCursor"].as_str().unwrap().to_owned();
    let second = hub
        .request(
            "GET",
            &format!("/v1/inbox?limit=2&cursor={cursor}"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(second.0, 200, "{}", second.1);
    assert_eq!(second.1["messages"].as_array().unwrap().len(), 1);
    assert!(second.1["nextCursor"].is_null());
    assert!(key(&messages[1]) > key(&second.1["messages"][0]));

    for query in [
        "?limit=0",
        "?limit=51",
        "?cursor=nope",
        "?bogus=1",
        "?limit=1&limit=2",
    ] {
        let bad = hub
            .request("GET", &format!("/v1/inbox{query}"), Some(ADMIN), None, None)
            .await;
        assert_eq!(bad.0, 400, "{query}: {}", bad.1);
    }
}

#[tokio::test]
async fn invalidations_reach_both_admin_and_owner_streams() {
    let hub = start().await;
    let (_owner_id, credential, _socket, _connection, task_id) =
        owner_with_claimed_task(&hub).await;
    let mut owner_stream = open_events(&hub, &credential).await;
    let mut admin_stream = open_events(&hub, ADMIN).await;

    let created = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k"),
            Some(&json!({ "markdown": "ping", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    for stream in [&mut admin_stream, &mut owner_stream] {
        let event = stream
            .next(Duration::from_secs(2))
            .await
            .expect("inbox invalidation")
            .expect("frame");
        assert_eq!(event["kind"], "inbox.changed");
        assert_eq!(event["payload"], json!({}));
    }
}

#[tokio::test]
async fn owner_senders_must_claim_the_task_too() {
    let hub = start().await;
    let (owner_id, credential) = hub.pair().await;
    hub.set_tier(&owner_id, "owner").await;
    let (mut socket, connection) = hub.connect(&owner_id, &credential).await;
    hub.approve(&owner_id).await;

    let readable = queued_task(&hub, "owner-readable", "Readable").await;
    let unrelated = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("owner-unrelated"),
            Some(&json!({ "markdown": "standalone", "taskId": readable }).to_string()),
        )
        .await;
    assert_eq!(unrelated.0, 404, "{}", unrelated.1);
    assert_eq!(unrelated.1["error"], "NotFound");

    let missing = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("owner-missing"),
            Some(r#"{"markdown":"no task"}"#),
        )
        .await;
    assert_eq!(missing.0, 400, "{}", missing.1);

    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], readable);
    let claim = json!({"taskId": readable, "slotId": "slot-1"}).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);

    let created = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("owner-claimed"),
            Some(&json!({ "markdown": "claimed", "taskId": readable }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["senderWorkerId"], owner_id);
    assert_eq!(created.1["taskId"], readable);
}

#[tokio::test]
async fn two_tasks_on_one_worker_list_and_detail_agree_on_both_ids() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection, first_task, second_task) =
        worker_with_two_claimed_tasks(&hub).await;

    let first = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("two-a"),
            Some(&json!({ "markdown": "from first", "taskId": first_task }).to_string()),
        )
        .await;
    assert_eq!(first.0, 201, "{}", first.1);
    let second = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("two-b"),
            Some(&json!({ "markdown": "from second", "taskId": second_task }).to_string()),
        )
        .await;
    assert_eq!(second.0, 201, "{}", second.1);
    assert_eq!(first.1["senderWorkerId"], worker_id);
    assert_eq!(second.1["senderWorkerId"], worker_id);
    assert_ne!(first.1["taskId"], second.1["taskId"]);

    let page = hub
        .request("GET", "/v1/inbox?limit=20", Some(ADMIN), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    let messages = page.1["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    for (created, expected_task) in [(&first, &first_task), (&second, &second_task)] {
        let id = created.1["id"].as_str().unwrap();
        let listed = messages
            .iter()
            .find(|message| message["id"] == id)
            .expect("message appears in the list");
        assert_eq!(listed["senderWorkerId"], worker_id);
        assert_eq!(listed["taskId"], expected_task.as_str());
        assert_eq!(listed["senderWorkerId"], created.1["senderWorkerId"]);
        assert_eq!(listed["taskId"], created.1["taskId"]);
        let detail = hub.get_admin(&format!("/v1/inbox/{id}")).await;
        assert_eq!(detail.0, 200, "{}", detail.1);
        assert_eq!(&detail.1, listed);
    }
}

#[tokio::test]
async fn malformed_message_ids_and_blank_content_are_invalid_input() {
    let hub = start().await;
    assert_eq!(hub.get_admin("/v1/inbox/not-an-id").await.0, 400);
    let blank = hub
        .post_admin("/v1/inbox", Some("k"), Some(r#"{"markdown":"  "}"#))
        .await;
    assert_eq!(blank.0, 400, "{}", blank.1);

    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let blank = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k"),
            Some(&json!({ "markdown": "  ", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(blank.0, 400, "{}", blank.1);
    assert_eq!(blank.1["error"], "InvalidInput");
}

#[tokio::test]
async fn same_idempotency_key_across_different_messages_rejects_before_second_append() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let first = create_decision(&hub, &credential, &task_id, "shared-key-q1", json!([])).await;
    assert_eq!(first.0, 201, "{}", first.1);
    let second = create_decision(&hub, &credential, &task_id, "shared-key-q2", json!([])).await;
    assert_eq!(second.0, 201, "{}", second.1);
    let first_id = first.1["id"].as_str().unwrap().to_owned();
    let second_id = second.1["id"].as_str().unwrap().to_owned();

    let request_one = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{first_id}/answer"),
        ADMIN.to_owned(),
        Some("shared-key".to_owned()),
        Some(r#"{"text":"answer one"}"#.to_owned()),
    );
    let request_two = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{second_id}/answer"),
        ADMIN.to_owned(),
        Some("shared-key".to_owned()),
        Some(r#"{"text":"answer two"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame).await;
    let one = request_one.await.unwrap();
    let two = request_two.await.unwrap();
    let (winner, conflict) = if one.0 == 200 {
        (&one, &two)
    } else {
        (&two, &one)
    };
    assert_eq!(winner.0, 200, "{}", winner.1);
    assert_eq!(conflict.0, 409, "{}", conflict.1);
    assert_eq!(conflict.1["error"], "IdempotencyConflict");
    assert_no_control_frame(&mut socket).await;

    let first_detail = hub.get_admin(&format!("/v1/inbox/{first_id}")).await;
    let second_detail = hub.get_admin(&format!("/v1/inbox/{second_id}")).await;
    assert_eq!(first_detail.0, 200, "{}", first_detail.1);
    assert_eq!(second_detail.0, 200, "{}", second_detail.1);
    let answered = [&first_detail.1, &second_detail.1]
        .iter()
        .filter(|message| message.get("answer").is_some())
        .count();
    assert_eq!(
        answered, 1,
        "a same-key conflict across messages must not record or send a second answer"
    );
}

#[tokio::test]
async fn demotion_during_inflight_append_still_commits_accepted_answer() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let (owner_id, owner_credential) = owner_credentials(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "demotion-during-append",
        json!([]),
    )
    .await;
    assert_eq!(decision.0, 201, "{}", decision.1);
    let message_id = decision.1["id"].as_str().unwrap().to_owned();

    let request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        owner_credential.clone(),
        Some("demotion-answer".to_owned()),
        Some(r#"{"text":"accepted before demotion"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    let demoted = hub
        .patch_admin(
            &format!("/v1/workers/{owner_id}"),
            Some(&json!({"permissionTier": "worker"}).to_string()),
        )
        .await;
    assert_eq!(demoted.0, 200, "{}", demoted.1);
    assert_eq!(demoted.1["permissionTier"], "worker");
    accept_control(&mut socket, &worker_id, &frame).await;

    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["text"], "accepted before demotion");
    assert_eq!(answered["answer"]["answeredBy"]["kind"], "worker");
    assert_eq!(answered["answer"]["answeredBy"]["workerId"], owner_id);
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["text"], "accepted before demotion");
    let denied = hub
        .request(
            "GET",
            &format!("/v1/inbox/{message_id}"),
            Some(&owner_credential),
            None,
            None,
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
}

#[tokio::test]
async fn revocation_during_inflight_append_still_commits_accepted_answer() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let (owner_id, owner_credential) = owner_credentials(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "revocation-during-append",
        json!([]),
    )
    .await;
    assert_eq!(decision.0, 201, "{}", decision.1);
    let message_id = decision.1["id"].as_str().unwrap().to_owned();

    let request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        owner_credential.clone(),
        Some("revocation-answer".to_owned()),
        Some(r#"{"text":"accepted before revocation"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    let revoked = hub
        .request(
            "POST",
            &format!("/v1/workers/{owner_id}/revoke"),
            Some(ADMIN),
            None,
            None,
        )
        .await;
    assert!(revoked.0 == 200 || revoked.0 == 204, "{}", revoked.1);
    accept_control(&mut socket, &worker_id, &frame).await;

    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["text"], "accepted before revocation");
    assert_eq!(answered["answer"]["answeredBy"]["kind"], "worker");
    assert_eq!(answered["answer"]["answeredBy"]["workerId"], owner_id);
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["text"], "accepted before revocation");
    let denied = hub
        .request(
            "GET",
            &format!("/v1/inbox/{message_id}"),
            Some(&owner_credential),
            None,
            None,
        )
        .await;
    assert_eq!(denied.0, 401, "{}", denied.1);
}

#[tokio::test]
async fn slow_body_delivery_does_not_cancel_written_append_before_recording() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let decision =
        create_decision(&hub, &credential, &task_id, "slow-body-decision", json!([])).await;
    assert_eq!(decision.0, 201, "{}", decision.1);
    let message_id = decision.1["id"].as_str().unwrap().to_owned();

    // Consume most of the 30-second request budget before the body completes, then reply
    // after the old combined deadline would have expired while the Append frame is written.
    // Keep the Worker WSS lease fresh while the slow body is still arriving.
    let request = spawn_slow_body_answer(
        &hub,
        format!("/v1/inbox/{message_id}/answer"),
        ADMIN.to_owned(),
        "slow-body-answer",
        Duration::from_secs(26),
        r#"{"text":"accepted after slow body"}"#.to_owned(),
    );
    for _ in 0..13 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        send_json(
            &mut socket,
            json!({
                "kind": "worker.heartbeat",
                "messageId": format!("msg_hb_{}", rand_suffix()),
                "workerId": worker_id,
                "sentAtMs": 1,
                "payload": {},
            }),
        )
        .await;
    }
    let frame = next_control_within(&mut socket, Duration::from_secs(40)).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    accept_control(&mut socket, &worker_id, &frame).await;

    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["text"], "accepted after slow body");
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["text"], "accepted after slow body");

    // A same-key retry replays the committed answer and never sends another Append.
    let replay = hub
        .post_admin(
            &format!("/v1/inbox/{message_id}/answer"),
            Some("slow-body-answer"),
            Some(r#"{"text":"accepted after slow body"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_no_control_frame(&mut socket).await;
}

#[tokio::test]
async fn dropped_answer_http_future_still_records_uncertain_outcome_and_replays() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "dropped-future-decision",
        json!([]),
    )
    .await;
    assert_eq!(decision.0, 201, "{}", decision.1);
    let message_id = decision.1["id"].as_str().unwrap().to_owned();

    let request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        ADMIN.to_owned(),
        Some("dropped-future-answer".to_owned()),
        Some(r#"{"text":"answer after client cancellation"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "append");
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{message_id}"));

    // The Append frame is written; drop the client HTTP future without replying.
    request.abort();
    let _ = request.await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Keep the Worker connection alive while the fixed control reply timeout expires.
    let mut detail = Value::Null;
    for attempt in 0..200 {
        if attempt > 0 && attempt % 30 == 0 {
            send_json(
                &mut socket,
                json!({
                    "kind": "worker.heartbeat",
                    "messageId": format!("msg_hb_{}", rand_suffix()),
                    "workerId": worker_id,
                    "sentAtMs": 1,
                    "payload": {},
                }),
            )
            .await;
        }
        let shown = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
        assert_eq!(shown.0, 200, "{}", shown.1);
        if shown.1.get("answer").is_some() {
            detail = shown.1;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        detail.get("answer").is_some(),
        "the detached answer task persisted its outcome after the HTTP future was dropped"
    );
    assert_eq!(detail["answer"]["text"], "answer after client cancellation");
    assert_eq!(detail["answer"]["appendResult"]["outcome"], "uncertain");
    assert_eq!(detail["answer"]["appendResult"]["reason"], "replyTimeout");

    // Same-key retry replays the committed uncertain outcome and sends no second Append.
    let replay = hub
        .post_admin(
            &format!("/v1/inbox/{message_id}/answer"),
            Some("dropped-future-answer"),
            Some(r#"{"text":"answer after client cancellation"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1, detail);
    assert_no_control_frame(&mut socket).await;
}

#[tokio::test]
async fn answer_connection_loss_after_written_append_records_uncertain_and_replays() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "connection-loss-decision",
        json!([]),
    )
    .await;
    assert_eq!(decision.0, 201, "{}", decision.1);
    let message_id = decision.1["id"].as_str().unwrap().to_owned();

    let request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        ADMIN.to_owned(),
        Some("connection-loss-answer".to_owned()),
        Some(r#"{"text":"answer after connection loss"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "append");

    // The Append frame was written; replacing the Worker connection loses that session.
    let (mut newer, _new_connection) = hub.connect(&worker_id, &credential).await;
    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["text"], "answer after connection loss");
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "uncertain");
    assert_eq!(
        answered["answer"]["appendResult"]["reason"],
        "connectionChanged"
    );

    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"], answered["answer"]);

    // Same-key retry replays the committed uncertain outcome and never sends another Append
    // on the replacement connection.
    let replay = hub
        .post_admin(
            &format!("/v1/inbox/{message_id}/answer"),
            Some("connection-loss-answer"),
            Some(r#"{"text":"answer after connection loss"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1, answered);
    assert_no_control_frame(&mut newer).await;
}
