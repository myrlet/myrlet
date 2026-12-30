use super::*;

#[tokio::test]
async fn mcp_initialize_lists_tools_and_reports_protocol_and_hub_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;

    let init = mcp.initialize().await;
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "myrlet");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert_eq!(init["result"]["capabilities"]["logging"], json!({}));
    assert!(init["result"]["capabilities"].get("events").is_none());
    let instructions = init["result"]["instructions"]
        .as_str()
        .expect("initialize instructions string");
    assert!((4..=6).contains(&instructions.lines().count()));
    for pointer in [
        "prompt:hub",
        "list spaces",
        "list roles",
        "prompt:space:<id>",
        "doc:space:<id>:memory",
        "doc:space:<id>:board",
        "parentTaskId",
        "dependsOn",
        "tags",
    ] {
        assert!(
            instructions.contains(pointer),
            "missing {pointer}: {instructions}"
        );
    }
    assert!(instructions.contains("notifications/message"));
    assert!(instructions.contains("webhooks"));
    assert!(instructions.contains("watch"));
    assert!(instructions.contains("best-effort"));
    assert!(instructions.contains("myrlet_owner_brief"));
    assert!(instructions.contains("myrlet_show_task"));
    assert!(instructions.contains("myrlet_list_tasks"));

    // The initialized notification emitted no response; ping answers with its own id.
    let pong = mcp.request(json!("ping-2"), "ping", None).await;
    assert_eq!(pong["id"], "ping-2");
    assert_eq!(pong["result"], json!({}));

    // The advertised logging capability accepts a minimal setLevel request.
    let set_level = mcp
        .request(
            json!("log-1"),
            "logging/setLevel",
            Some(json!({"level": "info"})),
        )
        .await;
    assert_eq!(set_level["id"], "log-1");
    assert_eq!(set_level["result"], json!({}));
    for params in [json!({}), json!({"level": "verbose"}), json!({"level": 1})] {
        let invalid_level = mcp
            .request(json!("log-invalid"), "logging/setLevel", Some(params))
            .await;
        assert_eq!(invalid_level["error"]["code"], -32602, "{invalid_level}");
    }

    // The negotiated 2025-03-26 protocol requires receiving JSON-RPC batches.
    mcp.send(&json!([
        { "jsonrpc": "2.0", "id": "batch-ping", "method": "ping" },
        { "jsonrpc": "2.0", "method": "notifications/initialized" },
        { "jsonrpc": "2.0", "id": "batch-tools", "method": "tools/list" }
    ]))
    .await;
    let batch = mcp.recv().await;
    let batch = batch
        .as_array()
        .expect("batch must answer with a JSON array");
    assert_eq!(batch.len(), 2, "{batch:?}");
    assert_eq!(batch[0]["id"], "batch-ping");
    assert_eq!(batch[0]["result"], json!({}));
    assert_eq!(batch[1]["id"], "batch-tools");
    assert!(batch[1]["result"]["tools"].is_array());

    let list = mcp.request(json!(3), "tools/list", None).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let names: BTreeSet<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let expected: BTreeSet<&str> = [
        "myrlet_list_tasks",
        "myrlet_show_task",
        "myrlet_submit_task",
        "myrlet_append_task",
        "myrlet_close_task",
        "myrlet_cancel_task",
        "myrlet_retry_task",
        "myrlet_chat_post",
        "myrlet_chat_list",
        "myrlet_list_messages",
        "myrlet_answer_message",
        "myrlet_show_doc",
        "myrlet_update_doc",
        "myrlet_watch_attention",
        "myrlet_stats",
        "myrlet_list_workers",
        "myrlet_list_roles",
        "myrlet_owner_brief",
        "myrlet_claim_task",
        "myrlet_report_progress",
        "myrlet_report_result",
        "myrlet_register_link",
        "myrlet_settle_task",
    ]
    .into_iter()
    .collect();
    assert_eq!(names, expected);
    for tool in tools {
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "missing description: {tool}"
        );
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
        for key in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                tool["annotations"][key].is_boolean(),
                "{tool} is missing annotation {key}"
            );
        }
    }

    let unknown = mcp.call(json!(4), "myrlet_missing", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");
    assert!(unknown["error"]["message"]
        .as_str()
        .unwrap()
        .contains("myrlet_missing"));

    let invalid = mcp
        .call(json!(5), "myrlet_show_task", json!({ "bogus": true }))
        .await;
    let error = assert_tool_error(&invalid);
    assert!(
        error.contains("bogus") || error.contains("unknown field"),
        "{error}"
    );
    assert!(
        non_event_requests(&hub).is_empty(),
        "invalid arguments must not reach the Hub"
    );

    hub.missing_tasks
        .lock()
        .unwrap()
        .insert(TASK_ID.to_string());
    let missing = mcp
        .call(json!(6), "myrlet_show_task", json!({ "task_id": TASK_ID }))
        .await;
    let error = assert_tool_error(&missing);
    assert!(error.contains("404"), "{error}");
    assert!(error.contains("no such Task"), "{error}");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));

    mcp.send_raw("{not json\n").await;
    let parse_error = mcp.recv().await;
    assert_eq!(parse_error["error"]["code"], -32700, "{parse_error}");
    assert!(parse_error["id"].is_null());

    let pong = mcp.request(json!(7), "ping", None).await;
    assert_eq!(pong["id"], 7);

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
    assert!(stderr.contains("myrlet mcp:"), "{stderr}");
}

#[tokio::test]
async fn mcp_rejects_invalid_request_shapes_and_recovers_after_oversized_frame() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;

    for (label, id) in [
        ("null", Value::Null),
        ("fractional", json!(1.5)),
        ("boolean", json!(true)),
    ] {
        mcp.send(&json!({"jsonrpc": "2.0", "id": id, "method": "ping"}))
            .await;
        let response = mcp.recv().await;
        assert_eq!(response["error"]["code"], -32600, "{label}: {response}");
        assert!(response["id"].is_null(), "{label}: {response}");
    }
    for id in [json!("string-id"), json!(42)] {
        let pong = mcp.request(id.clone(), "ping", None).await;
        assert_eq!(pong["id"], id);
    }

    mcp.send(&json!({"jsonrpc": "1.0", "id": 7, "method": "ping"}))
        .await;
    let wrong_version = mcp.recv().await;
    assert_eq!(wrong_version["error"]["code"], -32600);
    assert_eq!(wrong_version["id"], 7);

    let unknown = mcp.request(json!(8), "unknown/method", None).await;
    assert_eq!(unknown["error"]["code"], -32601);

    let bad_initialize = mcp
        .request(json!(9), "initialize", Some(json!("not-an-object")))
        .await;
    assert_eq!(bad_initialize["error"]["code"], -32602);

    let bad_call = mcp
        .request(
            json!(10),
            "tools/call",
            Some(json!({"name": "myrlet_stats", "arguments": []})),
        )
        .await;
    assert_eq!(bad_call["error"]["code"], -32602);

    mcp.send(&json!([])).await;
    let empty_batch = mcp.recv().await;
    assert_eq!(empty_batch["error"]["code"], -32600);

    let padding = "x".repeat(protocol::MAX_REQUEST_BODY_BYTES);
    let oversized = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"ping\",\"params\":{{\"pad\":\"{padding}\"}}}}\n"
    );
    mcp.send_raw(&oversized).await;
    let too_large = mcp.recv().await;
    assert_eq!(too_large["error"]["code"], -32600, "{too_large}");
    assert!(too_large["id"].is_null(), "{too_large}");
    assert!(
        too_large["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("2 MiB"),
        "{too_large}"
    );

    let pong = mcp.request(json!(12), "ping", None).await;
    assert_eq!(pong["id"], 12);
    assert!(
        non_event_requests(&hub).is_empty(),
        "rejected frames must not reach the Hub: {:?}",
        non_event_requests(&hub)
    );
    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}
