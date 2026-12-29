use super::*;

#[tokio::test]
async fn list_and_subscribe_enforce_catalog_validation_and_principal_boundaries() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let worker = McpCaller::Worker {
        worker_id: WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        credential: "worker-secret".to_owned(),
    };
    let listed = call(&test.state, &test.admin, "events/list", Value::Null).await;
    let names: Vec<&str> = listed["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "inbox.attention_required",
            "chat.owner_mentioned",
            "task.failed",
            "task.finished",
            "worker.pending_approval",
            "worker.offline",
        ]
    );
    let oauth_listed = call(
        &test.state,
        &oauth_caller("sub:alice"),
        "events/list",
        Value::Null,
    )
    .await;
    assert_eq!(oauth_listed["result"]["events"], listed["result"]["events"]);
    let cursor = call(
        &test.state,
        &test.admin,
        "events/list",
        json!({ "cursor": "next" }),
    )
    .await;
    assert_eq!(cursor["error"]["code"], EVENT_ERROR_UNSUPPORTED);
    for method in ["events/list", "events/subscribe", "events/unsubscribe"] {
        let response = call(&test.state, &worker, method, Value::Null).await;
        assert_eq!(response["error"]["code"], EVENT_ERROR_FORBIDDEN, "{method}");
    }

    let secret = signing_secret(7);
    let valid = subscribe_params(
        "inbox.attention_required",
        json!({ "space_id": "general" }),
        mock.url(),
        &secret,
    );
    let mut with_cursor = valid.clone();
    with_cursor["cursor"] = json!("token");
    let mut with_max_age = valid.clone();
    with_max_age["maxAgeMs"] = json!(60_000);
    let invalid_secret = subscribe_params(
        "inbox.attention_required",
        json!({ "space_id": "general" }),
        mock.url(),
        "whsec_not-base64",
    );
    let short_secret = subscribe_params(
        "inbox.attention_required",
        json!({ "space_id": "general" }),
        mock.url(),
        &format!("whsec_{}", STANDARD.encode([1_u8; 8])),
    );
    let mut missing_secret = valid.clone();
    missing_secret["delivery"]
        .as_object_mut()
        .unwrap()
        .remove("secret");
    let mut bad_mode = valid.clone();
    bad_mode["delivery"]["mode"] = json!("sse");
    let mut negative_ttl = valid.clone();
    negative_ttl["ttlMs"] = json!(-1);
    let cases: Vec<(Value, i64)> = vec![
        (
            subscribe_params("not.an.event", json!({}), mock.url(), &secret),
            EVENT_ERROR_NOT_FOUND,
        ),
        (
            subscribe_params("inbox.attention_required", json!({}), mock.url(), &secret),
            -32602,
        ),
        (
            subscribe_params("chat.owner_mentioned", json!({}), mock.url(), &secret),
            -32602,
        ),
        (
            subscribe_params(
                "worker.pending_approval",
                json!({ "space_id": "general" }),
                mock.url(),
                &secret,
            ),
            -32602,
        ),
        (with_cursor, EVENT_ERROR_UNSUPPORTED),
        (with_max_age, EVENT_ERROR_UNSUPPORTED),
        (invalid_secret, -32602),
        (short_secret, -32602),
        (missing_secret, -32602),
        (bad_mode, -32602),
        (negative_ttl, -32602),
        (
            subscribe_params(
                "inbox.attention_required",
                json!({ "space_id": "missing-space" }),
                mock.url(),
                &secret,
            ),
            EVENT_ERROR_NOT_FOUND,
        ),
        (
            subscribe_params(
                "worker.pending_approval",
                json!({ "worker_id": ADMIN_WORKER_ID }),
                mock.url(),
                &secret,
            ),
            EVENT_ERROR_NOT_FOUND,
        ),
    ];
    for (params, code) in cases {
        let response = call(&test.state, &test.admin, "events/subscribe", params.clone()).await;
        assert_eq!(response["error"]["code"], code, "{params}: {response}");
    }
    assert_eq!(mock.hits(), 0);

    enroll_worker(&test.state.store, ADMIN_WORKER_ID).await;
    let worker_filtered = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.offline",
            json!({ "worker_id": ADMIN_WORKER_ID }),
            mock.url(),
            &signing_secret(8),
        ),
    )
    .await;
    assert!(worker_filtered.get("error").is_none(), "{worker_filtered}");
    let default_ttl = call(&test.state, &test.admin, "events/subscribe", valid.clone()).await;
    assert!(default_ttl.get("error").is_none(), "{default_ttl}");
    let id = default_ttl["result"]["id"].as_str().unwrap().to_owned();
    let stored = test
        .state
        .store
        .mcp_event_subscription(id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.expires_at_ms - stored.created_at_ms,
        DEFAULT_EVENT_SUBSCRIPTION_TTL_MS
    );
    for (ttl, _expected) in [
        (1_i64, MIN_EVENT_SUBSCRIPTION_TTL_MS),
        (
            MAX_EVENT_SUBSCRIPTION_TTL_MS + 1,
            MAX_EVENT_SUBSCRIPTION_TTL_MS,
        ),
    ] {
        let mut params = valid.clone();
        params["ttlMs"] = json!(ttl);
        params["delivery"]["url"] = json!(mock.url_path(&format!("ttl-{ttl}")));
        let response = call(&test.state, &test.admin, "events/subscribe", params).await;
        assert!(response.get("error").is_none(), "{response}");
    }
}

#[tokio::test]
async fn unsubscribe_is_principal_scoped_and_does_not_reveal_targets() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let arguments = json!({ "space_id": "general" });
    let secret = signing_secret(16);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "inbox.attention_required",
            arguments.clone(),
            mock.url(),
            &secret,
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let admin_id = response["result"]["id"].as_str().unwrap().to_owned();
    let unsubscribe = json!({
        "name": "inbox.attention_required",
        "arguments": arguments,
        "delivery": { "mode": "webhook", "url": mock.url() },
    });
    let oauth = call(
        &test.state,
        &oauth_caller("sub:alice"),
        "events/unsubscribe",
        unsubscribe.clone(),
    )
    .await;
    assert_eq!(oauth["result"], json!({}));
    let still_active = test
        .state
        .store
        .mcp_event_subscription(admin_id.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(still_active.revoked_at_ms.is_none());
    let missing_target = json!({
        "name": "inbox.attention_required",
        "arguments": { "space_id": "missing-space" },
        "delivery": { "mode": "webhook", "url": mock.url() },
    });
    let response = call(
        &test.state,
        &test.admin,
        "events/unsubscribe",
        missing_target,
    )
    .await;
    assert_eq!(response["result"], json!({}));
    let unknown = call(
        &test.state,
        &test.admin,
        "events/unsubscribe",
        json!({
            "name": "not.an.event",
            "arguments": {},
            "delivery": { "url": mock.url() },
        }),
    )
    .await;
    assert_eq!(unknown["error"]["code"], EVENT_ERROR_NOT_FOUND);
    let bad_url = call(
        &test.state,
        &test.admin,
        "events/unsubscribe",
        json!({
            "name": "inbox.attention_required",
            "arguments": { "space_id": "general" },
            "delivery": { "url": "ftp://example.test/hook" },
        }),
    )
    .await;
    assert_eq!(bad_url["error"]["code"], -32602);
    let response = call(&test.state, &test.admin, "events/unsubscribe", unsubscribe).await;
    assert_eq!(response["result"], json!({}));
    let revoked = test
        .state
        .store
        .mcp_event_subscription(admin_id)
        .await
        .unwrap()
        .unwrap();
    assert!(revoked.revoked_at_ms.is_some());
}
