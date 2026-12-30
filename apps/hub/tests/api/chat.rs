//! Space Chat routes over the unified `messages` table: passive timeline, mention routing
//! through live Append, Inbox projection, authorization, pagination, and the anti-ping-pong
//! guard (`collaboration.md#space-chat-and-unified-messages`).

use crate::common::*;

async fn claimed_task(
    hub: &Hub,
    credential: &str,
    connection: &str,
    key: &str,
    definition: Value,
) -> String {
    let created = hub
        .post_admin("/v1/tasks", Some(key), Some(&definition.to_string()))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["task"]["id"].as_str().unwrap().to_owned();
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            credential,
            connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    task_id
}

fn control_reply(worker_id: &str, frame: &Value, outcome: &str) -> Value {
    let payload = frame["payload"].clone();
    json!({
        "kind": "task.control_result",
        "messageId": format!("msg_reply_{}", rand_suffix()),
        "workerId": worker_id,
        "sentAtMs": 1,
        "replyTo": frame["messageId"],
        "payload": {
            "taskId": payload["taskId"],
            "requestId": payload["requestId"],
            "operation": payload["operation"],
            "outcome": outcome,
            "reason": null,
            "startsRound": false,
        },
    })
}

async fn reply_control(socket: &mut Socket, worker_id: &str, frame: &Value, outcome: &str) {
    send_json(socket, control_reply(worker_id, frame, outcome)).await;
}

fn spawn_chat_post(
    hub: &Hub,
    space: &str,
    token: String,
    key: String,
    body: String,
) -> tokio::task::JoinHandle<(u16, Value)> {
    let url = format!("{}/v1/spaces/{space}/messages", hub.base);
    tokio::spawn(async move {
        let response = reqwest::Client::new()
            .post(url)
            .bearer_auth(token)
            .header("Idempotency-Key", key)
            .body(body)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    })
}

#[tokio::test]
async fn passive_space_chat_posts_persist_without_waking_any_task_or_touching_inbox() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = claimed_task(
        &hub,
        &credential,
        &connection,
        "chat-passive",
        json!({"title": "Source", "prompt": "p"}),
    )
    .await;

    let body = json!({"markdown": "routine note", "fromTaskId": task_id}).to_string();
    let created = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("chat-1"),
            Some(&body),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["spaceId"], "general");
    assert_eq!(created.1["senderKind"], "task");
    assert_eq!(created.1["senderWorkerId"], _worker_id);
    assert_eq!(created.1["taskId"], task_id);
    assert_eq!(created.1["inInbox"], false);
    assert_eq!(created.1["visibility"], "space");
    assert_eq!(created.1["mentions"], json!([]));
    assert_eq!(created.1["deliveries"], json!([]));
    assert_no_control_frame(&mut socket).await;

    // Replaying the same key/body returns the exact message and never adds a second row.
    let replay = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("chat-1"),
            Some(&body),
        )
        .await;
    assert_eq!(replay.0, 201, "{}", replay.1);
    assert_eq!(replay.1["id"], created.1["id"]);
    let conflict = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("chat-1"),
            Some(&json!({"markdown": "changed", "fromTaskId": task_id}).to_string()),
        )
        .await;
    assert_eq!(conflict.0, 409, "{}", conflict.1);
    assert_eq!(conflict.1["error"], "IdempotencyConflict");

    // The shared Inbox is a different filtered view of the same single table.
    let inbox = hub.get_admin("/v1/inbox").await;
    assert_eq!(inbox.0, 200, "{}", inbox.1);
    assert_eq!(inbox.1["messages"], json!([]));

    // Invalid shapes, broadcast, mention bound, and missing key are rejected.
    for (key, markdown, status) in [
        (Some("invalid-all"), "hello @all", 400),
        (None, "hello", 400),
    ] {
        let invalid = hub
            .request(
                "POST",
                "/v1/spaces/general/messages",
                Some(&credential),
                key,
                Some(&json!({"markdown": markdown, "fromTaskId": task_id}).to_string()),
            )
            .await;
        assert_eq!(invalid.0, status, "{}", invalid.1);
        if status == 400 && markdown.contains("@all") {
            assert_eq!(invalid.1["error"], "InvalidInput");
        }
    }
    let too_many = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("too-many"),
            Some(
                &json!({
                    "markdown": "@owner @admin @a @b @c @d",
                    "fromTaskId": task_id,
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(too_many.0, 400, "{}", too_many.1);
    assert_eq!(too_many.1["error"], "InvalidInput");

    // Pagination is newest-first, bounded, and rejects unknown/malformed query input.
    let second = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("chat-2"),
            Some(&json!({"markdown": "second", "fromTaskId": task_id}).to_string()),
        )
        .await;
    assert_eq!(second.0, 201, "{}", second.1);
    let page = hub
        .get_as("/v1/spaces/general/messages?limit=1", &credential)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    assert_eq!(page.1["messages"].as_array().unwrap().len(), 1);
    assert_eq!(page.1["messages"][0]["id"], second.1["id"]);
    let cursor = page.1["nextCursor"].as_str().expect("next page cursor");
    let earlier = hub
        .get_as(
            &format!("/v1/spaces/general/messages?before={cursor}"),
            &credential,
        )
        .await;
    assert_eq!(earlier.0, 200, "{}", earlier.1);
    assert_eq!(earlier.1["messages"][0]["id"], created.1["id"]);
    assert!(earlier.1["nextCursor"].is_null());
    for query in ["limit=51", "before=not-a-cursor", "unknown=1"] {
        let rejected = hub
            .get_as(&format!("/v1/spaces/general/messages?{query}"), &credential)
            .await;
        assert_eq!(rejected.0, 400, "{query}: {}", rejected.1);
    }
}

#[tokio::test]
async fn task_mentions_route_append_with_deterministic_request_id_and_provenance() {
    let hub = start().await;
    let (_sender_worker, sender_credential, _sender_socket, sender_connection) =
        hub.enrolled().await;
    let (target_worker, target_credential, mut target_socket, target_connection) =
        hub.enrolled().await;
    let sender_task = claimed_task(
        &hub,
        &sender_credential,
        &sender_connection,
        "chat-sender",
        json!({"title": "Sender", "prompt": "p", "handle": "dev-a"}),
    )
    .await;
    let target_task = claimed_task(
        &hub,
        &target_credential,
        &target_connection,
        "chat-target",
        json!({"title": "Target", "prompt": "p", "handle": "review-a"}),
    )
    .await;

    for (key, markdown, expected_target) in [
        (
            "mention-handle",
            "please check @review-a".to_owned(),
            "review-a".to_owned(),
        ),
        (
            "mention-task",
            format!("please check @task:{target_task}"),
            format!("task:{target_task}"),
        ),
    ] {
        let body = json!({"markdown": markdown, "fromTaskId": sender_task}).to_string();
        let request = spawn_chat_post(
            &hub,
            "general",
            sender_credential.clone(),
            key.to_owned(),
            body,
        );
        let frame = next_control(&mut target_socket).await;
        assert_eq!(frame["kind"], "task.control");
        let payload = &frame["payload"];
        assert_eq!(payload["taskId"], target_task);
        assert_eq!(payload["operation"], "append");
        let request_id = payload["requestId"].as_str().unwrap();
        assert!(
            request_id.ends_with(&format!("_{target_task}")),
            "{request_id}"
        );
        assert!(request_id.starts_with("chat_msg_"), "{request_id}");
        let message = payload["message"].as_str().unwrap();
        assert!(
            message.starts_with(&format!(
                "[from task:{sender_task} (@dev-a)]\n\nplease check"
            )),
            "{message}"
        );
        reply_control(&mut target_socket, &target_worker, &frame, "accepted").await;
        let (status, response) = request.await.unwrap();
        assert_eq!(status, 201, "{}", response);
        assert_eq!(response["deliveries"].as_array().unwrap().len(), 1);
        let delivery = &response["deliveries"][0];
        assert_eq!(delivery["target"], expected_target);
        assert_eq!(delivery["outcome"], "appended");
        assert_eq!(delivery["requestId"], request_id);
    }

    // A Worker rejection is recorded as a rejected receipt with its requestId.
    let reject = spawn_chat_post(
        &hub,
        "general",
        sender_credential.clone(),
        "mention-rejected".into(),
        json!({"markdown": format!("check @task:{target_task}"), "fromTaskId": sender_task})
            .to_string(),
    );
    let frame = next_control(&mut target_socket).await;
    let request_id = frame["payload"]["requestId"].as_str().unwrap().to_owned();
    reply_control(&mut target_socket, &target_worker, &frame, "rejected").await;
    let (status, response) = reject.await.unwrap();
    assert_eq!(status, 201, "{}", response);
    assert_eq!(response["deliveries"][0]["outcome"], "rejected");
    assert_eq!(response["deliveries"][0]["requestId"], request_id);
}

#[tokio::test]
async fn expired_chat_key_uses_a_fresh_id_before_append_and_replays_the_receipt() {
    let hub = start().await;
    let (worker, credential, mut socket, connection) = hub.enrolled().await;
    let target = hub
        .claim_one(&mut socket, &credential, &connection, "chat-expiry")
        .await;
    let url = "/v1/spaces/general/messages";
    let key = "reusable-chat-key";
    let mut ids = std::collections::HashSet::new();
    for generation in 0..3 {
        let body = json!({"markdown": format!("round {generation} @task:{target}")}).to_string();
        let request = spawn_chat_post(&hub, "general", ADMIN.into(), key.into(), body.clone());
        let frame = next_control(&mut socket).await;
        reply_control(&mut socket, &worker, &frame, "accepted").await;
        let (status, message) = request.await.unwrap();
        assert_eq!(status, 201, "{message}");
        let id = message["id"].as_str().unwrap();
        assert!(ids.insert(id.to_owned()));
        assert_eq!(frame["payload"]["requestId"], format!("chat_{id}_{target}"));
        let replay = hub.post_admin(url, Some(key), Some(&body)).await;
        assert_eq!(replay, (201, message));
        let sweep = hub
            .store()
            .prune_retained(
                0,
                0,
                hub.state().config.home.hub_artifacts_dir(),
                0,
                i64::MAX / 2,
            )
            .await
            .unwrap();
        assert!(sweep.idempotency_keys > 0);
    }
    assert_eq!(
        hub.get_admin(url).await.1["messages"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_no_control_frame(&mut socket).await;
}

#[tokio::test]
async fn timed_out_chat_retry_reuses_one_message_and_request_id_with_one_append() {
    let hub = start().await;
    let (_sender_worker, sender_credential, _sender_socket, sender_connection) =
        hub.enrolled().await;
    let (target_worker, target_credential, mut target_socket, target_connection) =
        hub.enrolled().await;
    let sender_task = claimed_task(
        &hub,
        &sender_credential,
        &sender_connection,
        "chat-retry-sender",
        json!({"title": "Sender", "prompt": "p"}),
    )
    .await;
    let target_task = claimed_task(
        &hub,
        &target_credential,
        &target_connection,
        "chat-retry-target",
        json!({"title": "Target", "prompt": "p"}),
    )
    .await;

    let body = json!({
        "markdown": format!("retry this @task:{target_task}"),
        "fromTaskId": sender_task,
    })
    .to_string();
    let request = spawn_chat_post(
        &hub,
        "general",
        sender_credential.clone(),
        "chat-timeout-retry".into(),
        body.clone(),
    );
    let frame = next_control(&mut target_socket).await;
    let first_request_id = frame["payload"]["requestId"].as_str().unwrap().to_owned();

    // The HTTP request times out / disappears after the Append frame was dispatched.
    request.abort();
    let _ = request.await;
    // The detached Chat task still completes the relay and commits the message.
    reply_control(&mut target_socket, &target_worker, &frame, "accepted").await;

    let (status, replay) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&sender_credential),
            Some("chat-timeout-retry"),
            Some(&body),
        )
        .await;
    assert_eq!(status, 201, "{replay}");
    let message_id = replay["id"].as_str().unwrap();
    assert_eq!(
        first_request_id,
        format!("chat_{message_id}_{target_task}"),
        "the retry reuses the timed-out attempt's messageId and requestId"
    );
    assert_eq!(replay["deliveries"][0]["requestId"], first_request_id);
    assert_eq!(replay["deliveries"][0]["outcome"], "appended");

    // No second Append frame is sent, and the timeline contains one message.
    assert_no_control_frame(&mut target_socket).await;
    let page = hub
        .get_as("/v1/spaces/general/messages", &sender_credential)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    assert_eq!(page.1["messages"].as_array().unwrap().len(), 1);
    assert_eq!(page.1["messages"][0]["id"], message_id);
}

#[tokio::test]
async fn chat_mentions_release_command_permits_and_use_the_chat_relay_pool() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let target_task = claimed_task(
        &hub,
        &credential,
        &connection,
        "chat-relay-permit",
        json!({"title": "Target", "prompt": "p"}),
    )
    .await;
    let body = json!({"markdown": format!("relay @task:{target_task}")}).to_string();
    let command_capacity = hub.state().command_permits.available_permits();
    let relay_capacity = hub.state().chat_relay_permits.available_permits();

    let first = spawn_chat_post(
        &hub,
        "general",
        ADMIN.to_owned(),
        "chat-relay-first".to_owned(),
        body.clone(),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity,
        "a detached mention relay must release the shared command permit"
    );
    assert_eq!(
        hub.state().chat_relay_permits.available_permits(),
        relay_capacity - 1
    );

    let held = hub
        .state()
        .chat_relay_permits
        .clone()
        .try_acquire_many_owned((relay_capacity - 1) as u32)
        .unwrap();
    let saturated = tokio::time::timeout(
        Duration::from_secs(2),
        hub.request(
            "POST",
            "/v1/spaces/general/messages",
            Some(ADMIN),
            Some("chat-relay-second"),
            Some(&body),
        ),
    )
    .await
    .expect("a saturated chat relay pool must fail immediately");
    assert_eq!(saturated.0, 503, "{}", saturated.1);
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity
    );

    drop(held);
    reply_control(&mut socket, &worker_id, &frame, "accepted").await;
    let (status, message) = first.await.unwrap();
    assert_eq!(status, 201, "{message}");
    assert_eq!(message["deliveries"][0]["outcome"], "appended");
    assert_eq!(
        hub.state().chat_relay_permits.available_permits(),
        relay_capacity
    );
}

#[tokio::test]
async fn mentions_skip_terminal_targets_project_inbox_and_legacy_inbox_stays_private() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = claimed_task(
        &hub,
        &credential,
        &connection,
        "chat-projection",
        json!({"title": "Source", "prompt": "p"}),
    )
    .await;

    let done = hub
        .post_admin(
            "/v1/tasks",
            Some("done-task"),
            Some(&json!({"title": "Done", "prompt": "p", "handle": "finished-task"}).to_string()),
        )
        .await;
    assert_eq!(done.0, 201, "{}", done.1);
    let done_id = done.1["task"]["id"].as_str().unwrap().to_owned();
    let cancelled = hub
        .post_admin(
            &format!("/v1/tasks/{done_id}/cancel"),
            Some("cancel-done"),
            Some(r#"{}"#),
        )
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);

    let body = json!({
        "markdown": format!("@task:{done_id} @finished-task @owner"),
        "fromTaskId": task_id,
    })
    .to_string();
    let created = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("terminal-mentions"),
            Some(&body),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(
        created.1["mentions"],
        json!([format!("task:{done_id}"), "finished-task", "owner"])
    );
    assert_eq!(created.1["inInbox"], true);
    assert_eq!(
        created.1["deliveries"],
        json!([
            {"target": format!("task:{done_id}"), "outcome": "skipped_finished"},
            {"target": "finished-task", "outcome": "skipped_finished"},
            {"target": "owner", "outcome": "inbox"},
        ])
    );
    let message_id = created.1["id"].as_str().unwrap().to_owned();
    assert_no_control_frame(&mut socket).await;

    // The same row appears in both filtered views: Space Chat and the shared Inbox.
    let inbox = hub.get_admin("/v1/inbox").await;
    assert_eq!(inbox.0, 200, "{}", inbox.1);
    assert_eq!(inbox.1["messages"].as_array().unwrap().len(), 1);
    assert_eq!(inbox.1["messages"][0]["id"], message_id);
    let chat = hub.get_as("/v1/spaces/general/messages", &credential).await;
    assert_eq!(chat.0, 200, "{}", chat.1);
    assert_eq!(chat.1["messages"].as_array().unwrap().len(), 1);
    assert_eq!(chat.1["messages"][0]["inInbox"], true);

    // Admin and standalone Owner posts mentioning @owner stay out of the Inbox and record
    // a global Owner attention signal rather than a rejected delivery; the committed
    // mention publishes the existing inbox.changed attention/SSE hint.
    let mut events = open_events(&hub, ADMIN).await;
    let admin_post = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(ADMIN),
            Some("admin-chat"),
            Some(r#"{"markdown":"note @owner"}"#),
        )
        .await;
    assert_eq!(admin_post.0, 201, "{}", admin_post.1);
    assert_eq!(admin_post.1["senderKind"], "admin");
    assert_eq!(admin_post.1["inInbox"], false);
    assert_eq!(admin_post.1["deliveries"][0]["outcome"], "attention");
    assert!(admin_post.1.get("taskId").is_none());
    assert!(admin_post.1.get("senderWorkerId").is_none());
    let event = events
        .next(Duration::from_secs(2))
        .await
        .expect("owner attention event")
        .expect("event frame");
    assert_eq!(event["kind"], "inbox.changed");

    hub.set_tier(&worker_id, "owner").await;
    let owner_post = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("owner-chat"),
            Some(r#"{"markdown":"note @owner"}"#),
        )
        .await;
    assert_eq!(owner_post.0, 201, "{}", owner_post.1);
    assert_eq!(owner_post.1["senderKind"], "owner");
    assert_eq!(owner_post.1["senderWorkerId"], worker_id);
    assert_eq!(owner_post.1["inInbox"], false);
    assert_eq!(owner_post.1["deliveries"][0]["outcome"], "attention");
    let event = loop {
        let event = events
            .next(Duration::from_secs(2))
            .await
            .expect("owner attention event")
            .expect("event frame");
        if event["kind"] == "inbox.changed" {
            break event;
        }
    };
    assert_eq!(event["kind"], "inbox.changed");

    // Legacy POST /v1/inbox writes the unified row with in_inbox=1 and inbox_only
    // visibility, so it remains readable in Inbox and hidden from Space Chat.
    let legacy = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("legacy-inbox"),
            Some(&json!({"markdown": "private report", "taskId": task_id}).to_string()),
        )
        .await;
    assert_eq!(legacy.0, 201, "{}", legacy.1);
    let inbox = hub.get_admin("/v1/inbox").await;
    assert_eq!(inbox.1["messages"].as_array().unwrap().len(), 2);
    let chat = hub.get_as("/v1/spaces/general/messages", &credential).await;
    assert_eq!(chat.1["messages"].as_array().unwrap().len(), 3);
    assert!(chat.1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .all(|message| message["id"] != legacy.1["id"]));
}

#[tokio::test]
async fn task_owner_and_admin_mentions_escalate_into_shared_inbox_and_emit_invalidations() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = claimed_task(
        &hub,
        &credential,
        &connection,
        "chat-escalation",
        json!({"title": "Escalation", "prompt": "p"}),
    )
    .await;
    let (owner_worker, owner_credential) = hub.pair().await;
    hub.set_tier(&owner_worker, "owner").await;
    hub.approve(&owner_worker).await;

    let mut admin_stream = open_events(&hub, ADMIN).await;
    let mut owner_stream = open_events(&hub, &owner_credential).await;

    for (key, markdown, target) in [
        (
            "chat-owner-escalation",
            "owner please advise @owner",
            "owner",
        ),
        (
            "chat-admin-escalation",
            "admin please advise @admin",
            "admin",
        ),
    ] {
        let (status, created) = hub
            .request(
                "POST",
                "/v1/spaces/general/messages",
                Some(&credential),
                Some(key),
                Some(&json!({"markdown": markdown, "fromTaskId": task_id}).to_string()),
            )
            .await;
        assert_eq!(status, 201, "{created}");
        assert_eq!(created["senderKind"], "task");
        assert_eq!(created["inInbox"], true);
        assert_eq!(created["mentions"], json!([target]));
        assert_eq!(
            created["deliveries"],
            json!([{"target": target, "outcome": "inbox"}])
        );
        // The committed row publishes one invalidation followed by the unified chat and
        // Inbox attention notifications to both Admin and Owner-tier global readers.
        for stream in [&mut admin_stream, &mut owner_stream] {
            let changed = stream
                .next(Duration::from_secs(2))
                .await
                .expect("escalation invalidation")
                .expect("event frame");
            assert_eq!(changed["kind"], "inbox.changed");
            assert_eq!(changed["payload"], json!({}));
            let chat_notice = stream
                .next(Duration::from_secs(2))
                .await
                .expect("chat owner-mention notification")
                .expect("event frame");
            assert_eq!(chat_notice["kind"], "chat.owner_mentioned");
            assert_eq!(chat_notice["payload"]["data"]["message_id"], created["id"]);
            assert_eq!(chat_notice["payload"]["data"]["mentions"], json!([target]));
            let inbox_notice = stream
                .next(Duration::from_secs(2))
                .await
                .expect("inbox attention notification")
                .expect("event frame");
            assert_eq!(inbox_notice["kind"], "inbox.attention_required");
            assert_eq!(inbox_notice["payload"]["data"]["message_id"], created["id"]);
            assert_eq!(
                inbox_notice["payload"]["data"]["attention_kind"],
                "unread_message"
            );
        }
        let detail = hub
            .get_admin(&format!("/v1/inbox/{}", created["id"].as_str().unwrap()))
            .await;
        assert_eq!(detail.0, 200, "{}", detail.1);
        assert_eq!(detail.1["taskId"], task_id);
        assert_eq!(detail.1["senderWorkerId"], worker_id);
        assert_eq!(detail.1["markdown"], markdown);
        assert!(detail.1["readAtMs"].is_null());
        assert!(detail.1.get("decision").is_none());
    }
    assert_no_control_frame(&mut socket).await;

    // Mentions inside an inline code span are documentation, not escalations.
    let (status, code_only) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("chat-code-span-mentions"),
            Some(
                &json!({
                    "markdown": "documentation for `@owner` and `@admin`",
                    "fromTaskId": task_id,
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(status, 201, "{code_only}");
    assert_eq!(code_only["inInbox"], false);
    assert_eq!(code_only["mentions"], json!([]));
    assert_eq!(code_only["deliveries"], json!([]));
    for stream in [&mut admin_stream, &mut owner_stream] {
        assert!(matches!(
            stream.next(Duration::from_millis(150)).await,
            Err(SseOutcome::TimedOut)
        ));
    }

    // Standalone Admin and Owner posts stay out of the Inbox and emit only the attention hint.
    for (key, token, sender_kind) in [
        ("chat-standalone-admin-admin", ADMIN, "admin"),
        (
            "chat-standalone-owner-owner",
            owner_credential.as_str(),
            "owner",
        ),
    ] {
        let (status, standalone) = hub
            .request(
                "POST",
                "/v1/spaces/general/messages",
                Some(token),
                Some(key),
                Some(r#"{"markdown":"operator note @admin"}"#),
            )
            .await;
        assert_eq!(status, 201, "{standalone}");
        assert_eq!(standalone["senderKind"], sender_kind);
        assert_eq!(standalone["inInbox"], false);
        assert_eq!(
            standalone["deliveries"],
            json!([{"target": "admin", "outcome": "attention"}])
        );
        for stream in [&mut admin_stream, &mut owner_stream] {
            let changed = stream
                .next(Duration::from_secs(2))
                .await
                .expect("attention invalidation")
                .expect("event frame");
            assert_eq!(changed["kind"], "inbox.changed");
            let mention = stream
                .next(Duration::from_secs(2))
                .await
                .expect("chat owner-mention notification")
                .expect("event frame");
            assert_eq!(mention["kind"], "chat.owner_mentioned");
            assert_eq!(mention["payload"]["data"]["message_id"], standalone["id"]);
        }
    }

    // Shared Inbox holds only the two Task escalations; Space Chat shows every post.
    let inbox = hub.get_admin("/v1/inbox").await;
    assert_eq!(inbox.0, 200, "{}", inbox.1);
    assert_eq!(inbox.1["messages"].as_array().unwrap().len(), 2);
    let chat = hub.get_as("/v1/spaces/general/messages", &credential).await;
    assert_eq!(chat.0, 200, "{}", chat.1);
    assert_eq!(chat.1["messages"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn role_mentions_route_live_rotations_and_ignore_code_spans() {
    let hub = start().await;
    let put_role = hub
        .request(
            "PUT",
            "/v1/roles/pr-reviewer",
            Some(ADMIN),
            None,
            Some(r#"{"execution":{"completionPolicy":"manual"}}"#),
        )
        .await;
    assert_eq!(put_role.0, 200, "{}", put_role.1);

    let (_sender_worker, sender_credential, _sender_socket, sender_connection) =
        hub.enrolled().await;
    let (_old_worker, old_credential, mut old_socket, old_connection) = hub.enrolled().await;
    let (new_worker, new_credential, mut new_socket, new_connection) = hub.enrolled().await;

    let sender_task = claimed_task(
        &hub,
        &sender_credential,
        &sender_connection,
        "role-sender",
        json!({"title": "Sender", "prompt": "p"}),
    )
    .await;
    let old_task = claimed_task(
        &hub,
        &old_credential,
        &old_connection,
        "role-old",
        json!({"title": "Old reviewer", "prompt": "p", "role": "pr-reviewer"}),
    )
    .await;
    let new_task = claimed_task(
        &hub,
        &new_credential,
        &new_connection,
        "role-new",
        json!({"title": "New reviewer", "prompt": "p", "role": "pr-reviewer"}),
    )
    .await;

    // The standing reviewer rotated: the old instance is terminal, the new one is live.
    hub.set_task_status(&old_task, "finished").await;
    hub.set_task_status(&new_task, "running").await;

    // Mentions inside fenced blocks and inline code spans are ignored before validation.
    let code_only = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&sender_credential),
            Some("role-code-only"),
            Some(
                &json!({
                    "markdown": format!(
                        "```\n@all @role:pr-reviewer @task:{new_task}\n```\n`@admin` and ``@owner``"
                    ),
                    "fromTaskId": sender_task.clone(),
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(code_only.0, 201, "{}", code_only.1);
    assert_eq!(code_only.1["mentions"], json!([]));
    assert_eq!(code_only.1["deliveries"], json!([]));
    assert_no_control_frame(&mut old_socket).await;
    assert_no_control_frame(&mut new_socket).await;

    // `@role:<name>` routes to the active rotated instance, not the finished old one.
    let request = spawn_chat_post(
        &hub,
        "general",
        sender_credential.clone(),
        "role-live".into(),
        json!({
            "markdown": "please review @role:pr-reviewer\n```\n@owner\n```\n`@all`",
            "fromTaskId": sender_task.clone(),
        })
        .to_string(),
    );
    let frame = next_control(&mut new_socket).await;
    assert_eq!(frame["payload"]["taskId"], new_task);
    assert_eq!(frame["payload"]["operation"], "append");
    let request_id = frame["payload"]["requestId"].as_str().unwrap().to_owned();
    assert!(
        request_id.ends_with(&format!("_{new_task}")),
        "{request_id}"
    );
    let forwarded = frame["payload"]["message"].as_str().unwrap();
    assert!(
        forwarded.starts_with(&format!("[from task:{sender_task}]\n\nplease review")),
        "{forwarded}"
    );
    reply_control(&mut new_socket, &new_worker, &frame, "accepted").await;
    let (status, response) = request.await.unwrap();
    assert_eq!(status, 201, "{}", response);
    assert_eq!(response["mentions"], json!(["role:pr-reviewer"]));
    assert_eq!(
        response["deliveries"],
        json!([{
            "target": "role:pr-reviewer",
            "outcome": "appended",
            "requestId": request_id,
        }])
    );
    assert_no_control_frame(&mut old_socket).await;

    // An idle Role instance remains a live target.
    hub.set_task_status(&new_task, "idle").await;
    let request = spawn_chat_post(
        &hub,
        "general",
        sender_credential.clone(),
        "role-idle".into(),
        json!({
            "markdown": "@role:pr-reviewer",
            "fromTaskId": sender_task.clone(),
        })
        .to_string(),
    );
    let frame = next_control(&mut new_socket).await;
    reply_control(&mut new_socket, &new_worker, &frame, "accepted").await;
    let (status, response) = request.await.unwrap();
    assert_eq!(status, 201, "{}", response);
    assert_eq!(response["deliveries"][0]["outcome"], "appended");

    // No running or idle instance for the Role: an explicit rejected receipt, no relay.
    hub.set_task_status(&new_task, "closing").await;
    let none_live = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&sender_credential),
            Some("role-none-live"),
            Some(
                &json!({
                    "markdown": "@role:pr-reviewer",
                    "fromTaskId": sender_task,
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(none_live.0, 201, "{}", none_live.1);
    assert_eq!(
        none_live.1["deliveries"],
        json!([{"target": "role:pr-reviewer", "outcome": "rejected"}])
    );
    assert_no_control_frame(&mut old_socket).await;
    assert_no_control_frame(&mut new_socket).await;
}

#[tokio::test]
async fn mixed_mentions_record_every_target_kind_and_delivery_outcome_in_one_message() {
    let hub = start().await;
    let put_role = hub
        .request(
            "PUT",
            "/v1/roles/pr-reviewer",
            Some(ADMIN),
            None,
            Some(r#"{"execution":{"completionPolicy":"manual"}}"#),
        )
        .await;
    assert_eq!(put_role.0, 200, "{}", put_role.1);

    let (_sender_worker, sender_credential, mut sender_socket, sender_connection) =
        hub.enrolled().await;
    let (role_worker, role_credential, mut role_socket, role_connection) = hub.enrolled().await;
    let (handle_worker, handle_credential, mut handle_socket, handle_connection) =
        hub.enrolled().await;

    let source_task = claimed_task(
        &hub,
        &sender_credential,
        &sender_connection,
        "mixed-source",
        json!({"title": "Source", "prompt": "p"}),
    )
    .await;
    let role_task = claimed_task(
        &hub,
        &role_credential,
        &role_connection,
        "mixed-role",
        json!({"title": "Role reviewer", "prompt": "p", "role": "pr-reviewer"}),
    )
    .await;
    hub.set_task_status(&role_task, "running").await;
    let handle_task = claimed_task(
        &hub,
        &handle_credential,
        &handle_connection,
        "mixed-handle",
        json!({"title": "Handle reviewer", "prompt": "p", "handle": "review-a"}),
    )
    .await;

    let finished = hub
        .post_admin(
            "/v1/tasks",
            Some("mixed-finished"),
            Some(&json!({"title": "Finished", "prompt": "p"}).to_string()),
        )
        .await;
    assert_eq!(finished.0, 201, "{}", finished.1);
    let finished_id = finished.1["task"]["id"].as_str().unwrap().to_owned();
    let cancelled = hub
        .post_admin(
            &format!("/v1/tasks/{finished_id}/cancel"),
            Some("mixed-cancel"),
            Some(r#"{}"#),
        )
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);

    let queued = hub
        .post_admin(
            "/v1/tasks",
            Some("mixed-queued"),
            Some(&json!({"title": "Queued", "prompt": "p"}).to_string()),
        )
        .await;
    assert_eq!(queued.0, 201, "{}", queued.1);
    let queued_id = queued.1["task"]["id"].as_str().unwrap().to_owned();

    let body = json!({
        "markdown": format!(
            "@task:{queued_id} @role:pr-reviewer @review-a @task:{finished_id} @owner"
        ),
        "fromTaskId": source_task,
    })
    .to_string();
    let request = spawn_chat_post(
        &hub,
        "general",
        sender_credential.clone(),
        "mixed-outcomes".into(),
        body,
    );

    let role_frame = next_control(&mut role_socket).await;
    assert_eq!(role_frame["payload"]["taskId"], role_task);
    let role_request_id = role_frame["payload"]["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    reply_control(&mut role_socket, &role_worker, &role_frame, "accepted").await;

    let handle_frame = next_control(&mut handle_socket).await;
    assert_eq!(handle_frame["payload"]["taskId"], handle_task);
    let handle_request_id = handle_frame["payload"]["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    reply_control(
        &mut handle_socket,
        &handle_worker,
        &handle_frame,
        "accepted",
    )
    .await;

    let (status, message) = request.await.unwrap();
    assert_eq!(status, 201, "{}", message);
    assert_eq!(
        message["mentions"],
        json!([
            format!("task:{queued_id}"),
            "role:pr-reviewer",
            "review-a",
            format!("task:{finished_id}"),
            "owner"
        ])
    );
    assert_eq!(message["inInbox"], true);
    assert_eq!(
        message["deliveries"],
        json!([
            {"target": format!("task:{queued_id}"), "outcome": "rejected"},
            {
                "target": "role:pr-reviewer",
                "outcome": "appended",
                "requestId": role_request_id,
            },
            {
                "target": "review-a",
                "outcome": "appended",
                "requestId": handle_request_id,
            },
            {"target": format!("task:{finished_id}"), "outcome": "skipped_finished"},
            {"target": "owner", "outcome": "inbox"},
        ])
    );

    let inbox = hub.get_admin("/v1/inbox").await;
    assert_eq!(inbox.0, 200, "{}", inbox.1);
    assert_eq!(inbox.1["messages"].as_array().unwrap().len(), 1);
    assert_eq!(inbox.1["messages"][0]["id"], message["id"]);
    assert_no_control_frame(&mut sender_socket).await;
}

#[tokio::test]
async fn chat_decision_answer_via_inbox_round_trips_into_the_space_timeline() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = claimed_task(
        &hub,
        &credential,
        &connection,
        "chat-decision-task",
        json!({"title": "Decision", "prompt": "p"}),
    )
    .await;
    let created = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("chat-decision"),
            Some(
                &json!({
                    "markdown": "choose @owner",
                    "fromTaskId": task_id,
                    "decision": {"choices": [{"id": "go", "label": "Go"}]},
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["inInbox"], true);
    let message_id = created.1["id"].as_str().unwrap().to_owned();

    let url = format!("{}/v1/inbox/{message_id}/answer", hub.base);
    let admin = ADMIN.to_owned();
    let request = tokio::spawn(async move {
        let response = reqwest::Client::new()
            .post(url)
            .bearer_auth(admin)
            .header("Idempotency-Key", "answer-chat")
            .body(r#"{"choiceId":"go"}"#)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    });
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{message_id}"));
    reply_control(&mut socket, &worker_id, &frame, "accepted").await;
    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["choiceId"], "go");

    let chat = hub.get_as("/v1/spaces/general/messages", &credential).await;
    assert_eq!(chat.0, 200, "{}", chat.1);
    assert_eq!(chat.1["messages"][0]["id"], message_id);
    assert_eq!(chat.1["messages"][0]["answer"]["choiceId"], "go");
}

#[tokio::test]
async fn space_chat_authorization_and_rate_guard_hold() {
    let hub = start().await;
    let ops = json!({"id": "ops", "name": "Ops"}).to_string();
    assert_eq!(hub.post_admin("/v1/spaces", None, Some(&ops)).await.0, 201);

    let (sender_worker, sender_credential, mut sender_socket, sender_connection) =
        hub.enrolled().await;
    let (target_worker, target_credential, mut target_socket, target_connection) =
        hub.enrolled().await;
    let sender_task = claimed_task(
        &hub,
        &sender_credential,
        &sender_connection,
        "chat-auth-sender",
        json!({"title": "Sender", "prompt": "p"}),
    )
    .await;
    let target_task = claimed_task(
        &hub,
        &target_credential,
        &target_connection,
        "chat-auth-target",
        json!({"title": "Target", "prompt": "p"}),
    )
    .await;

    // Authentication precedes body parsing and Idempotency-Key is required.
    let anonymous = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            None,
            Some("k"),
            Some("{"),
        )
        .await;
    assert_eq!(anonymous.0, 401, "{}", anonymous.1);
    let missing_key = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&sender_credential),
            None,
            Some(&json!({"markdown": "x", "fromTaskId": sender_task}).to_string()),
        )
        .await;
    assert_eq!(missing_key.0, 400, "{}", missing_key.1);

    // Ordinary Worker cannot post standalone; cross-Space Task sender is concealed.
    let standalone = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&sender_credential),
            Some("standalone"),
            Some(r#"{"markdown":"from worker"}"#),
        )
        .await;
    assert_eq!(standalone.0, 403, "{}", standalone.1);
    let cross_space = hub
        .request(
            "POST",
            "/v1/spaces/ops/messages",
            Some(&sender_credential),
            Some("cross-space"),
            Some(&json!({"markdown": "x", "fromTaskId": sender_task}).to_string()),
        )
        .await;
    assert_eq!(cross_space.0, 404, "{}", cross_space.1);

    // A Worker without a read grant cannot list the restricted Space; Admin and an
    // Owner-tier Worker can.
    let hidden = hub
        .get_as("/v1/spaces/ops/messages", &sender_credential)
        .await;
    assert_eq!(hidden.0, 404, "{}", hidden.1);
    assert_eq!(hub.get_admin("/v1/spaces/ops/messages").await.0, 200);
    hub.set_tier(&sender_worker, "owner").await;
    assert_eq!(
        hub.get_as("/v1/spaces/ops/messages", &sender_credential)
            .await
            .0,
        200
    );
    hub.set_tier(&sender_worker, "worker").await;

    // Six rapid mentions of the same target: five are relayed, the sixth is rate_limited.
    for index in 0..5 {
        let body = json!({
            "markdown": format!("ping @task:{target_task}"),
            "fromTaskId": sender_task,
        })
        .to_string();
        let request = spawn_chat_post(
            &hub,
            "general",
            sender_credential.clone(),
            format!("rate-{index}"),
            body,
        );
        let frame = next_control(&mut target_socket).await;
        reply_control(&mut target_socket, &target_worker, &frame, "accepted").await;
        let (status, response) = request.await.unwrap();
        assert_eq!(status, 201, "{}", response);
        assert_eq!(response["deliveries"][0]["outcome"], "appended");
    }
    let limited = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&sender_credential),
            Some("rate-limited"),
            Some(
                &json!({
                    "markdown": format!("ping @task:{target_task}"),
                    "fromTaskId": sender_task,
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(limited.0, 201, "{}", limited.1);
    assert_eq!(limited.1["deliveries"][0]["outcome"], "rate_limited");
    assert!(limited.1["deliveries"][0].get("requestId").is_none());
    assert_no_control_frame(&mut target_socket).await;

    let reverse = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&target_credential),
            Some("rate-reverse"),
            Some(
                &json!({
                    "markdown": format!("pong @task:{sender_task}"),
                    "fromTaskId": target_task,
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(reverse.0, 201, "{}", reverse.1);
    assert_eq!(reverse.1["deliveries"][0]["outcome"], "rate_limited");
    assert!(reverse.1["deliveries"][0].get("requestId").is_none());
    assert_no_control_frame(&mut sender_socket).await;
}
