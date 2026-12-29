use super::*;

#[tokio::test]
async fn mode_enforcement_on_tools_list_and_call() {
    let read_only = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let listed = post_rpc(&read_only, ADMIN, 1, "tools/list", None).await;
    assert_eq!(listed.status, 200);
    let names = tool_names(&listed.body);
    assert!(names.contains(&"myrlet_list_tasks".to_owned()));
    assert!(names.contains(&"myrlet_stats".to_owned()));
    assert!(!names.contains(&"myrlet_append_task".to_owned()));
    assert!(!names.contains(&"myrlet_submit_task".to_owned()));
    for tool in listed.body["result"]["tools"].as_array().unwrap() {
        let annotations = tool["annotations"].as_object().unwrap();
        assert_eq!(annotations["readOnlyHint"], true);
        assert!(annotations.contains_key("destructiveHint"));
        assert!(annotations.contains_key("idempotentHint"));
        assert!(annotations.contains_key("openWorldHint"));
    }
    let disallowed = post_rpc(
        &read_only,
        ADMIN,
        2,
        "tools/call",
        Some(json!({"name": "myrlet_append_task", "arguments": {"task_id": "T", "message": "x"}})),
    )
    .await;
    assert_eq!(disallowed.status, 200);
    assert!(
        disallowed.body.get("error").is_some(),
        "{}",
        disallowed.body
    );
    assert_eq!(disallowed.body["error"]["code"], -32602);
    let stats = post_rpc(
        &read_only,
        ADMIN,
        3,
        "tools/call",
        Some(json!({"name": "myrlet_stats", "arguments": {}})),
    )
    .await;
    stats.assert_status(200);
    assert!(stats.body["result"]["content"][0]["text"].is_string());
    assert!(stats.body["result"].get("isError").is_none());

    let light = start_mcp(admin_only(McpMode::LightActions)).await;
    let names = tool_names(&post_rpc(&light, ADMIN, 1, "tools/list", None).await.body);
    for name in [
        "myrlet_answer_message",
        "myrlet_append_task",
        "myrlet_chat_post",
        "myrlet_update_doc",
    ] {
        assert!(names.contains(&name.to_owned()), "missing {name}");
    }
    assert!(!names.contains(&"myrlet_submit_task".to_owned()));
    assert!(!names.contains(&"myrlet_cancel_task".to_owned()));
    let submit_denied = post_rpc(
        &light,
        ADMIN,
        2,
        "tools/call",
        Some(json!({"name": "myrlet_submit_task", "arguments": {"title": "Nope"}})),
    )
    .await;
    assert_eq!(submit_denied.body["error"]["code"], -32602);

    let full = start_mcp(admin_only(McpMode::Full)).await;
    let names = tool_names(&post_rpc(&full, ADMIN, 1, "tools/list", None).await.body);
    for name in [
        "myrlet_submit_task",
        "myrlet_cancel_task",
        "myrlet_close_task",
        "myrlet_retry_task",
    ] {
        assert!(names.contains(&name.to_owned()), "missing {name}");
    }
    let submitted = post_rpc(
        &full,
        ADMIN,
        2,
        "tools/call",
        Some(json!({
            "name": "myrlet_submit_task",
            "arguments": {"title": "Remote MCP task", "prompt": "hello"}
        })),
    )
    .await;
    submitted.assert_status(200);
    assert!(
        submitted.body["result"].get("isError").is_none(),
        "{}",
        submitted.body
    );
    let text = submitted.body["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let receipt: Value = serde_json::from_str(text).unwrap();
    assert_eq!(receipt["status"], "queued");
    let tasks = post_rpc(
        &full,
        ADMIN,
        3,
        "tools/call",
        Some(json!({"name": "myrlet_list_tasks", "arguments": {"limit": 10}})),
    )
    .await;
    let text = tasks.body["result"]["content"][0]["text"].as_str().unwrap();
    let page: Value = serde_json::from_str(text).unwrap();
    assert_eq!(page["totalTasks"], 1);
    assert_eq!(page["tasks"][0]["title"], "Remote MCP task");
}

#[tokio::test]
async fn full_mode_end_to_end_with_oauth_and_docs_and_chat() {
    let idp = mock_idp().await;
    let hub = start_mcp_with_idp(&idp, McpMode::Full).await;
    let bearer = token(&idp, "alice", None);

    let doc = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            1,
            "tools/call",
            Some(json!({"name": "myrlet_update_doc", "arguments": {"doc_id": "hub:memory", "markdown": "hello", "expected_revision": 0}})),
        )),
    )
    .await;
    doc.assert_status(200);
    assert!(doc.body["result"].get("isError").is_none(), "{}", doc.body);
    let shown = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_show_doc", "arguments": {"doc_id": "hub:memory"}})),
        )),
    )
    .await;
    let document: Value =
        serde_json::from_str(shown.body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(document["markdown"], "hello");

    let chat = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            3,
            "tools/call",
            Some(json!({"name": "myrlet_chat_post", "arguments": {"space_id": "general", "message": "remote mcp hello"}})),
        )),
    )
    .await;
    chat.assert_status(200);
    assert!(
        chat.body["result"].get("isError").is_none(),
        "{}",
        chat.body
    );
}

#[tokio::test]
async fn owner_brief_tool_is_available_in_every_mode_and_returns_the_cross_space_snapshot() {
    for mode in [McpMode::ReadOnly, McpMode::LightActions, McpMode::Full] {
        let idp = mock_idp().await;
        let hub = start_mcp_with_idp(&idp, mode).await;
        let bearer = token(&idp, "alice", None);

        let space = hub
            .post_admin(
                "/v1/spaces",
                None,
                Some(&json!({"id": "ops", "name": "Operations"}).to_string()),
            )
            .await;
        assert_eq!(space.0, 201, "{}", space.1);
        let (worker_id, credential, _socket, _connection, task_id) =
            worker_with_claimed_task(&hub, "brief-task").await;
        let chat = hub
            .request(
                "POST",
                "/v1/spaces/general/messages",
                Some(&credential),
                Some("brief-chat"),
                Some(&json!({"markdown": "need @owner", "fromTaskId": task_id}).to_string()),
            )
            .await;
        assert_eq!(chat.0, 201, "{}", chat.1);
        create_message(
            &hub,
            &credential,
            "brief-inbox",
            json!({
                "markdown": "Ship now?",
                "taskId": task_id,
                "decision": {"choices": [{"id": "go", "label": "Go"}]}
            }),
        )
        .await;
        let board = hub
            .request(
                "PUT",
                "/v1/documents/space:ops:board",
                Some(ADMIN),
                None,
                Some(&json!({"markdown": "# Board", "expectedRevision": 0}).to_string()),
            )
            .await;
        assert_eq!(board.0, 200, "{}", board.1);

        let listed = post_rpc(&hub, &bearer, 1, "tools/list", None).await;
        listed.assert_status(200);
        assert!(
            tool_names(&listed.body).contains(&"myrlet_owner_brief".to_owned()),
            "mode {} must expose myrlet_owner_brief",
            mode.as_str()
        );

        let called = post_rpc(
            &hub,
            &bearer,
            2,
            "tools/call",
            Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
        )
        .await;
        called.assert_status(200);
        assert!(
            called.body["result"].get("isError").is_none(),
            "{}",
            called.body
        );
        let brief: Value = serde_json::from_str(
            called.body["result"]["content"][0]["text"]
                .as_str()
                .expect("brief JSON text"),
        )
        .unwrap();
        assert!(brief["generatedAtMs"].as_i64().is_some());
        assert_eq!(brief["tasksTruncated"], false);
        let workers = &brief["workers"]["online"];
        let worker = workers
            .as_array()
            .unwrap()
            .iter()
            .find(|worker| worker["workerId"] == json!(worker_id))
            .expect("online worker in brief");
        assert_eq!(worker["slots"], 1);
        assert_eq!(worker["activeTasks"], 1);
        assert_eq!(worker["availableSlots"], 0);

        let spaces = brief["spaces"].as_array().unwrap();
        let ops = spaces
            .iter()
            .find(|space| space["id"] == "ops")
            .expect("ops space in brief");
        assert_eq!(ops["documents"]["board"]["id"], "space:ops:board");
        assert_eq!(ops["documents"]["board"]["revision"], 1);
        assert!(ops["documents"]["board"]["updatedAtMs"].as_i64().is_some());
        assert_eq!(ops["documents"]["memory"]["id"], "space:ops:memory");
        assert_eq!(ops["documents"]["memory"]["revision"], 0);
        assert!(ops["documents"]["memory"]["updatedAtMs"].is_null());

        let decisions = brief["pendingInboxDecisions"].as_array().unwrap();
        let pending = decisions
            .iter()
            .find(|decision| decision["taskId"] == json!(task_id))
            .expect("pending inbox decision in brief");
        assert_eq!(pending["spaceId"], "general");
        assert_eq!(pending["choices"][0]["id"], "go");
        assert_eq!(pending["markdown"], "Ship now?");

        let mentions = brief["recentOwnerMentions"].as_array().unwrap();
        assert!(mentions.iter().any(|mention| {
            mention["spaceId"] == "general"
                && mention["mentions"] == json!(["owner"])
                && mention["markdown"] == "need @owner"
        }));
    }
}

#[tokio::test]
async fn owner_brief_is_hidden_from_worker_bearers_on_remote_mcp() {
    let hub = start_mcp(McpConfig {
        enabled: true,
        mode: McpMode::Full,
        allow_admin_token: false,
        oauth: None,
    })
    .await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;

    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(1, "tools/list", None)),
    )
    .await;
    listed.assert_status(200);
    assert!(!tool_names(&listed.body).contains(&"myrlet_owner_brief".to_owned()));
    let called = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
        )),
    )
    .await;
    called.assert_status(200);
    assert_eq!(called.body["error"]["code"], -32602);
}

#[tokio::test]
async fn owner_brief_tool_bounds_inbox_pending_decisions_and_continues_with_cursor() {
    let idp = mock_idp().await;
    let hub = start_mcp_with_idp(&idp, McpMode::ReadOnly).await;
    let bearer = token(&idp, "alice", None);
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "brief-inbox-pages").await;
    for index in 0..25 {
        create_message(
            &hub,
            &credential,
            &format!("brief-inbox-{index}"),
            json!({
                "markdown": format!("Decision {index}"),
                "taskId": task_id,
                "decision": {"choices": [{"id": "go", "label": "Go"}]}
            }),
        )
        .await;
    }

    let first = post_rpc(
        &hub,
        &bearer,
        1,
        "tools/call",
        Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
    )
    .await;
    first.assert_status(200);
    assert!(
        first.body["result"].get("isError").is_none(),
        "{}",
        first.body
    );
    let brief: Value = serde_json::from_str(
        first.body["result"]["content"][0]["text"]
            .as_str()
            .expect("brief JSON text"),
    )
    .unwrap();
    assert_eq!(brief["pendingInboxDecisions"].as_array().unwrap().len(), 20);
    assert_eq!(brief["pendingInboxDecisionsTruncated"], true);
    let cursor = brief["pendingInboxDecisionsNextCursor"]
        .as_str()
        .expect("continuation cursor")
        .to_owned();

    let second = post_rpc(
        &hub,
        &bearer,
        2,
        "tools/call",
        Some(json!({
            "name": "myrlet_owner_brief",
            "arguments": {"inbox_cursor": cursor}
        })),
    )
    .await;
    second.assert_status(200);
    assert!(
        second.body["result"].get("isError").is_none(),
        "{}",
        second.body
    );
    let rest: Value = serde_json::from_str(
        second.body["result"]["content"][0]["text"]
            .as_str()
            .expect("continued brief JSON text"),
    )
    .unwrap();
    assert_eq!(rest["pendingInboxDecisions"].as_array().unwrap().len(), 5);
    assert_eq!(rest["pendingInboxDecisionsTruncated"], false);
    assert!(rest["pendingInboxDecisionsNextCursor"].is_null());

    let invalid = post_rpc(
        &hub,
        &bearer,
        3,
        "tools/call",
        Some(json!({
            "name": "myrlet_owner_brief",
            "arguments": {"inbox_cursor": "not-a-cursor"}
        })),
    )
    .await;
    invalid.assert_status(200);
    assert_eq!(invalid.body["result"]["isError"], true);
    assert!(invalid.body["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("inbox_cursor"));
}

#[tokio::test]
async fn owner_brief_tool_bounds_space_mentions_and_continues_with_cursor() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    for index in 0..11 {
        let space = format!("s{index:02}");
        let created = hub
            .post_admin(
                "/v1/spaces",
                None,
                Some(&json!({"id": space, "name": space}).to_string()),
            )
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
        let posted = hub
            .request(
                "POST",
                &format!("/v1/spaces/{space}/messages"),
                Some(ADMIN),
                Some(&format!("mention-{space}")),
                Some(
                    &json!({
                        "markdown": "@owner bounded"
                    })
                    .to_string(),
                ),
            )
            .await;
        assert_eq!(posted.0, 201, "{}", posted.1);
    }
    let general = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(ADMIN),
            Some("mention-general"),
            Some(&json!({"markdown": "@owner general"}).to_string()),
        )
        .await;
    assert_eq!(general.0, 201, "{}", general.1);

    let first = post_rpc(
        &hub,
        ADMIN,
        1,
        "tools/call",
        Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
    )
    .await;
    first.assert_status(200);
    let brief: Value = serde_json::from_str(
        first.body["result"]["content"][0]["text"]
            .as_str()
            .expect("brief JSON text"),
    )
    .unwrap();
    assert_eq!(brief["recentOwnerMentions"].as_array().unwrap().len(), 10);
    assert_eq!(brief["recentOwnerMentionsTruncated"], true);
    let cursor = brief["recentOwnerMentionsNextCursor"]
        .as_str()
        .expect("mention continuation cursor")
        .to_owned();
    let decoded = protocol::OwnerBriefMentionCursor::decode(&cursor).unwrap();
    assert_eq!(decoded.space_id.as_str(), "s09");
    assert!(decoded.before.is_none());

    let second = post_rpc(
        &hub,
        ADMIN,
        2,
        "tools/call",
        Some(json!({
            "name": "myrlet_owner_brief",
            "arguments": {"mentions_cursor": cursor}
        })),
    )
    .await;
    second.assert_status(200);
    let rest: Value = serde_json::from_str(
        second.body["result"]["content"][0]["text"]
            .as_str()
            .expect("continued brief JSON text"),
    )
    .unwrap();
    assert_eq!(rest["recentOwnerMentions"].as_array().unwrap().len(), 2);
    assert_eq!(rest["recentOwnerMentionsTruncated"], false);
    assert!(rest["recentOwnerMentionsNextCursor"].is_null());
}
