use super::*;

fn admin_subscription_id(
    credential_id: &str,
    name: EventName,
    arguments: &Value,
    url: &str,
) -> String {
    let filter = EventFilter::parse(name, arguments).unwrap();
    subscription_id(EventPrincipalKind::Admin, credential_id, name, &filter, url)
}

#[tokio::test]
async fn callback_challenge_verifies_signature_headers_body_and_subscription_identity() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let secret = signing_secret(9);
    let arguments = json!({ "space_id": "general" });
    let mut params = subscribe_params(
        "inbox.attention_required",
        arguments.clone(),
        mock.url(),
        &secret,
    );
    params["ttlMs"] = json!(60_000);
    let response = call(&test, &test.admin, "events/subscribe", params).await;
    assert!(response.get("error").is_none(), "{response}");
    let result = &response["result"];
    let expected_id = admin_subscription_id(
        &test.admin_credential_id,
        EventName::InboxAttentionRequired,
        &arguments,
        mock.url(),
    );
    assert_eq!(result["id"], expected_id);
    assert_eq!(result["cursor"], Value::Null);
    assert_eq!(result["truncated"], false);

    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["type"], "verification");
    let challenge = body["challenge"].as_str().unwrap();
    assert_eq!(challenge.len(), 64);
    let webhook_id = request
        .headers
        .get(WEBHOOK_ID_HEADER)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(webhook_id.starts_with("msg_"), "{webhook_id}");
    let timestamp: i64 = request
        .headers
        .get(WEBHOOK_TIMESTAMP_HEADER)
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let now_secs = now_ms() / 1_000;
    assert!(
        (now_secs - timestamp).abs() <= 5,
        "{timestamp} vs {now_secs}"
    );
    let signature = request
        .headers
        .get(WEBHOOK_SIGNATURE_HEADER)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        signature,
        signing_key(9).signature_header(webhook_id, timestamp, &request.body)
    );
    assert_eq!(
        request
            .headers
            .get(MCP_SUBSCRIPTION_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap(),
        expected_id
    );

    let stored = test
        .state
        .store
        .mcp_event_subscription(expected_id)
        .await
        .unwrap()
        .unwrap();
    assert!(stored.is_active(now_ms()));
    assert_eq!(
        result["refreshBefore"],
        format_rfc3339_utc(stored.expires_at_ms)
    );
    assert_eq!(stored.expires_at_ms - stored.created_at_ms, 60_000);
}

#[tokio::test]
async fn callback_failures_report_reasons_and_never_activate_a_subscription() {
    let mock = MockCallback::start().await;
    let test = test_state_with(Vec::new(), fast_timing(), Duration::from_millis(80)).await;
    let secret = signing_secret(4);
    let arguments = json!({ "space_id": "general" });
    let id = admin_subscription_id(
        &test.admin_credential_id,
        EventName::InboxAttentionRequired,
        &arguments,
        mock.url(),
    );
    let scenarios = vec![
        (CallbackBehavior::WrongChallenge, "challenge_failed"),
        (CallbackBehavior::Status(500), "http_status"),
        (CallbackBehavior::Status(302), "redirect"),
        (
            CallbackBehavior::DelayThenEcho(Duration::from_millis(250)),
            "timeout",
        ),
        (
            CallbackBehavior::Body {
                status: 200,
                body: b"not-json".to_vec(),
            },
            "challenge_failed",
        ),
        (
            CallbackBehavior::Body {
                status: 200,
                body: vec![b'x'; 20 * 1024],
            },
            "challenge_failed",
        ),
    ];
    for (behavior, reason) in scenarios {
        mock.set_behavior(behavior);
        let response = call(
            &test,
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
        assert_eq!(
            response["error"]["code"], EVENT_ERROR_CALLBACK,
            "{response}"
        );
        assert_eq!(response["error"]["data"]["reason"], reason, "{response}");
        assert!(test
            .state
            .store
            .mcp_event_subscription(id.clone())
            .await
            .unwrap()
            .is_none());
    }
    assert_eq!(mock.hits(), 6);
    let long_url = format!("https://example.test/{}", "a".repeat(2_100));
    for (url, reason) in [
        ("ftp://example.test/hook", "https_required"),
        (
            "https://user:pass@example.test/hook",
            "credentials_not_allowed",
        ),
        ("https://example.test/hook#frag", "fragment_not_allowed"),
        (long_url.as_str(), "url_too_long"),
        ("not-a-url", "invalid_url"),
    ] {
        let response = call(
            &test,
            &test.admin,
            "events/subscribe",
            subscribe_params("inbox.attention_required", arguments.clone(), url, &secret),
        )
        .await;
        assert_eq!(
            response["error"]["code"], EVENT_ERROR_CALLBACK,
            "{response}"
        );
        assert_eq!(response["error"]["data"]["reason"], reason, "{response}");
    }
    assert_eq!(mock.hits(), 6);
}

#[test]
fn verification_cache_expires_and_evicts_the_oldest_entry() {
    let mut cache = VerificationCache::new();
    let start = Instant::now();
    assert!(!cache.is_verified("key", start));
    cache.remember("key".to_owned(), start);
    assert!(cache.is_verified("key", start + Duration::from_secs(1)));
    assert!(!cache.is_verified(
        "key",
        start + VERIFICATION_CACHE_TTL + Duration::from_secs(1)
    ));
    cache.capacity = 2;
    let base = Instant::now();
    cache.remember("a".to_owned(), base);
    cache.remember("b".to_owned(), base + Duration::from_millis(1));
    cache.remember("c".to_owned(), base + Duration::from_millis(2));
    assert!(!cache.is_verified("a", base + Duration::from_millis(2)));
    assert!(cache.is_verified("b", base + Duration::from_millis(2)));
    assert!(cache.is_verified("c", base + Duration::from_millis(2)));
}

fn cache_key(
    principal_kind: EventPrincipalKind,
    principal_id: &str,
    name: EventName,
    arguments: &Value,
    url: &str,
    secret_byte: u8,
) -> String {
    let filter = EventFilter::parse(name, arguments).unwrap();
    let id = subscription_id(principal_kind, principal_id, name, &filter, url);
    verification_cache_key(&id, &signing_key(secret_byte))
}

#[test]
fn verification_cache_key_scopes_to_exact_subscription_identity_and_secret_digest() {
    let general = json!({ "space_id": "general" });
    let base = cache_key(
        EventPrincipalKind::Admin,
        "adm_1",
        EventName::InboxAttentionRequired,
        &general,
        "https://callback.example.test/hook",
        1,
    );
    assert_eq!(
        base,
        cache_key(
            EventPrincipalKind::Admin,
            "adm_1",
            EventName::InboxAttentionRequired,
            &general,
            "https://callback.example.test/hook",
            1,
        )
    );
    for other in [
        cache_key(
            EventPrincipalKind::OAuth,
            "adm_1",
            EventName::InboxAttentionRequired,
            &general,
            "https://callback.example.test/hook",
            1,
        ),
        cache_key(
            EventPrincipalKind::Admin,
            "adm_2",
            EventName::InboxAttentionRequired,
            &general,
            "https://callback.example.test/hook",
            1,
        ),
        cache_key(
            EventPrincipalKind::Admin,
            "adm_1",
            EventName::TaskFinished,
            &general,
            "https://callback.example.test/hook",
            1,
        ),
        cache_key(
            EventPrincipalKind::Admin,
            "adm_1",
            EventName::InboxAttentionRequired,
            &json!({ "space_id": "other" }),
            "https://callback.example.test/hook",
            1,
        ),
        cache_key(
            EventPrincipalKind::Admin,
            "adm_1",
            EventName::InboxAttentionRequired,
            &general,
            "https://other.example.test/hook",
            1,
        ),
        cache_key(
            EventPrincipalKind::Admin,
            "adm_1",
            EventName::InboxAttentionRequired,
            &general,
            "https://callback.example.test/hook",
            2,
        ),
    ] {
        assert_ne!(base, other);
    }
}

#[tokio::test]
async fn verification_cache_is_scoped_to_exact_active_subscription_identity() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let secret = signing_secret(3);

    let first = call(
        &test,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &secret),
    )
    .await;
    assert!(first.get("error").is_none(), "{first}");
    let id = first["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(mock.hits(), 1);

    let refresh = call(
        &test,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &secret),
    )
    .await;
    assert!(refresh.get("error").is_none(), "{refresh}");
    assert_eq!(
        mock.hits(),
        1,
        "refreshing the active subscription reuses its verification"
    );

    let other_event = call(
        &test,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "task.finished",
            json!({ "space_id": "general" }),
            mock.url(),
            &secret,
        ),
    )
    .await;
    assert!(other_event.get("error").is_none(), "{other_event}");
    assert_eq!(
        mock.hits(),
        2,
        "a new event name requires its own challenge"
    );

    enroll_worker(&test.state.store, ADMIN_WORKER_ID).await;
    let other_filter = call(
        &test,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.offline",
            json!({ "worker_id": ADMIN_WORKER_ID }),
            mock.url(),
            &secret,
        ),
    )
    .await;
    assert!(other_filter.get("error").is_none(), "{other_filter}");
    assert_eq!(mock.hits(), 3, "a new filter requires its own challenge");

    test.state
        .store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            test.admin_credential_id.clone(),
            id,
            now_ms(),
        )
        .await
        .unwrap();
    let reactivated = call(
        &test,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &secret),
    )
    .await;
    assert!(reactivated.get("error").is_none(), "{reactivated}");
    assert_eq!(mock.hits(), 4, "a revoked subscription must re-verify");
}

async fn pending_challenge_subscription() -> (
    MockCallback,
    TestState,
    Arc<Notify>,
    String,
    tokio::task::JoinHandle<Value>,
) {
    let mock = MockCallback::start().await;
    let release = Arc::new(Notify::new());
    mock.set_behavior(CallbackBehavior::EchoWhenReleased(release.clone()));
    let test = test_state(fast_timing()).await;
    let arguments = json!({ "space_id": "general" });
    let secret = signing_secret(12);
    let id = admin_subscription_id(
        &test.admin_credential_id,
        EventName::InboxAttentionRequired,
        &arguments,
        mock.url(),
    );
    let state = test.state.clone();
    let headers = authorization_header(&test.admin_token);
    let admin = test.admin.clone();
    let params = subscribe_params("inbox.attention_required", arguments, mock.url(), &secret);
    let pending = tokio::spawn(async move {
        handle(
            &state,
            &headers,
            &admin,
            protocol::McpMode::Full,
            json!(1),
            "events/subscribe",
            Some(&params),
        )
        .await
        .expect("events RPC")
    });
    (mock, test, release, id, pending)
}

#[tokio::test]
async fn subscribe_revalidates_caller_authority_after_the_callback_challenge() {
    let (mock, test, release, id, pending) = pending_challenge_subscription().await;
    wait_for_hits(&mock, 1).await;
    test.state
        .store
        .revoke_admin_credential(test.admin_credential_id.clone(), None, now_ms())
        .await
        .unwrap();
    release.notify_one();
    let response = pending.await.unwrap();
    assert_eq!(response["error"]["code"], -32603, "{response}");
    assert!(
        test.state
            .store
            .mcp_event_subscription(id)
            .await
            .unwrap()
            .is_none(),
        "a revoked caller must not activate the subscription"
    );
}

#[tokio::test]
async fn subscribe_revalidates_current_mcp_policy_after_the_callback_challenge() {
    let (mock, test, release, id, pending) = pending_challenge_subscription().await;
    wait_for_hits(&mock, 1).await;
    test.state
        .store
        .update_runtime_settings(
            protocol::UpdateRuntimeSettingsRequest {
                mcp_allow_admin_token: protocol::RuntimeSettingUpdate::Set(false),
                ..Default::default()
            },
            test.state.runtime_defaults(),
            now_ms(),
        )
        .await
        .unwrap();
    release.notify_one();
    let response = pending.await.unwrap();
    assert_eq!(response["error"]["code"], -32603, "{response}");
    assert!(
        test.state
            .store
            .mcp_event_subscription(id)
            .await
            .unwrap()
            .is_none(),
        "a policy change must prevent subscription activation"
    );
}

#[tokio::test]
async fn verification_cache_reuses_active_same_key_and_rechallenges_rotation_or_expiry() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let arguments = json!({ "space_id": "general" });
    let base_params = subscribe_params(
        "inbox.attention_required",
        arguments.clone(),
        mock.url(),
        &signing_secret(1),
    );
    let first = call(&test, &test.admin, "events/subscribe", base_params.clone()).await;
    assert!(first.get("error").is_none(), "{first}");
    let id = first["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(mock.hits(), 1);

    let mut refreshed = base_params.clone();
    refreshed["ttlMs"] = json!(120_000);
    let second = call(&test, &test.admin, "events/subscribe", refreshed).await;
    assert!(second.get("error").is_none(), "{second}");
    assert_eq!(mock.hits(), 1, "same key skips a new challenge");
    let rotated = subscribe_params(
        "inbox.attention_required",
        arguments.clone(),
        mock.url(),
        &signing_secret(2),
    );
    let third = call(&test, &test.admin, "events/subscribe", rotated).await;
    assert!(third.get("error").is_none(), "{third}");
    assert_eq!(third["result"]["id"], id);
    assert_eq!(mock.hits(), 2);

    let stored = test
        .state
        .store
        .mcp_event_subscription(id.clone())
        .await
        .unwrap()
        .unwrap();
    test.state
        .store
        .put_mcp_event_subscription(
            NewSubscription {
                id: id.clone(),
                principal_kind: stored.principal_kind,
                principal_id: stored.principal_id.clone(),
                event_name: stored.event_name,
                filter: stored.filter.clone(),
                callback_url: stored.callback_url.clone(),
                signing_key: signing_key(2),
                expires_at_ms: now_ms() - 1,
            },
            now_ms(),
        )
        .await
        .unwrap();
    let reactivation = call(
        &test,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "inbox.attention_required",
            arguments,
            mock.url(),
            &signing_secret(2),
        ),
    )
    .await;
    assert!(reactivation.get("error").is_none(), "{reactivation}");
    assert_eq!(mock.hits(), 3, "expired subscription re-verifies");
}
