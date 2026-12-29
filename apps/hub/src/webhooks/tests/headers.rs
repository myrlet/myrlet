use super::*;

#[tokio::test]
async fn delivers_bearer_token_alone_and_with_signature() {
    let (mut seen, base) = start_mock(&[], Duration::ZERO).await;
    let running = running(
        vec![
            webhook_with_bearer(
                "bearer-only",
                &format!("{base}/bearer"),
                &[WebhookEvent::TaskFailed],
                None,
                Some("cursor-token"),
                true,
            ),
            webhook_with_bearer(
                "both",
                &format!("{base}/both"),
                &[WebhookEvent::TaskFailed],
                Some("top-secret"),
                Some("cursor-token"),
                true,
            ),
        ],
        Timing::default(),
    )
    .await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));

    let mut deliveries = vec![recv(&mut seen).await, recv(&mut seen).await];
    deliveries.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(deliveries[0].path, "/hook/bearer");
    assert_eq!(deliveries[1].path, "/hook/both");
    for delivered in &deliveries {
        assert_eq!(
            delivered.header("authorization"),
            Some("Bearer cursor-token")
        );
        assert!(delivered.header("webhook-id").is_some());
        assert!(delivered.header("webhook-timestamp").is_some());
    }
    assert_eq!(deliveries[0].header("webhook-signature"), None);
    let body = deliveries[1].json();
    let timestamp: i64 = deliveries[1]
        .header("webhook-timestamp")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        deliveries[1].header("webhook-signature"),
        Some(
            signature_header(
                b"top-secret",
                body["eventId"].as_str().unwrap(),
                timestamp,
                &deliveries[1].body
            )
            .as_str()
        )
    );
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn explicit_test_sends_bearer_token_alone_and_with_signature() {
    let (mut seen, base) = start_mock(&[], Duration::ZERO).await;
    let running = running(
        vec![
            webhook_with_bearer(
                "bearer-only",
                &format!("{base}/bearer"),
                &[WebhookEvent::TaskFailed],
                None,
                Some("cursor-token"),
                false,
            ),
            webhook_with_bearer(
                "both",
                &format!("{base}/both"),
                &[WebhookEvent::TaskFailed],
                Some("top-secret"),
                Some("cursor-token"),
                true,
            ),
        ],
        Timing::default(),
    )
    .await;

    let response = running.webhooks.test("bearer-only").await.unwrap().unwrap();
    assert_eq!(response.status_code, Some(200));
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/hook/bearer");
    assert_eq!(
        captured.header("authorization"),
        Some("Bearer cursor-token")
    );
    assert_eq!(captured.header("webhook-signature"), None);
    assert_eq!(captured.json()["name"], "webhook.test");
    assert_eq!(captured.json()["eventId"], response.event_id);

    let response = running.webhooks.test("both").await.unwrap().unwrap();
    assert_eq!(response.status_code, Some(200));
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/hook/both");
    assert_eq!(
        captured.header("authorization"),
        Some("Bearer cursor-token")
    );
    let timestamp: i64 = captured
        .header("webhook-timestamp")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        captured.header("webhook-signature"),
        Some(
            signature_header(b"top-secret", &response.event_id, timestamp, &captured.body).as_str()
        )
    );
    assert_quiet(&mut seen).await;

    let serialized =
        serde_json::to_string(&running.webhooks.recent_deliveries().deliveries).unwrap();
    for leaked in ["cursor-token", "top-secret"] {
        assert!(
            !serialized.contains(leaked),
            "{leaked} leaked: {serialized}"
        );
    }
    running.stop().await;
}

#[tokio::test]
async fn redirect_refusal_never_forwards_bearer_token() {
    let (mut redirect_seen, redirect_url) = start_mock(&[], Duration::ZERO).await;
    let (mut origin_seen, origin_base) =
        start_mock_replies(&[(302, Some(&redirect_url))], Duration::ZERO).await;
    let running = running(
        vec![webhook_with_bearer(
            "ops",
            &format!("{origin_base}/hook"),
            &[WebhookEvent::TaskFailed],
            None,
            Some("cursor-token"),
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[5, 5, 5],
        },
    )
    .await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));

    let captured = recv(&mut origin_seen).await;
    assert_eq!(captured.path, "/hook");
    assert_eq!(
        captured.header("authorization"),
        Some("Bearer cursor-token")
    );
    assert_quiet(&mut redirect_seen).await;
    let receipts = wait_receipts(&running, 1).await;
    assert_eq!(receipts[0].status_code, Some(302));
    assert_eq!(receipts[0].error.as_deref(), Some("redirect refused"));
    assert_eq!(receipts[0].attempts, 1);
    assert!(!serde_json::to_string(&receipts)
        .unwrap()
        .contains("cursor-token"));
    running.stop().await;
}

#[tokio::test]
async fn delivers_and_tests_custom_headers() {
    let (mut seen, url) = start_mock(&[], Duration::ZERO).await;
    let mut entry = raw("headed", &url, &["task.failed"]);
    entry.headers = std::collections::BTreeMap::from([
        ("X-API-Key".to_owned(), "header-value".to_owned()),
        ("X-Tenant".to_owned(), "tenant-a".to_owned()),
    ]);
    let webhook = validate(vec![entry]).unwrap().remove(0);
    let running = running(vec![webhook], Timing::default()).await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
    let captured = recv(&mut seen).await;
    assert_eq!(captured.header("x-api-key"), Some("header-value"));
    assert_eq!(captured.header("x-tenant"), Some("tenant-a"));
    assert_quiet(&mut seen).await;

    let response = running.webhooks.test("headed").await.unwrap().unwrap();
    assert_eq!(response.status_code, Some(200));
    let captured = recv(&mut seen).await;
    assert_eq!(captured.header("x-api-key"), Some("header-value"));
    assert_eq!(captured.header("x-tenant"), Some("tenant-a"));
    assert_eq!(captured.json()["name"], "webhook.test");
    running.stop().await;
}
