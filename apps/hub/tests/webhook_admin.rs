//! Admin dynamic outbound webhook CRUD and dynamic MCP Events subscription management over
//! a real Hub and loopback receiver: redaction, static conflicts, immediate dispatch, test
//! endpoint, and subscription revocation.

#[path = "common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Router;
use common::*;
use hub::webhooks::signature_header;
use hub::HubConfig;
use protocol::{EventFilter, EventName, EventPrincipalKind, WebhookSigningKey};
use serde_json::{json, Value};
use store::NewSubscription;
use tokio::sync::mpsc;

struct Captured {
    path: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Captured {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

struct MockState {
    seen: mpsc::UnboundedSender<Captured>,
}

async fn hook(
    State(state): State<Arc<MockState>>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let _ = state.seen.send(Captured {
        path: uri.path().to_owned(),
        headers,
        body: body.to_vec(),
    });
    StatusCode::OK
}

async fn start_mock() -> (String, mpsc::UnboundedReceiver<Captured>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let state = Arc::new(MockState { seen: tx });
    let router = Router::new().fallback(hook).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (format!("http://{address}"), rx)
}

fn load_yaml(contents: &str) -> HubConfig {
    let home = tempfile::tempdir().unwrap();
    let hub_dir = home.path().join("hub");
    std::fs::create_dir(&hub_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hub_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = hub_dir.join("hub.yaml");
    std::fs::write(&path, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    HubConfig::load(Some(home.path())).unwrap()
}

async fn recv(seen: &mut mpsc::UnboundedReceiver<Captured>) -> Captured {
    tokio::time::timeout(Duration::from_secs(5), seen.recv())
        .await
        .expect("webhook delivery arrived in time")
        .expect("capture channel open")
}

async fn assert_quiet(seen: &mut mpsc::UnboundedReceiver<Captured>) {
    if let Ok(Some(extra)) = tokio::time::timeout(Duration::from_millis(300), seen.recv()).await {
        panic!("unexpected extra delivery: {} {}", extra.path, extra.json());
    }
}

fn verify_signature(captured: &Captured, secret: &[u8]) {
    let body = captured.json();
    let event_id = body["eventId"].as_str().unwrap();
    let timestamp: i64 = captured
        .header("webhook-timestamp")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        captured.header("webhook-signature"),
        Some(signature_header(secret, event_id, timestamp, &captured.body).as_str())
    );
}

#[tokio::test]
async fn dynamic_webhook_admin_crud_dispatch_test_and_static_conflicts() {
    let (base, mut seen) = start_mock().await;
    let yaml = format!(
        "webhooks:\n  - id: static-hook\n    url: {base}/static\n    secret: static-secret\n    events: [inbox.attention_required]\n"
    );
    let config = load_yaml(&yaml);
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;

    // Admin-only surface.
    let (status, _) = hub.request("GET", "/v1/webhooks", None, None, None).await;
    assert_eq!(status, 401);
    let (_worker_id, credential, _socket, _connection) = hub.enrolled().await;
    for (method, path) in [
        ("GET", "/v1/webhooks"),
        ("POST", "/v1/webhooks"),
        ("GET", "/v1/webhooks/static-hook"),
        ("PATCH", "/v1/webhooks/static-hook"),
        ("DELETE", "/v1/webhooks/static-hook"),
        ("POST", "/v1/webhooks/static-hook/test"),
        ("GET", "/v1/event-subscriptions"),
        (
            "DELETE",
            "/v1/event-subscriptions/sub_0123456789abcdef0123456789abcdef",
        ),
    ] {
        let (status, _) = hub
            .request(method, path, Some(&credential), None, Some("{}"))
            .await;
        assert_eq!(status, 403, "{method} {path}");
    }

    let (status, body) = hub.get_admin("/v1/webhooks").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["webhooks"][0]["id"], "static-hook");
    assert_eq!(body["webhooks"][0]["source"], "static");
    assert_eq!(body["webhooks"][0]["hasSecret"], true);
    assert_eq!(body["webhooks"][0]["hasBearerToken"], false);
    assert!(body["webhooks"][0]["createdAtMs"].is_null());
    assert!(!body.to_string().contains("static-secret"));

    let create_body = json!({
        "id": "dynamic",
        "url": format!("{base}/dynamic"),
        "events": ["inbox.attention_required"],
        "secret": "dynamic-secret",
        "bearerToken": "dynamic-bearer",
    })
    .to_string();
    let (status, created) = hub
        .post_admin("/v1/webhooks", None, Some(&create_body))
        .await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(created["id"], "dynamic");
    assert_eq!(created["source"], "dynamic");
    assert_eq!(created["hasSecret"], true);
    assert_eq!(created["hasBearerToken"], true);
    assert_eq!(created["enabled"], true);
    let rendered = created.to_string();
    for leaked in ["dynamic-secret", "dynamic-bearer"] {
        assert!(!rendered.contains(leaked), "{leaked}: {rendered}");
    }
    let (status, body) = hub.get_admin("/v1/webhooks").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["webhooks"].as_array().unwrap().len(), 2);
    assert_eq!(body["webhooks"][0]["id"], "dynamic");
    assert_eq!(body["webhooks"][1]["id"], "static-hook");
    assert!(!body.to_string().contains("dynamic-secret"));
    assert!(!body.to_string().contains("dynamic-bearer"));
    let (status, body) = hub.get_admin("/v1/webhooks/dynamic").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["id"], "dynamic");
    assert_eq!(hub.get_admin("/v1/webhooks/missing").await.0, 404);
    assert_eq!(hub.get_admin("/v1/webhooks/Bad!").await.0, 400);
    assert_eq!(
        hub.post_admin(
            "/v1/webhooks",
            None,
            Some(
                &json!({
                    "id": "dynamic",
                    "url": format!("{base}/duplicate"),
                    "events": ["inbox.attention_required"],
                })
                .to_string()
            )
        )
        .await
        .0,
        409
    );

    // Static entries are read-only; dynamic ids cannot collide with them.
    for (method, path, body) in [
        (
            "POST",
            "/v1/webhooks",
            Some(
                json!({
                    "id": "static-hook",
                    "url": format!("{base}/collision"),
                    "events": ["inbox.attention_required"],
                })
                .to_string(),
            ),
        ),
        (
            "PATCH",
            "/v1/webhooks/static-hook",
            Some(json!({"enabled": false}).to_string()),
        ),
        ("DELETE", "/v1/webhooks/static-hook", None),
    ] {
        let (status, response) = hub
            .request(method, path, Some(common::ADMIN), None, body.as_deref())
            .await;
        assert_eq!(status, 409, "{method} {path}: {response}");
    }

    // Immediate dispatch without Hub restart: static and dynamic both receive the event.
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(
            &mut socket,
            &credential,
            &connection,
            "dynamic-webhook-task",
        )
        .await;
    let (status, body) = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("dynamic-notice-1"),
            Some(&json!({"taskId": task_id, "markdown": "notice"}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let mut deliveries = [recv(&mut seen).await, recv(&mut seen).await];
    deliveries.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(deliveries[0].path, "/dynamic");
    assert_eq!(deliveries[1].path, "/static");
    assert_eq!(
        deliveries[0].header("authorization"),
        Some("Bearer dynamic-bearer")
    );
    verify_signature(&deliveries[0], b"dynamic-secret");
    verify_signature(&deliveries[1], b"static-secret");
    assert_eq!(deliveries[0].json()["name"], "inbox.attention_required");
    assert_quiet(&mut seen).await;

    // Explicit test works for the dynamic entry and never leaks its secrets.
    let (status, tested) = hub
        .post_admin("/v1/webhooks/dynamic/test", None, None)
        .await;
    assert_eq!(status, 200, "{tested}");
    assert_eq!(tested["webhookId"], "dynamic");
    assert_eq!(tested["statusCode"], 200);
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/dynamic");
    assert_eq!(captured.json()["name"], "webhook.test");
    assert_eq!(
        captured.header("authorization"),
        Some("Bearer dynamic-bearer")
    );
    verify_signature(&captured, b"dynamic-secret");
    assert_quiet(&mut seen).await;

    // Patch rotates the secret, clears the bearer token, changes URL and disables delivery.
    let patch = json!({
        "url": format!("{base}/dynamic-v2"),
        "secret": "rotated-secret",
        "bearerToken": null,
        "enabled": false,
    })
    .to_string();
    let (status, updated) = hub.patch_admin("/v1/webhooks/dynamic", Some(&patch)).await;
    assert_eq!(status, 200, "{updated}");
    assert_eq!(updated["url"], format!("{base}/dynamic-v2"));
    assert_eq!(updated["enabled"], false);
    assert_eq!(updated["hasSecret"], true);
    assert_eq!(updated["hasBearerToken"], false);
    assert!(!updated.to_string().contains("rotated-secret"));
    let (status, body) = hub.patch_admin("/v1/webhooks/dynamic", Some("{}")).await;
    assert_eq!(status, 400, "{body}");
    let (status, body) = hub
        .patch_admin(
            "/v1/webhooks/dynamic",
            Some(r#"{"secret":"whsec_not-base64"}"#),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("secret"));
    assert!(!body.to_string().contains("whsec_not-base64"));

    let (status, tested) = hub
        .post_admin("/v1/webhooks/dynamic/test", None, None)
        .await;
    assert_eq!(status, 200, "{tested}");
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/dynamic-v2");
    assert_eq!(captured.header("authorization"), None);
    verify_signature(&captured, b"rotated-secret");
    let (status, receipts) = hub.get_admin("/v1/webhook-deliveries").await;
    assert_eq!(status, 200, "{receipts}");
    let rendered = receipts.to_string();
    for leaked in ["dynamic-secret", "dynamic-bearer", "rotated-secret"] {
        assert!(!rendered.contains(leaked), "{leaked}: {rendered}");
    }
    assert_quiet(&mut seen).await;

    // Disabled dynamic receives no automatic delivery; static still does.
    let (status, body) = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("dynamic-notice-2"),
            Some(&json!({"taskId": task_id, "markdown": "notice"}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/static");
    assert_quiet(&mut seen).await;

    // Clear secret; list never reveals material and delete is final.
    let (status, cleared) = hub
        .patch_admin("/v1/webhooks/dynamic", Some(r#"{"secret":null}"#))
        .await;
    assert_eq!(status, 200, "{cleared}");
    assert_eq!(cleared["hasSecret"], false);
    let (status, deleted) = hub.delete_admin("/v1/webhooks/dynamic").await;
    assert_eq!(status, 200, "{deleted}");
    assert_eq!(deleted["id"], "dynamic");
    assert_eq!(deleted["removed"], true);
    assert_eq!(hub.get_admin("/v1/webhooks/dynamic").await.0, 404);
    assert_eq!(hub.delete_admin("/v1/webhooks/dynamic").await.0, 404);
}

#[tokio::test]
async fn admin_lists_sanitized_subscriptions_and_revokes_by_id() {
    let hub = start_with_config(|_| {}).await;
    let id = "sub_0123456789abcdef0123456789abcdef";
    let filter =
        EventFilter::parse(EventName::TaskFailed, &json!({"space_id": "general"})).unwrap();
    hub.store()
        .put_mcp_event_subscription(
            NewSubscription {
                id: id.to_owned(),
                principal_kind: EventPrincipalKind::Admin,
                principal_id: "adm_test_000000000".to_owned(),
                event_name: EventName::TaskFailed,
                filter,
                callback_url: "https://hooks.example.test/mcp".to_owned(),
                signing_key: WebhookSigningKey::from_bytes(vec![9_u8; 32]).unwrap(),
                expires_at_ms: 1_900_000_000_000,
            },
            100,
        )
        .await
        .unwrap();
    let (status, body) = hub.get_admin("/v1/event-subscriptions").await;
    assert_eq!(status, 200, "{body}");
    let subscriptions = body["subscriptions"].as_array().unwrap();
    assert_eq!(subscriptions.len(), 1);
    let record = &subscriptions[0];
    assert_eq!(record["id"], id);
    assert_eq!(record["principalKind"], "admin");
    assert_eq!(record["principalId"], "adm_test_000000000");
    assert_eq!(record["eventName"], "task.failed");
    assert_eq!(record["filter"]["spaceId"], "general");
    assert_eq!(record["callbackUrl"], "https://hooks.example.test/mcp");
    assert_eq!(record["expiresAtMs"], 1_900_000_000_000_i64);
    assert!(record["revokedAtMs"].is_null());
    assert!(record.get("secret").is_none());
    assert!(!body.to_string().contains("whsec_"));

    let (status, body) = hub
        .delete_admin(&format!("/v1/event-subscriptions/{id}"))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["id"], id);
    assert_eq!(body["removed"], true);
    let (status, body) = hub
        .delete_admin(&format!("/v1/event-subscriptions/{id}"))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["removed"], false);
    let (status, body) = hub.get_admin("/v1/event-subscriptions").await;
    assert_eq!(status, 200, "{body}");
    assert!(body["subscriptions"][0]["revokedAtMs"].as_i64().is_some());
    assert_eq!(
        hub.delete_admin("/v1/event-subscriptions/sub_ffffffffffffffffffffffffffffffff")
            .await
            .0,
        404
    );
    assert_eq!(hub.delete_admin("/v1/event-subscriptions/bad").await.0, 400);
}

#[tokio::test]
async fn unreadable_dynamic_webhook_secret_is_an_internal_error_not_not_found() {
    let hub = start_with_config(|_| {}).await;
    let create_body = json!({
        "id": "sealed",
        "url": "https://hooks.example.test/sealed",
        "events": ["task.failed"],
        "secret": "top-secret",
    })
    .to_string();
    let (status, body) = hub
        .post_admin("/v1/webhooks", None, Some(&create_body))
        .await;
    assert_eq!(status, 201, "{body}");
    hub.store()
        .execute_test_sql(
            "UPDATE webhooks SET secret_ciphertext = zeroblob(32) WHERE id = 'sealed'".to_owned(),
        )
        .await
        .unwrap();

    let (status, body) = hub.post_admin("/v1/webhooks/sealed/test", None, None).await;
    assert_eq!(status, 500, "{body}");
    assert_eq!(body["error"], "InternalError", "{body}");
    let (status, body) = hub
        .post_admin("/v1/webhooks/missing/test", None, None)
        .await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["error"], "NotFound", "{body}");
}

#[tokio::test]
async fn partial_filter_patches_merge_without_clobbering_other_fields() {
    let hub = start_with_config(|_| {}).await;
    let create_body = json!({
        "id": "dynamic",
        "url": "https://hooks.example.test/dynamic",
        "events": ["task.failed"],
        "spaceId": "general",
    })
    .to_string();
    let (status, body) = hub
        .post_admin("/v1/webhooks", None, Some(&create_body))
        .await;
    assert_eq!(status, 201, "{body}");

    let (status, body) = hub
        .patch_admin(
            "/v1/webhooks/dynamic",
            Some(r#"{"taskId":"0000000000000001"}"#),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["spaceId"], "general");
    assert_eq!(body["taskId"], "0000000000000001");

    let (status, body) = hub
        .patch_admin("/v1/webhooks/dynamic", Some(r#"{"spaceId":null}"#))
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(body["spaceId"].is_null());
    assert_eq!(body["taskId"], "0000000000000001");

    let (status, body) = hub
        .patch_admin(
            "/v1/webhooks/dynamic",
            Some(r#"{"workerId":"0000000000000002"}"#),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["taskId"], "0000000000000001");
    assert_eq!(body["workerId"], "0000000000000002");

    let (status, body) = hub
        .patch_admin("/v1/webhooks/dynamic", Some(r#"{"spaceId":"bad space"}"#))
        .await;
    assert_eq!(status, 400, "{body}");
    let (_, unchanged) = hub.get_admin("/v1/webhooks/dynamic").await;
    assert_eq!(unchanged["taskId"], "0000000000000001");
    assert_eq!(unchanged["workerId"], "0000000000000002");

    let ((status_a, body_a), (status_b, body_b)) = tokio::join!(
        hub.patch_admin("/v1/webhooks/dynamic", Some(r#"{"spaceId":"general"}"#),),
        hub.patch_admin(
            "/v1/webhooks/dynamic",
            Some(r#"{"taskId":"0000000000000003"}"#),
        )
    );
    assert_eq!(status_a, 200, "{body_a}");
    assert_eq!(status_b, 200, "{body_b}");
    let (status, merged) = hub.get_admin("/v1/webhooks/dynamic").await;
    assert_eq!(status, 200, "{merged}");
    assert_eq!(merged["spaceId"], "general");
    assert_eq!(merged["taskId"], "0000000000000003");
    assert_eq!(merged["workerId"], "0000000000000002");
}

#[tokio::test]
async fn dynamic_webhook_headers_validate_redact_apply_and_clear() {
    let (base, mut seen) = start_mock().await;
    let hub = start_with_config(|_| {}).await;
    let create_body = json!({
        "id": "headed",
        "url": format!("{base}/headed"),
        "events": ["inbox.attention_required"],
        "headers": {
            "X-Tenant": "secret-tenant-value",
            "X-API-Key": "secret-api-key",
        },
    })
    .to_string();
    let (status, created) = hub
        .post_admin("/v1/webhooks", None, Some(&create_body))
        .await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(
        created["headerNames"],
        json!(["X-API-Key", "X-Tenant"]),
        "{created}"
    );
    let rendered = created.to_string();
    for leaked in ["secret-tenant-value", "secret-api-key"] {
        assert!(!rendered.contains(leaked), "{leaked}: {rendered}");
    }
    let (_, listed) = hub.get_admin("/v1/webhooks").await;
    assert_eq!(
        listed["webhooks"][0]["headerNames"],
        json!(["X-API-Key", "X-Tenant"])
    );
    assert!(!listed.to_string().contains("secret-api-key"));

    for invalid in [
        json!({"Host": "example.com"}),
        json!({"Content-Type": "text/plain"}),
        json!({"X-A": "1", "x-a": "2"}),
        json!({"X-A": "1", "X-B": "2", "X-C": "3"}),
        json!({"Bad Name": "v"}),
        json!({"X-A": "line\nbreak"}),
        json!({"X-A": ""}),
    ] {
        let body = json!({
            "id": "invalid",
            "url": format!("{base}/invalid"),
            "events": ["task.failed"],
            "headers": invalid,
        })
        .to_string();
        let (status, response) = hub.post_admin("/v1/webhooks", None, Some(&body)).await;
        assert_eq!(status, 400, "{invalid}: {response}");
    }

    let (status, tested) = hub.post_admin("/v1/webhooks/headed/test", None, None).await;
    assert_eq!(status, 200, "{tested}");
    let captured = recv(&mut seen).await;
    assert_eq!(captured.header("x-api-key"), Some("secret-api-key"));
    assert_eq!(captured.header("x-tenant"), Some("secret-tenant-value"));
    assert_eq!(captured.json()["name"], "webhook.test");
    assert_quiet(&mut seen).await;

    let (status, replaced) = hub
        .patch_admin(
            "/v1/webhooks/headed",
            Some(r#"{"headers":{"X-Only":"one"}}"#),
        )
        .await;
    assert_eq!(status, 200, "{replaced}");
    assert_eq!(replaced["headerNames"], json!(["X-Only"]));

    let (status, patched) = hub
        .patch_admin(
            "/v1/webhooks/headed",
            Some(r#"{"headersPatch":{"set":{"X-Second":"two"},"clear":["X-Only"]}}"#),
        )
        .await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["headerNames"], json!(["X-Second"]));

    let (status, precedence) = hub
        .patch_admin(
            "/v1/webhooks/headed",
            Some(
                r#"{"headers":{"X-Ignored":"ignored"},"headersPatch":{"set":{"X-Wins":"winner"}}}"#,
            ),
        )
        .await;
    assert_eq!(status, 200, "{precedence}");
    assert_eq!(precedence["headerNames"], json!(["X-Second", "X-Wins"]));

    let (status, cleared) = hub
        .patch_admin("/v1/webhooks/headed", Some(r#"{"headers":null}"#))
        .await;
    assert_eq!(status, 200, "{cleared}");
    assert_eq!(cleared["headerNames"], json!([]));
    let _ = hub.delete_admin("/v1/webhooks/headed").await;
}

#[tokio::test]
async fn static_webhook_shadows_same_id_dynamic_row_until_static_is_removed() {
    let (base, mut seen) = start_mock().await;
    let dynamic_hub = start_with_config(|_| {}).await;
    let create_body = json!({
        "id": "shadowed",
        "url": format!("{base}/dynamic"),
        "events": ["inbox.attention_required"],
        "secret": "dynamic-secret",
        "bearerToken": "dynamic-bearer",
        "headers": {"X-Source": "dynamic-header-value"},
    })
    .to_string();
    let (status, created) = dynamic_hub
        .post_admin("/v1/webhooks", None, Some(&create_body))
        .await;
    assert_eq!(status, 201, "{created}");
    let store = dynamic_hub.store().clone();

    let config = load_yaml(&format!(
        "webhooks:\n\
         \x20 - id: shadowed\n\
         \x20   url: {base}/static\n\
         \x20   secret: static-secret\n\
         \x20   bearerToken: static-bearer\n\
         \x20   headers:\n\
         \x20     X-Source: static-header-value\n\
         \x20   events: [inbox.attention_required]\n"
    ));
    let shadowed = start_with_store(store.clone(), move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;

    let (status, listed) = shadowed.get_admin("/v1/webhooks").await;
    assert_eq!(status, 200, "{listed}");
    let webhooks = listed["webhooks"].as_array().unwrap();
    assert_eq!(webhooks.len(), 1, "{listed}");
    assert_eq!(webhooks[0]["id"], "shadowed");
    assert_eq!(webhooks[0]["source"], "static");
    assert_eq!(webhooks[0]["url"], format!("{base}/static"));
    assert_eq!(webhooks[0]["hasSecret"], true);
    assert_eq!(webhooks[0]["hasBearerToken"], true);
    assert_eq!(webhooks[0]["headerNames"], json!(["X-Source"]));
    for leaked in [
        "dynamic-secret",
        "dynamic-bearer",
        "dynamic-header-value",
        "static-secret",
        "static-bearer",
        "static-header-value",
    ] {
        assert!(!listed.to_string().contains(leaked), "{leaked}: {listed}");
    }
    assert_eq!(
        shadowed
            .patch_admin("/v1/webhooks/shadowed", Some(r#"{"enabled":false}"#))
            .await
            .0,
        409
    );
    assert_eq!(shadowed.delete_admin("/v1/webhooks/shadowed").await.0, 409);

    let (status, tested) = shadowed
        .post_admin("/v1/webhooks/shadowed/test", None, None)
        .await;
    assert_eq!(status, 200, "{tested}");
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/static");
    assert_eq!(
        captured.header("authorization"),
        Some("Bearer static-bearer")
    );
    assert_eq!(captured.header("x-source"), Some("static-header-value"));
    verify_signature(&captured, b"static-secret");
    assert_quiet(&mut seen).await;

    let (_worker_id, credential, mut socket, connection) = shadowed.enrolled().await;
    let task_id = shadowed
        .claim_one(
            &mut socket,
            &credential,
            &connection,
            "shadowed-webhook-task",
        )
        .await;
    let (status, body) = shadowed
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("shadowed-notice"),
            Some(&json!({"taskId": task_id, "markdown": "notice"}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/static");
    assert_eq!(captured.header("x-source"), Some("static-header-value"));
    verify_signature(&captured, b"static-secret");
    assert_quiet(&mut seen).await;

    let restored = start_with_store(store, |hub_config| hub_config.webhooks.clear()).await;
    let (status, listed) = restored.get_admin("/v1/webhooks").await;
    assert_eq!(status, 200, "{listed}");
    let webhooks = listed["webhooks"].as_array().unwrap();
    assert_eq!(webhooks.len(), 1, "{listed}");
    assert_eq!(webhooks[0]["id"], "shadowed");
    assert_eq!(webhooks[0]["source"], "dynamic");
    assert_eq!(webhooks[0]["url"], format!("{base}/dynamic"));
    assert_eq!(webhooks[0]["headerNames"], json!(["X-Source"]));
    assert_eq!(
        restored.get_admin("/v1/webhooks/shadowed").await.1["source"],
        "dynamic"
    );

    let (status, tested) = restored
        .post_admin("/v1/webhooks/shadowed/test", None, None)
        .await;
    assert_eq!(status, 200, "{tested}");
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/dynamic");
    assert_eq!(
        captured.header("authorization"),
        Some("Bearer dynamic-bearer")
    );
    assert_eq!(captured.header("x-source"), Some("dynamic-header-value"));
    verify_signature(&captured, b"dynamic-secret");
    assert_quiet(&mut seen).await;
}

#[tokio::test]
async fn dynamic_webhook_validation_is_atomic_and_errors_never_echo_material() {
    let hub = start_with_config(|_| {}).await;
    let create_body = json!({
        "id": "baseline",
        "url": "https://hooks.example.test/baseline",
        "events": ["task.failed"],
        "spaceId": "general",
        "secret": "baseline-secret-sentinel",
        "bearerToken": "baseline-bearer-sentinel",
        "headers": {"X-Existing": "baseline-header-sentinel"},
    })
    .to_string();
    let (status, created) = hub
        .post_admin("/v1/webhooks", None, Some(&create_body))
        .await;
    assert_eq!(status, 201, "{created}");

    let invalid_creates = [
        (
            json!({
                "id": "Bad!",
                "url": "https://hooks.example.test/hook",
                "events": ["task.failed"],
            }),
            Vec::<&str>::new(),
        ),
        (
            json!({
                "id": "creds",
                "url": "https://url-user-secret-sentinel@hooks.example.test/hook",
                "events": ["task.failed"],
            }),
            vec!["url-user-secret-sentinel"],
        ),
        (
            json!({
                "id": "events-empty",
                "url": "https://hooks.example.test/hook",
                "events": [],
            }),
            Vec::new(),
        ),
        (
            json!({
                "id": "events-duplicate",
                "url": "https://hooks.example.test/hook",
                "events": ["task.failed", "task.failed"],
            }),
            Vec::new(),
        ),
        (
            json!({
                "id": "events-test",
                "url": "https://hooks.example.test/hook",
                "events": ["webhook.test"],
            }),
            Vec::new(),
        ),
        (
            json!({
                "id": "bad-filter",
                "url": "https://hooks.example.test/hook",
                "events": ["task.failed"],
                "taskId": "not-a-task",
            }),
            Vec::new(),
        ),
        (
            json!({
                "id": "bad-secret",
                "url": "https://hooks.example.test/hook",
                "events": ["task.failed"],
                "secret": "whsec_secret-error-sentinel",
            }),
            vec!["secret-error-sentinel"],
        ),
        (
            json!({
                "id": "bad-bearer",
                "url": "https://hooks.example.test/hook",
                "events": ["task.failed"],
                "bearerToken": "bearer-error-sentinel\n",
            }),
            vec!["bearer-error-sentinel"],
        ),
        (
            json!({
                "id": "bad-header",
                "url": "https://hooks.example.test/hook",
                "events": ["task.failed"],
                "headers": {"Host": "header-error-sentinel"},
            }),
            vec!["header-error-sentinel"],
        ),
        (
            json!({
                "id": "too-many-headers",
                "url": "https://hooks.example.test/hook",
                "events": ["task.failed"],
                "headers": {"X-A": "a", "X-B": "b", "X-C": "c"},
            }),
            Vec::new(),
        ),
    ];
    for (body, leaked) in invalid_creates {
        let (status, response) = hub
            .post_admin("/v1/webhooks", None, Some(&body.to_string()))
            .await;
        assert_eq!(status, 400, "{body}: {response}");
        for value in leaked {
            assert!(
                !response.to_string().contains(value),
                "{value} leaked in {response}"
            );
        }
    }

    let invalid_patches = [
        (
            r#"{"url":"https://patch-user-secret-sentinel@hooks.example.test/hook"}"#,
            "patch-user-secret-sentinel",
        ),
        (r#"{"events":[]}"#, ""),
        (r#"{"events":["task.failed","task.failed"]}"#, ""),
        (r#"{"events":["webhook.test"]}"#, ""),
        (r#"{"spaceId":"bad space"}"#, ""),
        (
            r#"{"secret":"whsec_patch-secret-sentinel"}"#,
            "patch-secret-sentinel",
        ),
        (
            r#"{"bearerToken":"patch-bearer-sentinel\n"}"#,
            "patch-bearer-sentinel",
        ),
        (
            r#"{"headers":{"Host":"header-patch-secret-sentinel"}}"#,
            "header-patch-secret-sentinel",
        ),
        (r#"{"headersPatch":{"set":{},"clear":[]}}"#, ""),
        (
            r#"{"headersPatch":{"set":{"X-One":"one","X-Two":"two"}}}"#,
            "",
        ),
        (
            r#"{"headersPatch":{"set":{"Bad Name":"patch-name-sentinel"}}}"#,
            "patch-name-sentinel",
        ),
    ];
    for (body, leaked) in invalid_patches {
        let (status, response) = hub.patch_admin("/v1/webhooks/baseline", Some(body)).await;
        assert_eq!(status, 400, "{body}: {response}");
        if !leaked.is_empty() {
            assert!(
                !response.to_string().contains(leaked),
                "{leaked} leaked in {response}"
            );
        }
    }

    let (status, unchanged) = hub.get_admin("/v1/webhooks/baseline").await;
    assert_eq!(status, 200, "{unchanged}");
    assert_eq!(unchanged["url"], "https://hooks.example.test/baseline");
    assert_eq!(unchanged["events"], json!(["task.failed"]));
    assert_eq!(unchanged["headerNames"], json!(["X-Existing"]));
    assert_eq!(unchanged["hasSecret"], true);
    assert_eq!(unchanged["hasBearerToken"], true);

    let (status, listed) = hub.get_admin("/v1/webhooks").await;
    assert_eq!(status, 200, "{listed}");
    let serialized = listed.to_string();
    for leaked in [
        "baseline-secret-sentinel",
        "baseline-bearer-sentinel",
        "baseline-header-sentinel",
    ] {
        assert!(!serialized.contains(leaked), "{leaked}: {listed}");
    }
}
