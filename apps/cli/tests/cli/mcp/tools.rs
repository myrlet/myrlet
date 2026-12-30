use super::*;

#[tokio::test]
async fn mcp_tools_call_the_hub_client_with_existing_auth_and_core_surfaces() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;

    let submitted = mcp
        .call(
            json!(10),
            "myrlet_submit_task",
            json!({
                "title": "Review PR",
                "prompt": "Review the change.",
                "role": "reviewer",
                "handle": "review-42",
                "priority": "high",
                "depends_on": [DEPENDENCY_ID],
                "space_id": "ops",
                "capabilities": ["docker"],
                "preferred_executor_kind": "codex",
                "completion_policy": "manual",
                "idempotency_key": "submit-k1"
            }),
        )
        .await;
    let receipt = assert_tool_ok(&submitted);
    assert_eq!(receipt["id"], TASK_ID);
    assert_eq!(receipt["status"], "queued");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/tasks");
    assert_eq!(request.key.as_deref(), Some("submit-k1"));
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));
    assert_eq!(request.body["role"], "reviewer");
    assert_eq!(request.body["handle"], "review-42");
    assert_eq!(request.body["priority"], "high");
    assert_eq!(request.body["spaceId"], "ops");
    assert_eq!(
        request.body["dependencies"],
        json!([{ "taskId": DEPENDENCY_ID, "condition": "finished" }])
    );
    assert_eq!(
        request.body["routing"]["requiredCapabilities"],
        json!(["docker"])
    );
    assert_eq!(request.body["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(request.body["execution"]["completionPolicy"], "manual");
    assert!(
        request.body["execution"].get("preferredModel").is_none(),
        "omitted role-resolvable fields must stay absent: {}",
        request.body
    );

    let page = assert_tool_ok(
        &mcp.call(
            json!(11),
            "myrlet_list_tasks",
            json!({ "status": "running", "space_id": "ops", "limit": 5 }),
        )
        .await,
    );
    assert_eq!(page["totalTasks"], 1);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/tasks?status=running&spaceId=ops&limit=5");

    let show = assert_tool_ok(
        &mcp.call(json!(12), "myrlet_show_task", json!({ "task_id": TASK_ID }))
            .await,
    );
    assert_eq!(show["task"]["id"], TASK_ID);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, format!("/v1/tasks/{TASK_ID}"));

    let chat = assert_tool_ok(
        &mcp.call(
            json!(13),
            "myrlet_chat_post",
            json!({
                "space_id": "myrlet",
                "message": "@review-a ready",
                "from_task_id": TASK_ID,
                "idempotency_key": "chat-k1"
            }),
        )
        .await,
    );
    assert_eq!(chat["markdown"], "@review-a ready");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/spaces/myrlet/messages");
    assert_eq!(request.key.as_deref(), Some("chat-k1"));
    assert_eq!(request.body["fromTaskId"], TASK_ID);
    assert_eq!(request.body["markdown"], "@review-a ready");

    let chat_page = assert_tool_ok(
        &mcp.call(
            json!(14),
            "myrlet_chat_list",
            json!({ "space_id": "myrlet", "limit": 10 }),
        )
        .await,
    );
    assert_eq!(chat_page["messages"][0]["id"], MESSAGE_ID);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/spaces/myrlet/messages?limit=10");

    let board = assert_tool_ok(
        &mcp.call(
            json!(15),
            "myrlet_show_doc",
            json!({ "doc_id": "space:myrlet:board" }),
        )
        .await,
    );
    assert_eq!(board["id"], "space:myrlet:board");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/documents/space:myrlet:board");

    let updated = assert_tool_ok(
        &mcp.call(
            json!(16),
            "myrlet_update_doc",
            json!({
                "doc_id": "space:myrlet:board",
                "markdown": "# Board\n",
                "expected_revision": 2
            }),
        )
        .await,
    );
    assert_eq!(updated["revision"], 3);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.method, "PUT");
    assert_eq!(request.path, "/v1/documents/space:myrlet:board");
    assert_eq!(
        request.body,
        json!({ "markdown": "# Board\n", "expectedRevision": 2 })
    );

    let inbox = assert_tool_ok(
        &mcp.call(json!(17), "myrlet_list_messages", json!({ "limit": 5 }))
            .await,
    );
    assert!(inbox["messages"].is_array());
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/inbox?limit=5");

    let answered = assert_tool_ok(
        &mcp.call(
            json!(18),
            "myrlet_answer_message",
            json!({
                "message_id": MESSAGE_ID,
                "choice_id": "publish",
                "idempotency_key": "answer-k1"
            }),
        )
        .await,
    );
    assert_eq!(answered["answer"]["choiceId"], "publish");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, format!("/v1/inbox/{MESSAGE_ID}/answer"));
    assert_eq!(request.key.as_deref(), Some("answer-k1"));
    assert_eq!(request.body, json!({ "choiceId": "publish" }));

    let appended = assert_tool_ok(
        &mcp.call(
            json!(19),
            "myrlet_append_task",
            json!({
                "task_id": TASK_ID,
                "message": "also add the regression test",
                "request_id": "req_mcp_1",
                "after_round": 2
            }),
        )
        .await,
    );
    assert_eq!(appended["outcome"], "accepted");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, format!("/v1/tasks/{TASK_ID}/control"));
    assert_eq!(request.body["operation"], "append");
    assert_eq!(request.body["requestId"], "req_mcp_1");
    assert_eq!(request.body["afterRound"], 2);

    let closed = assert_tool_ok(
        &mcp.call(
            json!(20),
            "myrlet_close_task",
            json!({ "task_id": TASK_ID, "request_id": "req_close_1" }),
        )
        .await,
    );
    assert_eq!(closed["outcome"], "accepted");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.body["operation"], "close");
    assert_eq!(request.body["requestId"], "req_close_1");

    let cancelled = assert_tool_ok(
        &mcp.call(
            json!(21),
            "myrlet_cancel_task",
            json!({
                "task_id": TASK_ID,
                "reason": "stop",
                "idempotency_key": "cancel-k1"
            }),
        )
        .await,
    );
    assert_eq!(cancelled["status"], "cancelled");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, format!("/v1/tasks/{TASK_ID}/cancel"));
    assert_eq!(request.key.as_deref(), Some("cancel-k1"));
    assert_eq!(request.body, json!({ "reason": "stop" }));

    let retried = assert_tool_ok(
        &mcp.call(
            json!(22),
            "myrlet_retry_task",
            json!({ "task_id": TASK_ID, "idempotency_key": "retry-k1" }),
        )
        .await,
    );
    assert_eq!(retried["id"], TASK_ID);
    let retry_create = non_event_requests(&hub).pop().unwrap();
    assert_eq!(retry_create.method, "POST");
    assert_eq!(retry_create.path, "/v1/tasks");
    assert_eq!(retry_create.key.as_deref(), Some("retry-k1"));
    assert_eq!(retry_create.body["sourceTaskId"], TASK_ID);

    let attention = assert_tool_ok(
        &mcp.call(
            json!(23),
            "myrlet_watch_attention",
            json!({ "timeout_seconds": 1 }),
        )
        .await,
    );
    assert!(
        matches!(attention["outcome"].as_str(), Some("attention" | "timeout")),
        "{attention}"
    );
    let rejected_continuation = mcp
        .call(
            json!(30),
            "myrlet_watch_attention",
            json!({"timeout_seconds": 1, "continuation": "watch1:opaque"}),
        )
        .await;
    let error = assert_tool_error(&rejected_continuation);
    assert!(
        error.contains("continuation is only supported by the Remote MCP"),
        "{error}"
    );

    let stats = assert_tool_ok(&mcp.call(json!(24), "myrlet_stats", json!({})).await);
    assert_eq!(stats["generatedAtMs"], 100);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/stats");

    let workers = assert_tool_ok(&mcp.call(json!(25), "myrlet_list_workers", json!({})).await);
    assert_eq!(workers["workers"][0]["workerId"], "0000000000000000");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/workers");

    let roles = assert_tool_ok(&mcp.call(json!(26), "myrlet_list_roles", json!({})).await);
    assert_eq!(roles["roles"][0]["name"], "reviewer");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/roles");

    let brief = assert_tool_ok(&mcp.call(json!(29), "myrlet_owner_brief", json!({})).await);
    assert_eq!(brief["generatedAtMs"], 100);
    assert_eq!(brief["spaces"][0]["id"], "general");
    assert_eq!(brief["spaces"][0]["documents"]["memory"]["revision"], 2);
    assert_eq!(brief["recentOwnerMentions"][0]["mentions"][0], "owner");
    assert!(hub
        .all()
        .iter()
        .any(|request| { request.path == "/v1/documents/space:general:memory?metadataOnly=true" }));

    let rejected_control = mcp
        .call(
            json!(27),
            "myrlet_append_task",
            json!({
                "task_id": TASK_ID,
                "message": "REJECT",
                "request_id": "req_reject_mcp"
            }),
        )
        .await;
    let error = assert_tool_error(&rejected_control);
    assert!(error.contains("\"outcome\":\"rejected\""), "{error}");

    let bad_args = mcp
        .call(
            json!(28),
            "myrlet_update_doc",
            json!({
                "doc_id": "space:myrlet:board",
                "markdown": "# Board\n",
                "expected_revision": -1
            }),
        )
        .await;
    let error = assert_tool_error(&bad_args);
    assert!(
        error.contains("expected_revision") || error.contains("invalid value"),
        "{error}"
    );

    mcp.send(&json!([
        {
            "jsonrpc": "2.0",
            "id": 40,
            "method": "tools/call",
            "params": { "name": "myrlet_stats", "arguments": {} }
        },
        { "jsonrpc": "2.0", "id": 41, "method": "ping" }
    ]))
    .await;
    let batch = mcp.recv().await;
    let batch = batch.as_array().expect("batch response");
    assert_eq!(batch.len(), 2, "{batch:?}");
    let stats_result =
        serde_json::from_str::<Value>(batch[0]["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(stats_result["generatedAtMs"], 100);
    assert_eq!(batch[1]["id"], 41);

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_surfaces_an_uncertain_control_outcome_without_retrying() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;

    let response = mcp
        .call(
            json!(2),
            "myrlet_append_task",
            json!({"task_id": TASK_ID, "message": "UNCERTAIN"}),
        )
        .await;
    let error = assert_tool_error(&response);
    assert!(error.contains("\"outcome\":\"uncertain\""), "{error}");
    assert!(error.contains("\"reason\":\"replyTimeout\""), "{error}");
    let controls: Vec<_> = hub
        .all()
        .into_iter()
        .filter(|request| request.path.ends_with("/control"))
        .collect();
    assert_eq!(controls.len(), 1, "an uncertain reply must not be retried");
    assert_eq!(controls[0].body["operation"], "append");

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}
