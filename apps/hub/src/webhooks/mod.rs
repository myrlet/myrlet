//! Hub outbound notifications (`webhooks.md`): one in-memory Standard Webhooks dispatcher
//! shared by static `hub.yaml` webhooks and dynamic Remote MCP Events subscriptions.
//!
//! Static entries come from `hub/hub.yaml` only. Dynamic subscription metadata comes from
//! SQLite; delivery attempts, retries, and the recent receipt ring stay in memory. Secrets
//! and bearer tokens stay in memory, never appear in logs, and are never exposed on any
//! route.

pub mod config;
mod delivery;
mod receipts;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Instant;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hmac::{Hmac, Mac};
use protocol::{
    EventOccurrence, WebhookDeliveryListResponse, WebhookDeliveryReceipt, WebhookTestResponse,
    WEBHOOK_TEST_EVENT,
};
use serde::Serialize;
use serde_json::Value;
use sha2::Sha256;
use store::HubStore;
use tokio::sync::{mpsc, watch, Mutex, Semaphore};
use uuid::Uuid;

use crate::mcp::config::McpConfig;
use crate::mcp::events::callback::CallbackSender;

pub use config::{RawWebhook, Webhook, WebhookEvent};
use receipts::ReceiptLog;
pub use receipts::RECENT_DELIVERIES_LIMIT;

/// Per-attempt delivery timeout. A slow receiver never blocks the Hub or the event loop.
pub const DELIVERY_TIMEOUT_MS: u64 = 10_000;
/// Fixed delays between the initial attempt and its three retries (1 s, 5 s, 15 s).
pub const RETRY_DELAYS_MS: [u64; 3] = [1_000, 5_000, 15_000];
/// Bounded in-memory queue depth; a full queue drops the newest occurrence with a warning.
pub const QUEUE_DEPTH: usize = 256;
/// Concurrent in-flight HTTP attempts; each attempt releases its permit before backoff.
pub const MAX_IN_FLIGHT: usize = 8;

/// Delivery timing. Production uses the fixed constants; unit tests shrink them.
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    pub(crate) timeout_ms: u64,
    pub(crate) retry_delays_ms: &'static [u64],
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            timeout_ms: DELIVERY_TIMEOUT_MS,
            retry_delays_ms: &RETRY_DELAYS_MS,
        }
    }
}

/// The one Standard Webhooks JSON body shape every delivery carries.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireBody<'a> {
    pub(crate) event_id: &'a str,
    pub(crate) name: &'a str,
    pub(crate) timestamp: &'a str,
    pub(crate) data: Value,
    pub(crate) cursor: Option<()>,
}

/// Unified in-memory Standard Webhooks dispatcher owned by [`crate::HubState`].
pub struct Webhooks {
    webhooks: Arc<Vec<Webhook>>,
    store: Arc<HubStore>,
    mcp: McpConfig,
    tx: mpsc::Sender<Arc<EventOccurrence>>,
    rx: Mutex<Option<mpsc::Receiver<Arc<EventOccurrence>>>>,
    in_flight: Arc<Semaphore>,
    client: reqwest::Client,
    pub(crate) callback: CallbackSender,
    pub(crate) timing: Timing,
    pub(crate) receipts: ReceiptLog,
}

impl Webhooks {
    pub fn new(webhooks: Vec<Webhook>, store: Arc<HubStore>, mcp: McpConfig) -> Self {
        Self::with_parts(
            webhooks,
            store,
            mcp,
            Timing::default(),
            CallbackSender::production(),
        )
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        webhooks: Vec<Webhook>,
        store: Arc<HubStore>,
        mcp: McpConfig,
        timing: Timing,
        callback: CallbackSender,
    ) -> Self {
        Self::with_parts(webhooks, store, mcp, timing, callback)
    }

    fn with_parts(
        webhooks: Vec<Webhook>,
        store: Arc<HubStore>,
        mcp: McpConfig,
        timing: Timing,
        callback: CallbackSender,
    ) -> Self {
        let (tx, rx) = mpsc::channel(QUEUE_DEPTH);
        // Shared transport policy: verified TLS, no environment proxies, and redirects are
        // never followed. A subscribed receiver therefore cannot bounce a signed POST to a
        // host or scheme the configured URL rule rejects.
        let client = http_transport::build_http_client(None, None)
            .expect("the shared HTTP transport client policy builds");
        Self {
            webhooks: Arc::new(webhooks),
            store,
            mcp,
            tx,
            rx: Mutex::new(Some(rx)),
            in_flight: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
            client,
            callback,
            timing,
            receipts: ReceiptLog::new(),
        }
    }

    /// A newest-first snapshot of the bounded recent delivery receipts.
    pub(crate) fn recent_deliveries(&self) -> WebhookDeliveryListResponse {
        self.receipts.list()
    }

    /// Enqueue one occurrence without blocking the caller. When the bounded queue is full,
    /// the occurrence is logged and dropped with no receipt.
    pub(crate) fn notify(&self, occurrence: EventOccurrence) {
        let event_name = occurrence.data.event_name().as_str();
        let occurrence = Arc::new(occurrence);
        if self.tx.try_send(occurrence).is_err() {
            tracing::warn!(
                event = event_name,
                "outbound notification queue is full; event dropped"
            );
        }
    }

    /// Fan queued occurrences out to static webhooks and dynamic MCP subscriptions until the
    /// Hub shuts down.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let Some(mut rx) = self.rx.lock().await.take() else {
            return;
        };
        loop {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                received = rx.recv() => {
                    let Some(occurrence) = received else { break };
                    self.fan_out(occurrence).await;
                }
            }
        }
    }

    async fn fan_out(self: &Arc<Self>, occurrence: Arc<EventOccurrence>) {
        let Ok(body) = occurrence.encode_webhook_body() else {
            tracing::warn!(
                event = occurrence.data.event_name().as_str(),
                "notification body exceeds bound; event dropped"
            );
            return;
        };
        let body = Arc::new(body);
        let event_name = occurrence.data.event_name();
        for webhook in self.webhooks.iter() {
            if !webhook.enabled
                || !webhook.events.contains(&event_name)
                || !occurrence.data.matches(&webhook.filter)
            {
                continue;
            }
            let this = self.clone();
            let webhook = webhook.clone();
            let occurrence = occurrence.clone();
            let body = body.clone();
            tokio::spawn(async move {
                this.deliver_static(&webhook, &occurrence, &body).await;
            });
        }
        let subscriptions = match self
            .store
            .mcp_event_subscriptions_for_event(event_name, occurrence.occurred_at_ms)
            .await
        {
            Ok(subscriptions) => subscriptions,
            Err(error) => {
                tracing::warn!(%error, "MCP Events subscription lookup failed");
                return;
            }
        };
        for subscription in subscriptions {
            if !occurrence.data.matches(&subscription.filter) {
                continue;
            }
            let this = self.clone();
            let occurrence = occurrence.clone();
            let body = body.clone();
            let subscription_id = subscription.id;
            tokio::spawn(async move {
                this.deliver_dynamic(&subscription_id, &occurrence, &body)
                    .await;
            });
        }
    }

    /// Synchronously send one `webhook.test` event to the named configured webhook, with
    /// no queue and no retries. Returns `None` when the id is not configured.
    ///
    /// The configured secret signs the exact body when present, and a configured bearer
    /// token adds `Authorization: Bearer <token>`. A disabled entry is still explicitly
    /// testable.
    pub(crate) async fn test(&self, webhook_id: &str) -> Option<WebhookTestResponse> {
        let webhook = self
            .webhooks
            .iter()
            .find(|webhook| webhook.id == webhook_id)?
            .clone();
        let event_id = format!("evt_{}", Uuid::new_v4().simple());
        let timestamp_ms = protocol::now_ms();
        let timestamp = protocol::format_rfc3339_utc(timestamp_ms);
        let body = serde_json::to_vec(&WireBody {
            event_id: &event_id,
            name: WEBHOOK_TEST_EVENT,
            timestamp: &timestamp,
            data: serde_json::json!({}),
            cursor: None,
        })
        .expect("webhook test body serializes");
        let started = Instant::now();
        let outcome = self
            .attempt_static(&webhook, &event_id, &body, timestamp_ms.max(0) / 1_000)
            .await;
        let latency_ms = elapsed_ms(started);
        let response = WebhookTestResponse {
            webhook_id: webhook.id.clone(),
            event_id: event_id.clone(),
            status_code: outcome.status_code,
            latency_ms,
            error: outcome.error.map(str::to_owned),
        };
        self.receipts.record(WebhookDeliveryReceipt {
            event_id,
            webhook_id: webhook.id,
            event_type: WEBHOOK_TEST_EVENT.to_owned(),
            status_code: outcome.status_code,
            attempts: 1,
            latency_ms,
            timestamp_ms: protocol::now_ms(),
            error: response.error.clone(),
        });
        Some(response)
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Standard Webhooks `webhook-signature` value: `v1,<base64>` over
/// `"<eventId>.<timestamp>.<exact raw body bytes>"`.
pub fn signature_header(
    secret: &[u8],
    webhook_id: &str,
    timestamp_secs: i64,
    body: &[u8],
) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret).expect("HMAC-SHA256 accepts a key of any length");
    mac.update(webhook_id.as_bytes());
    mac.update(b".");
    mac.update(timestamp_secs.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("v1,{}", STANDARD.encode(mac.finalize().into_bytes()))
}

/// One delivery attempt's coarse outcome. Never carries response body, URL, or secret.
#[derive(Clone, Copy)]
pub(crate) struct AttemptOutcome {
    pub(crate) status_code: Option<u16>,
    pub(crate) error: Option<&'static str>,
    pub(crate) retryable: bool,
}

impl AttemptOutcome {
    pub(crate) fn success(status_code: u16) -> Self {
        Self {
            status_code: Some(status_code),
            error: None,
            retryable: false,
        }
    }

    pub(crate) fn status(status: u16) -> Self {
        if (200..300).contains(&status) {
            return Self::success(status);
        }
        if (300..400).contains(&status) {
            return Self {
                status_code: Some(status),
                error: Some("redirect refused"),
                retryable: false,
            };
        }
        Self {
            status_code: Some(status),
            error: Some("non-2xx response"),
            retryable: matches!(status, 408 | 425 | 429 | 500..=599),
        }
    }

    pub(crate) fn timeout() -> Self {
        Self {
            status_code: None,
            error: Some("timed out"),
            retryable: true,
        }
    }

    pub(crate) fn transport() -> Self {
        Self {
            status_code: None,
            error: Some("request failed"),
            retryable: true,
        }
    }

    pub(crate) fn terminal_transport() -> Self {
        Self {
            status_code: None,
            error: Some("request failed"),
            retryable: false,
        }
    }
}
