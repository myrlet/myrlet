use super::*;

fn tool_text(body: &Value) -> Value {
    assert!(body.get("error").is_none(), "{body}");
    assert!(body["result"].get("isError").is_none(), "{body}");
    serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn create_web_cookie(hub: &Hub) -> String {
    let (reply, events) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::WebTokenCreate,
            protocol::now_ms(),
        )
        .await
        .unwrap();
    hub.state().publish_events(events);
    let token = reply.web_admin_token.expect("the created Web token");
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .post(format!("{}/v1/auth/web/login", hub.base))
        .header("Origin", &hub.base)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("password={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 303);
    let prefix = format!("{}=", protocol::WEB_ADMIN_COOKIE);
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with(&prefix))
        .map(|value| value.split(';').next().unwrap().to_owned())
        .expect("the Web Admin cookie")
}

#[tokio::test]
async fn disabled_mcp_has_no_http_surface() {
    let hub = start().await;
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        404
    );
    assert_eq!(send(&hub, "GET", "/mcp", None, None).await.status, 404);
    assert_eq!(send(&hub, "DELETE", "/mcp", None, None).await.status, 404);
    assert_eq!(
        send(
            &hub,
            "GET",
            "/.well-known/oauth-protected-resource",
            None,
            None
        )
        .await
        .status,
        404
    );
}

#[tokio::test]
async fn protected_resource_metadata_and_401_challenge() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(&idp.base, None, vec!["alice"], vec![])).await;
    let metadata = send(
        &hub,
        "GET",
        "/.well-known/oauth-protected-resource",
        None,
        None,
    )
    .await;
    metadata.assert_status(200);
    assert_eq!(
        metadata.body,
        json!({
            "resource": "https://hub.example.test",
            "authorization_servers": [idp.base],
            "bearer_methods_supported": ["header"],
        })
    );

    let missing = send(&hub, "POST", "/mcp", None, Some(rpc(1, "ping", None))).await;
    assert_eq!(missing.status, 401);
    let challenge = missing
        .headers
        .get("www-authenticate")
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        challenge,
        "Bearer resource_metadata=\"https://hub.example.test/.well-known/oauth-protected-resource\""
    );

    let invalid = send(
        &hub,
        "POST",
        "/mcp",
        Some("not-a-jwt"),
        Some(rpc(1, "ping", None)),
    )
    .await;
    assert_eq!(invalid.status, 401);
    assert!(invalid.headers.contains_key("www-authenticate"));

    let get_missing = send(&hub, "GET", "/mcp", None, None).await;
    assert_eq!(get_missing.status, 401);
    assert!(get_missing.headers.contains_key("www-authenticate"));
    let get_invalid = send(&hub, "GET", "/mcp", Some("not-a-jwt"), None).await;
    assert_eq!(get_invalid.status, 401);
    assert!(get_invalid.headers.contains_key("www-authenticate"));
    let delete = send(&hub, "DELETE", "/mcp", None, None).await;
    assert_eq!(delete.status, 405);
    assert_eq!(delete.headers.get("allow").unwrap(), "GET, POST");
}

#[tokio::test]
async fn admin_bearer_is_opt_in_only() {
    let idp = mock_idp().await;
    let mut denied = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    denied.allow_admin_token = false;
    let hub = start_mcp(denied).await;
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        401
    );

    let denied_stream = reqwest::Client::new()
        .get(format!("{}/mcp", hub.base))
        .bearer_auth(ADMIN)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(denied_stream.status().as_u16(), 401);
    assert!(denied_stream.headers().contains_key("www-authenticate"));

    let allowed = McpConfig {
        enabled: true,
        mode: McpMode::ReadOnly,
        allow_admin_token: true,
        oauth: None,
    };
    let hub = start_mcp(allowed).await;
    let reply = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(1, "ping", None)),
    )
    .await;
    reply.assert_status(200);
    assert_eq!(reply.body["result"], json!({}));
}

#[tokio::test]
async fn scoped_api_credentials_enforce_tier_in_remote_mcp() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let readonly = issue_credential(&hub, ApiCredentialTier::Readonly)
        .await
        .credential;
    let owner = issue_credential(&hub, ApiCredentialTier::Owner)
        .await
        .credential;

    // Readonly sees only read-only tools even when mcp.mode is full.
    let listed = post_rpc(&hub, &readonly, 1, "tools/list", None).await;
    listed.assert_status(200);
    let names = tool_names(&listed.body);
    assert!(names.contains(&"myrlet_list_tasks".to_owned()));
    assert!(!names.contains(&"myrlet_submit_task".to_owned()));
    assert!(!names.contains(&"myrlet_append_task".to_owned()));

    for (id, name, arguments) in [
        (2, "myrlet_submit_task", json!({"title":"T","prompt":"p"})),
        (
            3,
            "myrlet_append_task",
            json!({"task_id":"0000000000000000","message":"x"}),
        ),
    ] {
        let denied = post_rpc(
            &hub,
            &readonly,
            id,
            "tools/call",
            Some(json!({"name": name, "arguments": arguments})),
        )
        .await;
        denied.assert_status(200);
        assert!(denied.body.get("error").is_some(), "{}", denied.body);
    }

    // Readonly cannot create events subscriptions; owner may pass the principal check.
    let denied_events = post_rpc(&hub, &readonly, 4, "events/subscribe", None).await;
    denied_events.assert_status(200);
    assert!(
        denied_events.body.get("error").is_some(),
        "{}",
        denied_events.body
    );
    assert_eq!(
        denied_events.body["error"]["message"],
        "MCP Events are not available to this principal"
    );

    // Owner keeps the full catalog and normal light/full actions.
    let owner_list = post_rpc(&hub, &owner, 5, "tools/list", None).await;
    owner_list.assert_status(200);
    let owner_names = tool_names(&owner_list.body);
    assert!(owner_names.contains(&"myrlet_submit_task".to_owned()));
    assert!(owner_names.contains(&"myrlet_append_task".to_owned()));
}

#[tokio::test]
async fn remote_mcp_rejects_web_cookie_and_malformed_authorization() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let cookie = create_web_cookie(&hub).await;
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        200,
        "the browser session authenticates ordinary Admin API routes"
    );

    // Without a same-origin Origin the cookie-write guard refuses it; with a matching
    // Origin it reaches MCP authentication, which never accepts the Web cookie.
    let without_origin = reqwest::Client::new()
        .post(format!("{}/mcp", hub.base))
        .header("Cookie", &cookie)
        .json(&rpc(1, "ping", None))
        .send()
        .await
        .unwrap();
    let without_origin_status = without_origin.status().as_u16();
    let without_origin_body: Value = without_origin.json().await.unwrap_or(Value::Null);
    assert_eq!(without_origin_status, 403, "{without_origin_body}");
    assert_eq!(without_origin_body["error"], "Forbidden");

    let response = reqwest::Client::new()
        .post(format!("{}/mcp", hub.base))
        .header("Cookie", &cookie)
        .header("Origin", &hub.base)
        .json(&rpc(1, "ping", None))
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    let challenge = response
        .headers()
        .get("www-authenticate")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body: Value = response.json().await.unwrap_or(Value::Null);
    assert_eq!(status, 401, "{body}");
    assert_eq!(challenge.as_deref(), Some("Bearer"));
    assert_eq!(body["error"], "Unauthorized");

    for value in ["Basic abc", "Bearer", "Bearer ", "Bearer two words"] {
        let reply = reqwest::Client::new()
            .post(format!("{}/mcp", hub.base))
            .header("Authorization", value)
            .json(&rpc(2, "ping", None))
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status().as_u16(), 401, "{value}");
        assert!(
            reply.headers().contains_key("www-authenticate"),
            "{value} must carry the discovery challenge"
        );
    }

    assert_eq!(post_rpc(&hub, ADMIN, 3, "ping", None).await.status, 200);
}

#[tokio::test]
async fn worker_mcp_rejects_revoked_credential_and_pending_worker_claim() {
    let hub = start_mcp(McpConfig {
        enabled: true,
        mode: McpMode::Full,
        allow_admin_token: false,
        oauth: None,
    })
    .await;
    let (worker_id, credential) = hub.pair().await;
    let task_id = queued_task(&hub, "pending-mcp", "Pending MCP").await;

    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(1, "tools/list", None)),
    )
    .await;
    listed.assert_status(200);

    let claim = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_claim_task", "arguments": {}})),
        )),
    )
    .await;
    claim.assert_status(200);
    assert_eq!(claim.body["result"]["isError"], true, "{}", claim.body);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "queued");

    hub.approve(&worker_id).await;
    assert_eq!(
        hub.post_admin(&format!("/v1/workers/{worker_id}/revoke"), None, None)
            .await
            .0,
        204
    );
    let revoked = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(3, "tools/list", None)),
    )
    .await;
    revoked.assert_status(401);
    assert!(revoked.headers.contains_key("www-authenticate"));
}

#[tokio::test]
async fn revoked_api_credentials_are_rejected_on_mcp_requests() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    for tier in [
        ApiCredentialTier::Admin,
        ApiCredentialTier::Owner,
        ApiCredentialTier::Readonly,
    ] {
        let issued = issue_credential(&hub, tier).await;
        assert_eq!(
            post_rpc(&hub, &issued.credential, 1, "ping", None)
                .await
                .status,
            200,
            "{tier:?} credential must work before revocation"
        );
        let revoked = hub
            .delete_admin(&format!("/v1/admin/credentials/{}", issued.credential_id))
            .await;
        assert_eq!(revoked.0, 204, "{}", revoked.1);
        let denied = post_rpc(&hub, &issued.credential, 2, "ping", None).await;
        denied.assert_status(401);
        assert!(
            denied.headers.contains_key("www-authenticate"),
            "{tier:?} rejection must keep the MCP challenge"
        );
    }
    assert_eq!(post_rpc(&hub, ADMIN, 3, "ping", None).await.status, 200);
}

#[tokio::test]
async fn admin_bearer_mcp_idempotency_uses_the_credential_id() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let other = issue_credential(&hub, ApiCredentialTier::Admin)
        .await
        .credential;
    let params = json!({
        "name": "myrlet_submit_task",
        "arguments": {
            "title": "scoped",
            "prompt": "p",
            "idempotency_key": "mcp-key"
        }
    });
    let first = post_rpc(&hub, ADMIN, 1, "tools/call", Some(params.clone())).await;
    first.assert_status(200);
    let first_task = tool_text(&first.body);
    let replay = post_rpc(&hub, ADMIN, 2, "tools/call", Some(params.clone())).await;
    let replay_task = tool_text(&replay.body);
    assert_eq!(replay_task["id"], first_task["id"]);
    let second = post_rpc(&hub, &other, 3, "tools/call", Some(params)).await;
    let second_task = tool_text(&second.body);
    assert_ne!(second_task["id"], first_task["id"]);
}
