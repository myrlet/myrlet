//! Unit tests for webhook configuration, signing, retry bounds, and non-blocking delivery.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{OriginalUri, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch};

use super::config::{validate, RawWebhook, Webhook, WebhookEvent};
use super::{signature_header, Timing, Webhooks};

fn raw(id: &str, url: &str, events: &[&str]) -> RawWebhook {
    RawWebhook {
        id: id.to_owned(),
        url: url.to_owned(),
        secret: None,
        events: events.iter().map(|event| (*event).to_owned()).collect(),
        enabled: true,
    }
}

fn webhook(
    id: &str,
    url: &str,
    events: &[WebhookEvent],
    secret: Option<&str>,
    enabled: bool,
) -> Webhook {
    let entry = RawWebhook {
        id: id.to_owned(),
        url: url.to_owned(),
        secret: secret.map(str::to_owned),
        events: events
            .iter()
            .map(|event| event.as_str().to_owned())
            .collect(),
        enabled,
    };
    validate(vec![entry]).unwrap().remove(0)
}

#[test]
fn signature_matches_the_rfc_4231_sha256_vector() {
    assert_eq!(
        signature_header("Jefe", b"what do ya want for nothing?"),
        "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
}

#[test]
fn accepts_https_and_loopback_http_targets() {
    for url in [
        "https://hooks.example.com/myrlet",
        "https://127.0.0.1:8443/hook",
        "http://127.0.0.1:9/hook",
        "http://localhost:8080/hook",
        "http://[::1]:8080/hook",
    ] {
        let webhooks = validate(vec![raw("ops", url, &["task.failed"])]).unwrap();
        assert_eq!(webhooks.len(), 1);
        assert!(webhooks[0].enabled);
    }
}

#[test]
fn rejects_unsafe_urls() {
    for url in [
        "http://hooks.example.com/myrlet",
        "http://10.0.0.5/hook",
        "http://169.254.169.254/latest",
        "ftp://hooks.example.com/myrlet",
        "file:///etc/passwd",
        "https://user:password@hooks.example.com/myrlet",
        "/relative/hook",
        "https://",
    ] {
        assert!(
            validate(vec![raw("ops", url, &["task.failed"])]).is_err(),
            "{url} must be rejected"
        );
    }
    let long = format!("https://hooks.example.com/{}", "a".repeat(2048));
    assert!(validate(vec![raw("ops", &long, &["task.failed"])]).is_err());
}

#[test]
fn rejects_bad_subscriptions_ids_and_secrets() {
    assert!(validate(vec![raw("ops", "https://example.com/h", &[])]).is_err());
    assert!(validate(vec![raw(
        "ops",
        "https://example.com/h",
        &["task.failed", "task.failed"]
    )])
    .is_err());
    assert!(validate(vec![raw(
        "ops",
        "https://example.com/h",
        &["activity.updated"]
    )])
    .is_err());
    assert!(validate(vec![raw(
        "Bad ID",
        "https://example.com/h",
        &["task.failed"]
    )])
    .is_err());
    assert!(validate(vec![
        raw("dup", "https://example.com/a", &["task.failed"]),
        raw("dup", "https://example.com/b", &["task.failed"]),
    ])
    .is_err());

    let mut empty_secret = raw("ops", "https://example.com/h", &["task.failed"]);
    empty_secret.secret = Some(String::new());
    assert!(validate(vec![empty_secret]).is_err());

    let mut long_secret = raw("ops", "https://example.com/h", &["task.failed"]);
    long_secret.secret = Some("s".repeat(257));
    assert!(validate(vec![long_secret]).is_err());
}

#[test]
fn debug_never_prints_the_secret() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.secret = Some("top-secret-value".to_owned());
    let webhooks = validate(vec![entry]).unwrap();
    let rendered = format!("{webhooks:?}");
    assert!(rendered.contains("<redacted>"), "{rendered}");
    assert!(!rendered.contains("top-secret-value"), "{rendered}");
}

#[test]
fn yaml_defaults_enabled_true_and_rejects_unknown_keys() {
    let entry: RawWebhook =
        serde_saphyr::from_str("id: ops\nurl: https://example.com/h\nevents: [task.failed]\n")
            .unwrap();
    assert!(entry.enabled);
    let entry: RawWebhook = serde_saphyr::from_str(
        "id: ops\nurl: https://example.com/h\nevents: [task.failed]\nenabled: false\n",
    )
    .unwrap();
    assert!(!entry.enabled);
    let unknown: Result<RawWebhook, _> = serde_saphyr::from_str(
        "id: ops\nurl: https://example.com/h\nevents: [task.failed]\nextra: 1\n",
    );
    assert!(unknown.is_err());
}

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
    /// Queued `(status, Location)` replies; `(200, None)` once the queue is empty.
    replies: Mutex<VecDeque<(u16, Option<String>)>>,
    delay: Duration,
}

async fn hook(
    State(state): State<Arc<MockState>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (status, location) = state
        .replies
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or((200, None));
    let _ = state.seen.send(Captured {
        path: uri.path().to_owned(),
        headers,
        body: body.to_vec(),
    });
    if !state.delay.is_zero() {
        tokio::time::sleep(state.delay).await;
    }
    let mut response = StatusCode::from_u16(status).unwrap().into_response();
    if let Some(location) = location {
        response
            .headers_mut()
            .insert("location", HeaderValue::from_str(&location).unwrap());
    }
    response
}

/// Start one loopback mock receiver that records each request path and answers with the
/// queued `(status, Location)` replies.
async fn start_mock_replies(
    replies: &[(u16, Option<&str>)],
    delay: Duration,
) -> (mpsc::UnboundedReceiver<Captured>, String) {
    let (tx, rx) = mpsc::unbounded_channel();
    let state = Arc::new(MockState {
        seen: tx,
        replies: Mutex::new(
            replies
                .iter()
                .map(|(status, location)| (*status, location.map(str::to_owned)))
                .collect(),
        ),
        delay,
    });
    let router = Router::new().fallback(hook).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (rx, format!("http://{address}"))
}

/// Start one loopback mock receiver answering with the queued statuses and no `Location`.
async fn start_mock(
    statuses: &[u16],
    delay: Duration,
) -> (mpsc::UnboundedReceiver<Captured>, String) {
    let replies: Vec<_> = statuses.iter().map(|status| (*status, None)).collect();
    let (rx, base) = start_mock_replies(&replies, delay).await;
    (rx, format!("{base}/hook"))
}

struct Running {
    webhooks: Arc<Webhooks>,
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

async fn running(webhooks: Vec<Webhook>, timing: Timing) -> Running {
    let webhooks = Arc::new(Webhooks::with_timing(webhooks, timing));
    let (shutdown, signal) = watch::channel(false);
    let task = tokio::spawn(webhooks.clone().run(signal));
    Running {
        webhooks,
        shutdown,
        task,
    }
}

impl Running {
    async fn stop(self) {
        let _ = self.shutdown.send(true);
        let _ = self.task.await;
    }
}

async fn recv(seen: &mut mpsc::UnboundedReceiver<Captured>) -> Captured {
    tokio::time::timeout(Duration::from_secs(2), seen.recv())
        .await
        .expect("a delivery reached the mock receiver")
        .expect("the capture channel stays open")
}

async fn assert_quiet(seen: &mut mpsc::UnboundedReceiver<Captured>) {
    assert!(
        tokio::time::timeout(Duration::from_millis(200), seen.recv())
            .await
            .is_err(),
        "an unexpected extra delivery arrived"
    );
}

#[tokio::test]
async fn delivers_signed_events_to_subscribed_enabled_webhooks_only() {
    let (mut seen, url) = start_mock(&[], Duration::ZERO).await;
    let running = running(
        vec![
            webhook(
                "failed",
                &url,
                &[WebhookEvent::TaskFailed],
                Some("top-secret"),
                true,
            ),
            webhook("offline", &url, &[WebhookEvent::WorkerOffline], None, true),
            webhook("disabled", &url, &[WebhookEvent::TaskFailed], None, false),
        ],
        Timing::default(),
    )
    .await;

    running
        .webhooks
        .notify(WebhookEvent::TaskFailed, json!({"taskId": "T1"}));
    // No webhook subscribes to this event, so nothing is queued at all.
    running.webhooks.notify(
        WebhookEvent::InboxDecisionCreated,
        json!({"messageId": "M1"}),
    );

    let delivered = recv(&mut seen).await;
    assert_eq!(delivered.header("x-myrlet-event"), Some("task.failed"));
    let body = delivered.json();
    assert_eq!(body["event"], "task.failed");
    assert_eq!(body["data"]["taskId"], "T1");
    let event_id = delivered.header("x-myrlet-event-id").unwrap().to_owned();
    assert_eq!(body["eventId"], event_id);
    assert!(event_id.starts_with("evt_"), "{event_id}");
    assert_eq!(
        delivered.header("x-myrlet-signature-256"),
        Some(signature_header("top-secret", &delivered.body).as_str())
    );
    assert_quiet(&mut seen).await;

    // A second occurrence keeps its own stable id and the unsubscribed webhook still
    // receives nothing.
    running
        .webhooks
        .notify(WebhookEvent::TaskFailed, json!({"taskId": "T2"}));
    let second = recv(&mut seen).await;
    assert_ne!(
        second.header("x-myrlet-event-id").unwrap(),
        event_id,
        "a new occurrence gets a new id"
    );
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn non_2xx_retries_keep_the_event_id_and_stop_after_the_bound() {
    let (mut seen, url) = start_mock(&[500, 502, 200], Duration::ZERO).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            None,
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
        .notify(WebhookEvent::TaskFailed, json!({"taskId": "T1"}));

    let mut ids = Vec::new();
    let mut bodies = Vec::new();
    for _ in 0..3 {
        let delivered = recv(&mut seen).await;
        ids.push(delivered.header("x-myrlet-event-id").unwrap().to_owned());
        bodies.push(delivered.body.clone());
        // A webhook without a configured secret is delivered unsigned.
        assert_eq!(delivered.header("x-myrlet-signature-256"), None);
    }
    assert!(ids.windows(2).all(|pair| pair[0] == pair[1]), "{ids:?}");
    assert!(bodies.windows(2).all(|pair| pair[0] == pair[1]));
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn persistent_failures_stop_after_the_last_retry_delay() {
    let (mut seen, url) = start_mock(&[500; 8], Duration::ZERO).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            None,
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[5, 5],
        },
    )
    .await;
    running
        .webhooks
        .notify(WebhookEvent::TaskFailed, json!({"taskId": "T1"}));
    // One initial attempt plus one per retry delay.
    for _ in 0..3 {
        recv(&mut seen).await;
    }
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn a_timed_out_delivery_retries_and_notify_never_blocks() {
    let (mut seen, url) = start_mock(&[], Duration::from_millis(200)).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            None,
            true,
        )],
        Timing {
            timeout_ms: 40,
            retry_delays_ms: &[10],
        },
    )
    .await;

    let started = Instant::now();
    running
        .webhooks
        .notify(WebhookEvent::TaskFailed, json!({"taskId": "T1"}));
    assert!(
        started.elapsed() < Duration::from_millis(20),
        "notify must only enqueue"
    );

    recv(&mut seen).await;
    recv(&mut seen).await;
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn redirects_are_refused_and_retried_on_the_configured_url_only() {
    let (mut seen, base) = start_mock_replies(
        &[
            (307, Some("/target")),
            (308, Some("http://169.254.169.254/latest")),
            (200, None),
        ],
        Duration::ZERO,
    )
    .await;
    let url = format!("{base}/hook");
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            None,
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[5, 5],
        },
    )
    .await;
    running
        .webhooks
        .notify(WebhookEvent::TaskFailed, json!({"taskId": "T1"}));

    let first = recv(&mut seen).await;
    let second = recv(&mut seen).await;
    let third = recv(&mut seen).await;
    // Both redirect answers are failed attempts retried against the configured URL; the
    // `Location` targets are never contacted.
    for captured in [&first, &second, &third] {
        assert_eq!(captured.path, "/hook");
        assert_eq!(
            captured.header("x-myrlet-event-id"),
            first.header("x-myrlet-event-id")
        );
    }
    assert_quiet(&mut seen).await;
    running.stop().await;
}

async fn wait_receipts(running: &Running, count: usize) -> Vec<protocol::WebhookDeliveryReceipt> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let deliveries = running.webhooks.recent_deliveries().deliveries;
        if deliveries.len() >= count {
            return deliveries;
        }
        assert!(
            Instant::now() < deadline,
            "expected {count} receipts, got {}: {deliveries:?}",
            deliveries.len()
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn explicit_test_sends_a_signed_webhook_test_once_and_records_a_receipt() {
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

    let response = running
        .webhooks
        .test("ops")
        .await
        .expect("the configured webhook is testable even while disabled");
    assert_eq!(response.webhook_id, "ops");
    assert!(response.event_id.starts_with("evt_"), "{response:?}");
    assert_eq!(response.status_code, Some(500));
    assert_eq!(response.error.as_deref(), Some("non-2xx response"));

    let captured = recv(&mut seen).await;
    assert_eq!(captured.header("x-myrlet-event"), Some("webhook.test"));
    assert_eq!(
        captured.header("x-myrlet-event-id"),
        Some(response.event_id.as_str())
    );
    let body = captured.json();
    assert_eq!(body["event"], "webhook.test");
    assert_eq!(body["eventId"], response.event_id);
    assert_eq!(body["data"], json!({}));
    assert_eq!(
        captured.header("x-myrlet-signature-256"),
        Some(signature_header("top-secret", &captured.body).as_str())
    );
    // The explicit test makes one attempt and never queues a retry.
    assert_quiet(&mut seen).await;

    let receipts = running.webhooks.recent_deliveries().deliveries;
    assert_eq!(receipts.len(), 1);
    let receipt = &receipts[0];
    assert_eq!(receipt.event_id, response.event_id);
    assert_eq!(receipt.webhook_id, "ops");
    assert_eq!(receipt.event_type, "webhook.test");
    assert_eq!(receipt.status_code, Some(500));
    assert_eq!(receipt.attempts, 1);
    assert_eq!(receipt.latency_ms, response.latency_ms);
    assert!(receipt.timestamp_ms > 0);
    assert_eq!(receipt.error.as_deref(), Some("non-2xx response"));
    let serialized = serde_json::to_string(&receipts).unwrap();
    assert!(!serialized.contains("top-secret"), "{serialized}");
    assert!(!serialized.contains(&url), "{serialized}");

    assert!(running.webhooks.test("missing").await.is_none());
    running.stop().await;
}

#[tokio::test]
async fn automatic_delivery_receipts_record_retries_and_never_leak_secret_or_body() {
    let (mut seen, url) = start_mock(&[500, 200], Duration::ZERO).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            Some("top-secret"),
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[5],
        },
    )
    .await;
    running.webhooks.notify(
        WebhookEvent::TaskFailed,
        json!({"taskId": "T1", "marker": "body-marker"}),
    );

    let first = recv(&mut seen).await;
    let second = recv(&mut seen).await;
    assert_eq!(
        first.header("x-myrlet-event-id"),
        second.header("x-myrlet-event-id")
    );

    let receipts = wait_receipts(&running, 1).await;
    assert_eq!(receipts.len(), 1);
    let receipt = &receipts[0];
    assert_eq!(receipt.event_type, "task.failed");
    assert_eq!(receipt.event_id, first.header("x-myrlet-event-id").unwrap());
    assert_eq!(receipt.webhook_id, "ops");
    assert_eq!(receipt.status_code, Some(200));
    assert_eq!(receipt.attempts, 2);
    assert!(receipt.latency_ms >= 5, "{receipt:?}");
    assert_eq!(receipt.error, None);
    let serialized = serde_json::to_string(&receipts).unwrap();
    for leaked in ["top-secret", "body-marker", "T1", &url] {
        assert!(
            !serialized.contains(leaked),
            "{leaked} leaked: {serialized}"
        );
    }
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn exhausted_delivery_receipt_records_attempts_final_status_and_error() {
    let (mut seen, url) = start_mock(&[500, 502, 503], Duration::ZERO).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[WebhookEvent::TaskFailed],
            None,
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[5, 5],
        },
    )
    .await;
    running
        .webhooks
        .notify(WebhookEvent::TaskFailed, json!({"taskId": "T1"}));
    for _ in 0..3 {
        recv(&mut seen).await;
    }
    let receipts = wait_receipts(&running, 1).await;
    assert_eq!(receipts.len(), 1);
    let receipt = &receipts[0];
    assert_eq!(receipt.status_code, Some(503));
    assert_eq!(receipt.attempts, 3);
    assert_eq!(receipt.error.as_deref(), Some("non-2xx response"));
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
        let response = running.webhooks.test("ops").await.unwrap();
        assert_eq!(response.status_code, Some(200));
        assert_eq!(response.error, None);
        ids.push(response.event_id);
    }
    let receipts = running.webhooks.recent_deliveries().deliveries;
    assert_eq!(receipts.len(), 50);
    assert_eq!(receipts[0].event_id, ids[54]);
    assert_eq!(receipts[49].event_id, ids[5]);
    assert!(receipts.iter().all(|receipt| {
        receipt.attempts == 1 && receipt.status_code == Some(200) && receipt.error.is_none()
    }));
    running.stop().await;
}
