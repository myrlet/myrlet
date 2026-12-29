use super::*;

#[tokio::test]
async fn mcp_keeps_requests_responsive_during_long_watch_and_cancels_it() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;

    let started = Instant::now();
    mcp.send(&json!({
        "jsonrpc": "2.0",
        "id": 30,
        "method": "tools/call",
        "params": {
            "name": "myrlet_watch_attention",
            "arguments": { "timeout_seconds": 5 }
        }
    }))
    .await;

    let pong = tokio::time::timeout(Duration::from_secs(2), mcp.request(json!(31), "ping", None))
        .await
        .expect("ping must not wait for a long watch");
    assert_eq!(pong["id"], 31);

    let stats = tokio::time::timeout(
        Duration::from_secs(2),
        mcp.call(json!(32), "myrlet_stats", json!({})),
    )
    .await
    .expect("other tool calls must not wait for a long watch");
    let stats = assert_tool_ok(&stats);
    assert_eq!(stats["generatedAtMs"], 100);

    mcp.notify_with_params(
        "notifications/cancelled",
        json!({ "requestId": 30, "reason": "test cancellation" }),
    )
    .await;
    let cancelled = tokio::time::timeout(Duration::from_secs(2), mcp.recv())
        .await
        .expect("cancelled watch must return promptly");
    assert_eq!(cancelled["id"], 30, "{cancelled}");
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the 5s watch must have been cancelled"
    );

    let pong = mcp.request(json!(33), "ping", None).await;
    assert_eq!(pong["id"], 33);
    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_batch_cancellation_prevents_a_queued_write_from_reaching_the_hub() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;

    mcp.send(&json!([
        {
            "jsonrpc": "2.0",
            "id": 30,
            "method": "tools/call",
            "params": {
                "name": "myrlet_watch_attention",
                "arguments": { "timeout_seconds": 1 }
            }
        },
        {
            "jsonrpc": "2.0",
            "id": 31,
            "method": "tools/call",
            "params": {
                "name": "myrlet_cancel_task",
                "arguments": {
                    "task_id": TASK_ID,
                    "reason": "must not write",
                    "idempotency_key": "withdrawn-31"
                }
            }
        }
    ]))
    .await;
    mcp.notify_with_params(
        "notifications/cancelled",
        json!({ "requestId": 31, "reason": "withdraw queued call" }),
    )
    .await;

    let response = mcp.recv().await;
    let batch = response
        .as_array()
        .expect("cancelled batch call must keep one aggregate array response");
    assert_eq!(batch.len(), 2, "{batch:?}");
    let watcher = batch
        .iter()
        .find(|entry| entry["id"] == 30)
        .expect("id 30 response");
    assert!(
        watcher["result"]["content"][0]["text"].is_string(),
        "{watcher}"
    );
    let cancelled = batch
        .iter()
        .find(|entry| entry["id"] == 31)
        .expect("id 31 response");
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");
    assert!(
        non_event_requests(&hub)
            .iter()
            .all(|request| !request.path.ends_with("/cancel")),
        "the withdrawn cancel_task must perform zero Hub writes: {:?}",
        non_event_requests(&hub)
    );

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_batch_cancellation_cancels_an_active_standalone_watch() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;

    mcp.send(&json!({
        "jsonrpc": "2.0",
        "id": 40,
        "method": "tools/call",
        "params": {
            "name": "myrlet_watch_attention",
            "arguments": { "timeout_seconds": 5 }
        }
    }))
    .await;
    // The response to ping guarantees the watch request was admitted before the batch.
    let pong = mcp.request(json!(42), "ping", None).await;
    assert_eq!(pong["id"], 42);

    mcp.send(&json!([
        {
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": 40, "reason": "batch cancel" }
        },
        { "jsonrpc": "2.0", "id": 41, "method": "ping" }
    ]))
    .await;

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_cancel = false;
    let mut saw_batch = false;
    while !(saw_cancel && saw_batch) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let frame = tokio::time::timeout(remaining, mcp.recv())
            .await
            .expect("batch cancellation must not wait for the watch timeout");
        if let Some(batch) = frame.as_array() {
            assert_eq!(batch.len(), 1, "{batch:?}");
            assert_eq!(batch[0]["id"], 41, "{batch:?}");
            assert_eq!(batch[0]["result"], json!({}), "{batch:?}");
            saw_batch = true;
        } else {
            assert_eq!(frame["id"], 40, "{frame}");
            assert_eq!(frame["error"]["code"], -32800, "{frame}");
            saw_cancel = true;
        }
    }

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_bounds_pending_calls_inside_batches_without_blocking_cancel_or_ping() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let count = protocol::MCP_MAX_BATCH_ITEMS;
    let calls: Vec<_> = (0..count)
        .map(|id| {
            json!({
                "jsonrpc":"2.0", "id":id, "method":"tools/call",
                "params":{"name":"myrlet_watch_attention", "arguments":{"timeout_seconds":30}}
            })
        })
        .collect();
    mcp.send(&Value::Array(calls)).await;
    let rejected = mcp
        .call(
            json!("excess"),
            "myrlet_cancel_task",
            json!({"task_id":TASK_ID}),
        )
        .await;
    assert_eq!(rejected["id"], "excess");
    assert_eq!(rejected["error"]["code"], protocol::MCP_LIMIT_ERROR_CODE);
    assert_eq!(mcp.request(json!("ping"), "ping", None).await["id"], "ping");
    let cancels: Vec<_> = (0..count)
        .map(|id| {
            json!({
                "jsonrpc":"2.0", "method":"notifications/cancelled", "params":{"requestId":id}
            })
        })
        .collect();
    mcp.send(&Value::Array(cancels)).await;
    let batch = mcp.recv().await;
    assert_eq!(batch.as_array().unwrap().len(), count);
    for id in 0..count {
        assert_eq!(batch[id]["id"], id);
        assert_eq!(batch[id]["error"]["code"], -32800);
    }
    assert_tool_ok(&mcp.call(json!("free"), "myrlet_stats", json!({})).await);
    assert!(!hub.all().iter().any(|r| r.path.ends_with("/cancel")));
    assert!(mcp.finish().await.0.success());
}

#[tokio::test]
async fn mcp_rejects_oversized_batches_before_writing_or_expanding_tools() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let mut calls: Vec<_> = (0..protocol::MCP_MAX_BATCH_ITEMS)
        .map(|id| json!({"jsonrpc":"2.0", "id":id, "method":"tools/list"}))
        .collect();
    calls.push(json!({"jsonrpc":"2.0", "id":"write", "method":"tools/call",
        "params":{"name":"myrlet_cancel_task", "arguments":{"task_id":TASK_ID}}}));
    calls.push(json!({"jsonrpc":"2.0", "method":"notifications/initialized"}));
    mcp.send(&Value::Array(calls)).await;
    let batch = mcp.recv().await;
    let replies = batch.as_array().unwrap();
    assert_eq!(replies.len(), protocol::MCP_MAX_BATCH_ITEMS + 1);
    assert_eq!(replies.last().unwrap()["id"], "write");
    assert!(replies.iter().all(|r| r["error"]["code"] == -32600));
    assert!(hub.all().is_empty());
    assert!(mcp.finish().await.0.success());
}

#[tokio::test]
async fn mcp_cancellation_after_dispatch_preserves_the_single_write_receipt() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (sent, mut writes) = tokio::sync::mpsc::channel(2);
    let app = Router::new().route(
        "/v1/tasks/:id/cancel",
        post(move || {
            let sent = sent.clone();
            async move {
                let (release, wait) = tokio::sync::oneshot::channel();
                sent.send(release).await.unwrap();
                wait.await.unwrap();
                Json(json!({"id":TASK_ID,"status":"cancelled","ownerWorkerId":"0000000000000000"}))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut mcp = McpSession::start(&url).await;
    mcp.send(&json!({"jsonrpc":"2.0", "id":41, "method":"tools/call",
        "params":{"name":"myrlet_cancel_task", "arguments":{"task_id":TASK_ID,"reason":"stop", "idempotency_key":"committed-41"}}
    })).await;
    let release = tokio::time::timeout(Duration::from_secs(5), writes.recv())
        .await
        .unwrap()
        .unwrap();
    mcp.notify_with_params("notifications/cancelled", json!({"requestId":41}))
        .await;
    // A pong proves the server read the cancellation before the Hub sent its ACK.
    assert_eq!(mcp.request(json!(42), "ping", None).await["id"], 42);
    release.send(()).unwrap();
    let receipt = mcp.recv().await;
    assert_eq!(receipt["id"], 41);
    assert_eq!(assert_tool_ok(&receipt)["status"], "cancelled");
    assert!(mcp.finish().await.0.success()); // also checks for extra stdout frames
    assert!(writes.try_recv().is_err());
    server.abort();
}
