//! End-to-end outbound notification tests over a real Hub and loopback mock receiver:
//! `hub.yaml` validation, unified Standard Webhooks delivery, filtering, signatures,
//! stable `eventId`, bounded retries, connectivity test, and recent receipts.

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
        self.json()["name"].as_str().unwrap().to_owned()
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

struct BlockingMockState {
    seen: mpsc::UnboundedSender<Captured>,
    release: tokio::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

async fn blocking_hook(
    State(state): State<Arc<BlockingMockState>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let _ = state.seen.send(Captured {
        path: uri.path().to_owned(),
        headers,
        body: body.to_vec(),
    });
    let release = state.release.lock().await.take();
    if let Some(release) = release {
        let _ = release.await;
    }
    StatusCode::OK
}

async fn start_blocking_mock() -> (
    String,
    mpsc::UnboundedReceiver<Captured>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (seen_tx, seen_rx) = mpsc::unbounded_channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let state = Arc::new(BlockingMockState {
        seen: seen_tx,
        release: tokio::sync::Mutex::new(Some(release_rx)),
    });
    let router = Router::new().fallback(blocking_hook).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (format!("http://{address}"), seen_rx, release_tx)
}

fn yaml_home(contents: &str) -> tempfile::TempDir {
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
    home
}

fn load_yaml(contents: &str) -> Result<HubConfig, hub::ConfigError> {
    HubConfig::load(Some(yaml_home(contents).path()))
}

#[test]
fn invalid_webhook_yaml_never_echoes_input_in_logs_or_stderr() {
    for yaml in [
        "webhooks:\n  - {id: demo, secret: snippet-sentinel, headers: [}\n",
        "webhooks:\n  - {id: demo, bearerToken: snippet-sentinel, enabled: scalar-sentinel}\n",
    ] {
        let home = yaml_home(yaml);
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_hub"))
            .env("MYRLET_HOME", home.path())
            .env("RUST_LOG", "error")
            .output()
            .unwrap();
        assert!(!output.status.success());
        for stream in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(stream);
            assert!(
                text.contains("hub/hub.yaml is not valid YAML: line ")
                    && text.contains(", column "),
                "{text}"
            );
            assert!(!text.contains("sentinel") && !text.contains("bearerToken"));
        }
    }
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
    assert!(matches!(
        unsafe_config,
        Err(hub::ConfigError::InvalidWebhook(_))
    ));
    let unsafe_config = load_yaml(
        "webhooks:\n  - id: ops\n    url: https://user:password@hooks.example.com/myrlet\n    events: [task.failed]\n",
    );
    assert!(matches!(
        unsafe_config,
        Err(hub::ConfigError::InvalidWebhook(_))
    ));
    let accepted = load_yaml(
        "webhooks:\n  - id: local\n    url: http://127.0.0.1:9000/hook\n    secret: s3cret\n    bearerToken: local-token\n    events: [task.failed]\n    spaceId: general\n",
    )
    .unwrap();
    assert_eq!(accepted.webhooks.len(), 1);
    assert_eq!(accepted.webhooks[0].id, "local");
    assert!(accepted.webhooks[0].enabled);
    assert!(!format!("{accepted:?}").contains("local-token"));
    assert_eq!(
        accepted.webhooks[0]
            .filter
            .space_id
            .as_ref()
            .unwrap()
            .as_str(),
        "general"
    );
}

#[tokio::test]
async fn high_signal_events_use_standard_webhooks_and_filters() {
    let (base, mut seen) = start_mock(&[], Duration::ZERO).await;
    let yaml = format!(
        "webhooks:\n\
         \x20 - id: all\n\
         \x20   url: {base}/all\n\
         \x20   secret: top-secret\n\
         \x20   events: [task.failed, task.finished, inbox.attention_required, \
         chat.owner_mentioned, worker.offline, worker.pending_approval]\n\
         \x20 - id: failed-only\n\
         \x20   url: {base}/failed\n\
         \x20   bearerToken: failed-token\n\
         \x20   events: [task.failed]\n\
         \x20 - id: wrong-space\n\
         \x20   url: {base}/wrong-space\n\
         \x20   events: [task.failed]\n\
         \x20   spaceId: other\n\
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

    for (key, body) in [
        (
            "webhook-notice",
            json!({"taskId": task_id, "markdown": "notice"}),
        ),
        (
            "webhook-decision",
            json!({
                "taskId": task_id,
                "markdown": "choose one",
                "decision": {"choices": [{"id": "A", "label": "Alpha"}]},
            }),
        ),
    ] {
        let (status, response) = hub
            .request(
                "POST",
                "/v1/inbox",
                Some(&credential),
                Some(key),
                Some(&body.to_string()),
            )
            .await;
        assert_eq!(status, 201, "{response}");
    }
    let (status, response) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("webhook-chat"),
            Some(&json!({"fromTaskId": task_id, "markdown": "@owner please review"}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{response}");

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

    let (_pending_worker, _pending_credential) = hub.pair().await;
    socket.close(None).await.unwrap();

    let mut deliveries = collect(&mut seen, 9).await;
    assert_quiet(&mut seen).await;
    deliveries.sort_by(|left, right| left.path.cmp(&right.path));
    let all: Vec<_> = deliveries.iter().filter(|c| c.path == "/all").collect();
    let failed: Vec<_> = deliveries.iter().filter(|c| c.path == "/failed").collect();
    assert_eq!(
        all.len(),
        8,
        "{:?}",
        all.iter().map(|c| c.event()).collect::<Vec<_>>()
    );
    assert_eq!(failed.len(), 1);
    assert!(deliveries.iter().all(|c| c.path != "/disabled"));
    assert!(deliveries.iter().all(|c| c.path != "/wrong-space"));

    let mut events: Vec<_> = all.iter().map(|c| c.event()).collect();
    events.sort();
    assert_eq!(
        events,
        vec![
            "chat.owner_mentioned",
            "inbox.attention_required",
            "inbox.attention_required",
            "inbox.attention_required",
            "task.failed",
            "worker.offline",
            "worker.pending_approval",
            "worker.pending_approval",
        ]
    );

    for captured in &all {
        let body = captured.json();
        let event_id = body["eventId"].as_str().unwrap();
        let timestamp: i64 = captured
            .header("webhook-timestamp")
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(captured.header("webhook-id"), Some(event_id));
        assert!(event_id.starts_with("evt_"));
        assert_eq!(body["name"], captured.event());
        assert!(body["timestamp"].as_str().unwrap().contains('T'));
        assert_eq!(body["cursor"], Value::Null);
        assert_eq!(
            captured.header("webhook-signature"),
            Some(signature_header(b"top-secret", event_id, timestamp, &captured.body).as_str())
        );
        assert_eq!(captured.header("x-myrlet-signature-256"), None);
        assert_eq!(captured.header("x-myrlet-event"), None);
        assert_eq!(captured.header("x-myrlet-event-id"), None);
    }
    let failed_task = failed[0];
    assert_eq!(
        failed_task.header("authorization"),
        Some("Bearer failed-token")
    );
    assert_eq!(failed_task.header("webhook-signature"), None);
    assert_eq!(failed_task.event(), "task.failed");
    let all_task_failed = all
        .iter()
        .find(|c| c.event() == "task.failed")
        .expect("task.failed delivered to all");
    assert_eq!(
        failed_task.header("webhook-id"),
        all_task_failed.header("webhook-id"),
        "one occurrence shares its stable eventId across webhooks"
    );
    assert_eq!(failed_task.json()["data"]["task_id"], task_id);
    assert_eq!(failed_task.json()["data"]["space_id"], "general");
    assert_eq!(failed_task.json()["data"]["failure_category"], "terminated");

    let (_, workers) = hub.get_admin("/v1/workers").await;
    assert!(!workers.to_string().contains("top-secret"));
    assert!(!workers.to_string().contains("failed-token"));
    let (_, health) = hub.get_admin("/v1/health").await;
    assert!(!health.to_string().contains("top-secret"));
    assert!(!health.to_string().contains("failed-token"));
    let _ = worker_id;
}

#[tokio::test]
async fn chat_escalations_emit_the_expected_attention_notification_payloads() {
    let (base, mut seen) = start_mock(&[], Duration::ZERO).await;
    let yaml = format!(
        "webhooks:\n  - id: attention\n    url: {base}/attention\n    \
         events: [inbox.attention_required, chat.owner_mentioned]\n"
    );
    let config = load_yaml(&yaml).unwrap();
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;

    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "notify-task")
        .await;

    // A Task-sender @admin escalation emits one Inbox attention occurrence and one
    // chat owner-mention occurrence for the same committed row.
    let (status, escalated) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("notify-admin-escalation"),
            Some(
                &json!({"markdown": "needs an operator @admin", "fromTaskId": task_id}).to_string(),
            ),
        )
        .await;
    assert_eq!(status, 201, "{escalated}");
    let message_id = escalated["id"].as_str().unwrap().to_owned();

    let first = recv(&mut seen).await;
    let second = recv(&mut seen).await;
    let mut delivered = [first, second];
    delivered.sort_by_key(|captured| captured.event());
    assert_eq!(delivered[0].event(), "chat.owner_mentioned");
    assert_eq!(delivered[1].event(), "inbox.attention_required");

    let chat = delivered[0].json();
    assert_eq!(chat["data"]["message_id"], message_id);
    assert_eq!(chat["data"]["space_id"], "general");
    assert_eq!(chat["data"]["task_id"], task_id);
    assert_eq!(chat["data"]["mentions"], json!(["admin"]));

    let inbox = delivered[1].json();
    assert_eq!(inbox["data"]["message_id"], message_id);
    assert_eq!(inbox["data"]["space_id"], "general");
    assert_eq!(inbox["data"]["task_id"], task_id);
    assert_eq!(inbox["data"]["attention_kind"], "unread_message");

    // A Task decision in Space Chat without a mention emits one decision-request attention
    // occurrence and no owner-mention occurrence.
    let (status, decision) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("notify-chat-decision"),
            Some(
                &json!({
                    "markdown": "choose one",
                    "fromTaskId": task_id,
                    "decision": {"choices": []},
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(status, 201, "{decision}");
    let decision_id = decision["id"].as_str().unwrap().to_owned();
    let attention = recv(&mut seen).await;
    assert_eq!(attention.event(), "inbox.attention_required");
    assert_eq!(attention.json()["data"]["message_id"], decision_id);
    assert_eq!(
        attention.json()["data"]["attention_kind"],
        "decision_request"
    );
    assert_quiet(&mut seen).await;

    // Lifecycle writes after creation never emit another attention notification.
    let (status, marked) = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{message_id}"),
            Some(ADMIN),
            Some("notify-mark"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(status, 200, "{marked}");
    let (status, withdrawn) = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{decision_id}"),
            Some(&credential),
            Some("notify-withdraw"),
            Some(r#"{"withdraw":true}"#),
        )
        .await;
    assert_eq!(status, 200, "{withdrawn}");
    assert_quiet(&mut seen).await;

    // A standalone Admin @owner post emits only chat.owner_mentioned with a null task_id.
    let (status, standalone) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(ADMIN),
            Some("notify-standalone-owner"),
            Some(r#"{"markdown":"operator note @owner"}"#),
        )
        .await;
    assert_eq!(status, 201, "{standalone}");
    let mention = recv(&mut seen).await;
    assert_eq!(mention.event(), "chat.owner_mentioned");
    assert_eq!(
        mention.json()["data"]["message_id"],
        standalone["id"].as_str().unwrap()
    );
    assert_eq!(mention.json()["data"]["space_id"], "general");
    assert_eq!(mention.json()["data"]["task_id"], Value::Null);
    assert_eq!(mention.json()["data"]["mentions"], json!(["owner"]));
    assert_quiet(&mut seen).await;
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
    assert_eq!(failed.json()["data"]["task_id"], task_id);
    assert_quiet(&mut seen).await;
}

#[tokio::test]
async fn a_slow_receiver_does_not_block_the_hub_request_path() {
    let (base, mut seen) = start_mock(&[], Duration::from_millis(1_500)).await;
    let yaml = format!(
        "webhooks:\n  - id: slow\n    url: {base}/slow\n    events: [inbox.attention_required]\n"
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
async fn a_non_2xx_retry_reuses_the_same_event_id_and_body() {
    let (base, mut seen) = start_mock(&[500, 200], Duration::ZERO).await;
    let yaml = format!(
        "webhooks:\n  - id: retry\n    url: {base}/retry\n    events: [inbox.attention_required]\n"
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
    assert_eq!(first.header("webhook-id"), second.header("webhook-id"));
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
         \x20   bearerToken: ops-bearer-token\n\
         \x20   events: [task.failed]\n\
         \x20 - id: off\n\
         \x20   url: {base}/off\n\
         \x20   bearerToken: off-bearer-token\n\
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
    assert!(event_id.starts_with("evt_"));
    assert_eq!(body["statusCode"], 500);
    assert!(body["latencyMs"].is_u64(), "{body}");
    assert_eq!(body["error"], "non-2xx response");

    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/hook");
    assert_eq!(
        captured.header("authorization"),
        Some("Bearer ops-bearer-token")
    );
    assert_eq!(captured.header("webhook-id"), Some(event_id.as_str()));
    let timestamp: i64 = captured
        .header("webhook-timestamp")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(captured.json()["name"], "webhook.test");
    assert_eq!(captured.json()["cursor"], Value::Null);
    assert_eq!(
        captured.header("webhook-signature"),
        Some(signature_header(b"top-secret", &event_id, timestamp, &captured.body).as_str())
    );

    let (status, body) = hub.post_admin("/v1/webhooks/off/test", None, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["statusCode"], 200);
    assert!(body["error"].is_null(), "{body}");
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/off");
    assert_eq!(
        captured.header("authorization"),
        Some("Bearer off-bearer-token")
    );
    assert_eq!(captured.header("webhook-signature"), None);

    let (status, body) = hub.get_admin("/v1/webhook-deliveries").await;
    assert_eq!(status, 200, "{body}");
    let serialized = body.to_string();
    for leaked in ["top-secret", "ops-bearer-token", "off-bearer-token"] {
        assert!(!serialized.contains(leaked), "{leaked}: {serialized}");
    }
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

#[tokio::test]
async fn explicit_webhook_tests_release_command_permits_and_use_their_own_pool() {
    let (base, mut seen, release) = start_blocking_mock().await;
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/webhooks",
            None,
            Some(
                &json!({
                    "id": "ops",
                    "url": format!("{base}/hook"),
                    "events": ["task.failed"],
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let command_capacity = hub.state().command_permits.available_permits();
    let test_capacity = hub.state().webhook_test_permits.available_permits();
    let url = format!("{}/v1/webhooks/ops/test", hub.base);
    let first = tokio::spawn(async move {
        let response = reqwest::Client::new()
            .post(url)
            .bearer_auth(ADMIN)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let body = response.json().await.unwrap_or(Value::Null);
        (status, body)
    });
    let captured = recv(&mut seen).await;
    assert_eq!(captured.path, "/hook");
    assert!(
        !first.is_finished(),
        "the target is blocked in outbound I/O"
    );
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity,
        "webhook target I/O must not retain a command permit"
    );
    assert_eq!(
        hub.state().webhook_test_permits.available_permits(),
        test_capacity - 1
    );

    let held = hub
        .state()
        .webhook_test_permits
        .clone()
        .try_acquire_many_owned((test_capacity - 1) as u32)
        .unwrap();
    let saturated = tokio::time::timeout(
        Duration::from_secs(2),
        hub.post_admin("/v1/webhooks/ops/test", None, None),
    )
    .await
    .expect("a saturated webhook test pool must fail immediately");
    assert_eq!(saturated.0, 503, "{}", saturated.1);
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity
    );

    drop(held);
    release.send(()).unwrap();
    let (status, body) = first.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["statusCode"], 200);
    assert_eq!(
        hub.state().webhook_test_permits.available_permits(),
        test_capacity
    );
    assert_quiet(&mut seen).await;
}

#[tokio::test(start_paused = true)]
async fn explicit_webhook_test_times_out_after_ten_seconds_without_retrying() {
    let (base, mut seen) = start_mock(&[], Duration::from_secs(60)).await;
    let yaml = format!(
        "webhooks:\n\
         \x20 - id: slow\n\
         \x20   url: {base}/slow\n\
         \x20   secret: slow-secret\n\
         \x20   bearerToken: slow-bearer\n\
         \x20   headers:\n\
         \x20     X-Source: slow-header\n\
         \x20   events: [task.failed]\n"
    );
    let config = load_yaml(&yaml).unwrap();
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;

    let started = tokio::time::Instant::now();
    let (status, body) = hub.post_admin("/v1/webhooks/slow/test", None, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(started.elapsed(), Duration::from_secs(10));
    assert!(body["statusCode"].is_null(), "{body}");
    assert_eq!(body["error"], "timed out");

    let captured = seen.recv().await.expect("timeout attempt was captured");
    assert_eq!(captured.path, "/slow");
    assert_eq!(captured.header("authorization"), Some("Bearer slow-bearer"));
    assert_eq!(captured.header("x-source"), Some("slow-header"));
    let event_id = captured.json()["eventId"].as_str().unwrap().to_owned();
    let timestamp: i64 = captured
        .header("webhook-timestamp")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        captured.header("webhook-signature"),
        Some(signature_header(b"slow-secret", &event_id, timestamp, &captured.body).as_str())
    );
    assert_quiet(&mut seen).await;

    let (status, receipts) = hub.get_admin("/v1/webhook-deliveries").await;
    assert_eq!(status, 200, "{receipts}");
    let deliveries = receipts["deliveries"].as_array().unwrap();
    assert_eq!(deliveries.len(), 1, "{receipts}");
    assert_eq!(deliveries[0]["webhookId"], "slow");
    assert_eq!(deliveries[0]["eventType"], "webhook.test");
    assert_eq!(deliveries[0]["attempts"], 1);
    assert!(deliveries[0]["statusCode"].is_null(), "{receipts}");
    assert_eq!(deliveries[0]["error"], "timed out");
    let serialized = receipts.to_string();
    for leaked in ["slow-secret", "slow-bearer", "slow-header", "/slow"] {
        assert!(!serialized.contains(leaked), "{leaked}: {receipts}");
    }
}

#[tokio::test(start_paused = true)]
async fn automatic_timeout_retries_stop_after_four_attempts() {
    let (base, mut seen) = start_mock(&[], Duration::from_secs(60)).await;
    let yaml = format!(
        "webhooks:\n\
         \x20 - id: retry-timeout\n\
         \x20   url: {base}/retry-timeout\n\
         \x20   secret: retry-secret\n\
         \x20   events: [worker.pending_approval]\n"
    );
    let config = load_yaml(&yaml).unwrap();
    let hub = start_with_config(move |hub_config| {
        hub_config.webhooks = config.webhooks.clone();
    })
    .await;
    let (_worker_id, _credential) = hub.pair().await;

    let mut ids = Vec::new();
    let mut bodies = Vec::new();
    for _ in 0..4 {
        let captured = tokio::time::timeout(Duration::from_secs(30), seen.recv())
            .await
            .expect("timed-out attempt reached the receiver")
            .expect("capture channel stays open");
        ids.push(captured.header("webhook-id").unwrap().to_owned());
        bodies.push(captured.body);
    }
    assert!(ids.windows(2).all(|pair| pair[0] == pair[1]), "{ids:?}");
    assert!(bodies.windows(2).all(|pair| pair[0] == pair[1]));
    assert_quiet(&mut seen).await;

    tokio::time::sleep(Duration::from_secs(30)).await;
    let (status, receipts) = hub.get_admin("/v1/webhook-deliveries").await;
    assert_eq!(status, 200, "{receipts}");
    let deliveries = receipts["deliveries"].as_array().unwrap();
    assert_eq!(deliveries.len(), 1, "{receipts}");
    assert_eq!(deliveries[0]["webhookId"], "retry-timeout");
    assert_eq!(deliveries[0]["attempts"], 4);
    assert!(deliveries[0]["statusCode"].is_null(), "{receipts}");
    assert_eq!(deliveries[0]["error"], "timed out");
    let serialized = receipts.to_string();
    for leaked in ["retry-secret", "/retry-timeout"] {
        assert!(!serialized.contains(leaked), "{leaked}: {receipts}");
    }
}
