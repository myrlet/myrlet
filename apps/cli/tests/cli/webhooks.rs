//! Outbound webhook connectivity test and recent delivery receipt commands.

use crate::support::*;

#[tokio::test]
async fn webhook_test_sends_one_admin_post_and_renders_the_target_outcome() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["webhook", "test", "ops-alerts"], &url).await;
    assert!(human.contains("WebhookId: ops-alerts"), "{human}");
    assert!(
        human.contains("EventId: evt_0123456789abcdef0123456789abcdef"),
        "{human}"
    );
    assert!(human.contains("StatusCode: 500"), "{human}");
    assert!(human.contains("LatencyMs: 12"), "{human}");
    assert!(human.contains("Error: non-2xx response"), "{human}");

    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/webhooks/ops-alerts/test");
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));

    let (json, _) = ok(&["--json", "webhook", "test", "ops-alerts"], &url).await;
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["webhookId"], "ops-alerts");
    assert_eq!(value["statusCode"], 500);
    assert_eq!(value["latencyMs"], 12);
    assert_eq!(value["error"], "non-2xx response");

    let (code, _, err) = ok_err(&["webhook", "test", "Bad!"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("webhook id"), "{err}");
}

#[tokio::test]
async fn list_webhook_deliveries_renders_recent_receipts() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["list", "webhook-deliveries"], &url).await;
    assert!(human.contains("EVENT-ID"), "{human}");
    assert!(human.contains("ops-alerts"), "{human}");
    assert!(human.contains("task.failed"), "{human}");
    assert!(human.contains("200"), "{human}");
    assert!(!human.contains("non-2xx"), "{human}");

    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/v1/webhook-deliveries");
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));

    let (json, _) = ok(&["--json", "list", "webhook-deliveries"], &url).await;
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["deliveries"][0]["webhookId"], "ops-alerts");
    assert_eq!(value["deliveries"][0]["attempts"], 2);
    assert!(value["deliveries"][0]["error"].is_null());
}
