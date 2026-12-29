use super::*;

#[tokio::test]
async fn runtime_settings_update_mcp_mode_admin_token_and_allowlist_without_restart() {
    let idp = mock_idp().await;
    let mut config = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    config.allow_admin_token = true;
    let hub = start_mcp(config).await;
    let alice = token(&idp, "alice", None);
    let bob = token(&idp, "bob", None);

    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&alice),
        Some(rpc(1, "tools/list", None)),
    )
    .await;
    listed.assert_status(200);
    assert!(!tool_names(&listed.body).contains(&"myrlet_submit_task".to_owned()));

    // A runtime mode override applies to the very next request without a restart.
    let patched = hub
        .patch_admin("/v1/settings/runtime", Some(r#"{"mcpMode":"full"}"#))
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&alice),
        Some(rpc(2, "tools/list", None)),
    )
    .await;
    listed.assert_status(200);
    assert!(tool_names(&listed.body).contains(&"myrlet_submit_task".to_owned()));

    // Disabling the Admin bearer gate takes effect immediately.
    let patched = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpAllowAdminToken":false}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    let denied = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(3, "ping", None)),
    )
    .await;
    denied.assert_status(401);

    // Replacing the OAuth allowlist takes effect immediately for both old and new subjects.
    let patched = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpOAuthAllowedSubjects":["bob"]}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&alice),
            Some(rpc(4, "ping", None))
        )
        .await
        .status,
        401
    );
    assert_eq!(
        send(&hub, "POST", "/mcp", Some(&bob), Some(rpc(5, "ping", None)))
            .await
            .status,
        200
    );

    // Fail-closed: OAuth is configured, so clearing both allowlists is refused and the
    // current allowlist stays in force.
    let rejected = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpOAuthAllowedSubjects":[],"mcpOAuthAllowedEmails":[]}"#),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert_eq!(
        send(&hub, "POST", "/mcp", Some(&bob), Some(rpc(6, "ping", None)))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn runtime_settings_change_closes_mcp_sse_streams_that_lose_authority() {
    let idp = mock_idp().await;
    let mut config = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    config.allow_admin_token = true;
    let hub = start_mcp(config).await;
    let alice = token(&idp, "alice", None);

    let mut admin_stream = open_mcp_sse(&hub, ADMIN).await;
    let mut oauth_stream = open_mcp_sse(&hub, &alice).await;
    let (worker_id, _credential) = hub.pair().await;
    let frame = admin_stream
        .next(Duration::from_secs(5))
        .await
        .expect("admin stream live frame")
        .expect("admin stream stays open");
    assert_eq!(frame["params"]["data"]["data"]["worker_id"], worker_id);
    let frame = oauth_stream
        .next(Duration::from_secs(5))
        .await
        .expect("oauth stream live frame")
        .expect("oauth stream stays open");
    assert_eq!(frame["params"]["data"]["data"]["worker_id"], worker_id);

    // Removing the OAuth subject and disabling the Admin bearer are both authority changes
    // published on the shared settings invalidation; each affected stream closes promptly.
    let patched = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpAllowAdminToken":false,"mcpOAuthAllowedSubjects":["bob"]}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    let admin_frames = common::collect_until_end(&mut admin_stream, Duration::from_secs(5)).await;
    assert!(admin_frames.is_empty(), "{admin_frames:?}");
    let oauth_frames = common::collect_until_end(&mut oauth_stream, Duration::from_secs(5)).await;
    assert!(oauth_frames.is_empty(), "{oauth_frames:?}");
}
