//! Unit tests for static webhook configuration, Standard Webhooks signing, filters,
//! bounded retries, permit release during backoff, and unified delivery receipts.

mod concurrency;
mod configuration;
mod delivery;
mod headers;
mod retries;
mod selection;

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
    running_with_store(
        webhooks,
        Arc::new(HubStore::open_in_memory().unwrap()),
        timing,
    )
    .await
}

async fn running_with_store(
    webhooks: Vec<Webhook>,
    store: Arc<HubStore>,
    timing: Timing,
) -> Running {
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
