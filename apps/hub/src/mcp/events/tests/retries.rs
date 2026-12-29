use super::*;

#[tokio::test]
async fn dynamic_delivery_retries_transient_then_resigns_and_suppresses_after_revoke() {
    let mock = MockCallback::start().await;
    let timing = Timing {
        timeout_ms: 2_000,
        retry_delays_ms: &[30, 30, 30],
    };
    let test = test_state(timing).await;
    let secret = signing_secret(8);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &secret),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let subscription_id = response["result"]["id"].as_str().unwrap().to_owned();

    let release = Arc::new(Notify::new());
    mock.set_behavior(CallbackBehavior::FailWhenReleased(release.clone()));
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_303,
    ));
    wait_for_hits(&mock, 2).await;
    let first = mock.requests()[1].clone();
    // Hold the first response until revocation commits, before retry backoff starts.
    test.state
        .store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            test.admin_credential_id.clone(),
            subscription_id.clone(),
            now_ms(),
        )
        .await
        .unwrap();
    release.notify_one();
    let receipt = wait_for_receipt(&test, &subscription_id).await;
    assert_eq!(receipt.attempts, 1);
    assert_eq!(receipt.status_code, Some(500));
    assert_eq!(mock.hits(), 2, "revoked subscription is not called again");
    let body: Value = serde_json::from_slice(&first.body).unwrap();
    assert_eq!(body["name"], "worker.offline");
    first.assert_signature(8);

    // A fresh subscription retries a transient failure and succeeds with the same body/id.
    let mock2 = MockCallback::start().await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.offline",
            json!({}),
            mock2.url(),
            &signing_secret(10),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    mock2.set_behavior(CallbackBehavior::FailWhenReleased(release.clone()));
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_304,
    ));
    wait_for_hits(&mock2, 2).await;
    mock2.set_behavior(CallbackBehavior::Status(200));
    release.notify_one();
    wait_for_hits(&mock2, 3).await;
    let requests = mock2.requests();
    assert_eq!(requests[1].body, requests[2].body);
    let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(body["name"], "worker.offline");
    for request in [&requests[1], &requests[2]] {
        request.assert_signature(10);
    }
}

#[tokio::test]
async fn dynamic_delivery_exhausts_transient_attempts_and_never_retries_410() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &signing_secret(5)),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    mock.set_behavior(CallbackBehavior::Status(500));
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_303,
    ));
    wait_for_hits(&mock, 5).await;
    let receipt = wait_for_receipt(&test, response["result"]["id"].as_str().unwrap()).await;
    assert_eq!(mock.hits(), 5, "verification plus four total attempts");
    assert_eq!(receipt.event_type, "worker.offline");
    assert_eq!(receipt.attempts, 4);
    assert_eq!(receipt.status_code, Some(500));
    assert_eq!(receipt.error.as_deref(), Some("non-2xx response"));

    let mock = MockCallback::start().await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &signing_secret(6)),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    mock.set_behavior(CallbackBehavior::Status(410));
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_305,
    ));
    wait_for_hits(&mock, 2).await;
    let receipt = wait_for_receipt(&test, response["result"]["id"].as_str().unwrap()).await;
    assert_eq!(receipt.attempts, 1);
    assert_eq!(receipt.status_code, Some(410));
    assert_eq!(mock.hits(), 2, "410 is terminal after the first attempt");
}

#[tokio::test]
async fn dynamic_delivery_suppresses_revoked_principal_and_expired_subscription() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &signing_secret(11)),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(mock.hits(), 1);
    test.state
        .store
        .revoke_admin_credential(test.admin_credential_id.clone(), None, now_ms())
        .await
        .unwrap();
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_303,
    ));
    // Suppression before the first attempt produces no receipt.
    assert!(
        tokio::time::timeout(Duration::from_millis(80), wait_for_hits(&mock, 2))
            .await
            .is_err()
    );
    assert_eq!(mock.hits(), 1, "revoked principal is not called");
}
