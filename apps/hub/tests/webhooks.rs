//! End-to-end outbound webhook tests over a real Hub and a loopback mock receiver:
//! `hub.yaml` validation, event filtering, HMAC-SHA256 signing, stable `eventId`,
//! bounded retries, and non-blocking delivery (`webhooks.md`).

#[path = "common/mod.rs"]
mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{OriginalUri, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Router;
use common::*;
use hub::webhooks::signature_header;
use hub::HubConfig;
use serde_json::{json, Value};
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

    fn event(&self) -> String {
        self.json()["event"].as_str().unwrap().to_owned()
    }
}

struct MockState {
    seen: mpsc::UnboundedSender<Captured>,
    statuses: Mutex<VecDeque<u16>>,
    delay: Duration,
}

async fn hook(
    State(state): State<Arc<MockState>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let status = state.statuses.lock().unwrap().pop_front().unwrap_or(200);
    let _ = state.seen.send(Captured {
        path: uri.path().to_owned(),
        headers,
        body: body.to_vec(),
    });
    if !state.delay.is_zero() {
        tokio::time::sleep(state.delay).await;
    }
    StatusCode::from_u16(status).unwrap()
}

/// Start one loopback mock receiver; requests on any path are captured with that path.
async fn start_mock(
    statuses: &[u16],
    delay: Duration,
) -> (String, mpsc::UnboundedReceiver<Captured>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let state = Arc::new(MockState {
        seen: tx,
        statuses: Mutex::new(statuses.iter().copied().collect()),
        delay,
    });
    let router = Router::new().fallback(hook).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (format!("http://{address}"), rx)
}

/// Parse one `hub.yaml` through the real Hub configuration loader.
fn load_yaml(contents: &str) -> Result<HubConfig, hub::ConfigError> {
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
    HubConfig::load(Some(home.path()))
}

async fn recv(seen: &mut mpsc::UnboundedReceiver<Captured>) -> Captured {
    tokio::time::timeout(Duration::from_secs(5), seen.recv())
        .await
        .expect("a webhook delivery arrived in time")
        .expect("the capture channel stays open")
}

async fn collect(seen: &mut mpsc::UnboundedReceiver<Captured>, count: usize) -> Vec<Captured> {
    let mut got = Vec::with_capacity(count);
    for _ in 0..count {
        got.push(recv(seen).await);
    }
    got
}

async fn assert_quiet(seen: &mut mpsc::UnboundedReceiver<Captured>) {
    if let Ok(Some(extra)) = tokio::time::timeout(Duration::from_millis(300), seen.recv()).await {
        panic!(
            "an unexpected extra delivery arrived: {} {}",
            extra.path,
            extra.event()
        );
    }
}

#[test]
fn config_rejects_unsafe_webhook_urls_and_accepts_loopback() {
    let unsafe_config = load_yaml(
        "webhooks:\n  - id: ops\n    url: http://hooks.example.com/myrlet\n    events: [task.failed]\n",
    );
    assert!(
        matches!(unsafe_config, Err(hub::ConfigError::InvalidWebhook(_))),
        "{unsafe_config:?}"
    );
    let unsafe_config = load_yaml(
        "webhooks:\n  - id: ops\n    url: https://user:password@hooks.example.com/myrlet\n    events: [task.failed]\n",
    );
    assert!(matches!(
        unsafe_config,
        Err(hub::ConfigError::InvalidWebhook(_))
    ));

    let accepted = load_yaml(
        "webhooks:\n  - id: local\n    url: http://127.0.0.1:9000/hook\n    secret: s3cret\n    events: [task.failed]\n",
    )
    .unwrap();
    assert_eq!(accepted.webhooks.len(), 1);
    assert_eq!(accepted.webhooks[0].id, "local");
    assert!(accepted.webhooks[0].enabled);
}

#[tokio::test]
async fn high_signal_events_are_signed_filtered_and_delivered_once() {
    let (base, mut seen) = start_mock(&[], Duration::ZERO).await;
    let yaml = format!(
        "webhooks:\n\
         \x20 - id: all\n\
         \x20   url: {base}/all\n\
         \x20   secret: top-secret\n\
         \x20   events: [task.failed, inbox.decision_created, inbox.message_created, \
         chat.owner_mentioned, worker.offline, worker.pending_approval]\n\
         \x20 - id: failed-only\n\
         \x20   url: {base}/failed\n\
         \x20   events: [task.failed]\n\
         \x20 - id: disabled\n\
         \x20   url: {base}/disabled\n\
         \x20   events: [task.failed]\n\
         \x20   enabled: false\n"
    );
    let config = load_yaml(&yaml).unwrap();
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;

    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "webhook-task")
        .await;

    // One notice, one decision request, and one `@owner` mention from the claimed Task.
    let (status, body) = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("webhook-notice"),
            Some(&json!({"taskId": task_id, "markdown": "notice"}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let (status, body) = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("webhook-decision"),
            Some(
                &json!({
                    "taskId": task_id,
                    "markdown": "choose one",
                    "decision": {"choices": [{"id": "A", "label": "Alpha"}]},
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let (status, body) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("webhook-chat"),
            Some(&json!({"fromTaskId": task_id, "markdown": "@owner please review"}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{body}");

    // An abnormal termination moves the Task to `failed` and raises `task.failed`.
    for report in [
        json!({"seq": 1, "observedAtMs": 1, "event": {"kind": "begin", "roundNumber": 1}}),
        json!({"seq": 2, "observedAtMs": 2, "event": {"kind": "settle", "roundNumber": 1, "reason": "terminated"}}),
    ] {
        let (status, body) = hub
            .post_worker(
                &format!("/v1/worker/tasks/{task_id}/lifecycle"),
                &credential,
                &connection,
                &report.to_string(),
            )
            .await;
        assert_eq!(status, 200, "{body}");
    }

    // A pending Worker approval is high-signal too.
    let (status, body) = hub
        .patch_admin(
            "/v1/settings/security-trust",
            Some(&json!({"requireWorkerApproval": true}).to_string()),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (_pending_worker, _pending_credential) = hub.pair().await;

    // Closing the only connection raises `worker.offline`.
    socket.close(None).await.unwrap();

    // `all` receives 9 events (the default Worker-approval gate also raises
    // `worker.pending_approval` for the first pairing), `failed-only` receives the same
    // task.failed occurrence, and the disabled webhook receives nothing.
    let mut deliveries = collect(&mut seen, 10).await;
    assert_quiet(&mut seen).await;
    deliveries.sort_by(|left, right| left.path.cmp(&right.path));
    let all: Vec<_> = deliveries.iter().filter(|c| c.path == "/all").collect();
    let failed: Vec<_> = deliveries.iter().filter(|c| c.path == "/failed").collect();
    assert_eq!(
        all.len(),
        9,
        "{:?}",
        all.iter().map(|c| c.event()).collect::<Vec<_>>()
    );
    assert_eq!(failed.len(), 1);
    assert!(deliveries.iter().all(|c| c.path != "/disabled"));

    let mut events: Vec<_> = all.iter().map(|c| c.event()).collect();
    events.sort();
    assert_eq!(
        events,
        vec![
            "chat.owner_mentioned",
            "inbox.decision_created",
            "inbox.message_created",
            "inbox.message_created",
            "inbox.message_created",
            "task.failed",
            "worker.offline",
            "worker.pending_approval",
            "worker.pending_approval",
        ]
    );

    // `all` is signed over the exact body bytes.
    for captured in &all {
        let expected = signature_header("top-secret", &captured.body);
        assert_eq!(
            captured.header("x-myrlet-signature-256"),
            Some(expected.as_str())
        );
        let body = captured.json();
        assert_eq!(
            body["eventId"],
            captured.header("x-myrlet-event-id").unwrap()
        );
        assert!(body["eventId"].as_str().unwrap().starts_with("evt_"));
        assert!(body["createdAtMs"].as_i64().unwrap() > 0);
    }
    // `failed-only` has no secret and is delivered unsigned.
    let failed_task = failed[0];
    assert_eq!(failed_task.header("x-myrlet-signature-256"), None);
    assert_eq!(failed_task.event(), "task.failed");
    let all_task_failed = all
        .iter()
        .find(|c| c.event() == "task.failed")
        .expect("task.failed delivered to all");
    assert_eq!(
        failed_task.header("x-myrlet-event-id"),
        all_task_failed.header("x-myrlet-event-id"),
        "one occurrence shares its stable eventId across webhooks"
    );
    assert_eq!(failed_task.json()["data"]["taskId"], task_id);

    // The configured secret never appears in a plain API response.
    let (_, workers) = hub.get_admin("/v1/workers").await;
    assert!(!workers.to_string().contains("top-secret"));
    let (_, health) = hub.get_admin("/v1/health").await;
    assert!(!health.to_string().contains("top-secret"));
    let _ = worker_id;
}

#[tokio::test]
async fn failed_lifecycle_dispatches_one_task_failed_webhook() {
    let (base, mut seen) = start_mock(&[], Duration::ZERO).await;
    let yaml =
        format!("webhooks:\n  - id: failed\n    url: {base}/failed\n    events: [task.failed]\n");
    let config = load_yaml(&yaml).unwrap();
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "failed-webhook-task")
        .await;

    // A terminated settlement enters failed, then Finish confirms handling ended.
    for report in [
        json!({"seq": 1, "observedAtMs": 1, "event": {"kind": "begin", "roundNumber": 1}}),
        json!({"seq": 2, "observedAtMs": 2, "event": {"kind": "settle", "roundNumber": 1, "reason": "terminated"}}),
        json!({"seq": 3, "observedAtMs": 3, "event": {"kind": "finish"}}),
    ] {
        let (status, body) = hub
            .post_worker(
                &format!("/v1/worker/tasks/{task_id}/lifecycle"),
                &credential,
                &connection,
                &report.to_string(),
            )
            .await;
        assert_eq!(status, 200, "{body}");
    }

    let failed = recv(&mut seen).await;
    assert_eq!(failed.path, "/failed");
    assert_eq!(failed.event(), "task.failed");
    assert_eq!(failed.json()["data"]["taskId"], task_id);
    assert_quiet(&mut seen).await;
}

#[tokio::test]
async fn a_slow_receiver_does_not_block_the_hub_request_path() {
    let (base, mut seen) = start_mock(&[], Duration::from_millis(1_500)).await;
    let yaml = format!(
        "webhooks:\n  - id: slow\n    url: {base}/slow\n    events: [inbox.message_created]\n"
    );
    let config = load_yaml(&yaml).unwrap();
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "slow-webhook-task")
        .await;

    let started = Instant::now();
    let (status, body) = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("slow-webhook-notice"),
            Some(&json!({"taskId": task_id, "markdown": "notice"}).to_string()),
        )
        .await;
    let elapsed = started.elapsed();
    assert_eq!(status, 201, "{body}");
    assert!(
        elapsed < Duration::from_millis(1_000),
        "the Hub request must not wait for the slow webhook: {elapsed:?}"
    );
    recv(&mut seen).await;
}

#[tokio::test]
async fn a_non_2xx_retry_reuses_the_same_event_id() {
    let (base, mut seen) = start_mock(&[500, 200], Duration::ZERO).await;
    let yaml = format!(
        "webhooks:\n  - id: retry\n    url: {base}/retry\n    events: [inbox.message_created]\n"
    );
    let config = load_yaml(&yaml).unwrap();
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "retry-webhook-task")
        .await;
    let (status, body) = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("retry-webhook-notice"),
            Some(&json!({"taskId": task_id, "markdown": "notice"}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{body}");

    let first = recv(&mut seen).await;
    let second = recv(&mut seen).await;
    assert_eq!(
        first.header("x-myrlet-event-id"),
        second.header("x-myrlet-event-id")
    );
    assert_eq!(first.body, second.body);
    assert_quiet(&mut seen).await;
}

#[tokio::test]
async fn admin_webhook_test_and_delivery_receipts_routes() {
    let (base, mut seen) = start_mock(&[500], Duration::ZERO).await;
    let yaml = format!(
        "webhooks:\n\
         \x20 - id: ops\n\
         \x20   url: {base}/hook\n\
         \x20   secret: top-secret\n\
         \x20   events: [task.failed]\n\
         \x20 - id: off\n\
         \x20   url: {base}/off\n\
         \x20   events: [task.failed]\n\
         \x20   enabled: false\n"
    );
    let config = load_yaml(&yaml).unwrap();
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;

    let (status, _) = hub
        .request("POST", "/v1/webhooks/ops/test", None, None, None)
        .await;
    assert_eq!(status, 401);
    let (status, _) = hub
        .request("GET", "/v1/webhook-deliveries", None, None, None)
        .await;
    assert_eq!(status, 401);

    let (_worker_id, credential, _socket, _connection) = hub.enrolled().await;
    let (status, _) = hub
        .request(
            "POST",
            "/v1/webhooks/ops/test",
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(status, 403);
    let (status, _) = hub
        .request(
            "GET",
            "/v1/webhook-deliveries",
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(status, 403);

    let (status, body) = hub.post_admin("/v1/webhooks/Bad!/test", None, None).await;
    assert_eq!(status, 400, "{body}");
    let (status, body) = hub
        .post_admin("/v1/webhooks/missing/test", None, None)
        .await;
    assert_eq!(status, 404, "{body}");

    let (status, body) = hub.post_admin("/v1/webhooks/ops/test", None, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["webhookId"], "ops");
    let event_id = body["eventId"].as_str().unwrap().to_owned();
    assert!(event_id.starts_with("evt_"), "{event_id}");
    assert_eq!(body["statusCode"], 500);
    assert!(body["latencyMs"].is_u64(), "{body}");
    assert_eq!(body["error"], "non-2xx response");

    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/hook");
    assert_eq!(captured.header("x-myrlet-event"), Some("webhook.test"));
    assert_eq!(
        captured.header("x-myrlet-event-id"),
        Some(event_id.as_str())
    );
    assert_eq!(captured.json()["event"], "webhook.test");
    assert_eq!(
        captured.header("x-myrlet-signature-256"),
        Some(signature_header("top-secret", &captured.body).as_str())
    );

    // An explicit test also reaches a disabled entry, unsigned when it has no secret.
    let (status, body) = hub.post_admin("/v1/webhooks/off/test", None, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["statusCode"], 200);
    assert!(body["error"].is_null(), "{body}");
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/off");
    assert_eq!(captured.header("x-myrlet-signature-256"), None);

    let (status, body) = hub.get_admin("/v1/webhook-deliveries").await;
    assert_eq!(status, 200, "{body}");
    let serialized = body.to_string();
    assert!(!serialized.contains("top-secret"), "{serialized}");
    let deliveries = body["deliveries"].as_array().unwrap();
    assert_eq!(deliveries.len(), 2);
    assert_eq!(deliveries[0]["webhookId"], "off");
    assert_eq!(deliveries[1]["webhookId"], "ops");
    assert_eq!(deliveries[1]["eventId"], event_id);
    assert_eq!(deliveries[1]["eventType"], "webhook.test");
    assert_eq!(deliveries[1]["attempts"], 1);
    assert_eq!(deliveries[1]["statusCode"], 500);
    assert_eq!(deliveries[1]["error"], "non-2xx response");
    assert!(deliveries[1]["timestampMs"].as_i64().unwrap() > 0);
    assert_quiet(&mut seen).await;
}
