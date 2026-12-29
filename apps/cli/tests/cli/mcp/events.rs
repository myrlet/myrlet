use super::*;

fn high_signal_frame(name: &str, event_id: &str, seq: u64, epoch: &str) -> Value {
    let data = match name {
        "task.failed" => json!({
            "space_id": "general",
            "task_id": TASK_ID,
            "failed_at": "2026-12-21T08:55:50Z",
            "failure_category": "terminated"
        }),
        "task.finished" => json!({
            "space_id": "general",
            "task_id": TASK_ID,
            "finished_at": "2026-12-21T08:55:50Z"
        }),
        "inbox.attention_required" => json!({
            "message_id": MESSAGE_ID,
            "space_id": "general",
            "task_id": TASK_ID,
            "attention_kind": "decision_request"
        }),
        "chat.owner_mentioned" => json!({
            "message_id": MESSAGE_ID,
            "space_id": "general",
            "task_id": TASK_ID,
            "mentions": ["owner"]
        }),
        "worker.pending_approval" | "worker.offline" => json!({
            "worker_id": "0000000000000000"
        }),
        other => panic!("unexpected event {other}"),
    };
    json!({
        "kind": name,
        "createdAtMs": 1_797_843_350_303_i64,
        "payload": {
            "eventId": event_id,
            "name": name,
            "timestamp": "2026-12-21T08:55:50Z",
            "data": data,
            "cursor": null
        },
        "eventSeq": seq,
        "epochId": epoch
    })
}

#[tokio::test]
async fn mcp_emits_live_notification_messages_while_tool_calls_are_active() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    *hub.event_delay_ms.lock().unwrap() = Some(200);
    *hub.event_frames.lock().unwrap() = Some(vec![
        high_signal_frame("task.failed", "evt_failed_1", 1, "epoch-live"),
        high_signal_frame("task.finished", "evt_finished_2", 2, "epoch-live"),
        json!({
            "kind": "resyncRequired",
            "createdAtMs": 1_797_843_350_400_i64,
            "payload": {
                "resyncRequired": true,
                "reason": "evicted",
                "requestedAfterEvent": 0,
                "currentEventSeq": 3
            },
            "eventSeq": 3,
            "epochId": "epoch-live"
        }),
    ]);
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;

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
    mcp.send(&json!({ "jsonrpc": "2.0", "id": 31, "method": "ping" }))
        .await;

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut notifications = Vec::new();
    let mut pong = None;
    while notifications.len() < 3 || pong.is_none() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let frame = tokio::time::timeout(remaining, mcp.recv())
            .await
            .expect("live notifications must arrive while the watch is still running");
        if frame["method"] == "notifications/message" {
            notifications.push(frame);
        } else {
            assert_eq!(frame["id"], 31, "{frame}");
            assert_eq!(frame["result"], json!({}), "{frame}");
            pong = Some(frame);
        }
    }
    let failed = &notifications[0];
    assert_eq!(failed["jsonrpc"], "2.0");
    assert_eq!(failed["method"], "notifications/message");
    assert_eq!(failed["params"]["level"], "info");
    assert_eq!(failed["params"]["logger"], "myrlet");
    assert_eq!(failed["params"]["data"]["eventId"], "evt_failed_1");
    assert_eq!(failed["params"]["data"]["name"], "task.failed");
    assert_eq!(
        failed["params"]["data"]["timestamp"],
        "2026-12-21T08:55:50Z"
    );
    assert_eq!(failed["params"]["data"]["data"]["task_id"], TASK_ID);
    assert!(failed["params"]["data"].get("resyncRequired").is_none());

    let finished = &notifications[1];
    assert_eq!(finished["params"]["data"]["name"], "task.finished");
    assert_eq!(finished["params"]["data"]["eventId"], "evt_finished_2");

    let resync = &notifications[2];
    assert_eq!(resync["params"]["data"]["name"], "resyncRequired");
    assert_eq!(resync["params"]["data"]["resyncRequired"], true);
    assert_eq!(resync["params"]["data"]["data"]["reason"], "evicted");

    mcp.notify_with_params(
        "notifications/cancelled",
        json!({ "requestId": 30, "reason": "test finished" }),
    )
    .await;
    let cancelled = tokio::time::timeout(Duration::from_secs(2), mcp.recv())
        .await
        .expect("watch must still be cancellable");
    assert_eq!(cancelled["id"], 30, "{cancelled}");
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_event_feed_reconnects_with_observed_after_event_and_epoch() {
    let hub = Hub::default();
    *hub.event_frames.lock().unwrap() = Some(vec![high_signal_frame(
        "task.failed",
        "evt_resume_7",
        7,
        "epoch-resume",
    )]);
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;

    let notification = mcp.recv().await;
    assert_eq!(notification["method"], "notifications/message");
    assert_eq!(notification["params"]["data"]["eventId"], "evt_resume_7");

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let paths: Vec<String> = hub
            .all()
            .into_iter()
            .filter(|request| request.path.starts_with("/v1/events"))
            .map(|request| request.path)
            .collect();
        if paths
            .iter()
            .any(|path| path.contains("after_event=7") && path.contains("epoch=epoch-resume"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "event feed must reconnect with the observed cursor: {paths:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_degrades_silently_for_worker_credentials_and_unavailable_streams() {
    // A Worker-tier credential receives 403 from /v1/events; tools must keep working and no
    // notification or error may leak to stdout/stderr.
    let hub = Hub::default();
    *hub.event_frames.lock().unwrap() = Some(vec![high_signal_frame(
        "inbox.attention_required",
        "evt_forbidden_1",
        1,
        "epoch-forbidden",
    )]);
    *hub.event_status.lock().unwrap() = Some(403);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let mut mcp = McpSession::worker(&url, home.path()).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let pong = mcp.request(json!(2), "ping", None).await;
    assert_eq!(pong["id"], 2);
    assert_eq!(pong["result"], json!({}));
    let page = assert_tool_ok(&mcp.call(json!(3), "myrlet_list_tasks", json!({})).await);
    assert!(page["tasks"].is_array(), "{page}");
    let event_request = hub
        .all()
        .into_iter()
        .find(|request| request.path == "/v1/events")
        .expect("the session attempted its global-read event subscription");
    assert_eq!(
        event_request.authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");

    // An Admin credential whose event stream answers 401 also degrades to tool-only mode.
    let hub = Hub::default();
    *hub.event_frames.lock().unwrap() = Some(vec![high_signal_frame(
        "task.finished",
        "evt_unauthorized_1",
        1,
        "epoch-unauthorized",
    )]);
    *hub.event_status.lock().unwrap() = Some(401);
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::initialized(&url).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let pong = mcp.request(json!(4), "ping", None).await;
    assert_eq!(pong["id"], 4);
    assert_eq!(pong["result"], json!({}));
    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
}
