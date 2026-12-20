#![allow(unused_imports)]

use crate::common::{self, *};
use hub::McpConfig;
use protocol::McpMode;

fn mcp_config(mode: McpMode) -> McpConfig {
    McpConfig {
        enabled: true,
        mode,
        allow_admin_token: true,
        oauth: None,
    }
}

async fn start_mcp(mode: McpMode) -> Hub {
    start_with_config(move |config| config.mcp = mcp_config(mode)).await
}

async fn rpc(
    hub: &Hub,
    bearer: &str,
    id: u64,
    method: &str,
    params: Option<Value>,
) -> (u16, Value) {
    let mut body = json!({"jsonrpc": "2.0", "id": id, "method": method});
    if let Some(params) = params {
        body["params"] = params;
    }
    hub.request("POST", "/mcp", Some(bearer), None, Some(&body.to_string()))
        .await
}

#[tokio::test]
async fn claim_next_claims_highest_priority_and_replays_the_active_slot() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;

    let low = hub
        .post_admin(
            "/v1/tasks",
            Some("low"),
            Some(r#"{"title":"Low","prompt":"p","priority":"low"}"#),
        )
        .await;
    assert_eq!(low.0, 201, "{}", low.1);
    let low_id = low.1["task"]["id"].as_str().unwrap().to_string();
    let high = hub
        .post_admin(
            "/v1/tasks",
            Some("high"),
            Some(r#"{"title":"High","prompt":"p","priority":"high"}"#),
        )
        .await;
    assert_eq!(high.0, 201, "{}", high.1);
    let high_id = high.1["task"]["id"].as_str().unwrap().to_string();

    // Direct pull-Worker HTTP mode: Worker credential, no connection token, no WSS session.
    let claimed = hub
        .request(
            "POST",
            "/v1/worker/claim-next",
            Some(&credential),
            None,
            Some(r#"{"capabilities":["shell"]}"#),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    assert_eq!(claimed.1["taskId"], high_id);
    assert_eq!(claimed.1["slotId"], "slot-1");
    assert!(claimed.1["context"]["spaceId"].is_string());
    assert_eq!(claimed.1["task"]["title"], "High");

    let shown = hub.get_admin(&format!("/v1/tasks/{high_id}")).await;
    assert_eq!(shown.1["task"]["status"], "starting");

    // A lost claim-next acknowledgement replays the active claim on the same Slot.
    let replay = hub
        .request(
            "POST",
            "/v1/worker/claim-next",
            Some(&credential),
            None,
            Some("{}"),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["taskId"], high_id);

    // A second Slot can claim the next eligible Task.
    let second = hub
        .request(
            "POST",
            "/v1/worker/claim-next",
            Some(&credential),
            None,
            Some(r#"{"slotId":"slot-2","capabilities":["shell"]}"#),
        )
        .await;
    assert_eq!(second.0, 200, "{}", second.1);
    assert_eq!(second.1["taskId"], low_id);

    // No eligible Task left on a third Slot.
    let empty = hub
        .request(
            "POST",
            "/v1/worker/claim-next",
            Some(&credential),
            None,
            Some(r#"{"slotId":"slot-3"}"#),
        )
        .await;
    assert_eq!(empty.0, 200, "{}", empty.1);
    assert_eq!(empty.1, json!({"claimed": null}));
}

#[tokio::test]
async fn claim_with_omitted_task_id_is_next_and_explicit_claim_stays_compatible() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let task_id = queued_task(&hub, "direct", "Direct claim").await;

    // Omitting taskId on /v1/worker/claim takes the claim-next path.
    let next = hub
        .request(
            "POST",
            "/v1/worker/claim",
            Some(&credential),
            None,
            Some(r#"{"slotId":"slot-1","capabilities":["shell"]}"#),
        )
        .await;
    assert_eq!(next.0, 200, "{}", next.1);
    assert_eq!(next.1["taskId"], task_id);

    // The explicit legacy claim still works for a WSS-enrolled Worker.
    let (worker2, credential2, _socket, connection) = hub.enrolled().await;
    let task2 = queued_task(&hub, "direct-2", "Second").await;
    let explicit = hub
        .post_worker(
            "/v1/worker/claim",
            &credential2,
            &connection,
            &json!({"taskId": task2, "slotId": "slot-1"}).to_string(),
        )
        .await;
    assert_eq!(explicit.0, 200, "{}", explicit.1);
    assert_eq!(explicit.1["taskId"], task2);
    let _ = worker2;
}

#[tokio::test]
async fn direct_worker_http_lifecycle_completes_without_a_connection_token() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let task_id = queued_task(&hub, "pull-hub", "Pull lifecycle").await;

    let claimed = hub
        .request(
            "POST",
            "/v1/worker/claim",
            Some(&credential),
            None,
            Some(&json!({"taskId": task_id, "slotId": "slot-1"}).to_string()),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    assert_eq!(claimed.1["taskId"], task_id);

    let begin = json!({
        "seq": 1,
        "observedAtMs": 100,
        "event": {"kind": "begin", "roundNumber": 1}
    });
    let begun = hub
        .request(
            "POST",
            &format!("/v1/worker/tasks/{task_id}/lifecycle"),
            Some(&credential),
            None,
            Some(&begin.to_string()),
        )
        .await;
    assert_eq!(begun.0, 200, "{}", begun.1);
    assert_eq!(begun.1["duplicate"], false);

    let progress = json!({
        "observedAtMs": 200,
        "roundNumber": 1,
        "progress": [{"index": 1, "title": "Work", "status": "done", "estimateMin": 5}]
    });
    let reported = hub
        .request(
            "POST",
            &format!("/v1/worker/tasks/{task_id}/progress"),
            Some(&credential),
            None,
            Some(&progress.to_string()),
        )
        .await;
    assert_eq!(reported.0, 200, "{}", reported.1);

    let result = hub
        .request(
            "POST",
            &format!("/v1/worker/tasks/{task_id}/result"),
            Some(&credential),
            None,
            Some(&json!({"observedAtMs": 300, "text": "# Pulled result"}).to_string()),
        )
        .await;
    assert_eq!(result.0, 200, "{}", result.1);

    let link = hub
        .request(
            "PUT",
            &format!(
                "/v1/worker/tasks/{task_id}/deliverable/links/lnk_0123456789abcdef0123456789abcdef"
            ),
            Some(&credential),
            None,
            Some(&json!({"url": "https://example.test/pr/1", "title": "PR"}).to_string()),
        )
        .await;
    assert_eq!(link.0, 200, "{}", link.1);

    for (seq, event) in [
        (
            2,
            json!({"kind": "settle", "roundNumber": 1, "reason": "idle"}),
        ),
        (3, json!({"kind": "finish"})),
    ] {
        let report = json!({"seq": seq, "observedAtMs": 400 + seq, "event": event});
        let reply = hub
            .request(
                "POST",
                &format!("/v1/worker/tasks/{task_id}/lifecycle"),
                Some(&credential),
                None,
                Some(&report.to_string()),
            )
            .await;
        assert_eq!(reply.0, 200, "{}", reply.1);
    }

    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "finished");
    assert_eq!(
        shown.1["task"]["deliverable"]["result"]["markdown"],
        "# Pulled result"
    );
    assert_eq!(
        shown.1["task"]["deliverable"]["links"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn worker_mcp_tools_complete_a_lifecycle_and_respect_credential_boundaries() {
    let hub = start_mcp(McpMode::Full).await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let task_id = queued_task(&hub, "pull-mcp", "Pull MCP").await;

    let (status, listed) = rpc(&hub, &credential, 1, "tools/list", None).await;
    assert_eq!(status, 200);
    let names: Vec<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        vec![
            "myrlet_claim_task",
            "myrlet_report_progress",
            "myrlet_report_result",
            "myrlet_register_link",
            "myrlet_settle_task",
        ]
    );

    // A Worker credential cannot invoke the Admin/OAuth catalog.
    let forbidden = rpc(
        &hub,
        &credential,
        2,
        "tools/call",
        Some(json!({"name": "myrlet_list_tasks", "arguments": {}})),
    )
    .await;
    assert_eq!(forbidden.1["error"]["code"], -32602);

    let claim = rpc(
        &hub,
        &credential,
        3,
        "tools/call",
        Some(json!({"name": "myrlet_claim_task", "arguments": {"capabilities": ["shell"]}})),
    )
    .await;
    assert_eq!(claim.0, 200, "{}", claim.1);
    let text = claim.1["result"]["content"][0]["text"].as_str().unwrap();
    let claimed: Value = serde_json::from_str(text).unwrap();
    assert_eq!(claimed["taskId"], task_id);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "running", "claim opens Round 1");

    let progress = rpc(
        &hub,
        &credential,
        4,
        "tools/call",
        Some(json!({
            "name": "myrlet_report_progress",
            "arguments": {
                "task_id": task_id,
                "progress": [{"index": 1, "title": "Step", "status": "done", "estimateMin": 2}]
            }
        })),
    )
    .await;
    assert_eq!(progress.0, 200, "{}", progress.1);
    assert!(
        progress.1["result"].get("isError").is_none(),
        "{}",
        progress.1
    );

    let result = rpc(
        &hub,
        &credential,
        5,
        "tools/call",
        Some(json!({
            "name": "myrlet_report_result",
            "arguments": {"task_id": task_id, "text": "# MCP Result"}
        })),
    )
    .await;
    assert!(result.1["result"].get("isError").is_none(), "{}", result.1);

    let link = rpc(
        &hub,
        &credential,
        6,
        "tools/call",
        Some(json!({
            "name": "myrlet_register_link",
            "arguments": {"task_id": task_id, "url": "https://example.test/pr/2", "title": "PR 2"}
        })),
    )
    .await;
    assert!(link.1["result"].get("isError").is_none(), "{}", link.1);

    let settled = rpc(
        &hub,
        &credential,
        7,
        "tools/call",
        Some(json!({
            "name": "myrlet_settle_task",
            "arguments": {"task_id": task_id, "outcome": "finished"}
        })),
    )
    .await;
    assert_eq!(settled.0, 200, "{}", settled.1);
    assert!(
        settled.1["result"].get("isError").is_none(),
        "{}",
        settled.1
    );

    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "finished");
    assert_eq!(
        shown.1["task"]["deliverable"]["result"]["markdown"],
        "# MCP Result"
    );

    // Admin/OAuth callers see the Admin catalog, never Worker-execution tools.
    let admin_listed = rpc(&hub, ADMIN, 8, "tools/list", None).await;
    let admin_names: Vec<_> = admin_listed.1["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(admin_names.contains(&"myrlet_list_tasks".to_owned()));
    assert!(!admin_names.iter().any(|name| name == "myrlet_claim_task"));
    let admin_claim = rpc(
        &hub,
        ADMIN,
        9,
        "tools/call",
        Some(json!({"name": "myrlet_claim_task", "arguments": {}})),
    )
    .await;
    assert_eq!(admin_claim.1["error"]["code"], -32602);
}

#[tokio::test]
async fn worker_mcp_tools_are_hidden_in_read_only_mode() {
    let hub = start_mcp(McpMode::ReadOnly).await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let listed = rpc(&hub, &credential, 1, "tools/list", None).await;
    assert_eq!(listed.0, 200);
    assert_eq!(listed.1["result"]["tools"], json!([]));
    let claim = rpc(
        &hub,
        &credential,
        2,
        "tools/call",
        Some(json!({"name": "myrlet_claim_task", "arguments": {}})),
    )
    .await;
    assert_eq!(claim.1["error"]["code"], -32602);
}

#[tokio::test]
async fn worker_mcp_tools_reject_a_live_wss_connected_worker() {
    let hub = start_mcp(McpMode::Full).await;
    let (worker_id, credential, _socket, _connection) = hub.enrolled().await;
    let task_id = queued_task(&hub, "live-mcp", "Live WSS MCP").await;

    let listed = rpc(&hub, &credential, 1, "tools/list", None).await;
    assert_eq!(listed.0, 409, "{}", listed.1);
    assert_eq!(listed.1["error"], "StaleWrite");

    let claim = rpc(
        &hub,
        &credential,
        2,
        "tools/call",
        Some(json!({"name": "myrlet_claim_task", "arguments": {}})),
    )
    .await;
    assert_eq!(claim.0, 409, "{}", claim.1);
    assert_eq!(claim.1["error"], "StaleWrite");
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "queued", "{}", shown.1);
    let _ = worker_id;
}

fn mcp_tool_text(reply: &Value) -> Value {
    assert_eq!(reply["result"]["isError"], Value::Null, "{reply}");
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .expect("tool result text");
    serde_json::from_str(text).expect("tool result JSON")
}

#[tokio::test]
async fn worker_mcp_claim_and_settle_retries_are_idempotent() {
    let hub = start_mcp(McpMode::Full).await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;

    for (key, title, outcome) in [
        ("idle-retry", "Idle retry", "idle"),
        ("finished-retry", "Finished retry", "finished"),
        ("failed-retry", "Failed retry", "failed"),
    ] {
        let task_id = queued_task(&hub, key, title).await;
        let claim_args = json!({
            "task_id": task_id,
            "slot_id": "slot-1",
            "capabilities": ["shell"],
        });
        let claimed = rpc(
            &hub,
            &credential,
            1,
            "tools/call",
            Some(json!({"name": "myrlet_claim_task", "arguments": claim_args.clone()})),
        )
        .await;
        let claimed_text = mcp_tool_text(&claimed.1);
        assert_eq!(claimed_text["taskId"], task_id);

        // A lost claim acknowledgement is recovered without a duplicate Begin/StaleWrite.
        let replayed_claim = rpc(
            &hub,
            &credential,
            2,
            "tools/call",
            Some(json!({"name": "myrlet_claim_task", "arguments": claim_args})),
        )
        .await;
        assert_eq!(replayed_claim.0, 200, "{}", replayed_claim.1);
        let replayed_text = mcp_tool_text(&replayed_claim.1);
        assert_eq!(replayed_text["taskId"], task_id);

        let settle_args = json!({"task_id": task_id, "outcome": outcome});
        let settled = rpc(
            &hub,
            &credential,
            3,
            "tools/call",
            Some(json!({"name": "myrlet_settle_task", "arguments": settle_args.clone()})),
        )
        .await;
        assert_eq!(settled.0, 200, "{}", settled.1);
        let first = mcp_tool_text(&settled.1);
        assert_eq!(first["outcome"], outcome);

        let retried = rpc(
            &hub,
            &credential,
            4,
            "tools/call",
            Some(json!({"name": "myrlet_settle_task", "arguments": settle_args})),
        )
        .await;
        assert_eq!(retried.0, 200, "{}", retried.1);
        let retried_text = mcp_tool_text(&retried.1);
        assert_eq!(retried_text["outcome"], outcome);
        let receipts = retried_text["receipts"].as_array().unwrap();
        assert!(!receipts.is_empty());
        assert!(
            receipts.iter().all(|receipt| receipt["duplicate"] == true),
            "settle retry returns duplicate receipts: {retried_text}"
        );
        let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
        let expected = match outcome {
            "idle" => "closing",
            "finished" => "finished",
            "failed" => "failed",
            _ => unreachable!(),
        };
        assert_eq!(shown.1["task"]["status"], expected, "{}", shown.1);

        if outcome == "idle" {
            // Release the retained claim so the next Task can use Slot 1.
            let finish = rpc(
                &hub,
                &credential,
                5,
                "tools/call",
                Some(json!({
                    "name": "myrlet_settle_task",
                    "arguments": {"task_id": task_id, "outcome": "finished"}
                })),
            )
            .await;
            assert_eq!(finish.0, 200, "{}", finish.1);
            assert_eq!(mcp_tool_text(&finish.1)["outcome"], "finished");
        }
    }
}

#[tokio::test]
async fn a_rotated_credential_cannot_commit_an_in_flight_direct_worker_write() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let hub = start().await;
    let (worker_id, old_credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let task_id = queued_task(&hub, "rotate-in-flight", "Rotate in flight").await;
    let claim = json!({"taskId": task_id, "slotId": "slot-1"}).to_string();
    let claimed = hub
        .request(
            "POST",
            "/v1/worker/claim",
            Some(&old_credential),
            None,
            Some(&claim),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    let begin = json!({
        "seq": 1,
        "observedAtMs": 100,
        "event": {"kind": "begin", "roundNumber": 1}
    })
    .to_string();
    let begun = hub
        .request(
            "POST",
            &format!("/v1/worker/tasks/{task_id}/lifecycle"),
            Some(&old_credential),
            None,
            Some(&begin),
        )
        .await;
    assert_eq!(begun.0, 200, "{}", begun.1);

    // Open the progress request with the old credential, send headers, and hold the body.
    let progress = json!({
        "observedAtMs": 200,
        "roundNumber": 1,
        "progress": [{"index": 1, "title": "Held body", "status": "done", "estimateMin": 1}]
    })
    .to_string();
    let address = hub.base.strip_prefix("http://").unwrap().to_owned();
    let mut stream = tokio::net::TcpStream::connect(&address).await.unwrap();
    let headers = format!(
        "POST /v1/worker/tasks/{task_id}/progress HTTP/1.1\r\n\
         Host: {address}\r\n\
         Authorization: Bearer {old_credential}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        progress.len()
    );
    stream.write_all(headers.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;

    let rotated = hub
        .post_admin(&format!("/v1/workers/{worker_id}/rotate"), None, None)
        .await;
    assert_eq!(rotated.0, 200, "{}", rotated.1);

    stream.write_all(progress.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(
        response.starts_with("HTTP/1.1 401"),
        "rotated credential must be rejected: {response}"
    );
    let round = hub
        .store()
        .task_round(TaskId::new(&task_id).unwrap(), 1)
        .await
        .unwrap();
    assert!(
        round.progress.is_none(),
        "the delayed body must not commit progress after rotation"
    );
}

#[tokio::test]
async fn a_rotated_credential_cannot_use_an_in_flight_remote_mcp_request() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let hub = start_mcp(McpMode::Full).await;
    let (worker_id, old_credential) = hub.pair().await;
    hub.approve(&worker_id).await;

    // Authenticate the old Worker credential, then hold the JSON-RPC body until after
    // Admin rotation. The post-body credential recheck must still reject it with 401.
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let address = hub.base.strip_prefix("http://").unwrap().to_owned();
    let mut stream = tokio::net::TcpStream::connect(&address).await.unwrap();
    let headers = format!(
        "POST /mcp HTTP/1.1\r\n\
         Host: {address}\r\n\
         Authorization: Bearer {old_credential}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(headers.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;

    let rotated = hub
        .post_admin(&format!("/v1/workers/{worker_id}/rotate"), None, None)
        .await;
    assert_eq!(rotated.0, 200, "{}", rotated.1);

    stream.write_all(body.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(
        response.starts_with("HTTP/1.1 401"),
        "rotated credential must be rejected before MCP dispatch: {response}"
    );
    assert!(
        !response.contains("tools/list") && !response.contains("myrlet_claim_task"),
        "no Worker MCP tool catalog may be returned after rotation: {response}"
    );
}

#[tokio::test]
async fn a_repaired_pending_worker_cannot_use_a_claim_over_http_until_approved() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let task_id = queued_task(&hub, "repair-http", "Repair HTTP").await;
    let claimed = hub
        .request(
            "POST",
            "/v1/worker/claim",
            Some(&credential),
            None,
            Some(&json!({"taskId": task_id, "slotId": "slot-1"}).to_string()),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    let begin = json!({
        "seq": 1,
        "observedAtMs": 100,
        "event": {"kind": "begin", "roundNumber": 1}
    })
    .to_string();
    assert_eq!(
        hub.request(
            "POST",
            &format!("/v1/worker/tasks/{task_id}/lifecycle"),
            Some(&credential),
            None,
            Some(&begin),
        )
        .await
        .0,
        200
    );

    assert_eq!(
        hub.post_admin(&format!("/v1/workers/{worker_id}/revoke"), None, None)
            .await
            .0,
        204
    );
    let (repaired, new_credential) = hub.pair_as(Some(&worker_id)).await;
    assert_eq!(repaired, worker_id);

    let read = hub
        .request(
            "GET",
            &format!("/v1/tasks/{task_id}"),
            Some(&new_credential),
            None,
            None,
        )
        .await;
    assert_eq!(read.0, 404, "{}", read.1);
    let progress = json!({
        "observedAtMs": 200,
        "roundNumber": 1,
        "progress": [{"index": 1, "title": "Blocked", "status": "running", "estimateMin": 1}]
    })
    .to_string();
    let report = hub
        .request(
            "POST",
            &format!("/v1/worker/tasks/{task_id}/progress"),
            Some(&new_credential),
            None,
            Some(&progress),
        )
        .await;
    assert_eq!(report.0, 401, "{}", report.1);
    assert_eq!(report.1["error"], "Unauthorized");

    let settle = json!({
        "seq": 2,
        "observedAtMs": 300,
        "event": {"kind": "finish"}
    })
    .to_string();
    let finish = hub
        .request(
            "POST",
            &format!("/v1/worker/tasks/{task_id}/lifecycle"),
            Some(&new_credential),
            None,
            Some(&settle),
        )
        .await;
    assert_eq!(finish.0, 401, "{}", finish.1);

    hub.approve(&worker_id).await;
    let report_after = hub
        .request(
            "POST",
            &format!("/v1/worker/tasks/{task_id}/progress"),
            Some(&new_credential),
            None,
            Some(&progress),
        )
        .await;
    assert_eq!(report_after.0, 200, "{}", report_after.1);
}
