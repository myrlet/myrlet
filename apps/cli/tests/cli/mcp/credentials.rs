use super::*;

#[tokio::test]
async fn mcp_preserves_worker_credential_mode_without_admin_fallback() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = private_tempdir();
    let mut mcp = McpSession::worker(&url, home.path()).await;
    let response = mcp
        .call(json!(2), "myrlet_show_task", json!({ "task_id": TASK_ID }))
        .await;
    let error = assert_tool_error(&response);
    assert!(error.contains("MYRLET_CREDENTIAL_MODE=worker"), "{error}");
    assert!(
        non_event_requests(&hub).is_empty(),
        "worker mode must not fall back to the Admin token"
    );
    let (status, _stderr) = mcp.finish().await;
    assert!(status.success());
}

#[tokio::test]
async fn mcp_worker_mode_uses_the_worker_credential_for_successful_calls() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let mut mcp = McpSession::worker(&url, home.path()).await;

    let page = assert_tool_ok(&mcp.call(json!(2), "myrlet_list_tasks", json!({})).await);
    assert!(page["tasks"].is_array(), "{page}");
    let requests = non_event_requests(&hub);
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].path.starts_with("/v1/tasks"), "{requests:?}");
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer worker-bearer"),
        "worker mode must not fall back to the Admin token"
    );

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}
