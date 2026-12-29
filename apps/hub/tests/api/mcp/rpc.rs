use super::*;

async fn send_bytes(hub: &Hub, path: &str, bearer: Option<&str>, body: Vec<u8>) -> Reply {
    let mut request = reqwest::Client::new()
        .post(format!("{}{path}", hub.base))
        .header("Content-Type", "application/json")
        .body(body);
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer);
    }
    read_reply(request).await
}

#[tokio::test]
async fn remote_mcp_rejects_invalid_jsonrpc_requests_and_oversized_bodies() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;

    let malformed = send_bytes(&hub, "/mcp", Some(ADMIN), b"{not json".to_vec()).await;
    malformed.assert_status(400);
    assert_eq!(malformed.body["error"], "BadRequest");
    assert_eq!(
        post_rpc(&hub, ADMIN, 1, "ping", None).await.status,
        200,
        "the Hub remains usable after malformed JSON"
    );

    let too_large = send_bytes(
        &hub,
        "/mcp",
        Some(ADMIN),
        vec![b'x'; protocol::MAX_REQUEST_BODY_BYTES + 1],
    )
    .await;
    too_large.assert_status(413);
    assert_eq!(too_large.body["error"], "PayloadTooLarge");

    let empty_batch = send(&hub, "POST", "/mcp", Some(ADMIN), Some(json!([]))).await;
    empty_batch.assert_status(200);
    assert_eq!(empty_batch.body["error"]["code"], -32600);
    assert!(empty_batch.body["id"].is_null());

    let mixed_batch = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(json!([
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            rpc(2, "ping", None),
        ])),
    )
    .await;
    mixed_batch.assert_status(200);
    let responses = mixed_batch.body.as_array().expect("batch response array");
    assert_eq!(responses.len(), 1, "{}", mixed_batch.body);
    assert_eq!(responses[0]["id"], 2);
    assert_eq!(responses[0]["result"], json!({}));

    for (label, id) in [
        ("null", Value::Null),
        ("fractional", json!(1.5)),
        ("boolean", json!(true)),
        ("object", json!({"id": 1})),
    ] {
        let reply = send(
            &hub,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(json!({"jsonrpc": "2.0", "id": id, "method": "ping"})),
        )
        .await;
        assert_eq!(reply.status, 200, "{label}: {}", reply.body);
        assert_eq!(
            reply.body["error"]["code"], -32600,
            "{label}: {}",
            reply.body
        );
        assert!(reply.body["id"].is_null(), "{label}: {}", reply.body);
    }
    for id in [json!("string-id"), json!(42)] {
        let reply = send(
            &hub,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(json!({"jsonrpc": "2.0", "id": id, "method": "ping"})),
        )
        .await;
        assert_eq!(reply.status, 200, "{id}: {}", reply.body);
        assert_eq!(reply.body["id"], id);
        assert_eq!(reply.body["result"], json!({}));
    }

    let unknown = post_rpc(&hub, ADMIN, 10, "unknown/method", None).await;
    assert_eq!(unknown.body["error"]["code"], -32601, "{}", unknown.body);

    let missing_method = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(json!({"jsonrpc": "2.0", "id": 11})),
    )
    .await;
    assert_eq!(missing_method.body["error"]["code"], -32600);
    assert_eq!(missing_method.body["id"], 11);

    let wrong_version = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(json!({"jsonrpc": "1.0", "id": 12, "method": "ping"})),
    )
    .await;
    assert_eq!(wrong_version.body["error"]["code"], -32600);
    assert_eq!(wrong_version.body["id"], 12);

    let bad_initialize =
        post_rpc(&hub, ADMIN, 13, "initialize", Some(json!("not-an-object"))).await;
    assert_eq!(bad_initialize.body["error"]["code"], -32602);

    for params in [
        json!("not-an-object"),
        json!({"arguments": {}}),
        json!({"name": "myrlet_stats", "arguments": []}),
    ] {
        let reply = post_rpc(&hub, ADMIN, 14, "tools/call", Some(params.clone())).await;
        assert_eq!(
            reply.body["error"]["code"], -32602,
            "{params}: {}",
            reply.body
        );
    }

    hub.state().begin_shutdown();
    let shutting_down = post_rpc(&hub, ADMIN, 15, "ping", None).await;
    shutting_down.assert_status(503);
}

#[tokio::test]
async fn remote_mcp_handles_logging_set_level_and_validates_params() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let valid = post_rpc(
        &hub,
        ADMIN,
        1,
        "logging/setLevel",
        Some(json!({"level": "warning"})),
    )
    .await;
    valid.assert_status(200);
    assert_eq!(valid.body["result"], json!({}));

    for (id, params) in [
        (2, json!({})),
        (3, json!({"level": "verbose"})),
        (4, json!({"level": 1})),
    ] {
        let invalid = post_rpc(&hub, ADMIN, id, "logging/setLevel", Some(params)).await;
        invalid.assert_status(200);
        assert_eq!(invalid.body["error"]["code"], -32602, "{}", invalid.body);
    }
    let missing = post_rpc(&hub, ADMIN, 5, "logging/setLevel", None).await;
    assert_eq!(missing.body["error"]["code"], -32602, "{}", missing.body);
}

#[tokio::test]
async fn remote_mcp_limits_batches_before_dispatch_and_preserves_notification_only_status() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let mut rows = vec![
        json!({"jsonrpc":"2.0", "method":"notifications/initialized"});
        protocol::MCP_MAX_BATCH_ITEMS + 1
    ];
    let accepted = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(Value::Array(rows.clone())),
    )
    .await;
    assert_eq!(accepted.status, 202);
    assert!(accepted.body.is_null());
    rows[0] = rpc(
        1,
        "tools/call",
        Some(
            json!({"name":"myrlet_submit_task", "arguments":{"title":"must not submit", "prompt":"no"}}),
        ),
    );
    rows[1] = rpc(2, "tools/list", None);
    let rejected = send(&hub, "POST", "/mcp", Some(ADMIN), Some(Value::Array(rows))).await;
    assert_eq!(rejected.body.as_array().unwrap().len(), 2);
    assert_eq!(rejected.body[0]["id"], 1);
    assert_eq!(rejected.body[1]["id"], 2);
    assert_eq!(rejected.body[0]["error"]["code"], -32600);
    let list = post_rpc(
        &hub,
        ADMIN,
        3,
        "tools/call",
        Some(json!({"name":"myrlet_list_tasks"})),
    )
    .await;
    let page: Value =
        serde_json::from_str(list.body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(page["totalTasks"], 0);
}

#[tokio::test]
async fn remote_mcp_response_budget_retains_the_first_write_and_skips_the_next() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let update = |id, revision, markdown: &str| {
        rpc(
            id,
            "tools/call",
            Some(json!({
                "name":"myrlet_update_doc", "arguments":{"doc_id":"hub:memory", "markdown": markdown, "expected_revision":revision}
            })),
        )
    };
    let show = |id| {
        rpc(
            id,
            "tools/call",
            Some(json!({"name":"myrlet_show_doc", "arguments":{"doc_id":"hub:memory"}})),
        )
    };
    let mut calls = vec![update(1, 0, &"\\".repeat(protocol::MAX_DOCUMENT_BYTES))];
    calls.extend((2..31).map(show));
    calls.push(update(31, 1, "must not run"));
    let reply = send(&hub, "POST", "/mcp", Some(ADMIN), Some(Value::Array(calls))).await;
    assert_eq!(reply.status, 200);
    assert!(serde_json::to_vec(&reply.body).unwrap().len() <= protocol::MCP_MAX_RESPONSE_BYTES);
    let responses = reply.body.as_array().unwrap();
    assert_eq!(responses.len(), 31);
    let revision = |response: &Value| {
        let doc: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        doc["revision"].as_u64().unwrap()
    };
    assert_eq!(revision(&responses[0]), 1);
    assert_eq!(responses[30]["id"], 31);
    assert_eq!(
        responses[30]["error"]["code"],
        protocol::MCP_LIMIT_ERROR_CODE
    );
    let current = send(&hub, "POST", "/mcp", Some(ADMIN), Some(show(32))).await;
    assert_eq!(revision(&current.body), 1);
}
