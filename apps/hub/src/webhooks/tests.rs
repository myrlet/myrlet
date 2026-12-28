//! Unit tests for static webhook configuration, Standard Webhooks signing, filters,
//! bounded retries, permit release during backoff, and unified delivery receipts.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{OriginalUri, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use base64::Engine;
use protocol::{EventName, EventOccurrence, SpaceId, TaskId, WebhookSigningKey, WorkerId};
use serde_json::{json, Value};
use store::HubStore;
use tokio::sync::{mpsc, watch};

use super::config::{validate, RawWebhook, Webhook, WebhookEvent};
use super::{signature_header, Timing, Webhooks};
use crate::mcp::config::McpConfig;
use crate::mcp::events::callback::CallbackSender;

fn raw(id: &str, url: &str, events: &[&str]) -> RawWebhook {
    RawWebhook {
        id: id.to_owned(),
        url: url.to_owned(),
        secret: None,
        bearer_token: None,
        headers: Default::default(),
        events: events.iter().map(|event| (*event).to_owned()).collect(),
        space_id: None,
        task_id: None,
        worker_id: None,
        enabled: true,
    }
}

fn webhook(
    id: &str,
    url: &str,
    events: &[EventName],
    secret: Option<&str>,
    enabled: bool,
) -> Webhook {
    webhook_with_bearer(id, url, events, secret, None, enabled)
}

fn webhook_with_bearer(
    id: &str,
    url: &str,
    events: &[EventName],
    secret: Option<&str>,
    bearer_token: Option<&str>,
    enabled: bool,
) -> Webhook {
    let entry = RawWebhook {
        id: id.to_owned(),
        url: url.to_owned(),
        secret: secret.map(str::to_owned),
        bearer_token: bearer_token.map(str::to_owned),
        headers: Default::default(),
        events: events
            .iter()
            .map(|event| event.as_str().to_owned())
            .collect(),
        space_id: None,
        task_id: None,
        worker_id: None,
        enabled,
    };
    validate(vec![entry]).unwrap().remove(0)
}

fn occurrence(event: EventName, data: Value, at_ms: i64) -> EventOccurrence {
    let occurred_at_ms = at_ms;
    match event {
        EventName::TaskFailed => EventOccurrence::task_failed(
            SpaceId::new("general"),
            TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            occurred_at_ms,
        ),
        EventName::TaskFinished => EventOccurrence::task_finished(
            SpaceId::new("general"),
            TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            occurred_at_ms,
        ),
        EventName::WorkerOffline => EventOccurrence::worker_offline(
            WorkerId::new("0000000000000000").unwrap(),
            occurred_at_ms,
        ),
        EventName::WorkerPendingApproval => EventOccurrence::worker_pending_approval(
            WorkerId::new("0000000000000000").unwrap(),
            "pairing-ref",
            occurred_at_ms,
        ),
        EventName::ChatOwnerMentioned => {
            let _ = data;
            let message: protocol::SpaceMessage = serde_json::from_value(json!({
                "id": "msg_00000000000000000000000000000001",
                "spaceId": "general",
                "senderKind": "admin",
                "markdown": "hi",
                "createdAtMs": occurred_at_ms,
                "mentions": ["owner"],
                "deliveries": [],
                "inInbox": false,
                "visibility": "space",
            }))
            .unwrap();
            EventOccurrence::chat_owner_mentioned(&message, occurred_at_ms)
        }
        EventName::InboxAttentionRequired => {
            let message: protocol::InboxMessage = serde_json::from_value(json!({
                "id": "msg_00000000000000000000000000000002",
                "senderWorkerId": "0000000000000000",
                "taskId": "ABCDEFGHJKMNPQRS",
                "markdown": "note",
                "createdAtMs": occurred_at_ms,
            }))
            .unwrap();
            EventOccurrence::inbox_attention(&message, SpaceId::new("general"), occurred_at_ms)
        }
    }
}

#[test]
fn standard_webhook_signature_matches_protocol_signing_key() {
    let key = WebhookSigningKey::from_bytes(vec![7_u8; 32]).unwrap();
    let body = br#"{"eventId":"evt_1","name":"task.failed","timestamp":"2026-12-21T00:00:00Z","data":{},"cursor":null}"#;
    let expected = key.signature_header("evt_1", 1_797_843_350, body);
    assert_eq!(
        signature_header(key.bytes(), "evt_1", 1_797_843_350, body),
        expected
    );
    assert!(expected.starts_with("v1,"));
}

#[test]
fn signature_covers_key_event_id_timestamp_and_exact_body() {
    let body = br#"{"eventId":"evt_1"}"#;
    let base = signature_header(b"secret", "evt_1", 1_797_843_350, body);
    let encoded = base.strip_prefix("v1,").expect("v1 prefix");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .expect("base64 signature");
    assert_eq!(decoded.len(), 32);
    assert_ne!(
        base,
        signature_header(b"other-secret", "evt_1", 1_797_843_350, body)
    );
    assert_ne!(
        base,
        signature_header(b"secret", "evt_2", 1_797_843_350, body)
    );
    assert_ne!(
        base,
        signature_header(b"secret", "evt_1", 1_797_843_351, body)
    );
    assert_ne!(
        base,
        signature_header(b"secret", "evt_1", 1_797_843_350, b"{}")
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
fn validates_all_six_events_filters_ids_and_secrets() {
    let all: Vec<&str> = EventName::ALL.iter().map(|name| name.as_str()).collect();
    assert_eq!(
        validate(vec![raw("all", "https://example.com/h", &all)])
            .unwrap()
            .len(),
        1
    );
    assert!(validate(vec![raw("ops", "https://example.com/h", &[])]).is_err());
    assert!(validate(vec![raw(
        "ops",
        "https://example.com/h",
        &["task.failed", "task.failed"]
    )])
    .is_err());
    assert!(validate(vec![raw("ops", "https://example.com/h", &["webhook.test"])]).is_err());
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

    let mut filtered = raw("filtered", "https://example.com/h", &["task.failed"]);
    filtered.space_id = Some("general".to_owned());
    filtered.task_id = Some("ABCDEFGHJKMNPQRS".to_owned());
    filtered.worker_id = Some("0000000000000000".to_owned());
    let validated = validate(vec![filtered]).unwrap();
    assert_eq!(
        validated[0].filter.space_id.as_ref().unwrap().as_str(),
        "general"
    );
    assert_eq!(
        validated[0].filter.task_id.as_ref().unwrap().as_str(),
        "ABCDEFGHJKMNPQRS"
    );
    assert_eq!(
        validated[0].filter.worker_id.as_ref().unwrap().as_str(),
        "0000000000000000"
    );

    for (field, value) in [
        ("space", "bad space"),
        ("task", "BAD"),
        ("worker", "000000000000000I"),
    ] {
        let mut invalid = raw("ops", "https://example.com/h", &["task.failed"]);
        match field {
            "space" => invalid.space_id = Some(value.to_owned()),
            "task" => invalid.task_id = Some(value.to_owned()),
            _ => invalid.worker_id = Some(value.to_owned()),
        }
        assert!(validate(vec![invalid]).is_err(), "{field}");
    }

    let mut empty_secret = raw("ops", "https://example.com/h", &["task.failed"]);
    empty_secret.secret = Some(String::new());
    assert!(validate(vec![empty_secret]).is_err());
    let mut long_secret = raw("ops", "https://example.com/h", &["task.failed"]);
    long_secret.secret = Some("s".repeat(257));
    assert!(validate(vec![long_secret]).is_err());
    let mut bad_whsec = raw("ops", "https://example.com/h", &["task.failed"]);
    bad_whsec.secret = Some("whsec_not-base64".to_owned());
    assert!(validate(vec![bad_whsec]).is_err());

    let mut whsec = raw("ops", "https://example.com/h", &["task.failed"]);
    whsec.secret = Some(format!(
        "whsec_{}",
        base64::engine::general_purpose::STANDARD.encode([9_u8; 32])
    ));
    let validated = validate(vec![whsec]).unwrap();
    assert_eq!(validated[0].secret.as_ref().unwrap().bytes(), &[9_u8; 32]);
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
fn debug_never_prints_the_bearer_token() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.bearer_token = Some("top-bearer-value".to_owned());
    let webhooks = validate(vec![entry]).unwrap();
    let rendered = format!("{webhooks:?}");
    assert!(rendered.contains("<redacted>"), "{rendered}");
    assert!(!rendered.contains("top-bearer-value"), "{rendered}");
}

#[test]
fn validates_bearer_token_bounds_and_rejects_controls() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.bearer_token = Some("cursor-token".to_owned());
    let validated = validate(vec![entry]).unwrap();
    assert_eq!(
        validated[0].bearer_token.as_ref().unwrap().bytes(),
        b"cursor-token"
    );

    let mut longest = raw("ops", "https://example.com/h", &["task.failed"]);
    longest.bearer_token = Some("t".repeat(512));
    assert!(validate(vec![longest]).is_ok());

    for invalid in [
        String::new(),
        "t".repeat(513),
        "line\nbreak".to_owned(),
        "carriage\rreturn".to_owned(),
        "tab\there".to_owned(),
        "nul\0byte".to_owned(),
        "del\u{7f}".to_owned(),
        "c1\u{85}".to_owned(),
    ] {
        let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
        entry.bearer_token = Some(invalid.clone());
        let error = validate(vec![entry]).unwrap_err();
        assert!(error.contains("bearerToken"), "{error}");
        if !invalid.is_empty() {
            assert!(
                !error.contains(&invalid),
                "validation echoed token: {error}"
            );
        }
    }

    let mut leaking = raw("ops", "https://example.com/h", &["task.failed"]);
    leaking.bearer_token = Some("leak-secret\nvalue".to_owned());
    let error = validate(vec![leaking]).unwrap_err();
    assert!(!error.contains("leak-secret"), "{error}");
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
    let entry: RawWebhook = serde_saphyr::from_str(
        "id: ops\nurl: https://example.com/h\nevents: [task.failed]\nbearerToken: yaml-token\n",
    )
    .unwrap();
    assert_eq!(entry.bearer_token.as_deref(), Some("yaml-token"));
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
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let webhooks = Arc::new(Webhooks::for_test(
        webhooks,
        store,
        McpConfig::default(),
        timing,
        CallbackSender::local_http(),
    ));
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

async fn with_subscription(webhooks: Vec<Webhook>, url: &str) -> (Arc<Webhooks>, String) {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let now = protocol::now_ms();
    let (admin, _) = store.issue_admin_credential(now).await.unwrap();
    store
        .put_mcp_event_subscription(
            store::NewSubscription {
                id: "sub_test".to_owned(),
                principal_kind: protocol::EventPrincipalKind::Admin,
                principal_id: admin.credential_id.clone(),
                event_name: EventName::WorkerOffline,
                filter: Default::default(),
                callback_url: url.to_owned(),
                signing_key: WebhookSigningKey::from_bytes(vec![3; 32]).unwrap(),
                expires_at_ms: now + 60_000,
            },
            now,
        )
        .await
        .unwrap();
    let dispatcher = Webhooks::for_test(
        webhooks,
        store,
        McpConfig {
            enabled: true,
            allow_admin_token: true,
            ..Default::default()
        },
        Timing::default(),
        CallbackSender::local_http(),
    );
    (Arc::new(dispatcher), admin.credential_id)
}

#[tokio::test]
async fn queued_delivery_rechecks_subscription_and_principal_after_http_admission() {
    for revoke_principal in [false, true] {
        let (mut seen, url) = start_mock(&[], Duration::ZERO).await;
        let (dispatcher, credential) = with_subscription(Vec::new(), &url).await;
        let slots = dispatcher
            .in_flight
            .try_acquire_many(super::MAX_IN_FLIGHT as u32)
            .unwrap();
        let event = occurrence(EventName::WorkerOffline, json!({}), protocol::now_ms());
        let body = event.encode_webhook_body().unwrap();
        let delivery = dispatcher.deliver_dynamic("sub_test", &event, &body);
        tokio::pin!(delivery);
        assert!(futures::poll!(&mut delivery).is_pending());
        if revoke_principal {
            dispatcher
                .store
                .revoke_admin_credential(credential, None, protocol::now_ms())
                .await
                .unwrap();
        } else {
            let revoked = dispatcher
                .store
                .admin_revoke_mcp_event_subscription("sub_test".to_owned(), protocol::now_ms())
                .await
                .unwrap();
            assert_eq!(revoked, Some(true));
        }
        drop(slots);
        delivery.await;
        assert!(seen.try_recv().is_err());
        assert!(dispatcher.recent_deliveries().deliveries.is_empty());
        assert_eq!(
            dispatcher.in_flight.available_permits(),
            super::MAX_IN_FLIGHT
        );
    }
}

#[tokio::test]
async fn all_targets_share_a_bounded_delivery_budget_before_spawn() {
    let (mut seen, url) = start_mock(&[], Duration::ZERO).await;
    let entry = webhook("static", &url, &[EventName::WorkerOffline], None, true);
    let (dispatcher, _) = with_subscription(vec![entry], &url).await;
    let now = protocol::now_ms();
    dispatcher
        .store
        .create_webhook(
            store::NewWebhook {
                id: "dynamic".to_owned(),
                url,
                events: vec![EventName::WorkerOffline],
                filter: Default::default(),
                enabled: true,
                secret: None,
                bearer_token: None,
                headers: Default::default(),
            },
            now,
        )
        .await
        .unwrap();
    // Leave room for exactly one occurrence across all three target types.
    let _held = dispatcher
        .pending
        .try_acquire_many((super::QUEUE_DEPTH - 3) as u32)
        .unwrap();
    let slots = dispatcher
        .in_flight
        .try_acquire_many(super::MAX_IN_FLIGHT as u32)
        .unwrap();
    let first = Arc::new(occurrence(EventName::WorkerOffline, json!({}), now));
    let mut deliveries = tokio::task::JoinSet::new();
    dispatcher.fan_out(first.clone(), &mut deliveries).await;
    assert_eq!(dispatcher.pending.available_permits(), 0);
    let excess = Arc::new(occurrence(EventName::WorkerOffline, json!({}), now + 1));
    tokio::time::timeout(
        Duration::from_secs(2),
        dispatcher.fan_out(excess, &mut deliveries),
    )
    .await
    .expect("overload drops work without waiting for capacity");
    drop(slots);
    let _returned =
        tokio::time::timeout(Duration::from_secs(2), dispatcher.pending.acquire_many(3))
            .await
            .expect("completed deliveries return their pending slots")
            .unwrap();
    for _ in 0..3 {
        let delivered = recv(&mut seen).await;
        assert_eq!(
            delivered.header("webhook-id"),
            Some(first.event_id.as_str())
        );
    }
    assert_quiet(&mut seen).await;
    assert_eq!(dispatcher.recent_deliveries().deliveries.len(), 3);
}

#[tokio::test]
async fn retry_backoff_holds_delivery_budget_but_releases_http_slot() {
    let (mut seen, url) = start_mock(&[500], Duration::ZERO).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[EventName::WorkerOffline],
            None,
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[60_000],
        },
    )
    .await;
    let dispatcher = &running.webhooks;
    dispatcher.notify(occurrence(EventName::WorkerOffline, json!({}), 100));
    recv(&mut seen).await;
    let idle = tokio::time::timeout(
        Duration::from_secs(2),
        dispatcher
            .in_flight
            .acquire_many(super::MAX_IN_FLIGHT as u32),
    )
    .await
    .expect("HTTP slots are available during retry backoff")
    .unwrap();
    assert_eq!(
        dispatcher.pending.available_permits(),
        super::QUEUE_DEPTH - 1
    );
    drop(idle);
    let pending = dispatcher.pending.clone();
    running.stop().await;
    assert_eq!(pending.available_permits(), super::QUEUE_DEPTH);
}

#[tokio::test]
async fn a_dispatcher_started_during_shutdown_does_not_wait_for_another_signal() {
    let dispatcher = Arc::new(Webhooks::new(
        vec![],
        Arc::new(HubStore::open_in_memory().unwrap()),
        McpConfig::default(),
    ));
    let (_tx, signal) = watch::channel(true);
    assert!(futures::poll!(Box::pin(dispatcher.run(signal))).is_ready());
}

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
async fn retries_only_transient_statuses_and_reuses_event_id_and_body() {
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
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));

    let mut ids = Vec::new();
    let mut bodies = Vec::new();
    for _ in 0..3 {
        let delivered = recv(&mut seen).await;
        ids.push(delivered.header("webhook-id").unwrap().to_owned());
        bodies.push(delivered.body.clone());
        assert_eq!(delivered.header("webhook-signature"), None);
    }
    assert!(ids.windows(2).all(|pair| pair[0] == pair[1]), "{ids:?}");
    assert!(bodies.windows(2).all(|pair| pair[0] == pair[1]));
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn terminal_statuses_and_redirects_are_not_retried() {
    for status in [301, 302, 307, 308, 400, 404, 410, 413, 422] {
        let (mut seen, url) = start_mock(&[status, 200], Duration::ZERO).await;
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
            .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
        let delivered = recv(&mut seen).await;
        assert_eq!(delivered.path, "/hook");
        assert_quiet(&mut seen).await;
        running.stop().await;
    }
}

#[tokio::test]
async fn retries_stop_after_the_configured_backoff_schedule() {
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
            retry_delays_ms: &[1, 1, 1],
        },
    )
    .await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
    for _ in 0..4 {
        let delivered = recv(&mut seen).await;
        assert_eq!(delivered.path, "/hook");
    }
    assert_quiet(&mut seen).await;
    let receipts = wait_receipts(&running, 1).await;
    assert_eq!(receipts[0].attempts, 4);
    assert_eq!(receipts[0].status_code, Some(500));
    assert_eq!(receipts[0].error.as_deref(), Some("non-2xx response"));
    running.stop().await;
}

#[tokio::test]
async fn attempt_timeout_is_bounded_and_recorded() {
    let (mut seen, url) = start_mock(&[200], Duration::from_millis(500)).await;
    let running = running(
        vec![webhook(
            "slow",
            &url,
            &[WebhookEvent::TaskFailed],
            None,
            true,
        )],
        Timing {
            timeout_ms: 50,
            retry_delays_ms: &[],
        },
    )
    .await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
    let _ = recv(&mut seen).await;
    let receipts = wait_receipts(&running, 1).await;
    assert_eq!(receipts[0].attempts, 1);
    assert_eq!(receipts[0].status_code, None);
    assert_eq!(receipts[0].error.as_deref(), Some("timed out"));
    assert!(receipts[0].latency_ms < 400);
    running.stop().await;
}

#[tokio::test]
async fn blocked_destinations_fail_terminally_without_retry_or_leaking_target() {
    for url in [
        "https://10.1.2.3/hook",
        "https://169.254.169.254/latest/meta-data",
        "https://192.168.1.5/hook",
        "https://[fd00::1]/hook",
    ] {
        let test_running = running(
            vec![webhook(
                "blocked",
                url,
                &[WebhookEvent::TaskFailed],
                Some("top-secret"),
                true,
            )],
            Timing {
                timeout_ms: 1_000,
                retry_delays_ms: &[1, 1, 1],
            },
        )
        .await;
        let response = test_running
            .webhooks
            .test("blocked")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.status_code, None, "{url}");
        assert_eq!(response.error.as_deref(), Some("request failed"), "{url}");
        test_running.stop().await;

        let running = running(
            vec![webhook(
                "blocked",
                url,
                &[WebhookEvent::TaskFailed],
                Some("top-secret"),
                true,
            )],
            Timing {
                timeout_ms: 1_000,
                retry_delays_ms: &[1, 1, 1],
            },
        )
        .await;
        running
            .webhooks
            .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
        let receipts = wait_receipts(&running, 1).await;
        assert_eq!(receipts[0].attempts, 1, "{url}");
        assert_eq!(receipts[0].status_code, None, "{url}");
        assert_eq!(
            receipts[0].error.as_deref(),
            Some("request failed"),
            "{url}"
        );
        let serialized = serde_json::to_string(&receipts).unwrap();
        assert!(!serialized.contains("top-secret"));
        assert!(!serialized.contains(url));
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(running.webhooks.recent_deliveries().deliveries.len(), 1);
        running.stop().await;
    }
}

#[tokio::test]
async fn backoff_releases_permits_so_a_healthy_receiver_is_not_starved() {
    let (mut slow_seen, slow_base) = start_mock(&[500; 8], Duration::ZERO).await;
    let (mut healthy_seen, healthy_base) = start_mock(&[], Duration::ZERO).await;
    let mut webhooks = Vec::new();
    for index in 0..8 {
        webhooks.push(webhook(
            &format!("slow-{index}"),
            &format!("{slow_base}/slow-{index}"),
            &[WebhookEvent::TaskFailed],
            None,
            true,
        ));
    }
    webhooks.push(webhook(
        "healthy",
        &format!("{healthy_base}/healthy"),
        &[WebhookEvent::TaskFailed],
        None,
        true,
    ));
    let running = running(
        webhooks,
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[500, 500, 500],
        },
    )
    .await;
    let started = Instant::now();
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
    let healthy = recv(&mut healthy_seen).await;
    assert_eq!(healthy.path, "/hook/healthy");
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "healthy receiver must not wait through slow receivers' backoff: {:?}",
        started.elapsed()
    );
    // The slow receivers made their first attempts, then sleep outside the HTTP budget.
    for _ in 0..8 {
        let _ = recv(&mut slow_seen).await;
    }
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

#[test]
fn validates_custom_headers() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.headers = std::collections::BTreeMap::from([
        ("X-API-Key".to_owned(), "value".to_owned()),
        ("X-Tenant".to_owned(), "tenant".to_owned()),
    ]);
    let validated = validate(vec![entry]).unwrap();
    assert_eq!(
        validated[0].headers.keys().cloned().collect::<Vec<_>>(),
        vec!["X-API-Key", "X-Tenant"]
    );
    assert_eq!(validated[0].headers["X-API-Key"].bytes(), b"value");

    for (headers, expected) in [
        (
            std::collections::BTreeMap::from([("Host".to_owned(), "example.com".to_owned())]),
            "reserved",
        ),
        (
            std::collections::BTreeMap::from([("Bad Name".to_owned(), "value".to_owned())]),
            "invalid header name",
        ),
        (
            std::collections::BTreeMap::from([("X-A".to_owned(), "line\nbreak".to_owned())]),
            "invalid value",
        ),
        (
            std::collections::BTreeMap::from([
                ("X-A".to_owned(), "1".to_owned()),
                ("x-a".to_owned(), "2".to_owned()),
            ]),
            "duplicate",
        ),
        (
            std::collections::BTreeMap::from([
                ("X-A".to_owned(), "1".to_owned()),
                ("X-B".to_owned(), "2".to_owned()),
                ("X-C".to_owned(), "3".to_owned()),
            ]),
            "at most 2",
        ),
    ] {
        let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
        entry.headers = headers;
        let error = validate(vec![entry]).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn debug_never_prints_custom_header_values() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.headers =
        std::collections::BTreeMap::from([("X-API-Key".to_owned(), "top-header-value".to_owned())]);
    let webhooks = validate(vec![entry]).unwrap();
    let rendered = format!("{webhooks:?}");
    assert!(rendered.contains("<redacted>"), "{rendered}");
    assert!(!rendered.contains("top-header-value"), "{rendered}");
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
