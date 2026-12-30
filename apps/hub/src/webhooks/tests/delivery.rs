use super::*;

#[tokio::test]
async fn delivers_standard_webhooks_signed_and_filtered() {
    let (mut seen, url) = start_mock(&[], Duration::ZERO).await;
    let mut matching = webhook(
        "failed",
        &url,
        &[WebhookEvent::TaskFailed],
        Some("top-secret"),
        true,
    );
    matching.filter.task_id = Some(TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
    let mut mismatched = webhook("other-task", &url, &[WebhookEvent::TaskFailed], None, true);
    mismatched.filter.task_id = Some(TaskId::new("0000000000000001").unwrap());
    let running = running(
        vec![
            matching,
            mismatched,
            webhook("offline", &url, &[WebhookEvent::WorkerOffline], None, true),
            webhook("disabled", &url, &[WebhookEvent::TaskFailed], None, false),
        ],
        Timing::default(),
    )
    .await;

    running.webhooks.notify(occurrence(
        WebhookEvent::TaskFailed,
        json!({}),
        1_797_843_350_303,
    ));

    let delivered = recv(&mut seen).await;
    assert_eq!(delivered.path, "/hook");
    assert!(delivered
        .header("webhook-id")
        .is_some_and(|id| id.starts_with("evt_")));
    let body = delivered.json();
    assert_eq!(body["name"], "task.failed");
    assert_eq!(body["data"]["task_id"], "ABCDEFGHJKMNPQRS");
    assert_eq!(body["cursor"], Value::Null);
    assert_eq!(
        body["onboardingHint"],
        "Before acting, read prompt:hub, prompt:space:general, doc:space:general:memory, and doc:space:general:board. For Owner Agents, run myrlet brief --space general and myrlet show prompt:owner."
    );
    assert_eq!(body["eventId"], delivered.header("webhook-id").unwrap());
    assert!(delivered.header("webhook-timestamp").is_some());
    assert!(delivered
        .header("webhook-signature")
        .unwrap()
        .starts_with("v1,"));
    assert_eq!(delivered.header("x-myrlet-event"), None);
    assert_eq!(delivered.header("x-myrlet-event-id"), None);
    assert_eq!(delivered.header("x-myrlet-signature-256"), None);
    let timestamp: i64 = delivered
        .header("webhook-timestamp")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        delivered.header("webhook-signature"),
        Some(
            signature_header(
                b"top-secret",
                body["eventId"].as_str().unwrap(),
                timestamp,
                &delivered.body
            )
            .as_str()
        )
    );
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn explicit_test_sends_signed_webhook_test_once_and_records_receipt() {
    let (mut seen, url) = start_mock(&[500], Duration::ZERO).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            Some("top-secret"),
            false,
        )],
        Timing::default(),
    )
    .await;

    let response = running.webhooks.test("ops").await.unwrap().unwrap();
    assert_eq!(response.webhook_id, "ops");
    assert!(response.event_id.starts_with("evt_"));
    assert_eq!(response.status_code, Some(500));
    assert_eq!(response.error.as_deref(), Some("non-2xx response"));

    let captured = recv(&mut seen).await;
    let body = captured.json();
    assert_eq!(body["name"], "webhook.test");
    assert_eq!(body["eventId"], response.event_id);
    assert_eq!(body["data"], json!({}));
    assert_eq!(body["cursor"], Value::Null);
    assert_eq!(body["onboardingHint"], "Before acting, read prompt:hub.");
    assert_eq!(
        captured.header("webhook-id"),
        Some(response.event_id.as_str())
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

    let receipts = running.webhooks.recent_deliveries().deliveries;
    assert_eq!(receipts.len(), 1);
    let receipt = &receipts[0];
    assert_eq!(receipt.event_id, response.event_id);
    assert_eq!(receipt.webhook_id, "ops");
    assert_eq!(receipt.event_type, "webhook.test");
    assert_eq!(receipt.status_code, Some(500));
    assert_eq!(receipt.attempts, 1);
    assert_eq!(receipt.error.as_deref(), Some("non-2xx response"));
    assert!(running.webhooks.test("missing").await.unwrap().is_none());
    running.stop().await;
}

#[tokio::test]
async fn automatic_delivery_receipts_record_retries_and_never_leak_secret_or_body() {
    let (mut seen, url) = start_mock(&[500, 200], Duration::ZERO).await;
    let running = running(
        vec![webhook_with_bearer(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            Some("top-secret"),
            Some("top-bearer-token"),
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[5],
        },
    )
    .await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));

    let first = recv(&mut seen).await;
    let second = recv(&mut seen).await;
    assert_eq!(first.header("webhook-id"), second.header("webhook-id"));
    for delivered in [&first, &second] {
        let event_id = delivered.header("webhook-id").unwrap();
        let timestamp: i64 = delivered
            .header("webhook-timestamp")
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            delivered.header("authorization"),
            Some("Bearer top-bearer-token")
        );
        assert_eq!(
            delivered.header("webhook-signature"),
            Some(signature_header(b"top-secret", event_id, timestamp, &delivered.body).as_str())
        );
    }
    let receipts = wait_receipts(&running, 1).await;
    let receipt = &receipts[0];
    assert_eq!(receipt.event_type, "task.failed");
    assert_eq!(receipt.webhook_id, "ops");
    assert_eq!(receipt.status_code, Some(200));
    assert_eq!(receipt.attempts, 2);
    assert!(receipt.latency_ms >= 5);
    assert_eq!(receipt.error, None);
    let serialized = serde_json::to_string(&receipts).unwrap();
    for leaked in ["top-secret", "top-bearer-token", "ABCDEFGHJKMNPQRS", &url] {
        assert!(
            !serialized.contains(leaked),
            "{leaked} leaked: {serialized}"
        );
    }
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn receipt_ring_keeps_only_the_most_recent_50_newest_first() {
    let (_seen, url) = start_mock(&[], Duration::ZERO).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            None,
            true,
        )],
        Timing::default(),
    )
    .await;
    let mut ids = Vec::new();
    for _ in 0..55 {
        let response = running.webhooks.test("ops").await.unwrap().unwrap();
        assert_eq!(response.status_code, Some(200));
        ids.push(response.event_id);
    }
    let receipts = running.webhooks.recent_deliveries().deliveries;
    assert_eq!(receipts.len(), 50);
    assert_eq!(receipts[0].event_id, ids[54]);
    assert_eq!(receipts[49].event_id, ids[5]);
    running.stop().await;
}
