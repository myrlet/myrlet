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
mod transport;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Instant;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use protocol::{
    EventOccurrence, WebhookDeliveryListResponse, WebhookDeliveryReceipt, WebhookRecord,
    WebhookSource, WebhookTestResponse, WEBHOOK_TEST_EVENT,
};
use ring::hmac;
use serde::Serialize;
use serde_json::Value;
use store::{HubStore, StoredWebhook, StoredWebhookWithSecrets};
use tokio::sync::{mpsc, watch, Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::mcp::config::McpConfig;
use crate::mcp::events::callback::CallbackSender;

use config::Secret;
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
    pub(crate) onboarding_hint: String,
}

/// Unified in-memory Standard Webhooks dispatcher owned by [`crate::HubState`].
pub struct Webhooks {
    webhooks: Arc<Vec<Webhook>>,
    store: Arc<HubStore>,
    mcp: McpConfig,
    tx: mpsc::Sender<Arc<EventOccurrence>>,
    rx: Mutex<Option<mpsc::Receiver<Arc<EventOccurrence>>>>,
    pending: Arc<Semaphore>,
    in_flight: Arc<Semaphore>,
    local_client: Result<reqwest::Client, http_transport::TlsConfigError>,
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
        // Shared transport policy for operator webhooks (`static_operator` and
        // `admin_webhook`): verified TLS, no environment proxies, and redirects are never
        // followed. Validated absolute `https://` URLs, including private and internal
        // receivers, use this client with no public-IP DNS pinning. Pinning stays on
        // dynamic `remote_mcp` callbacks only (`transport`).
        let local_client = http_transport::build_http_client(None, None);
        Self {
            webhooks: Arc::new(webhooks),
            store,
            mcp,
            tx,
            rx: Mutex::new(Some(rx)),
            pending: Arc::new(Semaphore::new(QUEUE_DEPTH)),
            in_flight: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
            local_client,
            callback,
            timing,
            receipts: ReceiptLog::new(),
        }
    }

    /// Whether a static `hub.yaml` entry owns `webhook_id`.
    pub(crate) fn has_static_webhook(&self, webhook_id: &str) -> bool {
        self.webhooks.iter().any(|webhook| webhook.id == webhook_id)
    }

    /// Sanitized projection of every static `hub.yaml` entry, id-ordered by the handler.
    pub(crate) fn static_webhook_records(&self) -> Vec<WebhookRecord> {
        self.webhooks.iter().map(static_webhook_record).collect()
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
        // Own every delivery, including permit waiters and retry timers. Dropping the
        // dispatcher also aborts the set if the supervisor cancels us mid-lookup.
        let mut deliveries = JoinSet::new();
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stopping| *stopping) => {}
            _ = async {
                loop {
                    tokio::select! {
                        biased;
                        _ = deliveries.join_next(), if !deliveries.is_empty() => {}
                        received = rx.recv() => {
                            let Some(occurrence) = received else { break };
                            self.fan_out(occurrence, &mut deliveries).await;
                        }
                    }
                }
            } => {}
        }
        deliveries.shutdown().await;
    }

    /// Bound fan-out across all targets, including jobs waiting for HTTP or in backoff.
    /// On overload stop dispatching this occurrence rather than spawn more waiters.
    fn reserve_delivery(&self, event: WebhookEvent) -> Option<OwnedSemaphorePermit> {
        let permit = self.pending.clone().try_acquire_owned().ok();
        if permit.is_none() {
            tracing::warn!(
                event = event.as_str(),
                "outbound delivery budget full; remaining notification targets dropped"
            );
        }
        permit
    }

    async fn fan_out(
        self: &Arc<Self>,
        occurrence: Arc<EventOccurrence>,
        deliveries: &mut JoinSet<()>,
    ) {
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
            if !matches_webhook(webhook, event_name, &occurrence) {
                continue;
            }
            if !self.spawn_delivery(webhook, event_name, &occurrence, &body, deliveries) {
                return;
            }
        }
        let candidates = match self.store.list_webhook_candidates().await {
            Ok(candidates) => candidates,
            Err(error) => {
                tracing::warn!(%error, "dynamic webhook lookup failed");
                Vec::new()
            }
        };
        let matched_ids = candidates
            .into_iter()
            .filter(|candidate| {
                !self.has_static_webhook(&candidate.id)
                    && candidate.enabled
                    && candidate.events.contains(&event_name)
                    && occurrence.data.matches(&candidate.filter)
            })
            .map(|candidate| candidate.id)
            .collect::<Vec<_>>();
        if !matched_ids.is_empty() {
            let dynamic = match self.store.list_webhooks_with_secrets(matched_ids).await {
                Ok(webhooks) => webhooks,
                Err(error) => {
                    tracing::warn!(%error, "dynamic webhook secret lookup failed");
                    Vec::new()
                }
            };
            for stored in dynamic {
                let Some(webhook) = dynamic_webhook(stored) else {
                    continue;
                };
                if !matches_webhook(&webhook, event_name, &occurrence) {
                    continue;
                }
                if !self.spawn_delivery(&webhook, event_name, &occurrence, &body, deliveries) {
                    return;
                }
            }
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
            let Some(pending) = self.reserve_delivery(event_name) else {
                return;
            };
            let this = self.clone();
            let occurrence = occurrence.clone();
            let body = body.clone();
            let subscription_id = subscription.id;
            deliveries.spawn(async move {
                let _pending = pending;
                this.deliver_dynamic(&subscription_id, &occurrence, &body)
                    .await;
            });
        }
    }

    /// Reserve delivery budget and spawn one static-webhook delivery. Returns `false` when
    /// the bounded delivery budget is exhausted and this occurrence must stop fanning out.
    fn spawn_delivery(
        self: &Arc<Self>,
        webhook: &Webhook,
        event: WebhookEvent,
        occurrence: &Arc<EventOccurrence>,
        body: &Arc<Vec<u8>>,
        deliveries: &mut JoinSet<()>,
    ) -> bool {
        let Some(pending) = self.reserve_delivery(event) else {
            return false;
        };
        let this = self.clone();
        let webhook = webhook.clone();
        let occurrence = occurrence.clone();
        let body = body.clone();
        deliveries.spawn(async move {
            let _pending = pending;
            this.deliver_static(&webhook, &occurrence, &body).await;
        });
        true
    }

    /// Resolve one explicit connectivity-test target without performing outbound I/O.
    pub(crate) async fn test_target(
        &self,
        webhook_id: &str,
    ) -> Result<Option<Webhook>, store::StoreError> {
        match self
            .webhooks
            .iter()
            .find(|webhook| webhook.id == webhook_id)
            .cloned()
        {
            Some(webhook) => Ok(Some(webhook)),
            None => {
                let Some(stored) = self
                    .store
                    .webhook_with_secrets(webhook_id.to_owned())
                    .await?
                else {
                    return Ok(None);
                };
                Ok(Some(dynamic_webhook(stored).ok_or_else(|| {
                    store::StoreError::internal(
                        "dynamic webhook secret material could not be opened",
                    )
                })?))
            }
        }
    }

    /// Synchronously send one `webhook.test` event to an already-resolved target, with no
    /// queue and no retries. The configured secret signs the exact body when present, and a
    /// configured bearer token adds `Authorization: Bearer <token>`.
    pub(crate) async fn send_test(
        &self,
        webhook: Webhook,
    ) -> Result<WebhookTestResponse, store::StoreError> {
        let event_id = format!("evt_{}", Uuid::new_v4().simple());
        let timestamp_ms = protocol::now_ms();
        let timestamp = protocol::format_rfc3339_utc(timestamp_ms);
        let body = serde_json::to_vec(&WireBody {
            event_id: &event_id,
            name: WEBHOOK_TEST_EVENT,
            timestamp: &timestamp,
            data: serde_json::json!({}),
            cursor: None,
            onboarding_hint: protocol::webhook_onboarding_hint(None),
        })
        .map_err(|error| {
            store::StoreError::internal(format!(
                "webhook test body could not be serialized: {error}"
            ))
        })?;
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
        Ok(response)
    }

    /// Synchronously resolve and test one webhook. Used by direct dispatcher tests; Hub
    /// HTTP calls split target lookup from outbound I/O so command permits are released
    /// before the network attempt.
    #[cfg(test)]
    pub(crate) async fn test(
        &self,
        webhook_id: &str,
    ) -> Result<Option<WebhookTestResponse>, store::StoreError> {
        let Some(webhook) = self.test_target(webhook_id).await? else {
            return Ok(None);
        };
        self.send_test(webhook).await.map(Some)
    }
}

fn matches_webhook(webhook: &Webhook, event: WebhookEvent, occurrence: &EventOccurrence) -> bool {
    webhook.enabled && webhook.events.contains(&event) && occurrence.data.matches(&webhook.filter)
}

fn static_webhook_record(webhook: &Webhook) -> WebhookRecord {
    WebhookRecord {
        id: webhook.id.clone(),
        url: webhook.url.clone(),
        events: webhook.events.clone(),
        space_id: webhook.filter.space_id.clone(),
        task_id: webhook.filter.task_id.clone(),
        worker_id: webhook.filter.worker_id.clone(),
        enabled: webhook.enabled,
        has_secret: webhook.secret.is_some(),
        has_bearer_token: webhook.bearer_token.is_some(),
        header_names: webhook.headers.keys().cloned().collect(),
        source: WebhookSource::Static,
        created_at_ms: None,
        updated_at_ms: None,
    }
}

fn dynamic_webhook(stored: StoredWebhookWithSecrets) -> Option<Webhook> {
    let StoredWebhookWithSecrets {
        webhook,
        secret,
        bearer_token,
        headers,
    } = stored;
    if (webhook.has_secret && secret.is_none())
        || (webhook.has_bearer_token && bearer_token.is_none())
        || (webhook.has_headers && headers.is_empty())
    {
        tracing::warn!(
            webhook = %webhook.id,
            "dynamic webhook secret material could not be opened; delivery skipped"
        );
        return None;
    }
    Some(Webhook {
        id: webhook.id,
        url: webhook.url,
        secret: secret.map(Secret::from_bytes),
        bearer_token: bearer_token.map(Secret::from_bytes),
        headers: headers
            .into_iter()
            .map(|(name, value)| (name, Secret::from_bytes(value)))
            .collect(),
        events: webhook.events,
        filter: webhook.filter,
        enabled: webhook.enabled,
    })
}

/// Sanitized response projection for one stored dynamic webhook.
pub(crate) fn stored_webhook_record(webhook: &StoredWebhook) -> WebhookRecord {
    WebhookRecord {
        id: webhook.id.clone(),
        url: webhook.url.clone(),
        events: webhook.events.clone(),
        space_id: webhook.filter.space_id.clone(),
        task_id: webhook.filter.task_id.clone(),
        worker_id: webhook.filter.worker_id.clone(),
        enabled: webhook.enabled,
        has_secret: webhook.has_secret,
        has_bearer_token: webhook.has_bearer_token,
        header_names: webhook.header_names.clone(),
        source: WebhookSource::Dynamic,
        created_at_ms: Some(webhook.created_at_ms),
        updated_at_ms: Some(webhook.updated_at_ms),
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
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let mut mac = hmac::Context::with_key(&key);
    mac.update(webhook_id.as_bytes());
    mac.update(b".");
    mac.update(timestamp_secs.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("v1,{}", STANDARD.encode(mac.sign().as_ref()))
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
