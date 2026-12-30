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
    assert!(human.contains("HTTP-STATUS"), "{human}");
    assert!(
        human.contains("503 | 1 | 12 | 1699999999000 | non-2xx response"),
        "{human}"
    );
    assert!(
        human.contains("none | 1 | 10000 | 1699999998000 | timed out"),
        "{human}"
    );
    assert!(!human.contains("admin-token"));

    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/v1/webhook-deliveries");
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));

    let (json, _) = ok(&["--json", "list", "webhook-deliveries"], &url).await;
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["deliveries"][0]["webhookId"], "ops-alerts");
    assert_eq!(value["deliveries"][0]["attempts"], 2);
    assert!(value["deliveries"][0]["error"].is_null());
    assert_eq!(value["deliveries"][1]["statusCode"], 503);
    assert_eq!(value["deliveries"][1]["error"], "non-2xx response");
    assert_eq!(value["deliveries"][2]["statusCode"], Value::Null);
    assert_eq!(value["deliveries"][2]["error"], "timed out");
    assert!(!json.contains("admin-token"));
}

#[tokio::test]
async fn list_and_show_webhooks_render_merged_sanitized_records() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["list", "webhooks"], &url).await;
    assert!(human.contains("ID | SOURCE"), "{human}");
    assert!(human.contains("dynamic-hook"), "{human}");
    assert!(human.contains("ops-alerts"), "{human}");
    assert!(human.contains("static"), "{human}");
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/v1/webhooks");
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));

    let (json, _) = ok(&["--json", "list", "webhooks"], &url).await;
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["webhooks"][0]["hasSecret"], true);
    assert_eq!(value["webhooks"][1]["hasBearerToken"], true);
    assert!(value.to_string().find("secret\"").is_none());

    let (human, _) = ok(&["show", "webhook:dynamic-hook"], &url).await;
    assert!(human.contains("Id: dynamic-hook"), "{human}");
    assert!(human.contains("HasSecret: true"), "{human}");
    assert!(human.contains("HasBearerToken: false"), "{human}");
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/v1/webhooks/dynamic-hook");

    let (code, _, err) = ok_err(&["show", "webhook:Bad!"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("webhook id"), "{err}");
}

#[tokio::test]
async fn create_update_and_delete_webhook_use_flat_commands_and_stdin_secrets() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let secret = "stdin-secret-value";
    let (code, out, err) = run_with_stdin(
        &[
            "--json",
            "create",
            "webhook:dynamic-hook",
            "--url",
            "https://hooks.example.test/dynamic",
            "--event",
            "task.failed",
            "--event",
            "task.finished",
            "--space",
            "general",
            "--task-id",
            "R1DX502S605EFK24",
            "--worker-id",
            "0000000000000000",
            "--disabled",
            "--secret-stdin",
        ],
        &url,
        secret,
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(!out.contains(secret), "{out}");
    assert!(!err.contains(secret), "{err}");
    let record: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(record["id"], "dynamic-hook");
    assert_eq!(record["hasSecret"], true);
    assert_eq!(record["hasBearerToken"], false);
    assert_eq!(record["enabled"], false);
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/webhooks");
    assert_eq!(request.body["id"], "dynamic-hook");
    assert_eq!(
        request.body["events"],
        json!(["task.failed", "task.finished"])
    );
    assert_eq!(request.body["spaceId"], "general");
    assert_eq!(request.body["taskId"], "R1DX502S605EFK24");
    assert_eq!(request.body["workerId"], "0000000000000000");
    assert_eq!(request.body["enabled"], false);
    assert_eq!(request.body["secret"], secret);
    assert!(request.body.get("bearerToken").is_none());

    let (code, out, err) = run_with_stdin(
        &[
            "--json",
            "update",
            "webhook:dynamic-hook",
            "--url",
            "https://hooks.example.test/v2",
            "--event",
            "task.failed",
            "--clear-space",
            "--clear-task-id",
            "--clear-worker-id",
            "--enabled",
            "--bearer-token-stdin",
        ],
        &url,
        "stdin-bearer-value",
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(!out.contains("stdin-bearer-value"), "{out}");
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "PATCH");
    assert_eq!(request.path, "/v1/webhooks/dynamic-hook");
    assert_eq!(request.body["url"], "https://hooks.example.test/v2");
    assert_eq!(request.body["events"], json!(["task.failed"]));
    assert!(request.body["spaceId"].is_null());
    assert!(request.body["taskId"].is_null());
    assert!(request.body["workerId"].is_null());
    assert_eq!(request.body["enabled"], true);
    assert_eq!(request.body["bearerToken"], "stdin-bearer-value");

    ok(
        &[
            "--json",
            "update",
            "webhook:dynamic-hook",
            "--space",
            "general",
        ],
        &url,
    )
    .await;
    assert_eq!(
        hub.all().last().unwrap().body,
        json!({"spaceId": "general"})
    );

    let (json, _) = ok(
        &[
            "--json",
            "update",
            "webhook:dynamic-hook",
            "--clear-secret",
            "--clear-bearer-token",
        ],
        &url,
    )
    .await;
    let record: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(record["hasSecret"], false);
    assert_eq!(record["hasBearerToken"], false);
    let request = hub.all().pop().unwrap();
    assert!(request.body["secret"].is_null());
    assert!(request.body["bearerToken"].is_null());

    let (json, _) = ok(&["--json", "delete", "webhook:dynamic-hook"], &url).await;
    let deleted: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(deleted["id"], "dynamic-hook");
    assert_eq!(deleted["removed"], true);
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "DELETE");
    assert_eq!(request.path, "/v1/webhooks/dynamic-hook");

    let (code, _, err) = ok_err(
        &[
            "create",
            "webhook:ops-alerts",
            "--url",
            "https://example.test/h",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--event"), "{err}");
}

#[tokio::test]
async fn list_and_delete_event_subscriptions_use_flat_commands() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["list", "event-subscriptions"], &url).await;
    assert!(
        human.contains("sub_0123456789abcdef0123456789abcdef"),
        "{human}"
    );
    assert!(human.contains("task.failed"), "{human}");
    assert!(!human.contains("whsec_"), "{human}");
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/v1/event-subscriptions");

    let (json, _) = ok(
        &[
            "--json",
            "delete",
            "event-subscription:sub_0123456789abcdef0123456789abcdef",
        ],
        &url,
    )
    .await;
    let removed: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(removed["id"], "sub_0123456789abcdef0123456789abcdef");
    assert_eq!(removed["removed"], true);
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "DELETE");
    assert_eq!(
        request.path,
        "/v1/event-subscriptions/sub_0123456789abcdef0123456789abcdef"
    );

    let (code, _, err) = ok_err(&["delete", "event-subscription:sub_bad"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("event-subscription id"), "{err}");
}

#[tokio::test]
async fn webhook_cli_rejects_missing_conflicting_or_empty_changes() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for args in [
        vec![
            "create",
            "webhook:ops",
            "--url",
            "https://hooks.example.test/h",
            "--event",
            "task.failed",
            "--secret-stdin",
            "--bearer-token-stdin",
        ],
        vec![
            "create",
            "webhook:ops",
            "--url",
            "https://hooks.example.test/h",
            "--event",
            "task.failed",
            "--enabled",
            "--disabled",
        ],
        vec!["create", "webhook:ops", "--event", "task.failed"],
        vec![
            "create",
            "webhook:ops",
            "--url",
            "https://hooks.example.test/h",
        ],
        vec!["update", "webhook:ops"],
        vec!["update", "webhook:ops", "--archive-retention-days", "5"],
        vec!["update", "settings", "--clear-headers"],
        vec!["update", "webhook:ops", "--secret-stdin", "--clear-secret"],
        vec![
            "update",
            "webhook:ops",
            "--space",
            "general",
            "--clear-space",
        ],
    ] {
        let (code, out, err) = run(&args, Some(&url), Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
    }
    assert!(hub.all().is_empty(), "usage errors never reach the Hub");
}

#[tokio::test]
async fn create_webhook_header_stdin_and_test_renders_both_results() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (code, out, err) = run_with_stdin(
        &[
            "--json",
            "create",
            "webhook:dynamic-hook",
            "--url",
            "https://hooks.example.test/dynamic",
            "--event",
            "task.failed",
            "--header-stdin",
            "X-API-Key",
            "--test",
        ],
        &url,
        "header-secret-value",
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(!out.contains("header-secret-value"), "{out}");
    assert!(!err.contains("header-secret-value"), "{err}");
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["webhook"]["id"], "dynamic-hook");
    assert_eq!(value["webhook"]["headerNames"], json!(["X-API-Key"]));
    assert_eq!(value["test"]["webhookId"], "dynamic-hook");
    assert_eq!(value["test"]["statusCode"], 500);
    assert_eq!(value["test"]["latencyMs"], 12);
    assert_eq!(value["test"]["error"], "non-2xx response");
    let requests = hub.all();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/webhooks");
    assert_eq!(
        requests[0].body["headers"],
        json!({"X-API-Key": "header-secret-value"})
    );
    assert_eq!(requests[1].method, "POST");
    assert_eq!(requests[1].path, "/v1/webhooks/dynamic-hook/test");

    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (code, out, err) = run_with_stdin(
        &[
            "create",
            "webhook:dynamic-hook",
            "--url",
            "https://hooks.example.test/dynamic",
            "--event",
            "task.failed",
            "--header-stdin",
            "X-API-Key",
            "--test",
        ],
        &url,
        "header-secret-value",
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("Id: dynamic-hook"), "{out}");
    assert!(out.contains("WebhookId: dynamic-hook"), "{out}");
    assert!(out.contains("StatusCode: 500"), "{out}");
    assert!(out.contains("LatencyMs: 12"), "{out}");
    assert!(out.contains("Error: non-2xx response"), "{out}");
    assert!(!out.contains("header-secret-value"), "{out}");
}

#[tokio::test]
async fn update_webhook_header_flags_use_incremental_patch_operations() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (code, out, err) = run_with_stdin(
        &[
            "--json",
            "update",
            "webhook:dynamic-hook",
            "--header-stdin",
            "X-API-Key",
        ],
        &url,
        "header-secret-value",
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(!out.contains("header-secret-value"), "{out}");
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "PATCH");
    assert_eq!(request.path, "/v1/webhooks/dynamic-hook");
    assert!(request.body.get("headers").is_none());
    assert_eq!(
        request.body["headersPatch"],
        json!({"set": {"X-API-Key": "header-secret-value"}})
    );

    let (json, _) = ok(
        &[
            "--json",
            "update",
            "webhook:dynamic-hook",
            "--clear-header",
            "X-API-Key",
        ],
        &url,
    )
    .await;
    let record: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(record["headerNames"], json!([] as [&str; 0]));
    let request = hub.all().pop().unwrap();
    assert_eq!(
        request.body["headersPatch"],
        json!({"clear": ["X-API-Key"]})
    );
    assert!(request.body.get("headers").is_none());

    let (json, _) = ok(
        &[
            "--json",
            "update",
            "webhook:dynamic-hook",
            "--clear-headers",
        ],
        &url,
    )
    .await;
    let _: Value = serde_json::from_str(&json).unwrap();
    let request = hub.all().pop().unwrap();
    assert!(request.body["headers"].is_null());

    for args in [
        vec![
            "create",
            "webhook:ops",
            "--url",
            "https://hooks.example.test/h",
            "--event",
            "task.failed",
            "--secret-stdin",
            "--header-stdin",
            "X-API-Key",
        ],
        vec![
            "update",
            "webhook:dynamic-hook",
            "--header-stdin",
            "X-API-Key",
            "--clear-header",
            "X-Other",
        ],
        vec![
            "update",
            "webhook:dynamic-hook",
            "--clear-header",
            "Bad Name",
        ],
        vec![
            "create",
            "webhook:ops",
            "--url",
            "https://hooks.example.test/h",
            "--event",
            "task.failed",
            "--header-stdin",
            "Host",
        ],
    ] {
        let (code, _, err) = run_with_stdin(&args, &url, "value").await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
    assert_eq!(hub.all().len(), 3, "usage errors never reach the Hub");
}
