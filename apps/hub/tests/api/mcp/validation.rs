use super::*;

#[track_caller]
fn tool_error(reply: &Reply) -> String {
    reply.assert_status(200);
    assert!(
        reply.body.get("error").is_none(),
        "tool failures must use a result: {}",
        reply.body
    );
    assert_eq!(
        reply.body["result"]["isError"], true,
        "expected isError: {}",
        reply.body
    );
    let content = reply.body["result"]["content"]
        .as_array()
        .expect("tool result content");
    assert_eq!(content.len(), 1, "{}", reply.body);
    assert_eq!(content[0]["type"], "text", "{}", reply.body);
    content[0]["text"]
        .as_str()
        .expect("tool error text")
        .to_owned()
}

#[track_caller]
fn tool_success_json(reply: &Reply) -> Value {
    reply.assert_status(200);
    assert!(
        reply.body.get("error").is_none(),
        "successful tool calls must not use a JSON-RPC error: {}",
        reply.body
    );
    assert!(
        reply.body["result"].get("isError").is_none(),
        "successful tool calls must omit isError: {}",
        reply.body
    );
    let content = reply.body["result"]["content"]
        .as_array()
        .expect("tool result content");
    assert_eq!(content.len(), 1, "{}", reply.body);
    assert_eq!(content[0]["type"], "text", "{}", reply.body);
    let text = content[0]["text"].as_str().expect("tool result text");
    assert!(
        !text
            .chars()
            .any(|character| matches!(character, '\n' | '\r' | '\t')),
        "tool result JSON must be compact: {text:?}"
    );
    serde_json::from_str(text).expect("tool result JSON")
}

#[track_caller]
fn invalid_params_error(reply: &Reply) -> String {
    reply.assert_status(200);
    assert!(
        reply.body.get("result").is_none(),
        "JSON-RPC errors must not also return a tool result: {}",
        reply.body
    );
    assert_eq!(
        reply.body["error"]["code"], -32602,
        "expected Invalid Params: {}",
        reply.body
    );
    reply.body["error"]["message"]
        .as_str()
        .expect("JSON-RPC error message")
        .to_owned()
}

async fn call_tool(hub: &Hub, bearer: &str, id: u64, name: &str, arguments: Value) -> Reply {
    post_rpc(
        hub,
        bearer,
        id,
        "tools/call",
        Some(json!({"name": name, "arguments": arguments})),
    )
    .await
}

#[tokio::test]
async fn unknown_and_mode_disallowed_tools_are_invalid_params_without_side_effects() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;

    let unknown = call_tool(&hub, ADMIN, 1, "myrlet_not_a_tool", json!({})).await;
    assert_eq!(
        invalid_params_error(&unknown),
        "Unknown tool: myrlet_not_a_tool"
    );

    let denied = call_tool(
        &hub,
        ADMIN,
        2,
        "myrlet_submit_task",
        json!({"title": "must not be created", "prompt": "p"}),
    )
    .await;
    assert_eq!(
        invalid_params_error(&denied),
        "Tool myrlet_submit_task is not available in mcp.mode read_only"
    );

    let listed =
        tool_success_json(&call_tool(&hub, ADMIN, 3, "myrlet_list_tasks", json!({})).await);
    assert_eq!(listed["totalTasks"], 0, "{listed}");
}

#[tokio::test]
async fn malformed_tool_arguments_are_safe_mcp_tool_failures() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let marker = "private-input-marker";

    for (id, arguments, expected) in [
        (1, json!({}), "invalid arguments: missing field"),
        (
            2,
            json!({"task_id": marker}),
            "invalid arguments: invalid value",
        ),
        (
            3,
            json!({(marker): true}),
            "invalid arguments: unknown field",
        ),
    ] {
        let reply = call_tool(&hub, ADMIN, id, "myrlet_show_task", arguments).await;
        assert_eq!(tool_error(&reply), expected);
        assert!(!reply.body.to_string().contains(marker));
    }

    let invalid_doc = call_tool(
        &hub,
        ADMIN,
        4,
        "myrlet_update_doc",
        json!({
            "doc_id": marker,
            "markdown": "must not be written",
            "expected_revision": 0
        }),
    )
    .await;
    assert_eq!(
        tool_error(&invalid_doc),
        protocol::DOCUMENT_ID_RULE,
        "{}",
        invalid_doc.body
    );
    assert!(!invalid_doc.body.to_string().contains(marker));

    let missing_task = call_tool(
        &hub,
        ADMIN,
        5,
        "myrlet_show_task",
        json!({"task_id": "0000000000000000"}),
    )
    .await;
    let message = tool_error(&missing_task);
    assert!(
        !message.starts_with("invalid arguments:"),
        "store failures must remain distinct from DTO validation: {message:?}"
    );
}

#[tokio::test]
async fn every_mcp_cursor_argument_rejects_malformed_input_without_echoing_it() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let marker = "private-cursor-marker";

    for (id, name, arguments, expected) in [
        (
            1,
            "myrlet_list_tasks",
            json!({"cursor": marker}),
            "cursor is not a cursor this Hub issued",
        ),
        (
            2,
            "myrlet_chat_list",
            json!({"space_id": "general", "before": marker}),
            "before is not a Space Chat cursor this Hub issued",
        ),
        (
            3,
            "myrlet_list_messages",
            json!({"cursor": marker}),
            "cursor is not a cursor this Hub issued",
        ),
        (
            4,
            "myrlet_owner_brief",
            json!({"inbox_cursor": marker}),
            "inbox_cursor must be a valid Inbox cursor returned by a previous owner brief",
        ),
    ] {
        let reply = call_tool(&hub, ADMIN, id, name, arguments).await;
        assert_eq!(tool_error(&reply), expected, "{name}: {}", reply.body);
        assert!(!reply.body.to_string().contains(marker), "{name}");
    }
}

#[tokio::test]
async fn rejected_mcp_mutations_leave_tasks_chat_and_documents_unchanged() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let task_id = queued_task(&hub, "mcp-validation-state", "Validation state").await;
    let marker = "private-mutation-marker/";

    let missing_title = call_tool(
        &hub,
        ADMIN,
        1,
        "myrlet_submit_task",
        json!({"prompt": "must not be created"}),
    )
    .await;
    assert_eq!(
        tool_error(&missing_title),
        "invalid arguments: missing field"
    );

    let invalid_control = call_tool(
        &hub,
        ADMIN,
        2,
        "myrlet_append_task",
        json!({
            "task_id": task_id,
            "message": "must not be appended",
            "request_id": marker
        }),
    )
    .await;
    assert!(tool_error(&invalid_control).starts_with("request_id must be"));
    assert!(!invalid_control.body.to_string().contains(marker));

    let invalid_chat = call_tool(
        &hub,
        ADMIN,
        3,
        "myrlet_chat_post",
        json!({
            "space_id": "general",
            "message": "must not be posted",
            "intent": "notice",
            "choices": [{"id": "go", "label": "Go"}]
        }),
    )
    .await;
    assert_eq!(
        tool_error(&invalid_chat),
        "choices requires intent decision"
    );

    let invalid_doc = call_tool(
        &hub,
        ADMIN,
        4,
        "myrlet_update_doc",
        json!({"doc_id": marker, "markdown": "must not be written", "expected_revision": 0}),
    )
    .await;
    assert_eq!(tool_error(&invalid_doc), protocol::DOCUMENT_ID_RULE);
    assert!(!invalid_doc.body.to_string().contains(marker));

    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.0, 200, "{}", shown.1);
    assert_eq!(shown.1["task"]["status"], "queued", "{}", shown.1);

    let pages = tool_success_json(&call_tool(&hub, ADMIN, 5, "myrlet_list_tasks", json!({})).await);
    assert_eq!(pages["totalTasks"], 1, "{pages}");
    assert_eq!(pages["tasks"][0]["id"], task_id, "{pages}");
    assert_eq!(pages["tasks"][0]["status"], "queued", "{pages}");

    let chat = hub.get_admin("/v1/spaces/general/messages").await;
    assert_eq!(chat.0, 200, "{}", chat.1);
    assert_eq!(chat.1["messages"], json!([]), "{}", chat.1);

    let document = hub.get_admin("/v1/documents/hub:memory").await;
    assert_eq!(document.0, 200, "{}", document.1);
    assert_eq!(document.1["revision"], 0, "{}", document.1);
    assert_eq!(document.1["markdown"], "", "{}", document.1);
}

#[tokio::test]
async fn worker_mcp_validation_failures_do_not_commit_or_echo_input() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let task_id = queued_task(&hub, "worker-mcp-validation", "Worker validation").await;
    let marker = "private-worker-marker";

    let invalid_claim = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            1,
            "tools/call",
            Some(json!({
                "name": "myrlet_claim_task",
                "arguments": {"task_id": task_id, "slot_id": marker}
            })),
        )),
    )
    .await;
    assert_eq!(
        tool_error(&invalid_claim),
        "slot_id must be slot-1 through slot-256"
    );
    assert!(!invalid_claim.body.to_string().contains(marker));
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "queued"
    );

    let claimed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({
                "name": "myrlet_claim_task",
                "arguments": {"task_id": task_id, "slot_id": "slot-1"}
            })),
        )),
    )
    .await;
    assert_eq!(tool_success_json(&claimed)["taskId"], task_id);
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "running"
    );

    let unknown_progress_field = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            3,
            "tools/call",
            Some(json!({
                "name": "myrlet_report_progress",
                "arguments": {
                    "task_id": task_id,
                    "progress": [],
                    (marker): true
                }
            })),
        )),
    )
    .await;
    assert_eq!(
        tool_error(&unknown_progress_field),
        "invalid arguments: unknown field"
    );
    assert!(!unknown_progress_field.body.to_string().contains(marker));

    let invalid_progress = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            4,
            "tools/call",
            Some(json!({
                "name": "myrlet_report_progress",
                "arguments": {
                    "task_id": task_id,
                    "progress": [
                        {"index": 1, "title": "One", "status": "done", "estimateMin": 1},
                        {"index": 1, "title": "Again", "status": "pending", "estimateMin": 1}
                    ]
                }
            })),
        )),
    )
    .await;
    assert!(tool_error(&invalid_progress).contains("progress step index 1 is duplicated"));
    let round = hub
        .store()
        .task_round(protocol::TaskId::new(&task_id).unwrap(), 1)
        .await
        .unwrap();
    assert!(
        round.progress.is_none(),
        "a rejected progress report must not replace the stored snapshot"
    );

    let missing_result = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            5,
            "tools/call",
            Some(json!({
                "name": "myrlet_report_result",
                "arguments": {"task_id": task_id, "clear": false}
            })),
        )),
    )
    .await;
    assert_eq!(
        tool_error(&missing_result),
        "text or clear is required for the Task Result"
    );

    let invalid_link = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            6,
            "tools/call",
            Some(json!({
                "name": "myrlet_register_link",
                "arguments": {
                    "task_id": task_id,
                    (marker): true
                }
            })),
        )),
    )
    .await;
    assert_eq!(
        tool_error(&invalid_link),
        "invalid arguments: unknown field"
    );

    let invalid_url = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            7,
            "tools/call",
            Some(json!({
                "name": "myrlet_register_link",
                "arguments": {"task_id": task_id, "url": marker, "title": "Link"}
            })),
        )),
    )
    .await;
    assert_eq!(
        tool_error(&invalid_url),
        "the Link URL must be an absolute HTTP(S) URL"
    );
    assert!(!invalid_url.body.to_string().contains(marker));

    let invalid_outcome = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            8,
            "tools/call",
            Some(json!({
                "name": "myrlet_settle_task",
                "arguments": {"task_id": task_id, "outcome": marker}
            })),
        )),
    )
    .await;
    assert_eq!(
        tool_error(&invalid_outcome),
        "outcome must be idle, finished, or failed"
    );
    assert!(!invalid_outcome.body.to_string().contains(marker));

    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.0, 200, "{}", shown.1);
    assert_eq!(shown.1["task"]["status"], "running", "{}", shown.1);
    assert!(
        shown.1["task"]["deliverable"]["result"].is_null(),
        "{}",
        shown.1
    );
    assert_eq!(
        shown.1["task"]["deliverable"]["links"],
        json!([]),
        "{}",
        shown.1
    );
}
